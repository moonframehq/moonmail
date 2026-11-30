//! Whole-mailbox commands: Mark All as Read and Empty Mailbox.
//!
//! Both record durable intent in the same journals as single-message edits
//! (`flag_operations`, `expunge_operations`), so Sync applies them with the
//! existing remote machinery and a restart never loses or repeats them.

use {
    crate::{Archive, Error, Result},
    rusqlite::params,
    serde::Serialize,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct MarkedRead {
    /// Messages marked read, with every live occurrence of each.
    pub marked: usize,
    /// Unread messages left alone because a move or copy is pending.
    pub skipped: usize,
}

const MOVING: &str = "EXISTS(SELECT 1 FROM move_operations v WHERE v.message_id=o.message_id
    AND v.state IN ('queued','running','unknown'))";

impl Archive {
    /// Mark every unread message in one folder read, beyond any page limit.
    /// A message is a single account's, so its other folders' copies are marked
    /// too, as a single-message edit does. Messages with a pending transfer are
    /// skipped (and counted) instead of failing the whole folder.
    pub fn mark_mailbox_read(&mut self, mailbox: i64) -> Result<MarkedRead> {
        let transaction = self.connection.transaction()?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM mailboxes WHERE id=?1 AND active AND selectable)",
            [mailbox],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(Error::Invalid("This folder is no longer available"));
        }
        transaction.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS read_targets(id INTEGER PRIMARY KEY); DELETE FROM read_targets;",
        )?;
        let marked = transaction.execute(
            &format!(
                "INSERT OR IGNORE INTO read_targets SELECT o.message_id FROM occurrences o
                 WHERE o.mailbox_id=?1 AND o.seen=0 AND NOT {MOVING}"
            ),
            [mailbox],
        )?;
        let skipped: i64 = transaction.query_row(
            &format!(
                "SELECT COUNT(DISTINCT o.message_id) FROM occurrences o
                 WHERE o.mailbox_id=?1 AND o.seen=0 AND {MOVING}"
            ),
            [mailbox],
            |row| row.get(0),
        )?;
        transaction.execute(
            "INSERT INTO flag_operations(mailbox_id,epoch,uid,kind,value)
             SELECT mailbox_id,epoch,uid,'seen',1 FROM occurrences
             WHERE message_id IN (SELECT id FROM read_targets) AND uid IS NOT NULL
             ON CONFLICT(mailbox_id,epoch,uid,kind) DO UPDATE SET value=excluded.value",
            [],
        )?;
        transaction.execute(
            "UPDATE maildir_files SET want_seen=1 WHERE message IN (SELECT id FROM read_targets)",
            [],
        )?;
        transaction.execute(
            "UPDATE occurrences SET seen=1 WHERE message_id IN (SELECT id FROM read_targets)",
            [],
        )?;
        transaction.execute("DELETE FROM read_targets", [])?;
        transaction.commit()?;
        Ok(MarkedRead {
            marked,
            skipped: skipped as usize,
        })
    }

    /// Queue permanent deletion of every UID at or below `upper` in a server
    /// folder's confirmed local inventory. The caller confirmed this folder by
    /// id, account, name and UIDVALIDITY; any change rejects the request.
    /// Messages that arrive later, or have a pending transfer, are kept.
    /// Each UID is deleted alone with UID EXPUNGE (UIDPLUS), never a bare
    /// EXPUNGE, so messages another client flagged \Deleted are not removed.
    pub fn queue_empty_mailbox(
        &mut self,
        account: &str,
        mailbox: i64,
        name: &str,
        epoch: u32,
        upper: u32,
    ) -> Result<usize> {
        if epoch == 0 || account == "local" {
            return Err(Error::Invalid("Choose a synced server folder"));
        }
        let transaction = self.connection.transaction()?;
        let valid: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM mailboxes WHERE id=?1 AND account=?2 AND name=?3
                AND epoch=?4 AND active AND selectable)",
            params![mailbox, account, name, epoch],
            |row| row.get(0),
        )?;
        if !valid {
            return Err(Error::Invalid("Folder changed; reopen confirmation"));
        }
        let count = Self::queue_folder_uids(&transaction, account, mailbox, name, epoch, upper)?;
        transaction.commit()?;
        Ok(count)
    }

    pub(crate) fn queue_folder_uids(
        transaction: &rusqlite::Transaction<'_>,
        account: &str,
        mailbox: i64,
        name: &str,
        epoch: u32,
        upper: u32,
    ) -> Result<usize> {
        Ok(transaction.execute(
            &format!(
                "INSERT OR IGNORE INTO expunge_operations(account,mailbox,epoch,uid)
                 SELECT ?1,?2,?3,d.uid FROM deletion_inventory d
                 WHERE d.mailbox_id=?4 AND d.epoch=?3 AND d.uid<=?5
                   AND NOT EXISTS(SELECT 1 FROM move_operations v
                       WHERE v.source_id=?4 AND v.epoch=?3 AND v.uid=d.uid
                         AND v.state IN ('queued','running','unknown'))
                   AND NOT EXISTS(SELECT 1 FROM occurrences o JOIN move_operations v ON v.message_id=o.message_id
                       WHERE o.mailbox_id=?4 AND o.epoch=?3 AND o.uid=d.uid
                         AND v.state IN ('queued','running','unknown'))
                 UNION SELECT ?1,?2,?3,o.uid FROM occurrences o
                 WHERE o.mailbox_id=?4 AND o.epoch=?3 AND o.uid<=?5 AND NOT {MOVING}"
            ),
            params![account, name, epoch, mailbox, upper],
        )?)
    }
}
