//! Message security: S/MIME through the macOS Security framework and OpenPGP
//! through the user's `gpg`, behind narrow per-operation traits. Nothing here
//! stores keys, decrypted content, or changes the original message bytes.
mod analyze;
#[cfg(target_os = "macos")]
mod certificate_policy;
mod cms;
mod engine;
pub mod gpg;
mod outgoing;
#[cfg(target_os = "macos")]
pub mod smime;
#[cfg(not(target_os = "macos"))]
#[path = "smime_unsupported.rs"]
pub mod smime;
mod status;
pub mod structure;

pub use {
    analyze::{Analysis, AnalyzeError, analyze},
    engine::{DetachedSignature, Encryptor, InlineVerifier, Opened, Opener, Signer, Verifier},
    gpg::{Gpg, GpgError},
    moonmail_core::{Protection, Protocol},
    outgoing::{ProtectError, hidden_recipients, protect},
    status::{SecurityReport, SignatureReport, SignatureStatus, Verdict, Verification},
};
