//! S/MIME needs the macOS Security framework; elsewhere every call reports
//! that plainly instead of pretending a message is unsigned.
use crate::{DetachedSignature, Encryptor, Opened, Opener, Signer, Verification, Verifier};

#[derive(Debug, thiserror::Error)]
pub enum SmimeError {
    #[error("S/MIME needs the macOS Security framework")]
    Unsupported,
}

#[derive(Default)]
pub struct AppleSmime;

impl AppleSmime {
    pub fn with_serials(self, _: std::collections::BTreeMap<String, String>) -> Self {
        self
    }
    pub fn new() -> Self {
        Self
    }
}

pub fn remember_certificate(_: &[u8]) -> Result<(), SmimeError> {
    Err(SmimeError::Unsupported)
}

impl Verifier for AppleSmime {
    type Error = SmimeError;
    fn verify_detached(&self, _: &[u8], _: &[u8]) -> Result<Verification, SmimeError> {
        Err(SmimeError::Unsupported)
    }
}

impl Opener for AppleSmime {
    type Error = SmimeError;
    fn open(&self, _: &[u8]) -> Result<Opened, SmimeError> {
        Err(SmimeError::Unsupported)
    }
}

impl Signer for AppleSmime {
    type Error = SmimeError;
    fn sign_detached(&self, _: &str, _: &[u8]) -> Result<DetachedSignature, SmimeError> {
        Err(SmimeError::Unsupported)
    }
}

impl Encryptor for AppleSmime {
    type Error = SmimeError;
    fn encrypt(&self, _: &[String], _: &[u8]) -> Result<Vec<u8>, SmimeError> {
        Err(SmimeError::Unsupported)
    }
}
