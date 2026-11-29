//! Thread muting, after MailMate: a muted thread's new replies arrive read.
//!
//! The state is local and account-scoped (never an IMAP keyword), keyed by
//! RFC Message-ID so it survives thread-graph merges, splits and reindexing.
//! Muting is inherited from parent to child at folder entry: a new message
//! whose nearest known ancestor is muted becomes muted itself. A reply sent
//! directly to one of the account's addresses (in To) is not muted, so that
//! subthread, and the replies under it, stay visible.

use {
    crate::{Archive, Error, Result},
    moonmail_core::{MailboxRole, MessageId},
    rusqlite::{Connection, OptionalExtension, params},
    serde::Serialize,
};

/// What a Mute / Unmute command changed.
#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub struct MuteOutcome {
    /// Thread messages now muted (or unmuted).
    pub messages: usize,
    /// Unread thread messages marked read by muting.
    pub marked_read: usize,
}

fn key(db: &Connection, id: i64) -> Result<(String, String)> {
    let (account, rfc): (String, Option<String>) = db
        .query_row(
            "SELECT account,rfc_id FROM messages WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    let key = rfc
        .filter(|rfc| !rfc.is_empty())
        .unwrap_or_else(|| format!("moonmail:{id}"));
    Ok((account, key))
}

fn is_muted(db: &Connection, account: &str, key: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM muted_messages WHERE account=?1 AND key=?2)",
        params![account, key],
        |row| row.get(0),
    )?)
}

/// Every message of this account-scoped thread, or just the message while
/// its thread graph is still pending.
fn thread(db: &Connection, id: MessageId) -> Result<Vec<i64>> {
    let mut statement = db.prepare_cached(
        "SELECT t.message_id FROM thread_members t JOIN thread_nodes n ON n.id=t.node_id
         WHERE n.component=(SELECT n.component FROM thread_members t JOIN thread_nodes n ON n.id=t.node_id WHERE t.message_id=?1)",
    )?;
    let mut members = statement
        .query_map([id.0 as i64], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    if members.is_empty() {
        members.push(id.0 as i64);
    }
    Ok(members)
}

/// Mark a message read in every live folder, as an explicit read would. A
/// message with a pending or uncertain transfer keeps its state.
fn mark_read(db: &Connection, id: i64) -> Result<bool> {
    let changeable: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM occurrences WHERE message_id=?1 AND seen=0)
         AND NOT EXISTS(SELECT 1 FROM move_operations WHERE message_id=?1 AND state IN ('queued','running','unknown'))",
        [id],
        |row| row.get(0),
    )?;
    if !changeable {
        return Ok(false);
    }
    db.execute(
        "INSERT INTO flag_operations(mailbox_id,epoch,uid,kind,value)
         SELECT mailbox_id,epoch,uid,'seen',1 FROM occurrences WHERE message_id=?1 AND uid IS NOT NULL
         ON CONFLICT(mailbox_id,epoch,uid,kind) DO UPDATE SET value=excluded.value",
        [id],
    )?;
    db.execute(
        "UPDATE maildir_files SET want_seen=1 WHERE message=?1",
        [id],
    )?;
    db.execute("UPDATE occurrences SET seen=1 WHERE message_id=?1", [id])?;
    Ok(true)
}

impl Archive {
    /// Mute or unmute the whole account-scoped thread of `id`. Muting also
    /// marks its unread messages read; unmuting leaves read state alone.
    pub fn set_thread_muted(&mut self, id: MessageId, muted: bool) -> Result<MuteOutcome> {
        let transaction = self.connection.transaction()?;
        let mut outcome = MuteOutcome::default();
        for member in thread(&transaction, id)? {
            let (account, key) = key(&transaction, member)?;
            outcome.messages += if muted {
                transaction.execute(
                    "INSERT INTO muted_messages(account,key,origin) VALUES (?1,?2,'thread')
                     ON CONFLICT(account,key) DO UPDATE SET origin='thread'",
                    params![account, key],
                )?
            } else {
                transaction.execute(
                    "DELETE FROM muted_messages WHERE account=?1 AND key=?2",
                    params![account, key],
                )?
            };
            if muted && mark_read(&transaction, member)? {
                outcome.marked_read += 1;
            }
        }
        transaction.commit()?;
        Ok(outcome)
    }

    /// Whether any message of `id`'s thread is muted.
    pub fn thread_muted(&self, id: MessageId) -> Result<bool> {
        for member in thread(&self.connection, id)? {
            let (account, key) = key(&self.connection, member)?;
            if is_muted(&self.connection, &account, &key)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether this account's muted replies that arrive in the Inbox are also
    /// moved to its Archive folder.
    pub fn mute_archives(&self, account: &str) -> Result<bool> {
        Ok(self
            .connection
            .query_row(
                "SELECT archive FROM mute_settings WHERE account=?1",
                [account],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub fn set_mute_archives(&self, account: &str, archive: bool) -> Result<()> {
        if account.is_empty() {
            return Err(Error::Invalid("Choose an account"));
        }
        self.connection.execute(
            "INSERT INTO mute_settings(account,archive) VALUES (?1,?2)
             ON CONFLICT(account) DO UPDATE SET archive=excluded.archive",
            params![account, archive],
        )?;
        Ok(())
    }
}

/// The parents to consult, nearest first: In-Reply-To, then References from
/// the end.
fn ancestors(db: &Connection, id: MessageId) -> Result<Vec<String>> {
    let (reply, references): (Option<String>, Option<String>) = db.query_row(
        "SELECT in_reply_to,references_json FROM messages WHERE id=?1",
        [id.0 as i64],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let references: Vec<String> = match references {
        Some(json) => serde_json::from_str(&json)?,
        None => Vec::new(),
    };
    let mut ancestors = Vec::new();
    for parent in reply.into_iter().chain(references.into_iter().rev()) {
        if !parent.is_empty() && !ancestors.contains(&parent) {
            ancestors.push(parent);
        }
    }
    Ok(ancestors)
}

/// Whether the nearest ancestor this account knows of (or has muted) is
/// muted. An ancestor that is neither muted nor in the archive is skipped.
fn parent_muted(db: &Connection, account: &str, id: MessageId) -> Result<bool> {
    for parent in ancestors(db, id)? {
        if is_muted(db, account, &parent)? {
            return Ok(true);
        }
        let known: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE account=?1 AND rfc_id=?2)",
            params![account, parent],
            |row| row.get(0),
        )?;
        if known {
            return Ok(false);
        }
    }
    Ok(false)
}

/// A To recipient is the account itself or one of its sending identities.
fn addressed_to_me(db: &Connection, account: &str, id: MessageId) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM addresses a WHERE a.message_id=?1 AND a.role='to'
         AND (lower(a.address)=lower(?2)
              OR lower(a.address) IN (SELECT lower(address) FROM identities WHERE account=?2)))",
        params![id.0 as i64, account],
        |row| row.get(0),
    )?)
}

/// Folder-entry hook, run in the entry's transaction before the entry rules.
/// A message that is already muted is left alone, so repeated entries and
/// local moves never re-mark mail the user marked unread.
pub(crate) fn on_entry(db: &Connection, mailbox: i64, id: MessageId) -> Result<()> {
    let (account, key) = key(db, id.0 as i64)?;
    if is_muted(db, &account, &key)?
        || !parent_muted(db, &account, id)?
        || addressed_to_me(db, &account, id)?
    {
        return Ok(());
    }
    db.execute(
        "INSERT INTO muted_messages(account,key,origin) VALUES (?1,?2,'inherited')",
        params![account, key],
    )?;
    mark_read(db, id.0 as i64)?;
    let archive: bool = db
        .query_row(
            "SELECT archive FROM mute_settings WHERE account=?1",
            [&account],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    let in_inbox: bool = db.query_row(
        &format!("SELECT ?1 IN ({})", crate::queries::inbox_folders()),
        [mailbox],
        |row| row.get(0),
    )?;
    if archive && in_inbox {
        // Without a usable Archive folder (or with a transfer already
        // pending) the reply stays in the Inbox, read and muted.
        match crate::mailboxes::role_mailbox_on(db, &account, MailboxRole::Archive)
            .and_then(|folder| crate::moves::transfer_one(db, id, Some(mailbox), folder, false))
        {
            Ok(_) | Err(Error::Invalid(_)) => {},
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
