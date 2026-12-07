use {
    crate::{Error, Result},
    std::collections::{BTreeMap, BTreeSet},
};

pub const ACCOUNTS: [&str; 2] = ["alice@moonmail.test", "bob@moonmail.test"];
pub const PASSWORD: &str = "moonmail-test-only";
pub const MAX_MESSAGE: usize = 1024 * 1024;
pub const MAX_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_MESSAGES: usize = 256;
pub const DEFAULT_INTERNAL_DATE: &str = "01-Jan-2026 00:00:00 +0000";

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_message_bytes: usize,
    pub max_bytes: usize,
    pub max_messages: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_message_bytes: MAX_MESSAGE,
            max_bytes: MAX_BYTES,
            max_messages: MAX_MESSAGES,
        }
    }
}

pub(crate) fn validate_flags(flags: &BTreeSet<String>) -> Result {
    if flags.len() > 64 || flags.iter().any(|flag| flag.len() > 64) {
        return Err(Error::Invalid("Fixture flag limit reached"));
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct Message {
    pub uid: u32,
    pub modseq: u64,
    pub raw: Vec<u8>,
    pub flags: BTreeSet<String>,
    pub internal_date: String,
}

pub(crate) struct Folder {
    pub next: u32,
    pub highest_modseq: u64,
    pub messages: Vec<Message>,
}

pub(crate) struct Store {
    pub epoch: u32,
    pub accounts: BTreeMap<String, BTreeMap<String, Folder>>,
    pub server_sent: bool,
    /// Imitate Stalwart 0.15.5: `SEARCH HEADER` matches nothing.
    pub header_search_misses: bool,
    pub limits: Limits,
    bytes: usize,
}

impl Store {
    #[cfg(test)]
    pub fn new(server_sent: bool, header_search_misses: bool) -> Self {
        Self::with_limits(server_sent, header_search_misses, Limits::default())
    }

    pub fn with_limits(server_sent: bool, header_search_misses: bool, limits: Limits) -> Self {
        let mut accounts = BTreeMap::new();
        for account in ACCOUNTS {
            accounts.insert(
                account.into(),
                ["INBOX", "Sent", "Archive", "Trash", "Junk", "Drafts"]
                    .into_iter()
                    .map(|name| {
                        (
                            name.into(),
                            Folder {
                                next: 1,
                                highest_modseq: 1,
                                messages: Vec::new(),
                            },
                        )
                    })
                    .collect(),
            );
        }
        let bytes = *uuid::Uuid::new_v4().as_bytes();
        Self {
            epoch: u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]).max(1),
            accounts,
            server_sent,
            header_search_misses,
            limits,
            bytes: 0,
        }
    }

    pub fn folder(&self, account: &str, folder: &str) -> Result<&Folder> {
        self.accounts
            .get(account)
            .and_then(|a| a.get(folder))
            .ok_or(Error::Invalid("Unknown mailbox"))
    }

    pub fn folder_mut(&mut self, account: &str, folder: &str) -> Result<&mut Folder> {
        self.accounts
            .get_mut(account)
            .and_then(|a| a.get_mut(folder))
            .ok_or(Error::Invalid("Unknown mailbox"))
    }

    pub fn append(
        &mut self,
        account: &str,
        folder: &str,
        raw: &[u8],
        flags: BTreeSet<String>,
    ) -> Result<u32> {
        self.append_with_date(
            account,
            folder,
            raw,
            flags,
            DEFAULT_INTERNAL_DATE.to_owned(),
        )
    }

    pub fn append_with_date(
        &mut self,
        account: &str,
        folder: &str,
        raw: &[u8],
        flags: BTreeSet<String>,
        internal_date: String,
    ) -> Result<u32> {
        validate_flags(&flags)?;
        if raw.len() > self.limits.max_message_bytes
            || self.bytes.saturating_add(raw.len()) > self.limits.max_bytes
        {
            return Err(Error::Invalid("Fixture storage limit reached"));
        }
        let max_messages = self.limits.max_messages;
        let mailbox = self.folder_mut(account, folder)?;
        if mailbox.messages.len() >= max_messages {
            return Err(Error::Invalid("Fixture mailbox message limit reached"));
        }
        let uid = mailbox.next;
        mailbox.next = uid
            .checked_add(1)
            .ok_or(Error::Invalid("UID limit reached"))?;
        mailbox.highest_modseq += 1;
        mailbox.messages.push(Message {
            uid,
            modseq: mailbox.highest_modseq,
            raw: raw.to_vec(),
            flags,
            internal_date,
        });
        self.bytes += raw.len();
        Ok(uid)
    }

    pub fn deliver(&mut self, sender: &str, recipients: &[String], raw: &[u8]) -> Result {
        let recipients: BTreeSet<_> = recipients.iter().collect();
        if recipients.is_empty()
            || !self.accounts.contains_key(sender)
            || recipients
                .iter()
                .any(|r| !self.accounts.contains_key(r.as_str()))
        {
            return Err(Error::Invalid("Only fixture accounts can send or receive"));
        }
        let copies = recipients.len() + usize::from(self.server_sent);
        if raw.len() > self.limits.max_message_bytes
            || self.bytes.saturating_add(raw.len().saturating_mul(copies)) > self.limits.max_bytes
        {
            return Err(Error::Invalid("Fixture storage limit reached"));
        }
        // Preflight all targets before publishing any delivery.
        for recipient in &recipients {
            self.preflight(recipient, "INBOX")?;
        }
        if self.server_sent {
            self.preflight(sender, "Sent")?;
        }
        for recipient in recipients {
            self.append(recipient, "INBOX", raw, BTreeSet::new())?;
        }
        if self.server_sent {
            self.append(sender, "Sent", raw, BTreeSet::from(["\\Seen".into()]))?;
        }
        Ok(())
    }

    pub fn remove(&mut self, account: &str, folder: &str, index: usize) -> Result {
        let folder = self.folder_mut(account, folder)?;
        if index >= folder.messages.len() {
            return Err(Error::Invalid("Unknown message"));
        }
        folder.highest_modseq += 1;
        let message = folder.messages.remove(index);
        self.bytes -= message.raw.len();
        Ok(())
    }

    fn preflight(&self, account: &str, folder: &str) -> Result {
        let folder = self.folder(account, folder)?;
        if folder.next == u32::MAX || folder.messages.len() >= self.limits.max_messages {
            return Err(Error::Invalid("Fixture mailbox limit reached"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_preflights_all_targets_and_sent_before_publishing() -> Result {
        let mut store = Store::new(true, false);
        store.folder_mut(ACCOUNTS[1], "INBOX")?.next = u32::MAX;
        assert!(
            store
                .deliver(ACCOUNTS[0], &ACCOUNTS.map(str::to_owned), b"message")
                .is_err()
        );
        assert!(store.folder(ACCOUNTS[0], "INBOX")?.messages.is_empty());
        assert_eq!(store.folder(ACCOUNTS[0], "INBOX")?.next, 1);
        store.folder_mut(ACCOUNTS[1], "INBOX")?.next = 1;
        store.folder_mut(ACCOUNTS[0], "Sent")?.next = u32::MAX;
        assert!(
            store
                .deliver(ACCOUNTS[0], &[ACCOUNTS[1].into()], b"message")
                .is_err()
        );
        assert!(store.folder(ACCOUNTS[1], "INBOX")?.messages.is_empty());
        assert_eq!(store.bytes, 0);
        Ok(())
    }

    #[test]
    fn quota_failure_is_atomic_and_expunge_reclaims_bytes_without_reusing_uids() -> Result {
        let mut store = Store::new(false, false);
        let raw = vec![b'x'; MAX_MESSAGE];
        for _ in 0..32 {
            store.append(ACCOUNTS[0], "INBOX", &raw, BTreeSet::new())?;
        }
        assert!(
            store
                .deliver(ACCOUNTS[0], &ACCOUNTS.map(str::to_owned), b"new")
                .is_err()
        );
        assert_eq!(store.folder(ACCOUNTS[0], "INBOX")?.next, 33);
        assert!(store.folder(ACCOUNTS[1], "INBOX")?.messages.is_empty());
        store.remove(ACCOUNTS[0], "INBOX", 0)?;
        assert_eq!(
            store.append(ACCOUNTS[0], "INBOX", &raw, BTreeSet::new())?,
            33
        );
        assert_eq!(store.bytes, MAX_BYTES);
        Ok(())
    }

    #[test]
    fn empty_messages_are_bounded_and_duplicate_recipients_deliver_once() -> Result {
        let mut store = Store::new(false, false);
        store.deliver(
            ACCOUNTS[0],
            &[ACCOUNTS[1].into(), ACCOUNTS[1].into()],
            b"one",
        )?;
        assert_eq!(store.folder(ACCOUNTS[1], "INBOX")?.messages.len(), 1);
        for _ in 1..MAX_MESSAGES {
            store.append(ACCOUNTS[1], "INBOX", b"", BTreeSet::new())?;
        }
        assert!(
            store
                .append(ACCOUNTS[1], "INBOX", b"", BTreeSet::new())
                .is_err()
        );
        Ok(())
    }
}

#[cfg(test)]
mod modseq_tests {
    use super::*;

    #[test]
    fn expunging_the_newest_message_advances_the_mailbox_clock() -> Result {
        let mut store = Store::new(false, false);
        store.append(ACCOUNTS[0], "INBOX", b"one", BTreeSet::new())?;
        store.append(ACCOUNTS[0], "INBOX", b"two", BTreeSet::new())?;
        let before = store.folder(ACCOUNTS[0], "INBOX")?.highest_modseq;
        store.remove(ACCOUNTS[0], "INBOX", 1)?;
        let folder = store.folder(ACCOUNTS[0], "INBOX")?;
        assert!(folder.highest_modseq > before);
        assert!(folder.messages[0].modseq < before);
        Ok(())
    }
}
