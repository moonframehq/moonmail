use crate::{
    Opener, SecurityReport, SignatureReport, Verifier,
    structure::{Envelope, StructureError, envelope},
};

#[derive(Debug, thiserror::Error)]
pub enum AnalyzeError<S: std::error::Error + 'static, P: std::error::Error + 'static> {
    #[error(transparent)]
    Structure(#[from] StructureError),
    #[error(transparent)]
    Smime(S),
    #[error(transparent)]
    OpenPgp(P),
}

/// The reader's view of one message. `content` is the recovered inner MIME
/// entity when the body was opaque (decrypted, or S/MIME signed-data); it is
/// kept in memory for display and optional session search.
#[derive(Debug, Default)]
pub struct Analysis {
    pub report: SecurityReport,
    pub content: Option<Vec<u8>>,
    /// For a `multipart/signed` root, the entity its signature covers, exactly
    /// as checked. Displaying this instead of the stored body means the reader
    /// shows only signed text, whatever another MIME parser makes of the rest.
    pub signed_content: Option<Vec<u8>>,
}

/// Envelopes nest at most sign-inside-encrypt; allow one extra level.
const MAX_DEPTH: usize = 3;

/// Verifications and decryptions per message. Each one starts gpg or a CMS
/// decoder, and a crafted `multipart/mixed` could otherwise ask for thousands.
const MAX_OPERATIONS: usize = 16;

fn spend(budget: &mut usize) -> Result<(), StructureError> {
    *budget = budget.checked_sub(1).ok_or(StructureError::Limit)?;
    Ok(())
}

/// Check `raw` without changing it. Signatures are always verified; encrypted
/// payloads are opened only when `decrypt` is set, because that may prompt for
/// a passphrase or keychain access. `from` holds the From header addresses.
pub fn analyze<S, P>(
    raw: &[u8],
    from: &[String],
    smime: &S,
    pgp: &P,
    decrypt: bool,
) -> Result<Analysis, AnalyzeError<<S as Verifier>::Error, <P as Verifier>::Error>>
where
    S: Verifier + Opener<Error = <S as Verifier>::Error>,
    P: crate::InlineVerifier + Verifier + Opener<Error = <P as Verifier>::Error>,
{
    let mut budget = MAX_OPERATIONS;
    analyze_at(raw, from, smime, pgp, decrypt, 0, &mut budget)
}

fn analyze_at<S, P>(
    raw: &[u8],
    from: &[String],
    smime: &S,
    pgp: &P,
    decrypt: bool,
    depth: usize,
    budget: &mut usize,
) -> Result<Analysis, AnalyzeError<<S as Verifier>::Error, <P as Verifier>::Error>>
where
    S: Verifier + Opener<Error = <S as Verifier>::Error>,
    P: crate::InlineVerifier + Verifier + Opener<Error = <P as Verifier>::Error>,
{
    analyze_envelope(
        raw,
        envelope(raw)?,
        from,
        smime,
        pgp,
        decrypt,
        depth,
        budget,
    )
}

#[allow(clippy::too_many_arguments)]
fn analyze_envelope<S, P>(
    raw: &[u8],
    envelope: Envelope,
    from: &[String],
    smime: &S,
    pgp: &P,
    decrypt: bool,
    depth: usize,
    budget: &mut usize,
) -> Result<Analysis, AnalyzeError<<S as Verifier>::Error, <P as Verifier>::Error>>
where
    S: Verifier + Opener<Error = <S as Verifier>::Error>,
    P: crate::InlineVerifier + Opener<Error = <P as Verifier>::Error>,
{
    let mut report = SecurityReport::default();
    match envelope {
        Envelope::Mixed {
            parts,
            other_bodies,
        } => {
            // Decrypted text is shown, quoted and indexed as the message body
            // only when nothing else claims to be the body. Beside other text,
            // a sender could make a recipient decrypt and reply with someone
            // else's ciphertext while reading only the text the sender wrote.
            let sole = other_bodies == 0 && parts.len() == 1;
            let mut content = Vec::new();
            let mut copied = 0;
            let mut pending_decryption = false;
            for part in parts {
                let mut inner = analyze_envelope(
                    &raw[part.range.clone()],
                    part.envelope,
                    from,
                    smime,
                    pgp,
                    decrypt && sole,
                    depth,
                    budget,
                )?;
                if !sole && inner.report.encrypted && !inner.report.decrypted {
                    inner.report.decryption_refused = true;
                    report.decryption_refused = true;
                }
                report.part_labels.push(format!(
                    "MIME part {} only · {}",
                    part.number,
                    inner.report.label()
                ));
                report.protocol = report.protocol.or(inner.report.protocol);
                report.encrypted |= inner.report.encrypted;
                pending_decryption |= inner.report.encrypted && !inner.report.decrypted;
                if let Some(signature) = inner.report.signature
                    && report
                        .signature
                        .as_ref()
                        .is_none_or(|s| signature.verdict < s.verdict)
                {
                    report.signature = Some(signature);
                }
                if let Some(bytes) = inner.content {
                    content.extend_from_slice(&raw[copied..part.range.start]);
                    content.extend_from_slice(&bytes);
                    copied = part.range.end;
                }
            }
            // Text or attachments outside the signed part are not covered, so
            // the message as a whole is never shown as validly signed.
            if let Some(signature) = &mut report.signature
                && signature.verdict == crate::Verdict::Valid
            {
                signature.verdict = crate::Verdict::Partial;
            }
            if report.signature.is_some() {
                report
                    .part_labels
                    .insert(0, "Only part of this message is signed".into());
            }
            report.decrypted = report.encrypted && !pending_decryption;
            let content = if copied == 0 {
                None
            } else {
                content.extend_from_slice(&raw[copied..]);
                Some(content)
            };
            Ok(Analysis {
                report,
                content,
                signed_content: None,
            })
        },
        Envelope::Inline {
            payload,
            encrypted,
            charset,
        } => {
            report.protocol = Some(crate::Protocol::OpenPgp);
            report.encrypted = encrypted;
            if encrypted && !decrypt {
                return Ok(Analysis {
                    report,
                    content: None,
                    signed_content: None,
                });
            }
            spend(budget)?;
            let opened = if encrypted {
                pgp.open(&payload)
            } else {
                pgp.verify_inline(&payload)
            }
            .map_err(AnalyzeError::OpenPgp)?;
            // An armored message may turn out to be only signed.
            report.encrypted = opened.encrypted;
            report.decrypted = opened.encrypted;
            report.signature = opened
                .signature
                .map(|v| SignatureReport::new(v, from, crate::Protocol::OpenPgp));
            // Inline plaintext may itself begin with MIME-looking headers.
            let mut content =
                format!("Content-Type: text/plain; charset=\"{charset}\"\r\n\r\n").into_bytes();
            content.extend_from_slice(&opened.content);
            Ok(Analysis {
                report,
                content: Some(content),
                signed_content: None,
            })
        },
        Envelope::Plain => Ok(Analysis::default()),
        Envelope::Unsupported(protocol) => {
            report.unsupported = Some(if protocol.is_empty() {
                "unknown protocol".into()
            } else {
                protocol
            });
            Ok(Analysis {
                report,
                content: None,
                signed_content: None,
            })
        },
        Envelope::Signed {
            protocol,
            content,
            signature,
        } => {
            spend(budget)?;
            let verification = match protocol {
                crate::Protocol::Smime => smime
                    .verify_detached(&content, &signature)
                    .map_err(AnalyzeError::Smime)?,
                crate::Protocol::OpenPgp => pgp
                    .verify_detached(&content, &signature)
                    .map_err(AnalyzeError::OpenPgp)?,
            };
            report.protocol = Some(protocol);
            report.signature = Some(SignatureReport::new(verification, from, protocol));
            let mut opened = None;
            if depth + 1 < MAX_DEPTH {
                let inner = analyze_at(&content, from, smime, pgp, decrypt, depth + 1, budget)?;
                report.describe_nested(&inner.report);
                report.encrypted = inner.report.encrypted;
                report.decryption_refused = inner.report.decryption_refused;
                report.decrypted = inner.report.decrypted;
                report.unsupported = inner.report.unsupported;
                if let Some(signature) = inner.report.signature
                    && report
                        .signature
                        .as_ref()
                        .is_none_or(|s| signature.verdict < s.verdict)
                {
                    report.signature = Some(signature);
                }
                opened = inner.content;
            }
            Ok(Analysis {
                report,
                content: opened,
                signed_content: Some(content),
            })
        },
        Envelope::Opaque {
            protocol,
            payload,
            encrypted,
        } => {
            report.protocol = Some(protocol);
            report.encrypted = encrypted;
            if encrypted && !decrypt {
                return Ok(Analysis {
                    report,
                    content: None,
                    signed_content: None,
                });
            }
            spend(budget)?;
            let opened = match protocol {
                crate::Protocol::Smime => smime.open(&payload).map_err(AnalyzeError::Smime)?,
                crate::Protocol::OpenPgp => pgp.open(&payload).map_err(AnalyzeError::OpenPgp)?,
            };
            // The structure decides when consent is needed; after opening,
            // report what the payload actually was (an armored OpenPGP
            // message may be only signed).
            report.encrypted = opened.encrypted;
            report.decrypted = opened.encrypted;
            report.signature = opened
                .signature
                .map(|verification| SignatureReport::new(verification, from, protocol));
            let outer_encrypted = report.encrypted;
            let mut content = opened.content;
            if depth + 1 < MAX_DEPTH {
                let inner = analyze_at(&content, from, smime, pgp, decrypt, depth + 1, budget)?;
                report.describe_nested(&inner.report);
                report.decryption_refused |= inner.report.decryption_refused;
                if let Some(inner_sig) = inner.report.signature {
                    let replace = report
                        .signature
                        .as_ref()
                        .is_none_or(|s| inner_sig.verdict < s.verdict);
                    if replace {
                        report.signature = Some(inner_sig);
                    }
                }
                if inner.report.encrypted {
                    report.encrypted = true;
                    report.decrypted =
                        (!outer_encrypted || report.decrypted) && inner.report.decrypted;
                }
                if report.unsupported.is_none() && inner.report.unsupported.is_some() {
                    report.unsupported = inner.report.unsupported;
                }
                if let Some(inner) = inner.content {
                    content = inner;
                }
            }
            Ok(Analysis {
                report,
                content: Some(content),
                signed_content: None,
            })
        },
    }
}
