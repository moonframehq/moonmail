//! Message security: S/MIME through the macOS Security framework and OpenPGP
//! through the user's `gpg` (the `gpg` feature), behind narrow per-operation
//! traits. Nothing here stores keys, decrypted content, or changes the
//! original message bytes.
mod analyze;
mod cms;
mod engine;
#[cfg(feature = "gpg")]
pub mod gpg;
#[cfg(not(feature = "gpg"))]
#[path = "gpg_unavailable.rs"]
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
    engine::{DetachedSignature, Encryptor, Opened, Opener, Signer, Verifier},
    gpg::{Gpg, GpgError},
    outgoing::{ProtectError, Protection, protect},
    status::{Protocol, SecurityReport, SignatureReport, SignatureStatus, Verdict, Verification},
};
