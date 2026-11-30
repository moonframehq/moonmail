//! OpenPGP in a build without the `gpg` feature, such as the Mac App Store
//! one, whose sandbox may not run the user's GnuPG. Every call reports that
//! plainly, as `smime_unsupported.rs` does, instead of calling a message
//! unsigned; the structure parser still recognizes PGP/MIME.
use {
    crate::{DetachedSignature, Encryptor, Opened, Opener, Signer, Verification, Verifier},
    std::path::{Path, PathBuf},
};

#[derive(Debug, thiserror::Error)]
pub enum GpgError {
    #[error("this build of Moonmail does not include OpenPGP")]
    Unavailable,
}

#[derive(Clone, Debug)]
pub struct Gpg {
    program: PathBuf,
}

impl Gpg {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }

    pub fn discover() -> Result<Self, GpgError> {
        Err(GpgError::Unavailable)
    }

    pub fn program(&self) -> &Path {
        &self.program
    }
}

impl Verifier for Gpg {
    type Error = GpgError;
    fn verify_detached(&self, _: &[u8], _: &[u8]) -> Result<Verification, GpgError> {
        Err(GpgError::Unavailable)
    }
}

impl Opener for Gpg {
    type Error = GpgError;
    fn open(&self, _: &[u8]) -> Result<Opened, GpgError> {
        Err(GpgError::Unavailable)
    }
}

impl Signer for Gpg {
    type Error = GpgError;
    fn sign_detached(&self, _: &str, _: &[u8]) -> Result<DetachedSignature, GpgError> {
        Err(GpgError::Unavailable)
    }
}

impl Encryptor for Gpg {
    type Error = GpgError;
    fn encrypt(&self, _: &[String], _: &[u8]) -> Result<Vec<u8>, GpgError> {
        Err(GpgError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_openpgp_call_reports_that_the_build_has_none() {
        let gpg = Gpg::new("gpg");
        assert!(matches!(Gpg::discover(), Err(GpgError::Unavailable)));
        assert!(gpg.verify_detached(b"", b"").is_err());
        assert!(gpg.open(b"").is_err());
        assert!(gpg.sign_detached("a@example.test", b"").is_err());
        assert!(gpg.encrypt(&[], b"").is_err());
    }
}
