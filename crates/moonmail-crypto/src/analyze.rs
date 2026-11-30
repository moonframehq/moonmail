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
/// for display from memory only and must not be written to disk or indexed.
#[derive(Debug, Default)]
pub struct Analysis {
    pub report: SecurityReport,
    pub content: Option<Vec<u8>>,
}

/// Envelopes nest at most sign-inside-encrypt; allow one extra level.
const MAX_DEPTH: usize = 3;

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
    P: Verifier + Opener<Error = <P as Verifier>::Error>,
{
    analyze_at(raw, from, smime, pgp, decrypt, 0)
}

fn analyze_at<S, P>(
    raw: &[u8],
    from: &[String],
    smime: &S,
    pgp: &P,
    decrypt: bool,
    depth: usize,
) -> Result<Analysis, AnalyzeError<<S as Verifier>::Error, <P as Verifier>::Error>>
where
    S: Verifier + Opener<Error = <S as Verifier>::Error>,
    P: Verifier + Opener<Error = <P as Verifier>::Error>,
{
    let mut report = SecurityReport::default();
    match envelope(raw)? {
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
            })
        },
        Envelope::Signed {
            protocol,
            content,
            signature,
        } => {
            let verification = match protocol {
                crate::Protocol::Smime => smime
                    .verify_detached(&content, &signature)
                    .map_err(AnalyzeError::Smime)?,
                crate::Protocol::OpenPgp => pgp
                    .verify_detached(&content, &signature)
                    .map_err(AnalyzeError::OpenPgp)?,
            };
            report.protocol = Some(protocol);
            report.signature = Some(SignatureReport::new(verification, from));
            Ok(Analysis {
                report,
                content: None,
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
                });
            }
            let opened = match protocol {
                crate::Protocol::Smime => smime.open(&payload).map_err(AnalyzeError::Smime)?,
                crate::Protocol::OpenPgp => pgp.open(&payload).map_err(AnalyzeError::OpenPgp)?,
            };
            report.encrypted |= opened.encrypted;
            report.decrypted = opened.encrypted;
            report.signature = opened
                .signature
                .map(|verification| SignatureReport::new(verification, from));
            let outer_encrypted = report.encrypted;
            let mut content = opened.content;
            if depth + 1 < MAX_DEPTH {
                let inner = analyze_at(&content, from, smime, pgp, decrypt, depth + 1)?;
                if let Some(inner_sig) = inner.report.signature {
                    let rank = |verdict: crate::Verdict| match verdict {
                        crate::Verdict::Invalid => 0,
                        crate::Verdict::SignerMismatch => 1,
                        crate::Verdict::UnknownKey => 2,
                        crate::Verdict::Untrusted => 3,
                        crate::Verdict::Valid => 4,
                    };
                    let replace = report
                        .signature
                        .as_ref()
                        .is_none_or(|outer_sig| rank(inner_sig.verdict) < rank(outer_sig.verdict));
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
            })
        },
    }
}
