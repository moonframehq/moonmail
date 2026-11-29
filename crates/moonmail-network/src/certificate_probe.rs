//! Fetch a mail server's certificate so the user can decide whether to trust
//! it. The probe stops the handshake as soon as the certificate arrives: it
//! never authenticates, sends a password or reads mail.
use {
    crate::{Account, Error, Result, TlsMode, certificate_trust::fingerprint},
    rustls::{
        DigitallySignedStruct, SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        pki_types::{CertificateDer, ServerName, UnixTime},
    },
    serde::Serialize,
    std::{
        io::{BufRead, BufReader, Read, Write},
        net::{TcpStream, ToSocketAddrs},
        sync::{Arc, Mutex},
        time::Duration,
    },
};

const TIMEOUT: Duration = Duration::from_secs(15);

/// What the user sees before choosing to trust a certificate.
#[derive(Clone, Debug, Serialize)]
pub struct CertificateDetails {
    pub service: &'static str,
    pub host: String,
    pub port: u16,
    pub subject: String,
    pub issuer: String,
    pub not_before: String,
    pub not_after: String,
    pub names: Vec<String>,
    pub sha256: String,
    pub self_signed: bool,
    pub current: bool,
    /// The system accepts this certificate for `host`; no exception is needed.
    pub system_trusted: bool,
    /// Why the system refused it, when it did.
    pub system_error: String,
}

/// The IMAP and SMTP certificates of an account's servers, in that order; one
/// entry when both services share a host and port.
pub fn probe_certificates(account: &Account) -> Result<Vec<CertificateDetails>> {
    account.validate()?;
    let mut found = vec![probe(
        "IMAP",
        &account.imap_host,
        account.imap_port,
        account.imap_tls,
    )?];
    if (account.smtp_host.as_str(), account.smtp_port)
        != (account.imap_host.as_str(), account.imap_port)
    {
        found.push(probe(
            "SMTP",
            &account.smtp_host,
            account.smtp_port,
            account.smtp_tls,
        )?);
    }
    Ok(found)
}

fn probe(service: &'static str, host: &str, port: u16, tls: TlsMode) -> Result<CertificateDetails> {
    let mut socket = connect(host, port)?;
    if tls == TlsMode::Starttls {
        socket = if service == "IMAP" {
            let mut client = imap::Client::new(socket);
            client.read_greeting()?;
            crate::imap_tls::upgrade(client)?
        } else {
            smtp_starttls(socket)?
        };
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let capture = Arc::new(Capture {
        system: rustls_platform_verifier::Verifier::new(provider.clone())
            .map_err(|_| Error::Invalid("System certificate verification is unavailable"))?,
        seen: Mutex::new(None),
    });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::Invalid("TLS configuration failed"))?
        .dangerous()
        .with_custom_certificate_verifier(capture.clone())
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| Error::Invalid("Invalid server hostname"))?;
    let mut connection = rustls::ClientConnection::new(Arc::new(config), name)
        .map_err(|_| Error::Invalid("TLS configuration failed"))?;
    // The capture verifier always refuses, so this ends with an error once
    // the certificate has been seen (or earlier, if the server fails).
    while connection.is_handshaking() {
        if connection.complete_io(&mut socket).is_err() {
            break;
        }
    }
    let seen = capture
        .seen
        .lock()
        .map_err(|_| Error::Invalid("Certificate probe failed"))?
        .take();
    let (der, system) = seen.ok_or(Error::Invalid(
        "The server did not present a TLS certificate",
    ))?;
    details(service, host, port, &der, system)
}

fn connect(host: &str, port: u16) -> Result<TcpStream> {
    let mut last = None;
    for address in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, TIMEOUT) {
            Ok(socket) => {
                socket.set_read_timeout(Some(TIMEOUT))?;
                socket.set_write_timeout(Some(TIMEOUT))?;
                return Ok(socket);
            },
            Err(error) => last = Some(error),
        }
    }
    Err(last.map_or(Error::Invalid("No server addresses resolved"), Error::Io))
}

/// Read one SMTP reply without reading past it into the TLS handshake.
fn smtp_reply(socket: &mut TcpStream) -> Result<(u16, String)> {
    let mut text = String::new();
    for _ in 0..64 {
        let mut line = Vec::new();
        BufReader::with_capacity(1, &mut *socket)
            .take(1001)
            .read_until(b'\n', &mut line)?;
        if line.len() > 1000 || line.len() < 5 || !line.ends_with(b"\r\n") {
            return Err(Error::Invalid("Invalid SMTP reply"));
        }
        let code = std::str::from_utf8(&line[..3])
            .ok()
            .and_then(|code| code.parse().ok())
            .ok_or(Error::Invalid("Invalid SMTP reply"))?;
        text.push_str(&String::from_utf8_lossy(
            line.get(4..line.len() - 2).unwrap_or_default(),
        ));
        text.push('\n');
        match line[3] {
            b'-' => {},
            b' ' | b'\r' => return Ok((code, text)),
            _ => return Err(Error::Invalid("Invalid SMTP reply")),
        }
    }
    Err(Error::Invalid("SMTP reply is too long"))
}

fn smtp_starttls(mut socket: TcpStream) -> Result<TcpStream> {
    if smtp_reply(&mut socket)?.0 != 220 {
        return Err(Error::Invalid("SMTP server refused the connection"));
    }
    socket.write_all(b"EHLO moonmail.invalid\r\n")?;
    let (code, extensions) = smtp_reply(&mut socket)?;
    if code != 250
        || !extensions
            .lines()
            .any(|line| line.trim().eq_ignore_ascii_case("STARTTLS"))
    {
        return Err(Error::Invalid(
            "SMTP server does not offer required STARTTLS",
        ));
    }
    socket.write_all(b"STARTTLS\r\n")?;
    if smtp_reply(&mut socket)?.0 != 220 {
        return Err(Error::Invalid("SMTP STARTTLS was refused"));
    }
    Ok(socket)
}

/// The end-entity certificate's DER bytes and why the system refused it.
type Seen = (Vec<u8>, std::result::Result<(), String>);

/// Records the end-entity certificate and the system's verdict, then refuses.
struct Capture {
    system: rustls_platform_verifier::Verifier,
    seen: Mutex<Option<Seen>>,
}

impl std::fmt::Debug for Capture {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Capture")
    }
}

impl ServerCertVerifier for Capture {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let system = self
            .system
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
            .map(|_| ())
            .map_err(|error| error.to_string());
        if let Ok(mut seen) = self.seen.lock() {
            *seen = Some((end_entity.to_vec(), system));
        }
        Err(rustls::Error::General("certificate probe complete".into()))
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("certificate probe complete".into()))
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("certificate probe complete".into()))
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.system.supported_verify_schemes()
    }
}

pub(crate) fn details(
    service: &'static str,
    host: &str,
    port: u16,
    der: &[u8],
    system: std::result::Result<(), String>,
) -> Result<CertificateDetails> {
    let (_, certificate) = x509_parser::parse_x509_certificate(der)
        .map_err(|_| Error::Invalid("The server's certificate is unreadable"))?;
    let names = match certificate.subject_alternative_name() {
        Ok(Some(extension)) => extension
            .value
            .general_names
            .iter()
            .filter_map(|name| match name {
                x509_parser::extensions::GeneralName::DNSName(name) => Some((*name).to_owned()),
                x509_parser::extensions::GeneralName::IPAddress(bytes) => match bytes.len() {
                    4 => <[u8; 4]>::try_from(*bytes)
                        .ok()
                        .map(|ip| std::net::Ipv4Addr::from(ip).to_string()),
                    16 => <[u8; 16]>::try_from(*bytes)
                        .ok()
                        .map(|ip| std::net::Ipv6Addr::from(ip).to_string()),
                    _ => None,
                },
                _ => None,
            })
            .take(32)
            .collect(),
        _ => Vec::new(),
    };
    let validity = certificate.validity();
    let subject = certificate.subject().to_string();
    let issuer = certificate.issuer().to_string();
    Ok(CertificateDetails {
        service,
        host: host.into(),
        port,
        self_signed: subject == issuer,
        subject,
        issuer,
        not_before: validity.not_before.to_rfc2822().unwrap_or_default(),
        not_after: validity.not_after.to_rfc2822().unwrap_or_default(),
        current: validity.is_valid(),
        names,
        sha256: fingerprint(der),
        system_trusted: system.is_ok(),
        system_error: system.err().unwrap_or_default(),
    })
}
