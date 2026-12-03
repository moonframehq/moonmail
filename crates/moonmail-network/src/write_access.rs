//! Compile-time proof that Moonmail may change an account's server.
use crate::{Account, Error, Result};

/// Built with the `read-only` feature: no account can change its server.
pub const READ_ONLY_BUILD: bool = cfg!(feature = "read-only");

/// Every operation that changes a mail server takes `&WriteAccess`: the IMAP
/// writes of [`crate::RemoteChanges`] (STORE, MOVE, COPY, APPEND, EXPUNGE,
/// folder edits), JMAP `/set`, `/import` and uploads, and [`crate::Submission`].
/// [`Account::write_access`] is the only way to make one and refuses a
/// read-only account, so code serving a read-only account cannot reach a
/// server write: there is no value to pass, and the call does not compile.
///
/// Nothing outside this crate can make one from nothing:
///
/// ```compile_fail
/// let access = moonmail_network::WriteAccess(());
/// ```
#[cfg(not(feature = "read-only"))]
#[derive(Debug)]
pub struct WriteAccess(());

/// In a read-only build `WriteAccess` has no values at all, so every server
/// write is unreachable code the compiler can prove is never run.
#[cfg(feature = "read-only")]
#[derive(Debug)]
pub enum WriteAccess {}

impl Account {
    /// Permission to change this account's server, or [`Error::ReadOnly`]
    /// for a read-only account or in a read-only build.
    pub fn write_access(&self) -> Result<WriteAccess> {
        #[cfg(not(feature = "read-only"))]
        if !self.read_only {
            return Ok(WriteAccess(()));
        }
        Err(Error::ReadOnly)
    }

    /// Whether Moonmail may change this account's server.
    pub fn can_write(&self) -> bool {
        !READ_ONLY_BUILD && !self.read_only
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_writable_account_in_a_normal_build_gets_write_access() -> Result<()> {
        let mut account = Account::fastmail("me@example.org")?;
        assert_eq!(account.write_access().is_ok(), !READ_ONLY_BUILD);
        assert_eq!(account.can_write(), !READ_ONLY_BUILD);
        account.read_only = true;
        assert!(matches!(account.write_access(), Err(Error::ReadOnly)));
        assert!(!account.can_write());
        Ok(())
    }
}
