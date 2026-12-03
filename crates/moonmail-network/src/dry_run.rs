//! A read-only account's dry run: log what it would have sent.
use {crate::store::SyncStore, moonmail_store::Result};

/// Log every change still queued for `account`'s server. Called where a
/// writable account would send them; the queues themselves stay untouched.
pub(crate) fn record(store: &mut SyncStore<'_>, account: &str) -> Result<usize> {
    let account = account.to_owned();
    store.write_low("record_dry_run", move |archive| {
        archive.record_dry_run(&account)
    })
}
