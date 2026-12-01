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
        if self.encrypted {
            parts.push(if self.decrypted {
                format!("Decrypted {name} message (shown from memory only)")
            } else {
                format!("Encrypted with {name}")
            });
        }
        match &self.signature {
            Some(report) => {
                let who = if report.signer.is_empty() {
                    String::new()
                } else {
                    format!(" by {}", report.signer)
                };
                let name = report.protocol.label();
                parts.push(match report.verdict {
                    Verdict::Valid => format!("Valid {name} signature{who}"),
                    Verdict::Invalid => {
                        format!("Invalid {name} signature{who}: the message changed after signing")
                    },
                    Verdict::UnknownKey => {
                        format!("{name} signature from an unknown key; it cannot be checked")
                    },
                    Verdict::Untrusted => {
                        format!("{name} signature{who} is intact, but the signer is not trusted")
                    },
                    Verdict::SignerMismatch => format!(
                        "{name} signature{who} does not match the sender ({})",
                        report.addresses.join(", ")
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
