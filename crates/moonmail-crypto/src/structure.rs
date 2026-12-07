//! Recognize MIME protection and retain exact signed bytes and part boundaries.
use {
    crate::Protocol,
    mailparse::{MailHeaderMap, ParsedContentType},
};

#[derive(Debug, thiserror::Error)]
pub enum StructureError {
    #[error("Too many MIME parts to check")]
    Limit,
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
    Inline {
        charset: String,
        payload: Vec<u8>,
        encrypted: bool,
    },
    /// A `multipart/mixed` whose protected parts are listed. `other_bodies`
    /// counts unprotected parts that are not attachments: body text the
    /// sender added beside the protected parts.
    Mixed {
        parts: Vec<ProtectedPart>,
        other_bodies: usize,
    },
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

#[derive(Debug, PartialEq, Eq)]
pub struct ProtectedPart {
    pub number: usize,
    pub range: std::ops::Range<usize>,
    pub envelope: Envelope,
}

impl Envelope {
    pub fn protocol(&self) -> Option<Protocol> {
        match self {
            Self::Signed { protocol, .. } | Self::Opaque { protocol, .. } => Some(*protocol),
            Self::Mixed { parts, .. } => parts.iter().find_map(|p| p.envelope.protocol()),
            Self::Inline { .. } => Some(Protocol::OpenPgp),
            Self::Plain | Self::Unsupported(_) => None,
        }
    }
}

/// Fast reader dispatch. Encoded bodies and multipart traversal go to the worker.
pub fn needs_check(raw: &[u8]) -> bool {
    let Ok((headers, offset)) = mailparse::parse_headers(raw) else {
        return true;
    };
    let kind = headers
        .get_first_value("Content-Type")
        .map(|s| mailparse::parse_content_type(&s).mimetype)
        .unwrap_or_else(|| "text/plain".into());
    match kind.as_str() {
        "multipart/mixed"
        | "multipart/signed"
        | "multipart/encrypted"
        | "application/pkcs7-mime"
        | "application/x-pkcs7-mime" => true,
        "text/plain" => {
            headers
                .get_first_value("Content-Transfer-Encoding")
                .is_some_and(|s| {
                    s.eq_ignore_ascii_case("base64") || s.eq_ignore_ascii_case("quoted-printable")
                })
                || raw[offset..]
                    .trim_ascii_start()
                    .starts_with(b"-----BEGIN PGP")
        },
        _ => false,
    }
}

pub fn envelope(raw: &[u8]) -> Result<Envelope, StructureError> {
    envelope_at(raw, 0)
}

fn envelope_at(raw: &[u8], depth: usize) -> Result<Envelope, StructureError> {
    let (headers, body_start) = mailparse::parse_headers(raw)?;
    let values = headers.get_all_values("Content-Type");
    // Parsers disagree about which of several Content-Type fields wins (the
    // reader's uses the last, this one the first), so a signature checked
    // under one could be displayed under another.
    if values.len() > 1 {
        let structural = values.iter().any(|value| {
            let kind = mailparse::parse_content_type(value).mimetype;
            kind.starts_with("multipart/") || kind.contains("pkcs7") || kind.contains("pgp")
        });
        if structural {
            return Ok(Envelope::Unsupported(
                "conflicting Content-Type headers".into(),
            ));
        }
    }
    let value = values
        .into_iter()
        .next()
        .unwrap_or_else(|| "text/plain".into());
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
                encrypted: !crate::cms::is_plain_signed_data(&payload),
                payload,
            })
        },
        "text/plain" => {
            let encoded = headers.get_first_value("Content-Transfer-Encoding");
            if !body.trim_ascii_start().starts_with(b"-----BEGIN PGP")
                && !encoded.is_some_and(|v| {
                    v.eq_ignore_ascii_case("base64") || v.eq_ignore_ascii_case("quoted-printable")
                })
            {
                return Ok(Envelope::Plain);
            }
            let payload = decoded(raw)?;
            let bytes = payload.trim_ascii();
            for (begin, end, encrypted) in [
                (
                    "-----BEGIN PGP SIGNED MESSAGE-----",
                    "-----END PGP SIGNATURE-----",
                    false,
                ),
                (
                    "-----BEGIN PGP MESSAGE-----",
                    "-----END PGP MESSAGE-----",
                    true,
                ),
            ] {
                if bytes
                    .split(|b| *b == b'\n')
                    .next()
                    .is_some_and(|line| trim_line_end(line) == begin.as_bytes())
                    && bytes.ends_with(end.as_bytes())
                    && bytes
                        .split(|b| *b == b'\n')
                        .filter(|line| trim_line_end(line) == end.as_bytes())
                        .count()
                        == 1
                {
                    // Copy only a safe charset name into the display entity.
                    let charset = kind
                        .params
                        .get("charset")
                        .map(String::as_str)
                        .filter(|s| {
                            !s.is_empty()
                                && s.bytes()
                                    .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
                        })
                        .unwrap_or("utf-8")
                        .to_owned();
                    return Ok(Envelope::Inline {
                        charset,
                        payload: bytes.to_vec(),
                        encrypted,
                    });
                }
            }
            Ok(Envelope::Plain)
        },
        "multipart/mixed" if depth < 8 => {
            let mut protected = Vec::new();
            let mut other_bodies = 0;
            for (index, part) in mime_parts(body, &kind, "multipart/mixed")?
                .into_iter()
                .enumerate()
            {
                let (headers, _) = mailparse::parse_headers(part)?;
                if headers
                    .get_first_value("Content-Disposition")
                    .is_some_and(|v| {
                        v.split(';')
                            .next()
                            .is_some_and(|d| d.trim().eq_ignore_ascii_case("attachment"))
                    })
                {
                    continue;
                }
                let inner = envelope_at(part, depth + 1)?;
                if inner == Envelope::Plain {
                    other_bodies += 1;
                } else {
                    // mime_parts always returns subslices of this original.
                    let start = part.as_ptr() as usize - raw.as_ptr() as usize;
                    protected.push(ProtectedPart {
                        number: index + 1,
                        range: start..start + part.len(),
                        envelope: inner,
                    });
                }
            }
            if protected.is_empty() {
                Ok(Envelope::Plain)
            } else {
                Ok(Envelope::Mixed {
                    parts: protected,
                    other_bodies,
                })
            }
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
    let parts = mime_parts(body, kind, name)?;
    parts.try_into().map_err(|_| StructureError::Parts(name))
}

fn mime_parts<'a>(
    body: &'a [u8],
    kind: &ParsedContentType,
    name: &'static str,
) -> Result<Vec<&'a [u8]>, StructureError> {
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
                if parts.len() >= 1024 {
                    return Err(StructureError::Limit);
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
    if !closed {
        return Err(StructureError::Parts(name));
    }
    Ok(parts)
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
        let signed =
            crate::cms::tests::signed_data(&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01]);
        let encrypted = |raw: String| match envelope(raw.as_bytes()) {
            Ok(Envelope::Opaque { encrypted, .. }) => Ok(encrypted),
            Ok(other) => panic!("not opaque: {other:?}"),
            Err(error) => Err(error),
        };
        // Enveloped data labelled signed-data still waits for Decrypt.
        assert!(encrypted(message("signed-data", &enveloped))?);
        assert!(!encrypted(message("enveloped-data", &signed))?);
        assert!(encrypted(message("signed-data", b"garbage"))?);
        // A signature over an enveloped layer still needs consent to open.
        let nested = crate::cms::tests::signed_data(&enveloped[4..]);
        assert!(encrypted(message("signed-data", &nested))?);
        Ok(())
    }

    #[test]
    fn conflicting_content_types_are_not_checked() -> Result<(), StructureError> {
        let doubled = b"Content-Type: multipart/signed; protocol=\"application/pgp-signature\"; boundary=s\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\n\r\nshown\r\n--x--\r\n";
        assert!(matches!(envelope(doubled)?, Envelope::Unsupported(_)));
        Ok(())
    }

    #[test]
    fn mixed_counts_unprotected_body_parts() -> Result<(), StructureError> {
        let mixed = [
            b"Content-Type: multipart/mixed; boundary=outer\r\n\r\n--outer\r\nContent-Type: text/plain\r\n\r\nintro\r\n--outer\r\n".as_slice(),
            &SIGNED[..SIGNED.len() - 10],
            b"\r\n--outer\r\nContent-Disposition: attachment\r\n\r\nfile\r\n--outer--\r\n",
        ]
        .concat();
        let Envelope::Mixed {
            parts,
            other_bodies,
        } = envelope(&mixed)?
        else {
            panic!("not mixed");
        };
        assert_eq!((parts.len(), other_bodies), (1, 1));
        Ok(())
    }

    #[test]
    fn canonical_restores_crlf_only_where_missing() {
        assert_eq!(canonical(b"a\nb\r\nc\n"), b"a\r\nb\r\nc\r\n");
    }
}
