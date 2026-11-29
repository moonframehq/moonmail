//! Recognize the RFC 8551 (S/MIME) and RFC 3156 (PGP/MIME) envelopes at the
//! root of a message and slice out the exact bytes each check needs. Only the
//! root entity is examined: a signed part nested inside `multipart/mixed`
//! (for example after a mailing list appends a footer) is reported as unsigned.
use {
    crate::Protocol,
    mailparse::{MailHeaderMap, ParsedContentType},
};

#[derive(Debug, thiserror::Error)]
pub enum StructureError {
    #[error("the message headers are malformed")]
    Headers(#[from] mailparse::MailParseError),
    #[error("the {0} envelope has no boundary")]
    Boundary(&'static str),
    #[error("the {0} envelope must contain exactly two parts")]
    Parts(&'static str),
}

/// What protects the root entity. Byte slices are owned so they can move to a
/// verification worker.
#[derive(Debug, PartialEq, Eq)]
pub enum Envelope {
    Plain,
    /// `multipart/signed`: the first part exactly as signed (CRLF canonical) and
    /// the decoded detached signature.
    Signed {
        protocol: Protocol,
        content: Vec<u8>,
        signature: Vec<u8>,
    },
    /// `application/pkcs7-mime` (DER) or the encrypted part of
    /// `multipart/encrypted` (ASCII-armored OpenPGP). `encrypted` is false only
    /// for S/MIME `smime-type=signed-data`, whose content is merely wrapped.
    Opaque {
        protocol: Protocol,
        payload: Vec<u8>,
        encrypted: bool,
    },
    /// A `multipart/signed` or `multipart/encrypted` whose protocol Moonmail
    /// does not implement.
    Unsupported(String),
}

impl Envelope {
    pub fn protocol(&self) -> Option<Protocol> {
        match self {
            Self::Signed { protocol, .. } | Self::Opaque { protocol, .. } => Some(*protocol),
            Self::Plain | Self::Unsupported(_) => None,
        }
    }
}

pub fn envelope(raw: &[u8]) -> Result<Envelope, StructureError> {
    let (headers, body_start) = mailparse::parse_headers(raw)?;
    let Some(value) = headers.get_first_value("Content-Type") else {
        return Ok(Envelope::Plain);
    };
    let kind = mailparse::parse_content_type(&value);
    let param = |name: &str| {
        kind.params
            .get(name)
            .map(|value| value.to_ascii_lowercase())
    };
    let body = raw.get(body_start..).unwrap_or_default();
    match kind.mimetype.as_str() {
        "multipart/signed" => {
            let protocol = match param("protocol").as_deref() {
                Some("application/pkcs7-signature" | "application/x-pkcs7-signature") => {
                    Protocol::Smime
                },
                Some("application/pgp-signature") => Protocol::OpenPgp,
                other => return Ok(Envelope::Unsupported(other.unwrap_or_default().into())),
            };
            let [content, signature] = two_parts(body, &kind, "multipart/signed")?;
            Ok(Envelope::Signed {
                protocol,
                content: canonical(content),
                signature: decoded(signature)?,
            })
        },
        "multipart/encrypted" => {
            if param("protocol").as_deref() != Some("application/pgp-encrypted") {
                return Ok(Envelope::Unsupported(param("protocol").unwrap_or_default()));
            }
            let [_version, payload] = two_parts(body, &kind, "multipart/encrypted")?;
            Ok(Envelope::Opaque {
                protocol: Protocol::OpenPgp,
                payload: decoded(payload)?,
                encrypted: true,
            })
        },
        "application/pkcs7-mime" | "application/x-pkcs7-mime" => {
            // The `smime-type` parameter is the sender's claim; opening an
            // enveloped structure uses a private key, so decide from the CMS
            // content type itself.
            let payload = mailparse::parse_mail(raw)?.get_body_raw()?;
            Ok(Envelope::Opaque {
                protocol: Protocol::Smime,
                encrypted: !is_signed_data(&payload),
                payload,
            })
        },
        _ => Ok(Envelope::Plain),
    }
}

/// The parts between delimiters, excluding the CRLF that RFC 2046 assigns to
/// the following delimiter. The preamble and epilogue are ignored.
fn two_parts<'a>(
    body: &'a [u8],
    kind: &ParsedContentType,
    name: &'static str,
) -> Result<[&'a [u8]; 2], StructureError> {
    let boundary = kind
        .params
        .get("boundary")
        .filter(|value| !value.is_empty())
        .ok_or(StructureError::Boundary(name))?;
    let delimiter = format!("--{boundary}");
    let mut parts = Vec::with_capacity(2);
    let mut start: Option<usize> = None;
    let mut closed = false;
    let mut offset = 0;
    while offset < body.len() {
        let end = body[offset..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(body.len(), |i| offset + i + 1);
        let line = trim_line_end(&body[offset..end]);
        if let Some(rest) = line.strip_prefix(delimiter.as_bytes())
            && is_delimiter_tail(rest)
        {
            if let Some(begin) = start {
                // Drop the line break that belongs to this delimiter.
                let mut stop = offset;
                if stop > begin && body[stop - 1] == b'\n' {
                    stop -= 1;
                    if stop > begin && body[stop - 1] == b'\r' {
                        stop -= 1;
                    }
                }
                parts.push(&body[begin..stop.max(begin)]);
            }
            if rest.starts_with(b"--") {
                closed = true;
                break;
            }
            start = Some(end);
        }
        offset = end;
    }
    if !closed || parts.len() != 2 {
        return Err(StructureError::Parts(name));
    }
    Ok([parts[0], parts[1]])
}

fn trim_line_end(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

/// A delimiter line may carry `--` (close) and trailing linear whitespace only.
fn is_delimiter_tail(rest: &[u8]) -> bool {
    let rest = rest.strip_prefix(b"--").unwrap_or(rest);
    rest.iter().all(|byte| matches!(byte, b' ' | b'\t'))
}

/// `id-signedData` (1.2.840.113549.1.7.2), DER-encoded with its tag.
const SIGNED_DATA: &[u8] = &[
    0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02,
];

/// Whether a CMS ContentInfo (RFC 5652 §3) carries SignedData. Anything else,
/// including unparseable data, counts as encrypted, so it waits for consent.
fn is_signed_data(der: &[u8]) -> bool {
    let Some((&0x30, rest)) = der.split_first() else {
        return false;
    };
    let Some((&length, rest)) = rest.split_first() else {
        return false;
    };
    // Short form, BER indefinite (0x80), or long form with 1–4 length bytes.
    let skip = match length {
        0x81..=0x84 => usize::from(length & 0x7f),
        _ => 0,
    };
    rest.get(skip..)
        .is_some_and(|content| content.starts_with(SIGNED_DATA))
}

fn decoded(part: &[u8]) -> Result<Vec<u8>, StructureError> {
    Ok(mailparse::parse_mail(part)?.get_body_raw()?)
}

/// RFC 8551 §3.1.1 and RFC 3156 §5: signatures cover CRLF line endings. Local
/// archives may hold LF-only copies, so bare LF is restored before checking.
pub fn canonical(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + bytes.len() / 32);
    let mut previous = 0u8;
    for &byte in bytes {
        if byte == b'\n' && previous != b'\r' {
            out.push(b'\r');
        }
        out.push(byte);
        previous = byte;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIGNED: &[u8] = b"Content-Type: multipart/signed; protocol=\"application/pgp-signature\"; micalg=pgp-sha256; boundary=\"b\"\r\n\r\npreamble\r\n--b\r\nContent-Type: text/plain\r\n\r\nbody\r\n\r\n--b \r\nContent-Type: application/pgp-signature\r\n\r\nSIG\r\n--b--\r\nepilogue\r\n";

    #[test]
    fn signed_content_excludes_the_delimiter_line_break() -> Result<(), StructureError> {
        let Envelope::Signed {
            protocol,
            content,
            signature,
        } = envelope(SIGNED)?
        else {
            panic!("not signed");
        };
        assert_eq!(protocol, Protocol::OpenPgp);
        // The blank line before the delimiter is content; its CRLF is not.
        assert_eq!(content, b"Content-Type: text/plain\r\n\r\nbody\r\n");
        assert_eq!(signature, b"SIG");
        Ok(())
    }

    #[test]
    fn malformed_and_unknown_envelopes() -> Result<(), StructureError> {
        let unclosed = &SIGNED[..SIGNED.len() - 18];
        assert!(matches!(envelope(unclosed), Err(StructureError::Parts(_))));
        let unknown =
            b"Content-Type: multipart/signed; protocol=\"application/x-other\"; boundary=b\r\n\r\n";
        assert_eq!(
            envelope(unknown)?,
            Envelope::Unsupported("application/x-other".into())
        );
        assert_eq!(envelope(b"Subject: plain\r\n\r\nbody")?, Envelope::Plain);
        Ok(())
    }

    #[test]
    fn smime_type_label_cannot_skip_decrypt_consent() -> Result<(), StructureError> {
        use base64::Engine;
        let message = |label: &str, der: &[u8]| {
            format!(
                "Content-Type: application/pkcs7-mime; smime-type={label}\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
                base64::engine::general_purpose::STANDARD.encode(der)
            )
        };
        let enveloped = [
            0x30, 0x80, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x03,
        ];
        let signed = [&[0x30, 0x82, 0x01, 0x00][..], SIGNED_DATA].concat();
        let encrypted = |raw: String| match envelope(raw.as_bytes()) {
            Ok(Envelope::Opaque { encrypted, .. }) => Ok(encrypted),
            Ok(other) => panic!("not opaque: {other:?}"),
            Err(error) => Err(error),
        };
        // Enveloped data labelled signed-data still waits for Decrypt.
        assert!(encrypted(message("signed-data", &enveloped))?);
        assert!(!encrypted(message("enveloped-data", &signed))?);
        assert!(encrypted(message("signed-data", b"garbage"))?);
        Ok(())
    }

    #[test]
    fn canonical_restores_crlf_only_where_missing() {
        assert_eq!(canonical(b"a\nb\r\nc\n"), b"a\r\nb\r\nc\r\n");
    }
}
