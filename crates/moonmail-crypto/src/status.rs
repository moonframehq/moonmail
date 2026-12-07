use {crate::Protocol, serde::Serialize};

/// What the engine concluded about one signature, before Moonmail compares
/// the signer with the From header.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignatureStatus {
    /// The bytes match and the certificate or key is trusted.
    Valid,
    /// The bytes do not match the signature, or the key was revoked.
    Invalid,
    /// No certificate or public key for the signer is available.
    UnknownKey,
    /// The bytes match, but the certificate chain or key validity is not
    /// trusted (self-signed, unknown CA, expired, or an uncertified key).
    Untrusted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Verification {
    pub details: String,
    pub certificate: Option<Vec<u8>>,
    pub status: SignatureStatus,
    /// Certificate subject or OpenPGP user ID, for display only.
    pub signer: String,
    /// Every address the certificate or key binds to the signer.
    pub addresses: Vec<String>,
}

/// The reader's verdict, including the From comparison.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Invalid,
    SignerMismatch,
    UnknownKey,
    Untrusted,
    /// Intact and trusted, but it covers only one part of a larger message.
    Partial,
    Valid,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SignatureReport {
    pub protocol: Protocol,
    pub details: String,
    #[serde(skip)]
    pub certificate: Option<Vec<u8>>,
    pub verdict: Verdict,
    pub signer: String,
    pub addresses: Vec<String>,
}

impl SignatureReport {
    /// An invalid signature stays invalid; otherwise a signer that does not
    /// cover any From address is a mismatch, even when trusted.
    pub fn new(verification: Verification, from: &[String], protocol: Protocol) -> Self {
        let covered = verification.addresses.iter().any(|signer| {
            from.iter()
                .any(|address| address.trim().eq_ignore_ascii_case(signer.trim()))
        });
        let verdict = match verification.status {
            SignatureStatus::Invalid => Verdict::Invalid,
            SignatureStatus::UnknownKey => Verdict::UnknownKey,
            _ if !covered => Verdict::SignerMismatch,
            SignatureStatus::Valid => Verdict::Valid,
            SignatureStatus::Untrusted => Verdict::Untrusted,
        };
        Self {
            verdict,
            protocol,
            details: verification.details,
            certificate: verification.certificate,
            signer: verification.signer,
            addresses: verification.addresses,
        }
    }
}

/// Everything the reader shows about a message's protection. It never holds
/// decrypted content.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct SecurityReport {
    pub protocol: Option<Protocol>,
    pub encrypted: bool,
    pub decrypted: bool,
    /// Scoped notices, in outer-to-inner order, before signature verdicts are aggregated.
    pub part_labels: Vec<String>,
    /// An encrypted part sits beside unencrypted body text, so it is not
    /// opened: its plaintext could be hidden behind text the sender chose.
    pub decryption_refused: bool,
    pub signature: Option<SignatureReport>,
    /// A protocol Moonmail cannot check, such as an unknown `multipart/signed`.
    pub unsupported: Option<String>,
}

impl SecurityReport {
    pub fn is_protected(&self) -> bool {
        self.protocol.is_some() || self.unsupported.is_some() || !self.part_labels.is_empty()
    }

    /// One line for the reader notice.
    pub fn label(&self) -> String {
        if !self.part_labels.is_empty() {
            return self.part_labels.join(" · ");
        }
        self.envelope_label(true)
    }

    pub(crate) fn describe_nested(&mut self, inner: &Self) {
        if inner.is_protected() {
            self.part_labels = [self.envelope_label(false), inner.label()]
                .into_iter()
                .filter(|label| !label.is_empty())
                .collect();
        }
    }

    fn envelope_label(&self, show_unsigned: bool) -> String {
        if let Some(protocol) = &self.unsupported {
            return format!("Unsupported protection ({protocol}); not checked");
        }
        let Some(protocol) = self.protocol else {
            return String::new();
        };
        let name = protocol.label();
        let mut parts = Vec::new();
        if self.decryption_refused {
            parts.push(format!(
                "Encrypted with {name}; not opened because the message mixes it with unencrypted text"
            ));
        } else if self.encrypted {
            parts.push(if self.decrypted {
                format!("Decrypted {name} message (shown from memory only)")
            } else {
                format!("Encrypted with {name}")
            });
        }
        match &self.signature {
            Some(report) => {
                // The verdict comes first: the signer name is chosen by the
                // sender and the notice is truncated to one line.
                let who = if report.signer.is_empty() {
                    String::new()
                } else {
                    format!(" by {}", bounded(&report.signer))
                };
                let name = report.protocol.label();
                parts.push(match report.verdict {
                    Verdict::Valid => format!("Valid {name} signature{who}"),
                    Verdict::Partial => {
                        format!(
                            "Partly signed: a valid {name} signature{who} covers only this part"
                        )
                    },
                    Verdict::Invalid => {
                        format!("Invalid {name} signature: the message changed after signing{who}")
                    },
                    Verdict::UnknownKey => {
                        format!("{name} signature from an unknown key; it cannot be checked")
                    },
                    Verdict::Untrusted => {
                        format!("Signer not trusted: {name} signature is intact{who}")
                    },
                    Verdict::SignerMismatch => format!(
                        "Signer does not match the sender: {name} signature{who} ({})",
                        bounded(&report.addresses.join(", "))
                    ),
                });
            },
            None if show_unsigned && (!self.encrypted || self.decrypted) => {
                parts.push(format!("Not signed inside the {name} envelope"))
            },
            None => {},
        }
        parts.join(" · ")
    }
}

/// Sender-chosen text in a one-line notice: no control characters, bounded.
fn bounded(text: &str) -> String {
    const LIMIT: usize = 64;
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    if clean.chars().count() <= LIMIT {
        return clean;
    }
    let mut short: String = clean.chars().take(LIMIT - 1).collect();
    short.push('…');
    short
}
