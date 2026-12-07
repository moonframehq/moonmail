//! A per-account exception for a server certificate the system does not trust.
//!
//! Semantics, kept deliberately narrow:
//! - Only an Other Mail Account (custom servers) can hold a pin. Provider
//!   presets, OAuth sign-in and JMAP (HTTPS) always need system trust.
//! - A pin names one host and the SHA-256 of one end-entity certificate, in DER.
//! - With a pin for a host, that host must present exactly the pinned
//!   certificate. Any other certificate fails before credentials are sent,
//!   even one the system would trust: the user re-checks the server.
//! - A pin never relaxes encryption: the connection is TLS or STARTTLS as
//!   configured, with the server's handshake signature checked against the
//!   pinned certificate's key. There is no plaintext mode.
//! - Hosts without a pin use system trust only, as before.
use {
    crate::{Account, Error, Provider, Result, Transport},
    rustls::{
        DigitallySignedStruct, SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        crypto::CryptoProvider,
        pki_types::{CertificateDer, ServerName, UnixTime},
    },
    serde::{Deserialize, Serialize},
    sha2::{Digest, Sha256},
    std::sync::Arc,
};

const MAX_PINS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertificatePin {
    pub host: String,
    /// Lowercase hex SHA-256 of the end-entity certificate's DER bytes.
    pub sha256: String,
}

#[derive(Debug, thiserror::Error)]
pub enum CertificateError {
    #[error(
        "{host} presented a different certificate from the one you trusted for this account; Moonmail did not sign in. Check the server, then remove the exception in Internet Accounts"
    )]
    Changed { host: String },
    #[error("{host} presented no certificate")]
    Missing { host: String },
    #[error(
        "The secure connection to {host}:{port} failed; its certificate may not be trusted. Moonmail sent no password"
    )]
    Handshake { host: String, port: u16 },
}

/// Lowercase hex SHA-256 of a certificate's DER bytes.
pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn validate_pins(account: &Account) -> Result<()> {
    let pins = &account.certificate_pins;
    if pins.is_empty() {
        return Ok(());
    }
    if account.provider != Provider::Other || account.transport != Transport::Imap {
        return Err(Error::Invalid(
            "Certificate exceptions are only for IMAP Other Mail Accounts",
        ));
    }
    if pins.len() > MAX_PINS
        || pins.iter().enumerate().any(|(index, pin)| {
            !crate::account::valid_host(&pin.host)
                || pin.sha256.len() != 64
                || !pin
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || pins[..index]
                    .iter()
                    .any(|other| other.host.eq_ignore_ascii_case(&pin.host))
        })
    {
        return Err(Error::Invalid("Invalid certificate exception"));
    }
    Ok(())
}

impl Account {
    /// The pinned fingerprint for `host`, if the user trusted one.
    pub fn certificate_pin(&self, host: &str) -> Option<&str> {
        self.certificate_pins
            .iter()
            .find(|pin| pin.host.eq_ignore_ascii_case(host))
            .map(|pin| pin.sha256.as_str())
    }
}

/// Fail unless `presented` is exactly the pinned certificate.
pub(crate) fn check_pin(
    host: &str,
    pin: &str,
    presented: Option<&[u8]>,
) -> std::result::Result<(), CertificateError> {
    let der = presented.ok_or_else(|| CertificateError::Missing { host: host.into() })?;
    if fingerprint(der) == pin {
        Ok(())
    } else {
        tracing::warn!("pinned certificate mismatch; connection refused");
        Err(CertificateError::Changed { host: host.into() })
    }
}

/// A native-tls connector for a pinned IMAP host. It skips chain and name
/// checks, so the caller must run `check_pin` on the peer certificate right
/// after the handshake and before reading or writing anything else.
pub(crate) fn pinned_imap_connector() -> Result<native_tls::TlsConnector> {
    Ok(native_tls::TlsConnector::builder()
        .danger_accept_invalid_certs(true)
        .danger_accept_invalid_hostnames(true)
        .min_protocol_version(Some(native_tls::Protocol::Tlsv12))
        .build()?)
}

/// Accepts exactly one end-entity certificate. Handshake signatures are still
/// verified against its key, so a peer without the private key fails.
#[derive(Debug)]
pub(crate) struct PinnedVerifier {
    host: String,
    sha256: String,
    provider: Arc<CryptoProvider>,
}

impl PinnedVerifier {
    pub(crate) fn new(host: &str, sha256: &str, provider: Arc<CryptoProvider>) -> Self {
        Self {
            host: host.into(),
            sha256: sha256.into(),
            provider,
        }
    }
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        check_pin(&self.host, &self.sha256, Some(end_entity.as_ref()))
            .map(|()| ServerCertVerified::assertion())
            .map_err(|error| {
                rustls::Error::InvalidCertificate(rustls::CertificateError::Other(
                    rustls::OtherError(Arc::new(error)),
                ))
            })
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Whether an SMTP failure is the server's certificate being refused.
pub fn smtp_certificate_refused(error: &crate::SubmitError) -> bool {
    matches!(
        error,
        crate::SubmitError::Connect(mail_send::Error::Tls(error))
            if matches!(**error, rustls::Error::InvalidCertificate(_))
    )
}

/// Whether a setup or sync failure may be an untrusted certificate, which a
/// certificate exception could address.
pub fn certificate_refused(error: &Error) -> bool {
    match error {
        Error::Certificate(CertificateError::Handshake { .. }) => true,
        Error::Submission(error) => smtp_certificate_refused(error),
        Error::AccountSync { source, .. } => certificate_refused(source),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn other() -> Result<Account> {
        Account::preset(Provider::Other, "alice@example.org")
    }

    #[test]
    fn pins_are_bounded_unique_and_only_for_custom_servers() -> Result<()> {
        let pin = |host: &str, sha256: &str| CertificatePin {
            host: host.into(),
            sha256: sha256.into(),
        };
        let good = fingerprint(b"synthetic");
        let mut account = other()?;
        account.imap_host = "mail.example.org".into();
        account.smtp_host = "mail.example.org".into();
        account.certificate_pins = vec![pin("mail.example.org", &good)];
        account.validate()?;
        assert_eq!(
            account.certificate_pin("MAIL.example.org"),
            Some(good.as_str())
        );
        assert_eq!(account.certificate_pin("other.example.org"), None);
        for pins in [
            vec![pin("mail.example.org", &good.to_uppercase())],
            vec![pin("mail.example.org", &good[..63])],
            vec![pin("https://mail.example.org", &good)],
            vec![
                pin("mail.example.org", &good),
                pin("Mail.example.org", &good),
            ],
        ] {
            account.certificate_pins = pins;
            assert!(account.validate().is_err());
        }
        let mut preset = Account::preset(Provider::Fastmail, "alice@fastmail.com")?;
        preset.certificate_pins = vec![pin("imap.fastmail.com", &good)];
        assert!(preset.validate().is_err(), "presets never take exceptions");
        Ok(())
    }

    #[test]
    fn a_pin_accepts_only_the_exact_certificate() {
        let pin = fingerprint(b"pinned");
        assert!(check_pin("mail.example.org", &pin, Some(b"pinned")).is_ok());
        assert!(matches!(
            check_pin("mail.example.org", &pin, Some(b"replaced")),
            Err(CertificateError::Changed { .. })
        ));
        assert!(matches!(
            check_pin("mail.example.org", &pin, None),
            Err(CertificateError::Missing { .. })
        ));
    }
}
