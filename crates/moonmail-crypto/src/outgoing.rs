//! Wrap a frozen outgoing message in S/MIME or PGP/MIME before it enters the
//! Outbox. The routing headers (From, To, Cc, Subject, Date, Message-ID,
//! threading) stay outside; the content headers and body become the protected
//! entity. Subject and recipients therefore remain visible to servers.
//!
//! Sign-and-encrypt nests: the `multipart/signed` entity is encrypted, as
//! RFC 8551 §3.7 and RFC 3156 §6.1 describe, for both protocols.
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
    #[error("the frozen message has no header/body separator")]
    Malformed,
    #[error("the message body is not 7-bit clean, so it cannot be signed safely")]
    EightBit,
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
    let Some(protocol) = protection.protocol.filter(|_| protection.is_requested()) else {
        return Ok(raw.to_vec());
    };
    let raw = canonical(raw);
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or(ProtectError::Malformed)?;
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
