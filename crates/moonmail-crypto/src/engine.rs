//! Narrow boundaries for one protocol's cryptography. Each implementation owns
//! its key store (the macOS keychain, the user's GnuPG home); Moonmail passes
//! addresses and bytes and never holds key material.
//!
//! All calls block and may wait for a passphrase or keychain prompt, so they
//! belong on a worker thread, never the UI thread.
use crate::Verification;

pub trait Verifier {
    type Error: std::error::Error + Send + Sync + 'static;

    /// `content` is the signed entity exactly as covered (CRLF canonical);
    /// `signature` is the decoded detached signature.
    fn verify_detached(
        &self,
        content: &[u8],
        signature: &[u8],
    ) -> Result<Verification, Self::Error>;
}

/// Inner content recovered from an opaque payload. It lives only in memory.
#[derive(Debug)]
pub struct Opened {
    pub content: Vec<u8>,
    pub encrypted: bool,
    /// A signature carried inside the payload (S/MIME signed-data, or an
    /// OpenPGP message that was signed and encrypted in one pass).
    pub signature: Option<Verification>,
}

pub trait InlineVerifier: Verifier {
    /// Verify clearsigned input and return exactly the text that was checked.
    fn verify_inline(&self, payload: &[u8]) -> Result<Opened, Self::Error>;
}

pub trait Opener {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Decrypt or unwrap an S/MIME CMS structure (DER) or an armored OpenPGP
    /// message, using the private keys of the store this engine wraps.
    fn open(&self, payload: &[u8]) -> Result<Opened, Self::Error>;
}

#[derive(Debug)]
pub struct DetachedSignature {
    pub bytes: Vec<u8>,
    /// The `micalg` parameter value, such as `sha-256` or `pgp-sha256`.
    pub micalg: String,
}

pub trait Signer {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Sign `content` with the identity or secret key bound to `sender`.
    fn sign_detached(&self, sender: &str, content: &[u8])
    -> Result<DetachedSignature, Self::Error>;
}

pub trait Encryptor {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Encrypt `content` to every address. Callers include the sender so the
    /// Sent copy stays readable. A missing key is an error, never a skip.
    fn encrypt(&self, recipients: &[String], content: &[u8]) -> Result<Vec<u8>, Self::Error>;
}
