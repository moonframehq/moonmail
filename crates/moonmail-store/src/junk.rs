use {
    crate::{Archive, Error, Result},
    moonmail_core::{MailboxRole, MessageId},
    rusqlite::{Connection, OptionalExtension, params},
    serde::Serialize,
    std::collections::BTreeSet,
};

/// IMAP's registered junk keywords (RFC 5788 registry), stored canonically.
pub const JUNK_KEYWORD: &str = "$junk";
pub const NOT_JUNK_KEYWORD: &str = "$notjunk";

const REPORT_FOLDERS: &str = "SELECT r.account,b.id FROM junk_report_folders r
    JOIN mailboxes b ON b.id=r.mailbox AND b.account=r.account WHERE b.active AND b.selectable";

/// What one Junk / Not Junk command committed.
#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub struct JunkOutcome {
    /// Messages whose `$Junk`/`$NotJunk` keywords changed in every live folder.
    pub marked: usize,
    /// Messages queued (or, without a UID, moved locally) to Junk or the Inbox.
    pub moved: usize,
    /// Messages left where they are because their account has no usable
    /// destination folder, or they are in several folders and none is the
    /// obvious source.
    pub unmoved: usize,
}

impl Archive {
    pub fn set_junk_report_folder(&mut self, account: &str, folder: Option<i64>) -> Result<()> {
        let tx = self.connection.transaction()?;
        if let Some(folder) = folder {
            crate::maildir::check_folder_editable(&tx, account)?;
            let valid: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM mailboxes WHERE id=?1 AND account=?2 AND active AND selectable)",
                params![folder, account], |r| r.get(0),
            )?;
            if !valid {
                return Err(Error::Invalid(
                    "Choose an active folder belonging to this account",
                ));
            }
            tx.execute(
                "INSERT OR REPLACE INTO junk_report_folders VALUES (?1,?2)",
                params![account, folder],
            )?;
        } else {
            tx.execute(
                "DELETE FROM junk_report_folders WHERE account=?1",
                [account],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn junk_report_folders(&self) -> Result<std::collections::BTreeMap<String, i64>> {
        let mut q = self.connection.prepare_cached(REPORT_FOLDERS)?;
        Ok(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Preserve filing on servers without junk keywords. Other tag failures
    /// stay visible and block transfers until explicitly resolved.
    pub fn reject_keyword(&self, operation: i64, detail: &str) -> Result<()> {
        if self.connection.execute(
            "DELETE FROM keyword_operations WHERE id=?1 AND id IN
            (SELECT operation FROM junk_filing_keywords)",
            [operation],
        )? == 0
        {
            self.block_keyword(operation, detail)?;
        }
        Ok(())
    }

    /// Junk (including queued reports), Trash, and spam-learning folders
    /// always block remote resources, even for a multiply filed message.
    pub fn remote_image_policy(&self, id: MessageId) -> Result<(bool, bool)> {
        let sql = format!("SELECT
            EXISTS(SELECT 1 FROM occurrences o JOIN mailboxes b ON b.id=o.mailbox_id
                WHERE o.message_id=?1 AND ({} IN ('junk','trash') OR b.id IN (SELECT mailbox FROM junk_report_folders)))
            OR EXISTS(SELECT 1 FROM occurrence_keywords WHERE message_id=?1 AND keyword='$junk')
            OR EXISTS(SELECT 1 FROM move_operations m JOIN mailboxes b ON b.id=m.destination_id
                WHERE m.message_id=?1 AND m.state IN ('queued','running','unknown') AND ({} IN ('junk','trash') OR b.id IN (SELECT mailbox FROM junk_report_folders))),
            EXISTS(SELECT 1 FROM occurrence_keywords WHERE message_id=?1 AND keyword='$notjunk')",
            crate::queries::EFFECTIVE_ROLE,crate::queries::EFFECTIVE_ROLE);
        Ok(self
            .connection
            .query_row(&sql, [id.0 as i64], |r| Ok((r.get(0)?, r.get(1)?)))?)
    }

    /// Mark up to 100 messages as Junk or Not Junk in one transaction.
    ///
    /// Each message gets `$Junk` (or `$NotJunk`) and loses the opposite keyword
    /// through the durable keyword intents. Junk mail then moves to its
    /// account's Junk role folder; Not Junk mail that is in Junk moves back to
    /// the Inbox ("Move Out of Junk"). Not Junk mail elsewhere only changes
    /// keywords. Moves use the same durable transfer journal as Archive and
    /// Trash. A message with a pending or uncertain transfer rejects the whole
    /// command, as keyword edits do.
    ///
    /// `source` is the folder the command was issued from (`None` for a
    /// cross-folder view); `unified_inbox` says it came from the unified Inbox.
    pub fn set_junk(
        &mut self,
        ids: &[MessageId],
        source: Option<i64>,
        unified_inbox: bool,
        junk: bool,
    ) -> Result<JunkOutcome> {
        if ids.is_empty() || ids.len() > 100 {
            return Err(Error::Invalid("Choose between one and 100 messages"));
        }
        let ids: BTreeSet<_> = ids.iter().copied().collect();
        let source = source.filter(|_| !unified_inbox);
        let transaction = self.connection.transaction()?;
        let outcome = apply_junk(&transaction, ids.iter().copied(), source, junk, true)?;
        for id in ids {
            crate::spamsieve::manual_feedback(&transaction, id, junk)?;
        }
        transaction.commit()?;
        Ok(outcome)
    }
}

pub(crate) fn apply_junk(
    transaction: &rusqlite::Transaction<'_>,
    ids: impl IntoIterator<Item = MessageId>,
    source: Option<i64>,
    junk: bool,
    explicit: bool,
) -> Result<JunkOutcome> {
    let (add, remove) = if junk {
        (JUNK_KEYWORD, NOT_JUNK_KEYWORD)
    } else {
        (NOT_JUNK_KEYWORD, JUNK_KEYWORD)
    };
    let mut outcome = JunkOutcome::default();
    for id in ids {
        // Keywords first: the sync worker stores them on the source UID
        // before it dispatches the move queued below.
        crate::keywords::set_one(transaction, id, add, true)?;
        crate::keywords::set_one(transaction, id, remove, false)?;
        outcome.marked += 1;
        let account: String = transaction.query_row(
            "SELECT account FROM messages WHERE id=?1",
            [id.0 as i64],
            |row| row.get(0),
        )?;
        let junk_folder = optional_role(transaction, &account, MailboxRole::Junk)?;
        let report_folder: Option<i64> = if explicit {
            transaction
                .query_row(
                    &format!("{REPORT_FOLDERS} AND r.account=?1"),
                    [&account],
                    |r| r.get(1),
                )
                .optional()?
        } else {
            None
        };
        let route = if junk {
            match report_folder.or(junk_folder) {
                Some(folder) if occurs_in(transaction, id, folder)? => continue,
                Some(folder) => {
                    junk_source(transaction, id, &account, source)?.map(|from| (from, folder))
                },
                None => None,
            }
        } else {
            let from = if let Some(folder) = report_folder
                && occurs_in(transaction, id, folder)?
            {
                Some(folder)
            } else {
                junk_folder
            };
            match from {
                Some(folder) if occurs_in(transaction, id, folder)? => {
                    inbox_of(transaction, &account)?.map(|inbox| (folder, inbox))
                },
                _ => continue,
            }
        };
        match route {
            Some((from, to)) => {
                if crate::moves::transfer_one(transaction, id, Some(from), to, false)? {
                    mark_filing_keywords_optional(transaction, id)?;
                    outcome.moved += 1;
                }
            },
            None => outcome.unmoved += 1,
        }
    }
    Ok(outcome)
}

/// The folder move can still report the classification when the provider
/// rejects its companion junk keywords. Keep unrelated keyword edits required.
pub(crate) fn mark_filing_keywords_optional(db: &Connection, id: MessageId) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO junk_filing_keywords
         SELECT k.id FROM keyword_operations k JOIN occurrences o
           ON o.mailbox_id=k.mailbox_id AND o.epoch=k.epoch AND o.uid=k.uid
         WHERE o.message_id=?1 AND k.gmail=0 AND k.keyword IN ('$junk','$notjunk')",
        [id.0 as i64],
    )?;
    Ok(())
}

/// A missing or ambiguous role folder leaves the message in place; any other
/// failure aborts the command.
fn optional_role(db: &Connection, account: &str, role: MailboxRole) -> Result<Option<i64>> {
    match crate::mailboxes::role_mailbox_on(db, account, role) {
        Ok(id) => Ok(Some(id)),
        Err(Error::Invalid(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The account's one effective Inbox (override, server role, or the intrinsic
/// `INBOX` name); `None` when there is none or more than one.
fn inbox_of(db: &Connection, account: &str) -> Result<Option<i64>> {
    let sql = format!(
        "SELECT id FROM mailboxes WHERE account=?1 AND id IN ({}) ORDER BY id LIMIT 2",
        crate::queries::inbox_folders()
    );
    single(db, &sql, params![account])
}

fn occurs_in(db: &Connection, id: MessageId, folder: i64) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM occurrences WHERE message_id=?1 AND mailbox_id=?2)",
        params![id.0 as i64, folder],
        |row| row.get(0),
    )?)
}

/// Which occurrence a Junk command moves: the folder it was issued from, else
/// the message's Inbox copy, else its only live folder.
pub(crate) fn junk_source(
    db: &Connection,
    id: MessageId,
    account: &str,
    source: Option<i64>,
) -> Result<Option<i64>> {
    if let Some(folder) = source
        && occurs_in(db, id, folder)?
    {
        return Ok(Some(folder));
    }
    if let Some(inbox) = inbox_of(db, account)?
        && occurs_in(db, id, inbox)?
    {
        return Ok(Some(inbox));
    }
    // Gmail labels identify one server message across folders. All Mail is
    // the stable source for reports from searches containing archived messages.
    let gmail = db
        .query_row(
            "SELECT o.mailbox_id FROM occurrences o JOIN mailboxes b ON b.id=o.mailbox_id
         JOIN messages m ON m.id=o.message_id WHERE m.id=?1 AND m.gm_msgid IS NOT NULL
         AND o.uid IS NOT NULL AND b.active AND b.selectable
         ORDER BY (b.server_role='archive') IS TRUE DESC,b.sync_enabled DESC,b.id LIMIT 1",
            [id.0 as i64],
            |row| row.get(0),
        )
        .optional()?;
    if gmail.is_some() {
        return Ok(gmail);
    }
    single(
        db,
        "SELECT o.mailbox_id FROM occurrences o JOIN mailboxes b ON b.id=o.mailbox_id
         WHERE o.message_id=?1 AND b.active=1 AND b.selectable=1 LIMIT 2",
        params![id.0 as i64],
    )
}

/// The only row's ID, or `None` for zero or several rows.
fn single(db: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<Option<i64>> {
    let mut statement = db.prepare_cached(sql)?;
    let ids = statement
        .query_map(args, |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(match ids.as_slice() {
        [id] => Some(*id),
        _ => None,
    })
}
