//! A log of the server changes a read-only account held back.
use {
    crate::{Archive, Result},
    moonmail_core::FolderChange,
    rusqlite::{OptionalExtension, params},
    serde::Serialize,
};

/// Rows kept; the oldest are dropped as new ones arrive.
const KEEP: i64 = 1000;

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

    /// How many changes are queued for `account`'s server right now: what
    /// allowing changes on a read-only account would send.
    pub fn held_back(&self, account: &str) -> Result<usize> {
        Ok(self.pending_changes(account)?.len())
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
        for op in self.keyword_operations(account, 0)? {
            if op.state != "queued" {
                continue;
            }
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
        for op in self.pending_moves(account)? {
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
        for op in self.folder_operations()? {
            if op.account != account || op.state != "queued" {
                continue;
            }
            let (action, command, target) = match &op.change {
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
                key: format!("folder:{}", op.id),
                kind: "folder",
                action,
                command,
                target,
            });
        }
        for op in self.remote_operations(Some(account))? {
            out.push(Pending {
                key: format!("delete:{}", op.id),
                kind: "delete",
                action: format!("Delete permanently from {}", op.mailbox),
                command: format!(
                    "UID STORE {uid} +FLAGS.SILENT (\\Deleted); UID EXPUNGE {uid} in {}",
                    op.mailbox,
                    uid = op.uid
                ),
                target: self.uid_subject(account, &op.mailbox, op.epoch, op.uid)?,
            });
        }
        let mut drafts = self.connection.prepare(
            "SELECT id,updated,subject FROM drafts
             WHERE account=?1 AND dirty AND redirect_json IS NULL AND quote_blob IS NULL
             AND COALESCE(json_extract(protection_json,'$.encrypt'),0)=0
             AND NOT EXISTS(SELECT 1 FROM draft_uploads WHERE draft_id=drafts.id)
             ORDER BY updated LIMIT 100",
        )?;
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
        for item in self.outbox()? {
            if item.account != account || item.state != "queued" {
                continue;
            }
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
        for id in self.pending_sent_copies(account)? {
            let item = self.outbox_item(id)?;
            out.push(Pending {
                key: format!("sent-copy:{id}"),
                kind: "sent-copy",
                action: "File a copy in Sent".into(),
                command: "APPEND Sent (\\Seen)".into(),
                target: item.subject,
            });
        }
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
