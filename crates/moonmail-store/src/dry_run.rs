//! A log of the server changes a read-only account held back.
use {
    crate::{Archive, Result},
    moonmail_core::FolderChange,
    rusqlite::{OptionalExtension, params},
    serde::Serialize,
};

/// Rows kept; the oldest are dropped as new ones arrive.
const KEEP: i64 = 1000;

/// Drafts a sync would upload: dirty, plain, and not already being uploaded.
const DIRTY_DRAFTS: &str = "account=?1 AND dirty AND redirect_json IS NULL AND quote_blob IS NULL
     AND COALESCE(json_extract(protection_json,'$.encrypt'),0)=0
     AND NOT EXISTS(SELECT 1 FROM draft_uploads WHERE draft_id=drafts.id)";

/// Accepted messages whose Sent copy a sync would still file.
const PENDING_SENT_COPIES: &str =
    "account=?1 AND state='sent' AND sent_copy_state IN ('pending','verify','confirm')";

/// One change a read-only account would have sent to its server.
#[derive(Clone, Debug, Serialize)]
pub struct DryRun {
    pub id: i64,
    pub account: String,
    /// `flag`, `keyword`, `move`, `copy`, `folder`, `delete`, `draft`, `send`
    /// or `sent-copy`.
    pub kind: String,
    /// What the change does, such as "Mark read" or "Move to Archive".
    pub action: String,
    /// What the server would have received, such as
    /// `UID STORE 12 +FLAGS.SILENT (\Seen)`. Never message contents.
    pub command: String,
    /// The message subject or folder the change concerns.
    pub target: String,
    /// Unix seconds when it was first and last seen queued.
    pub first_at: i64,
    pub last_at: i64,
}

struct Pending {
    key: String,
    kind: &'static str,
    action: String,
    command: String,
    target: String,
}

impl Archive {
    /// Log every change still queued for `account`'s server: flags, keywords,
    /// moves and copies, folder edits, permanent deletions, draft uploads,
    /// messages to send and Sent copies. A change already logged only has its
    /// last-seen time refreshed. Returns how many were logged for the first time.
    pub fn record_dry_run(&self, account: &str) -> Result<usize> {
        let pending = self.pending_changes(account)?;
        let mut added = 0;
        for change in &pending {
            let inserted = self.connection.execute(
                "INSERT INTO dry_run(account,key,kind,action,command,target,first_at,last_at)
                 VALUES (?1,?2,?3,?4,?5,?6,unixepoch(),unixepoch())
                 ON CONFLICT(account,key) DO NOTHING",
                params![
                    account,
                    change.key,
                    change.kind,
                    change.action,
                    change.command,
                    change.target
                ],
            )?;
            if inserted == 0 {
                self.connection.execute(
                    "UPDATE dry_run SET last_at=unixepoch() WHERE account=?1 AND key=?2",
                    params![account, change.key],
                )?;
            }
            added += inserted;
        }
        self.connection.execute(
            "DELETE FROM dry_run WHERE id NOT IN
             (SELECT id FROM dry_run ORDER BY last_at DESC, id DESC LIMIT ?1)",
            [KEEP],
        )?;
        Ok(added)
    }

    /// Logged changes, most recently seen first, at most `limit`.
    pub fn dry_runs(&self, limit: usize) -> Result<Vec<DryRun>> {
        let mut query = self.connection.prepare(
            "SELECT id,account,kind,action,command,target,first_at,last_at
             FROM dry_run ORDER BY last_at DESC, id DESC LIMIT ?1",
        )?;
        Ok(query
            .query_map([limit.min(KEEP as usize) as i64], |row| {
                Ok(DryRun {
                    id: row.get(0)?,
                    account: row.get(1)?,
                    kind: row.get(2)?,
                    action: row.get(3)?,
                    command: row.get(4)?,
                    target: row.get(5)?,
                    first_at: row.get(6)?,
                    last_at: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// How many changes are queued for `account`'s server right now, all of
    /// them, not a display page: what allowing changes on a read-only account
    /// sends on the next Sync. Outbox messages are not included; they wait
    /// for an explicit Send (see [`Archive::held_messages`]).
    pub fn held_back(&self, account: &str) -> Result<u64> {
        let count = |sql: &str| -> Result<u64> {
            Ok(self
                .connection
                .query_row(sql, [account], |row| row.get::<_, i64>(0))?
                .max(0) as u64)
        };
        Ok(count(
            "SELECT COUNT(*) FROM flag_operations f JOIN mailboxes b ON b.id=f.mailbox_id WHERE b.account=?1",
        )? + count(
            "SELECT COUNT(*) FROM keyword_operations f JOIN mailboxes b ON b.id=f.mailbox_id WHERE b.account=?1 AND f.state='queued'",
        )? + count(
            "SELECT COUNT(*) FROM move_operations o JOIN mailboxes s ON s.id=o.source_id WHERE s.account=?1 AND o.state='queued'",
        )? + count(
            "SELECT COUNT(*) FROM folder_operations WHERE account=?1 AND state='queued'",
        )? + count(
            "SELECT COUNT(*) FROM expunge_operations WHERE account=?1 AND state='queued'",
        )? + count(&format!("SELECT COUNT(*) FROM drafts WHERE {DIRTY_DRAFTS}"))?
            + count(&format!(
                "SELECT COUNT(*) FROM outbox WHERE {PENDING_SENT_COPIES}"
            ))?)
    }

    /// Messages waiting in `account`'s Outbox. Allowing changes does not send
    /// them; they go out when you send them from the Outbox.
    pub fn held_messages(&self, account: &str) -> Result<u64> {
        Ok(self
            .connection
            .query_row(
                "SELECT COUNT(*) FROM outbox WHERE account=?1 AND state='queued'",
                [account],
                |row| row.get::<_, i64>(0),
            )?
            .max(0) as u64)
    }

    pub fn clear_dry_runs(&self) -> Result<()> {
        self.connection.execute("DELETE FROM dry_run", [])?;
        Ok(())
    }

    fn pending_changes(&self, account: &str) -> Result<Vec<Pending>> {
        let mut out = Vec::new();
        for flag in self.pending_flags(account)? {
            let (name, action) = match (flag.kind.as_str(), flag.value) {
                ("seen", true) => ("\\Seen", "Mark read"),
                ("seen", false) => ("\\Seen", "Mark unread"),
                ("flagged", true) => ("\\Flagged", "Flag"),
                ("flagged", false) => ("\\Flagged", "Unflag"),
                (other, _) => (other, "Change flag"),
            };
            let sign = if flag.value { '+' } else { '-' };
            let keyword = match flag.kind.as_str() {
                "seen" => "$seen",
                "flagged" => "$flagged",
                other => other,
            };
            out.push(Pending {
                key: format!(
                    "flag:{}:{}:{}:{}:{}",
                    flag.mailbox, flag.epoch, flag.uid, flag.kind, flag.value
                ),
                kind: "flag",
                action: action.into(),
                command: if flag.epoch == 0 {
                    format!("Email/set keywords {sign}{keyword} in {}", flag.mailbox)
                } else {
                    format!(
                        "UID STORE {} {sign}FLAGS.SILENT ({name}) in {}",
                        flag.uid, flag.mailbox
                    )
                },
                target: self.uid_subject(account, &flag.mailbox, flag.epoch, flag.uid)?,
            });
        }
        let mut keywords = Vec::new();
        let mut after = 0;
        loop {
            let page = self.keyword_operations(account, after)?;
            let Some(last) = page.last() else {
                break;
            };
            after = last.id;
            keywords.extend(page.into_iter().filter(|op| op.state == "queued"));
            if keywords.len() >= KEEP as usize {
                break;
            }
        }
        for op in keywords {
            let sign = if op.value { '+' } else { '-' };
            let noun = if op.gmail { "label" } else { "keyword" };
            out.push(Pending {
                key: format!("keyword:{}", op.id),
                kind: "keyword",
                action: format!(
                    "{} {noun} {}",
                    if op.value { "Add" } else { "Remove" },
                    op.keyword
                ),
                command: if op.epoch == 0 {
                    format!("Email/set keywords {sign}{} in {}", op.keyword, op.mailbox)
                } else if op.gmail {
                    format!(
                        "UID STORE {} {sign}X-GM-LABELS ({}) in {}",
                        op.uid, op.keyword, op.mailbox
                    )
                } else {
                    format!(
                        "UID STORE {} {sign}FLAGS.SILENT ({}) in {}",
                        op.uid, op.keyword, op.mailbox
                    )
                },
                target: self.uid_subject(account, &op.mailbox, op.epoch, op.uid)?,
            });
        }
        let moves = self.read_moves(
            &format!(
                "{} WHERE s.account=?1 AND o.state='queued' ORDER BY o.id LIMIT {KEEP}",
                crate::moves::SELECT
            ),
            Some(account),
        )?;
        for op in moves {
            let copy = op.kind == "copy";
            out.push(Pending {
                key: format!("{}:{}", op.kind, op.id),
                kind: if copy { "copy" } else { "move" },
                action: format!(
                    "{} {} to {}",
                    if copy { "Copy" } else { "Move" },
                    op.source,
                    op.destination
                ),
                command: if op.epoch == 0 {
                    format!("Email/set mailboxIds {} → {}", op.source, op.destination)
                } else {
                    format!(
                        "UID {} {} \"{}\" from {}",
                        if copy { "COPY" } else { "MOVE" },
                        op.uid,
                        op.destination,
                        op.source
                    )
                },
                target: op.subject,
            });
        }
        let mut folders = self.connection.prepare(&format!(
            "SELECT id,change_json FROM folder_operations WHERE account=?1 AND state='queued' ORDER BY id LIMIT {KEEP}"
        ))?;
        let folders = folders
            .query_map([account], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, change) in folders {
            let change: FolderChange = serde_json::from_str(&change)?;
            let (action, command, target) = match &change {
                FolderChange::Create { name } => (
                    "Create folder".to_owned(),
                    format!("CREATE \"{name}\""),
                    name.clone(),
                ),
                FolderChange::Rename {
                    source,
                    destination,
                } => (
                    format!("Rename folder to {destination}"),
                    format!("RENAME \"{source}\" \"{destination}\""),
                    source.clone(),
                ),
                FolderChange::Delete { name } => (
                    "Delete folder".to_owned(),
                    format!("DELETE \"{name}\""),
                    name.clone(),
                ),
            };
            out.push(Pending {
                key: format!("folder:{id}"),
                kind: "folder",
                action,
                command,
                target,
            });
        }
        let mut deletions = self.connection.prepare(&format!(
            "SELECT id,mailbox,epoch,uid FROM expunge_operations WHERE account=?1 AND state='queued' ORDER BY id LIMIT {KEEP}"
        ))?;
        let deletions = deletions
            .query_map([account], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, u32>(2)?,
                    row.get::<_, u32>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, mailbox, epoch, uid) in deletions {
            out.push(Pending {
                key: format!("delete:{id}"),
                kind: "delete",
                action: format!("Delete permanently from {mailbox}"),
                command: if epoch == 0 {
                    format!("Email/set destroy in {mailbox}")
                } else {
                    format!(
                        "UID STORE {uid} +FLAGS.SILENT (\\Deleted); UID EXPUNGE {uid} in {mailbox}"
                    )
                },
                target: self.uid_subject(account, &mailbox, epoch, uid)?,
            });
        }
        let mut drafts = self.connection.prepare(&format!(
            "SELECT id,updated,subject FROM drafts WHERE {DIRTY_DRAFTS} ORDER BY updated LIMIT {KEEP}"
        ))?;
        let rows = drafts
            .query_map([account], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, updated, subject) in rows {
            out.push(Pending {
                key: format!("draft:{id}:{updated}"),
                kind: "draft",
                action: "Save draft on the server".into(),
                command: "APPEND Drafts (\\Draft \\Seen)".into(),
                target: subject,
            });
        }
        let mut queued = self.connection.prepare(&format!(
            "SELECT id FROM outbox WHERE account=?1 AND state='queued' ORDER BY id LIMIT {KEEP}"
        ))?;
        let queued = queued
            .query_map([account], |row| row.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in queued {
            let item = self.outbox_item(id)?;
            out.push(Pending {
                key: format!("send:{}", item.id),
                kind: "send",
                action: format!("Send to {}", item.recipients.join(", ")),
                command: format!(
                    "Submit from <{}> to {}",
                    item.sender,
                    item.recipients
                        .iter()
                        .map(|r| format!("<{r}>"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                target: item.subject,
            });
        }
        let mut copies = self.connection.prepare(&format!(
            "SELECT id FROM outbox WHERE {PENDING_SENT_COPIES} ORDER BY id LIMIT {KEEP}"
        ))?;
        let copies = copies
            .query_map([account], |row| row.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in copies {
            let item = self.outbox_item(id)?;
            out.push(Pending {
                key: format!("sent-copy:{id}"),
                kind: "sent-copy",
                action: "File a copy in Sent".into(),
                command: "APPEND Sent (\\Seen)".into(),
                target: item.subject,
            });
        }
        // The log keeps at most KEEP rows; there is no point listing more.
        out.truncate(KEEP as usize);
        Ok(out)
    }

    /// The subject of the message at `uid`, or a description of the UID.
    fn uid_subject(&self, account: &str, mailbox: &str, epoch: u32, uid: u32) -> Result<String> {
        let subject = self
            .connection
            .query_row(
                "SELECT m.subject FROM occurrences o
                 JOIN mailboxes b ON b.id=o.mailbox_id JOIN messages m ON m.id=o.message_id
                 WHERE b.account=?1 AND b.name=?2 AND o.epoch=?3 AND o.uid=?4",
                params![account, mailbox, epoch, uid],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(subject.unwrap_or_else(|| format!("UID {uid} in {mailbox}")))
    }
}
