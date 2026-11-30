//! Per-mailbox synchronization schedules on top of the account-wide interval
//! (MailMate's Mailbox › Synchronization Schedule).
//!
//! Semantics:
//! - A mailbox without a schedule follows the account-wide interval: every
//!   pass refreshes it, except a timer pass that woke early for a faster
//!   schedule. With no schedules at all, passes behave exactly as before.
//! - A schedule of N minutes refreshes that mailbox at most every N minutes in
//!   automatic passes, and the worker wakes at least that often.
//! - A schedule of 0 ("manual") refreshes the mailbox only in a pass the user
//!   asked for with Sync; INBOX on a manual schedule is not watched with IDLE.
//! - A user-requested Sync refreshes every enabled mailbox, whatever its
//!   schedule. Pausing a mailbox (`sync_enabled`) still excludes it entirely.
//! - Schedules cover IMAP only: JMAP synchronizes the whole account at once.
//!
//! Refresh times live in the worker's memory: a restarted worker treats every
//! scheduled mailbox as due, which only refreshes early, never late.
use {
    crate::{Account, Error, Result},
    std::{
        collections::{BTreeMap, HashMap},
        time::{Duration, Instant},
    },
};

/// The longest schedule: one day.
pub const MAX_MINUTES: u16 = 24 * 60;
const MAX_SCHEDULES: usize = 512;
/// A pass that starts a little before a mailbox is due still refreshes it, so
/// timer rounding never pushes it a whole interval later.
const SLACK: Duration = Duration::from_secs(5);

pub(crate) fn validate(schedules: &BTreeMap<String, u16>) -> Result<()> {
    if schedules.len() > MAX_SCHEDULES
        || schedules.iter().any(|(name, minutes)| {
            name.is_empty()
                || name.len() > 1000
                || name.chars().any(char::is_control)
                || *minutes > MAX_MINUTES
        })
    {
        return Err(Error::Invalid("Invalid mailbox synchronization schedule"));
    }
    Ok(())
}

/// How long an idle worker may wait before an automatic pass is due: the
/// shortest of the account interval and every timed mailbox schedule.
/// `None` means nothing refreshes automatically.
pub(crate) fn wait(account: &Account, account_minutes: u16) -> Option<Duration> {
    std::iter::once(account_minutes)
        .chain(account.mailbox_schedules.values().copied())
        .filter(|minutes| *minutes > 0)
        .min()
        .map(minutes)
}

fn minutes(minutes: u16) -> Duration {
    Duration::from_secs(u64::from(minutes) * 60)
}

/// When this worker last refreshed each mailbox.
#[derive(Default)]
pub(crate) struct Refreshes(HashMap<String, Instant>);

impl Refreshes {
    pub(crate) fn mark(&mut self, folder: &str) {
        self.0.insert(folder.to_owned(), Instant::now());
    }
}

/// Why a worker runs a pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trigger {
    /// The user chose Sync: every enabled mailbox.
    Requested,
    /// The wait for the next scheduled refresh ended.
    Timer,
    /// Start, reconnect, or local edits waiting to upload.
    Other,
}

/// One synchronization pass: which mailboxes it refreshes.
pub(crate) struct Pass<'a> {
    refreshes: Option<&'a mut Refreshes>,
    trigger: Trigger,
    account_minutes: u16,
    now: Instant,
}

impl<'a> Pass<'a> {
    /// Every enabled mailbox, as a one-off sync or a check does.
    pub(crate) fn all() -> Self {
        Self {
            refreshes: None,
            trigger: Trigger::Requested,
            account_minutes: 0,
            now: Instant::now(),
        }
    }

    /// A worker's pass.
    pub(crate) fn scheduled(
        refreshes: &'a mut Refreshes,
        trigger: Trigger,
        account_minutes: u16,
    ) -> Self {
        Self {
            refreshes: Some(refreshes),
            trigger,
            account_minutes,
            now: Instant::now(),
        }
    }

    pub(crate) fn due(&self, account: &Account, folder: &str) -> bool {
        let Some(refreshes) = &self.refreshes else {
            return true;
        };
        if self.trigger == Trigger::Requested {
            return true;
        }
        let interval = match account.mailbox_schedules.get(folder) {
            Some(minutes) => *minutes,
            None if self.trigger == Trigger::Other => return true,
            // A timer pass refreshes unscheduled mailboxes on the account's
            // interval; a manual account's timer passes are for timed ones.
            None => self.account_minutes,
        };
        if interval == 0 {
            return false;
        }
        refreshes.0.get(folder).is_none_or(|last| {
            self.now.saturating_duration_since(*last) + SLACK >= minutes(interval)
        })
    }

    pub(crate) fn refreshed(&mut self, folder: &str) {
        if let Some(refreshes) = &mut self.refreshes {
            refreshes.0.insert(folder.to_owned(), self.now);
        }
    }
}

/// Whether the worker may watch INBOX with IDLE.
pub(crate) fn watch_inbox(account: &Account, inbox: &str) -> bool {
    account.mailbox_schedules.get(inbox) != Some(&0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(schedules: &[(&str, u16)]) -> Result<Account> {
        let mut account = Account::preset(crate::Provider::Other, "alice@example.org")?;
        account.mailbox_schedules = schedules
            .iter()
            .map(|(name, minutes)| ((*name).to_owned(), *minutes))
            .collect();
        Ok(account)
    }

    #[test]
    fn automatic_passes_follow_each_schedule_and_sync_refreshes_all() -> Result<()> {
        let account = account(&[("Lists", 60), ("Archive", 0), ("Fast", 1)])?;
        let mut refreshes = Refreshes::default();
        let mut pass = Pass::scheduled(&mut refreshes, Trigger::Timer, 15);
        for folder in ["INBOX", "Lists", "Fast"] {
            assert!(pass.due(&account, folder), "{folder}");
            pass.refreshed(folder);
        }
        assert!(!pass.due(&account, "Archive"), "manual waits for Sync");
        // Two minutes later only the one-minute mailbox is due again.
        let later = Instant::now() + Duration::from_secs(120);
        let mut pass = Pass::scheduled(&mut refreshes, Trigger::Timer, 15);
        pass.now = later;
        assert!(pass.due(&account, "Fast"));
        assert!(!pass.due(&account, "INBOX"));
        assert!(!pass.due(&account, "Lists"));
        // Uploading local edits refreshes unscheduled mailboxes, as before
        // schedules existed, but leaves scheduled ones to their schedule.
        let mut pass = Pass::scheduled(&mut refreshes, Trigger::Other, 15);
        pass.now = later;
        assert!(pass.due(&account, "INBOX"));
        assert!(!pass.due(&account, "Lists"));
        assert!(!pass.due(&account, "Archive"));
        let pass = Pass::scheduled(&mut refreshes, Trigger::Requested, 15);
        for folder in ["INBOX", "Lists", "Archive", "Fast"] {
            assert!(pass.due(&account, folder), "Sync refreshes {folder}");
        }
        assert!(Pass::all().due(&account, "Archive"));
        Ok(())
    }

    #[test]
    fn the_worker_wakes_for_the_shortest_timed_schedule() -> Result<()> {
        assert_eq!(wait(&account(&[])?, 0), None);
        assert_eq!(wait(&account(&[("Archive", 0)])?, 0), None);
        assert_eq!(wait(&account(&[("Lists", 5)])?, 0), Some(minutes(5)));
        assert_eq!(wait(&account(&[("Lists", 60)])?, 15), Some(minutes(15)));
        // A manual account only refreshes its timed mailboxes.
        let account = account(&[("Lists", 5)])?;
        let mut refreshes = Refreshes::default();
        let pass = Pass::scheduled(&mut refreshes, Trigger::Timer, 0);
        assert!(pass.due(&account, "Lists"));
        assert!(!pass.due(&account, "INBOX"));
        Ok(())
    }

    #[test]
    fn schedules_are_bounded_and_manual_inbox_is_not_watched() -> Result<()> {
        let mut account = account(&[("INBOX", 0)])?;
        assert!(!watch_inbox(&account, "INBOX"));
        account.mailbox_schedules.insert("INBOX".into(), 5);
        assert!(watch_inbox(&account, "INBOX"));
        account
            .mailbox_schedules
            .insert("Bad".into(), MAX_MINUTES + 1);
        assert!(account.validate().is_err());
        account.mailbox_schedules.remove("Bad");
        account.mailbox_schedules.insert("Bad\r\nname".into(), 5);
        assert!(account.validate().is_err());
        Ok(())
    }
}
