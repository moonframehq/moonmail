//! Wrap a frozen outgoing message in S/MIME or PGP/MIME before it enters the
//! Outbox. The routing headers (From, To, Cc, Subject, Date, Message-ID,
//! threading) stay outside; the content headers and body become the protected
//! entity. Subject and recipients therefore remain visible to servers.
//!
//! Sign-and-encrypt nests: the `multipart/signed` entity is encrypted, as
//! RFC 8551 §3.7 and RFC 3156 §6.1 describe, for both protocols.
//!
//! Encryption refuses Bcc recipients. Each recipient's key ID (OpenPGP) or
//! certificate issuer and serial (S/MIME) is readable in the one encrypted
//! part every recipient gets, which would reveal them. GnuPG can hide key IDs
//! but the Security framework cannot, and separate per-Bcc copies would need
//! several Outbox entries for one draft.
use {
    crate::{Encryptor, Protocol, Signer, structure::canonical},
    base64::Engine,
    serde::{Deserialize, Serialize},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Protection {
    pub protocol: Option<Protocol>,
    pub sign: bool,
    pub encrypt: bool,
}

impl Protection {
    pub fn is_requested(&self) -> bool {
        self.protocol.is_some() && (self.sign || self.encrypt)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProtectError<S: std::error::Error + 'static, E: std::error::Error + 'static> {
    #[error("choose S/MIME or OpenPGP before signing or encrypting")]
    MissingProtocol,
    #[error("the frozen message has no header/body separator")]
    Malformed,
    #[error("the message body is not 7-bit clean, so it cannot be signed safely")]
    EightBit,
    #[error(
        "encrypted mail cannot have Bcc recipients ({}): their keys would be visible to everyone it reaches. Send them a separate message",
        .0.join(", ")
    )]
    Bcc(Vec<String>),
    #[error(transparent)]
    Sign(S),
    #[error(transparent)]
    Encrypt(E),
}

/// Apply `protection` to `raw`, a complete RFC 5322 message with CRLF lines.
/// `recipients` are the envelope recipients; the sender is always added so the
/// Sent copy can be decrypted. Returns `raw` unchanged when nothing applies.
pub fn protect<S: Signer, E: Encryptor>(
    raw: &[u8],
    sender: &str,
    recipients: &[String],
    protection: Protection,
    signer: &S,
    encryptor: &E,
) -> Result<Vec<u8>, ProtectError<S::Error, E::Error>> {
    if !protection.sign && !protection.encrypt {
        return Ok(raw.to_vec());
    }
    let protocol = protection.protocol.ok_or(ProtectError::MissingProtocol)?;
    let raw = canonical(raw);
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or(ProtectError::Malformed)?;
    if protection.encrypt {
        let bcc = hidden_recipients(&raw[..split + 2], sender, recipients);
        if !bcc.is_empty() {
            return Err(ProtectError::Bcc(bcc));
        }
    }
    let (outer, mut entity) = headers_split(&raw[..split + 2], &raw[split + 4..]);
    if protection.sign {
        if entity.iter().any(|byte| *byte >= 0x80) {
            return Err(ProtectError::EightBit);
        }
        let signature = signer
            .sign_detached(sender, &entity)
            .map_err(ProtectError::Sign)?;
        entity = signed_entity(protocol, &entity, &signature.bytes, &signature.micalg);
    }
    if protection.encrypt {
        let mut targets: Vec<String> = Vec::with_capacity(recipients.len() + 1);
        for address in recipients.iter().map(String::as_str).chain([sender]) {
            if !targets
                .iter()
                .any(|known| known.eq_ignore_ascii_case(address))
            {
                targets.push(address.to_owned());
            }
        }
        let ciphertext = encryptor
            .encrypt(&targets, &entity)
            .map_err(ProtectError::Encrypt)?;
        entity = encrypted_entity(protocol, &ciphertext);
    }
    let mut message = outer;
    message.extend_from_slice(b"MIME-Version: 1.0\r\n");
    message.extend_from_slice(&entity);
    Ok(message)
}

/// Envelope recipients that no To or Cc header names, other than the sender.
fn hidden_recipients(headers: &[u8], sender: &str, recipients: &[String]) -> Vec<String> {
    let mut visible: Vec<String> = Vec::new();
    if let Ok((fields, _)) = mailparse::parse_headers(headers) {
        for field in fields.iter().filter(|field| {
            let key = field.get_key_ref();
            key.eq_ignore_ascii_case("to") || key.eq_ignore_ascii_case("cc")
        }) {
            if let Ok(list) = mailparse::addrparse_header(field) {
                for address in list.iter() {
                    match address {
                        mailparse::MailAddr::Single(info) => visible.push(info.addr.clone()),
                        mailparse::MailAddr::Group(group) => {
                            visible.extend(group.addrs.iter().map(|info| info.addr.clone()));
                        },
                    }
                }
            }
        }
    }
    recipients
        .iter()
        .filter(|address| {
            !address.eq_ignore_ascii_case(sender)
                && !visible
                    .iter()
                    .any(|known| known.trim().eq_ignore_ascii_case(address.trim()))
        })
        .cloned()
        .collect()
}

/// Routing headers, and the content headers + blank line + body as one entity.
/// Header folding is preserved because continuation lines follow their field.
fn headers_split(headers: &[u8], body: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut outer = Vec::with_capacity(headers.len());
    let mut inner = Vec::new();
    let (mut into_inner, mut skip) = (false, false);
    for line in headers.split_inclusive(|byte| *byte == b'\n') {
        // Continuation lines stay with the field they fold.
        if !matches!(line.first(), Some(b' ' | b'\t')) {
            let name = line.split(|byte| *byte == b':').next().unwrap_or_default();
            let name = String::from_utf8_lossy(name).trim().to_ascii_lowercase();
            skip = name == "mime-version";
            into_inner = name.starts_with("content-");
        }
        if skip {
            continue;
        }
        if into_inner {
            inner.extend_from_slice(line);
        } else {
            outer.extend_from_slice(line);
        }
    }
    if inner.is_empty() {
        inner.extend_from_slice(b"Content-Type: text/plain; charset=us-ascii\r\n");
    }
    inner.extend_from_slice(b"\r\n");
    inner.extend_from_slice(body);
    (outer, inner)
}

fn boundary(kind: &str) -> String {
    format!("moonmail-{kind}-{}", uuid::Uuid::new_v4().simple())
}

fn base64_lines(bytes: &[u8]) -> Vec<u8> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut out = Vec::with_capacity(encoded.len() + encoded.len() / 38);
    for chunk in encoded.as_bytes().chunks(76) {
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\r\n");
    }
    out
}

fn signed_entity(protocol: Protocol, content: &[u8], signature: &[u8], micalg: &str) -> Vec<u8> {
    let b = boundary("signed");
    let (kind, part) = match protocol {
        Protocol::Smime => (
            "application/pkcs7-signature",
            [
                b"Content-Type: application/pkcs7-signature; name=\"smime.p7s\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"smime.p7s\"\r\n\r\n".as_slice(),
                &base64_lines(signature),
            ]
            .concat(),
        ),
        Protocol::OpenPgp => (
            "application/pgp-signature",
            [
                b"Content-Type: application/pgp-signature; name=\"signature.asc\"\r\nContent-Description: OpenPGP digital signature\r\nContent-Disposition: attachment; filename=\"signature.asc\"\r\n\r\n".as_slice(),
                &canonical(signature),
            ]
            .concat(),
        ),
    };
    let mut out = format!(
        "Content-Type: multipart/signed; protocol=\"{kind}\"; micalg={micalg}; boundary=\"{b}\"\r\n\r\nThis is a cryptographically signed message in MIME format.\r\n\r\n--{b}\r\n"
    )
    .into_bytes();
    // The signed bytes end where the delimiter's leading CRLF begins.
    out.extend_from_slice(content);
    out.extend_from_slice(format!("\r\n--{b}\r\n").as_bytes());
    out.extend_from_slice(&part);
    if !part.ends_with(b"\r\n") {
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
    out
}

fn encrypted_entity(protocol: Protocol, ciphertext: &[u8]) -> Vec<u8> {
    match protocol {
        Protocol::Smime => [
            b"Content-Type: application/pkcs7-mime; smime-type=enveloped-data; name=\"smime.p7m\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"smime.p7m\"\r\n\r\n".as_slice(),
            &base64_lines(ciphertext),
        ]
        .concat(),
        Protocol::OpenPgp => {
            let b = boundary("encrypted");
            let mut out = format!(
                "Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"{b}\"\r\n\r\nThis is an OpenPGP/MIME encrypted message (RFC 3156).\r\n\r\n--{b}\r\nContent-Type: application/pgp-encrypted\r\nContent-Description: PGP/MIME version identification\r\n\r\nVersion: 1\r\n\r\n--{b}\r\nContent-Type: application/octet-stream; name=\"encrypted.asc\"\r\nContent-Description: OpenPGP encrypted message\r\nContent-Disposition: inline; filename=\"encrypted.asc\"\r\n\r\n"
            )
            .into_bytes();
            out.extend_from_slice(&canonical(ciphertext));
            if !out.ends_with(b"\r\n") {
                out.extend_from_slice(b"\r\n");
            }
            out.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
            out
        },
    }
}

#[cfg(test)]
mod tests {
    use {super::*, crate::DetachedSignature, std::cell::Cell};

    #[derive(Debug, thiserror::Error)]
    #[error("unused")]
    struct Never;

    #[derive(Default)]
    struct Recorder(Cell<bool>);

    impl Signer for Recorder {
        type Error = Never;
        fn sign_detached(&self, _: &str, _: &[u8]) -> Result<DetachedSignature, Never> {
            Ok(DetachedSignature {
                bytes: b"SIG".to_vec(),
                micalg: "sha-256".into(),
            })
        }
    }

    impl Encryptor for Recorder {
        type Error = Never;
        fn encrypt(&self, _: &[String], content: &[u8]) -> Result<Vec<u8>, Never> {
            self.0.set(true);
            Ok(content.to_vec())
        }
    }

    const RAW: &[u8] = b"From: a@example.test\r\nTo: Bob <b@example.test>\r\nCc: c@example.test, Team: d@example.test;\r\nSubject: s\r\nContent-Type: text/plain\r\n\r\nbody\r\n";

    fn run(recipients: &[&str]) -> (Result<Vec<u8>, ProtectError<Never, Never>>, bool) {
        let engine = Recorder::default();
        let recipients: Vec<String> = recipients.iter().map(|a| (*a).to_owned()).collect();
        let protection = Protection {
            protocol: Some(Protocol::OpenPgp),
            sign: true,
            encrypt: true,
        };
        let result = protect(
            RAW,
            "a@example.test",
            &recipients,
            protection,
            &engine,
            &engine,
        );
        (result, engine.0.get())
    }

    #[test]
    fn encryption_refuses_bcc_recipients_before_encrypting() {
        let (result, encrypted) = run(&["b@example.test", "hidden@example.test", "C@example.test"]);
        assert!(!encrypted);
        assert!(
            matches!(result, Err(ProtectError::Bcc(ref bcc)) if bcc == &["hidden@example.test"])
        );
        // To, Cc, group members and the sender's own Bcc copy are not hidden.
        let (result, encrypted) = run(&[
            "b@example.test",
            "c@example.test",
            "d@example.test",
            "a@example.test",
        ]);
        assert!(result.is_ok() && encrypted);
    }

    #[test]
    fn missing_protocol_fails_closed_instead_of_sending_plaintext() {
        let engine = Recorder::default();
        let protection = Protection {
            protocol: None,
            sign: false,
            encrypt: true,
        };
        let result = protect(
            RAW,
            "a@example.test",
            &["b@example.test".into()],
            protection,
            &engine,
            &engine,
        );
        assert!(matches!(result, Err(ProtectError::MissingProtocol)));
        assert!(!engine.0.get());
    }
}
