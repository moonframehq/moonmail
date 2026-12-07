use {
    crate::{Error, IngestError, Result},
    moonmail_core::{
        BlobStore, MessageId, MimeParser, ParsedMessage, ReplyAddresses, SearchDocument,
    },
    rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params},
    std::{path::Path, time::Duration},
};

/// Current `archive.sqlite3` schema version (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = 40;

/// Result of a SQLite `PRAGMA wal_checkpoint(...)` call.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WalCheckpoint {
    /// Non-zero when a reader prevented all frames from being checkpointed.
    pub busy: i64,
    /// Total frames currently in the WAL file.
    pub log_frames: i64,
    /// Frames successfully moved from the WAL back into the database file.
    pub checkpointed_frames: i64,
}

pub struct Archive {
    pub(crate) connection: Connection,
    pub(crate) search_prepared: bool,
    pub(crate) search_predicate: Option<crate::predicates::CompiledPredicate>,
}

pub struct IncomingMessage<'a, Body = &'a [u8]> {
    pub account: &'a str,
    pub mailbox: i64,
    pub origin: &'a str,
    pub epoch: u32,
    pub uid: Option<u32>,
    pub seen: bool,
    pub starred: bool,
    /// Source timestamp; IMAP uses INTERNALDATE. Zero for a local import with no
    /// known source timestamp remains unknown in received_at metadata.
    pub received_at: i64,
    pub raw: Body,
}

/// Parsed metadata and the immutable blob produced from the same bytes. A worker
/// can prepare this before taking the SQLite writer, including on another thread.
pub struct StoredMime {
    parsed: ParsedMessage,
    hash: String,
    /// None when the structure could not be inspected (unknown, not "no files").
    attachments: Option<bool>,
    list: Option<crate::lists::ListId>,
}

impl StoredMime {
    pub fn prepare<P: MimeParser, B: BlobStore>(
        parser: &P,
        blobs: &B,
        raw: &[u8],
    ) -> std::result::Result<Self, IngestError<P::Error, B::Error>> {
        if raw.len() > 64 * 1024 * 1024 {
            return Err(Error::Invalid("message exceeds 64 MiB limit").into());
        }
        let parsed = parser.parse(raw).map_err(IngestError::Parser)?;
        let hash = blobs.put(raw).map_err(IngestError::Blob)?;
        let attachments = moonmail_mime::has_attachments(raw).ok();
        Ok(Self {
            parsed,
            hash,
            attachments,
            list: crate::lists::extract(raw),
        })
    }
}

enum Source<'a> {
    Regular,
    Staged,
    StagedGeneration(i64),
    Maildir(&'a crate::MaildirLocation),
}

pub struct IndexWork {
    pub blob: String,
    pub sequence: i64,
    pub id: MessageId,
    pub document: SearchDocument,
}

/// A read-only transaction: one consistent snapshot without the write lock.
///
/// Connections default to IMMEDIATE so writers reserve the database before
/// reading their preconditions. A read must not: it would queue behind every
/// writer and block each of them for as long as it runs.
pub(crate) fn read_transaction(
    connection: &Connection,
) -> rusqlite::Result<rusqlite::Transaction<'_>> {
    rusqlite::Transaction::new_unchecked(connection, TransactionBehavior::Deferred)
}

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

/// Enable WAL mode without failing on simultaneous first-open races, where
/// SQLite returns `SQLITE_BUSY` immediately instead of waiting `busy_timeout`.
fn enable_wal(connection: &Connection) -> rusqlite::Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match connection.pragma_query_value::<String, _>(None, "journal_mode", |row| row.get(0)) {
            Ok(mode) if mode.eq_ignore_ascii_case("wal") => return Ok(()),
            Ok(_) => {},
            Err(error) if is_busy(&error) && std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            },
            Err(error) => return Err(error),
        }
        match connection.pragma_update(None, "journal_mode", "WAL") {
            Ok(()) => return Ok(()),
            Err(error) if is_busy(&error) && std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            },
            Err(error) => return Err(error),
        }
    }
}

impl Archive {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        std::fs::create_dir_all(root.as_ref())?;
        let mut connection = Connection::open(root.as_ref().join("archive.sqlite3"))?;
        // Concurrent account writers must acquire the write reservation before
        // reading preconditions, avoiding un-retryable WAL snapshot upgrades.
        connection.set_transaction_behavior(TransactionBehavior::Immediate);
        connection.busy_timeout(Duration::from_secs(10))?;
        enable_wal(&connection)?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let transaction = connection.transaction()?;
        let version: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match version {
            0 => transaction.execute_batch(include_str!("schema.sql"))?,
            1..=SCHEMA_VERSION => {},
            version => return Err(Error::Schema(version)),
        }
        if version < 2 {
            transaction.execute_batch(
                "ALTER TABLE mailboxes ADD COLUMN delimiter TEXT DEFAULT '/';
             ALTER TABLE mailboxes ADD COLUMN selectable INTEGER NOT NULL DEFAULT 1;
             CREATE INDEX IF NOT EXISTS messages_sender ON messages(sender COLLATE NOCASE,id);
             CREATE INDEX IF NOT EXISTS messages_subject ON messages(subject COLLATE NOCASE,id);
             PRAGMA user_version=2;",
            )?;
        }
        if version < 3 {
            // Projection semantics changed: include Cc and sender display names.
            // Replay is durable/resumable and is acknowledged only after the
            // separate search database commits each bounded batch.
            transaction.execute_batch(
                "UPDATE projection SET cursor=0 WHERE name='search';
                 PRAGMA user_version=3;",
            )?;
        }
        if version < 4 {
            transaction.execute_batch(
                "ALTER TABLE mailboxes ADD COLUMN active INTEGER NOT NULL DEFAULT 1;
                 ALTER TABLE messages ADD COLUMN references_json TEXT;
                 ALTER TABLE messages ADD COLUMN in_reply_to TEXT;
                 ALTER TABLE drafts ADD COLUMN references_json TEXT NOT NULL DEFAULT '[]';
                 PRAGMA user_version=4;",
            )?;
        }
        if version < 5 {
            transaction.execute_batch(include_str!("management.sql"))?;
        }
        if version < 6 {
            transaction.execute_batch(include_str!("composition.sql"))?;
        }
        if version < 7 {
            transaction.execute_batch(include_str!("attachments.sql"))?;
        }
        if version < 8 {
            transaction.execute_batch(include_str!("outbox.sql"))?;
        }
        if version < 9 {
            transaction.execute_batch(include_str!("sent.sql"))?;
        }
        if version < 10 {
            transaction.execute_batch(include_str!("identities.sql"))?;
        }
        if version < 11 {
            transaction.execute_batch(include_str!("dates.sql"))?;
        }
        if version < 12 {
            transaction.execute_batch(include_str!("saved_searches.sql"))?;
        }
        if version < 13 {
            transaction.execute_batch(include_str!("search_sources.sql"))?;
        }
        if version < 14 {
            transaction.execute_batch(include_str!("thread_graph.sql"))?;
        }
        if version < 15 {
            transaction.execute_batch(include_str!("folder_operations.sql"))?;
        }
        if version < 16 {
            transaction.execute_batch(include_str!("copies.sql"))?;
        }
        if version < 17 {
            transaction.execute_batch(include_str!("keywords.sql"))?;
        }
        if version < 18 {
            transaction.execute_batch(include_str!("rules.sql"))?;
        }
        if version < 19 {
            transaction.execute_batch(include_str!("partitions.sql"))?;
        }
        if version < 20 {
            transaction.execute_batch(include_str!("sent_copy.sql"))?;
        }
        if version < 21 {
            transaction.execute_batch(include_str!("gmail.sql"))?;
        }
        if version < 22 {
            transaction.execute_batch(include_str!("remote_drafts.sql"))?;
        }
        if version < 23 {
            transaction.execute_batch(include_str!("imap_checkpoint.sql"))?;
        }
        if version < 24 {
            transaction.execute_batch(include_str!("jmap.sql"))?;
        }
        if version < 25 {
            transaction.execute_batch(include_str!("maildir.sql"))?;
        }
        if version < 26 {
            transaction.execute_batch(include_str!("msgvault.sql"))?;
        }
        // Early JMAP builds used version 27 for the deletion journal before
        // the released version 27 introduced msgvault backfill.
        let has_jmap_expunge: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('expunge_operations') WHERE name='remote_folder')",
            [],
            |row| row.get(0),
        )?;
        let jmap_v27 = version == 27 && has_jmap_expunge;
        if version < 27 || jmap_v27 {
            // -1: newest-first import not started; 0: complete; otherwise the
            // lowest msgvault ID mirrored. Rows mirrored oldest-first are complete.
            let has_backfill: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('msgvault_accounts') WHERE name='backfill')",
                [],
                |row| row.get(0),
            )?;
            if !has_backfill {
                transaction.execute_batch(
                    "ALTER TABLE msgvault_accounts ADD COLUMN backfill INTEGER NOT NULL DEFAULT 0;",
                )?;
            }
            transaction.execute_batch(include_str!("msgvault_backfill.sql"))?;
        }
        if version < 28 {
            transaction.execute_batch(include_str!("external_blobs.sql"))?;
        }
        if version < 29 {
            transaction.execute_batch(include_str!("activity.sql"))?;
        }
        if version < 30 {
            transaction.execute_batch(include_str!("requests.sql"))?;
        }
        if version < 31 || (version == 31 && has_jmap_expunge) {
            let has_rule_destinations: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='rule_destinations')",
                [],
                |row| row.get(0),
            )?;
            if !has_rule_destinations {
                transaction.execute_batch(
                    "CREATE TABLE IF NOT EXISTS rule_destinations(rule_id INTEGER PRIMARY KEY REFERENCES keyword_rules(id) ON DELETE CASCADE, destination INTEGER NOT NULL REFERENCES mailboxes(id));
                     UPDATE projection SET cursor=0 WHERE name='search';",
                )?;
            }
            transaction.execute_batch("PRAGMA user_version=31;")?;
        }
        if version < 32 {
            // Idempotent: a replayed upgrade may find the column already present.
            let has_flag: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name='attachments')",
                [],
                |row| row.get(0),
            )?;
            if !has_flag {
                transaction.execute_batch(include_str!("attachment_flag.sql"))?;
            }
            transaction.execute_batch("PRAGMA user_version=32;")?;
        }
        if version < 33 {
            transaction.execute_batch(include_str!("lists.sql"))?;
        }
        if version < 34 {
            // Composer modes. A rewound archive may have the columns already.
            let has_markdown: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('drafts') WHERE name='markdown')",
                [],
                |row| row.get(0),
            )?;
            if !has_markdown {
                transaction.execute_batch(include_str!("composer.sql"))?;
            }
            transaction.execute_batch("PRAGMA user_version=34;")?;
        }
        if version < 35 {
            let has_generation: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('projection') WHERE name='generation')",
                [],
                |row| row.get(0),
            )?;
            if !has_generation {
                transaction.execute_batch(
                    "ALTER TABLE projection ADD COLUMN generation INTEGER NOT NULL DEFAULT 0;",
                )?;
            }
            if !has_jmap_expunge {
                transaction.execute_batch(
                    "DROP TRIGGER IF EXISTS draft_cleanup;
                     DROP TRIGGER IF EXISTS draft_account_change;
                     CREATE TABLE expunge_operations_v35 (
                         id INTEGER PRIMARY KEY, account TEXT NOT NULL, mailbox TEXT NOT NULL,
                         epoch INTEGER NOT NULL CHECK(epoch>0), uid INTEGER NOT NULL CHECK(uid>0),
                         draft_id TEXT,
                         state TEXT NOT NULL DEFAULT 'queued' CHECK(state IN ('queued','unknown','done','unsupported','stale','dismissed'))
                     );
                     INSERT INTO expunge_operations_v35(id,account,mailbox,epoch,uid,draft_id,state)
                     SELECT id,account,mailbox,epoch,uid,draft_id,state FROM expunge_operations;
                     DROP TABLE expunge_operations;
                     ALTER TABLE expunge_operations_v35 RENAME TO expunge_operations;
                     CREATE UNIQUE INDEX expunge_active ON expunge_operations(account,mailbox,epoch,uid) WHERE state IN ('queued','unknown');
                     CREATE INDEX expunge_queue ON expunge_operations(account,state,id);
                     CREATE TRIGGER draft_cleanup BEFORE DELETE ON drafts WHEN OLD.remote_uid IS NOT NULL BEGIN
                         INSERT OR IGNORE INTO expunge_operations(account,mailbox,epoch,uid,draft_id)
                         VALUES(OLD.account,OLD.remote_mailbox,OLD.remote_epoch,OLD.remote_uid,OLD.id);
                     END;
                     CREATE TRIGGER draft_account_change AFTER UPDATE OF account ON drafts
                     WHEN NEW.account<>OLD.account AND OLD.remote_uid IS NOT NULL BEGIN
                         INSERT OR IGNORE INTO expunge_operations(account,mailbox,epoch,uid,draft_id)
                         VALUES(OLD.account,OLD.remote_mailbox,OLD.remote_epoch,OLD.remote_uid,OLD.id);
                         UPDATE drafts SET remote_mailbox=NULL,remote_epoch=NULL,remote_uid=NULL,remote_synced_at=NULL,pending_remote_delete=1 WHERE id=NEW.id;
                     END;",
                )?;
            }
            transaction.execute_batch("PRAGMA user_version=35;")?;
        }
        if version < 36 {
            let exists: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('drafts') WHERE name='protection_json')", [], |row| row.get(0))?;
            if !exists {
                transaction.execute_batch("ALTER TABLE drafts ADD COLUMN protection_json TEXT; ALTER TABLE drafts ADD COLUMN quote_blob TEXT;")?;
            }
            transaction.execute_batch("CREATE TABLE IF NOT EXISTS encrypted_search(ordinal INTEGER PRIMARY KEY, message_id INTEGER NOT NULL UNIQUE REFERENCES messages(id) ON DELETE CASCADE); PRAGMA user_version=36;")?;
        }
        if version < 37 {
            // When a transfer settled (done, failed, uncertain, cancelled or
            // dismissed); queued and running ones have none yet.
            let exists: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('move_operations') WHERE name='finished')", [], |row| row.get(0))?;
            if !exists {
                transaction
                    .execute_batch("ALTER TABLE move_operations ADD COLUMN finished INTEGER;")?;
            }
            transaction.execute_batch("PRAGMA user_version=37;")?;
        }
        if version < 38 {
            // A move queued by Undo names the finished move it reverses, and
            // a transfer keeps the destination UID the server reported, so
            // Undo moves back that exact copy.
            let exists: bool = transaction.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('move_operations') WHERE name='undo_of')", [], |row| row.get(0))?;
            if !exists {
                transaction.execute_batch(
                    "ALTER TABLE move_operations ADD COLUMN undo_of INTEGER REFERENCES move_operations(id);
                     ALTER TABLE move_operations ADD COLUMN destination_epoch INTEGER;
                     ALTER TABLE move_operations ADD COLUMN destination_uid INTEGER;",
                )?;
            }
            transaction.execute_batch(
                "CREATE INDEX IF NOT EXISTS move_undo ON move_operations(undo_of) WHERE undo_of IS NOT NULL;
                 PRAGMA user_version=38;",
            )?;
        }
        if version < 39 {
            // The read-only dry-run log.
            transaction.execute_batch(include_str!("dry_run.sql"))?;
        }
        if version < 40 {
            if !has_jmap_expunge {
                transaction.execute_batch(
                    "ALTER TABLE expunge_operations ADD COLUMN remote_folder TEXT;
                     ALTER TABLE expunge_operations ADD COLUMN confirmed_role TEXT;",
                )?;
            }
            transaction.execute_batch(include_str!("jmap_expunge.sql"))?;
        }
        // Additive tables without a schema version of their own.
        transaction.execute_batch(include_str!("mute.sql"))?;
        transaction.execute_batch(include_str!("spamsieve.sql"))?;
        transaction.commit()?;
        connection.execute_batch(
            "PRAGMA temp_store=FILE;
             PRAGMA temp.cache_size=-2048;
             CREATE TEMP TABLE search_matches(id INTEGER PRIMARY KEY);",
        )?;
        crate::thread_graph::backfill(&mut connection)?;
        Ok(Self {
            connection,
            search_prepared: false,
            search_predicate: None,
        })
    }

    /// Open `archive.sqlite3` strictly read-only (`SQLITE_OPEN_READ_ONLY`,
    /// `PRAGMA query_only = ON`, and `Deferred` transactions). Skips migrations
    /// and never acquires a write lock; fails with [`Error::Schema`] if the
    /// database is not yet at [`SCHEMA_VERSION`].
    pub fn open_read_only(root: impl AsRef<Path>) -> Result<Self> {
        let connection = Self::open_read_only_connection(root, true)?;
        Ok(Self {
            connection,
            search_prepared: false,
            search_predicate: None,
        })
    }

    /// Open `archive.sqlite3` read-only while allowing connection-local `TEMP`
    /// table staging (`temp.search_matches`, `temp.search_terms`,
    /// `temp.count_terms`) for `prepare_search`, `prepare_predicate`, and
    /// `count_predicate`.
    ///
    /// Does not set `PRAGMA query_only = ON` (which blocks `TEMP` writes);
    /// `SQLITE_OPEN_READ_ONLY` guarantees `archive.sqlite3` itself can never be
    /// written or write-locked.
    pub fn open_read_only_searchable(root: impl AsRef<Path>) -> Result<Self> {
        let connection = Self::open_read_only_connection(root, false)?;
        connection.execute_batch(
            "PRAGMA temp_store=FILE;
             PRAGMA temp.cache_size=-2048;
             CREATE TEMP TABLE search_matches(id INTEGER PRIMARY KEY);",
        )?;
        Ok(Self {
            connection,
            search_prepared: false,
            search_predicate: None,
        })
    }

    fn open_read_only_connection(root: impl AsRef<Path>, query_only: bool) -> Result<Connection> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut connection =
            Connection::open_with_flags(root.as_ref().join("archive.sqlite3"), flags)?;
        connection.set_transaction_behavior(TransactionBehavior::Deferred);
        connection.busy_timeout(Duration::from_secs(10))?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != SCHEMA_VERSION {
            return Err(Error::Schema(version));
        }
        if query_only {
            connection.pragma_update(None, "query_only", "ON")?;
        }
        Ok(connection)
    }

    /// Run a non-blocking `PRAGMA wal_checkpoint(PASSIVE)` on this connection.
    pub fn wal_checkpoint_passive(&self) -> Result<WalCheckpoint> {
        self.wal_checkpoint("PASSIVE")
    }

    /// Run `PRAGMA wal_checkpoint(TRUNCATE)` on this connection (clean shutdown).
    pub fn wal_checkpoint_truncate(&self) -> Result<WalCheckpoint> {
        self.wal_checkpoint("TRUNCATE")
    }

    /// Run `PRAGMA wal_checkpoint(TRUNCATE)` without waiting on `busy_timeout`.
    ///
    /// If another reader is mid-query during app quit, returns immediately and
    /// falls back to a non-blocking `PASSIVE` checkpoint so shutdown never
    /// stalls for `busy_timeout`.
    pub fn wal_checkpoint_truncate_nowait(&self) -> Result<WalCheckpoint> {
        let _ = self.connection.busy_timeout(Duration::ZERO);
        let result = self.wal_checkpoint("TRUNCATE");
        let _ = self.connection.busy_timeout(Duration::from_secs(10));
        match result {
            Ok(cp) if cp.busy == 0 => Ok(cp),
            Ok(_) | Err(_) => self.wal_checkpoint_passive(),
        }
    }

    fn wal_checkpoint(&self, mode: &str) -> Result<WalCheckpoint> {
        let sql = format!("PRAGMA wal_checkpoint({mode})");
        let checkpoint = self.connection.query_row(&sql, [], |row| {
            Ok(WalCheckpoint {
                busy: row.get(0)?,
                log_frames: row.get(1)?,
                checkpointed_frames: row.get(2)?,
            })
        })?;
        Ok(checkpoint)
    }

    pub fn mailbox(&self, account: &str, name: &str) -> Result<i64> {
        self.connection.execute(
            "INSERT INTO mailboxes(account,name) VALUES (?1,?2) ON CONFLICT(account,name) DO UPDATE SET active=1",
            params![account, name],
        )?;
        Ok(self.connection.query_row(
            "SELECT id FROM mailboxes WHERE account=?1 AND name=?2",
            params![account, name],
            |row| row.get(0),
        )?)
    }

    pub fn mailbox_hierarchy(
        &self,
        id: i64,
        delimiter: Option<&str>,
        selectable: bool,
    ) -> Result<()> {
        self.connection.execute(
            "UPDATE mailboxes SET delimiter=?2,selectable=?3 WHERE id=?1",
            params![id, delimiter, selectable],
        )?;
        Ok(())
    }

    pub fn ingest<P: MimeParser, B: BlobStore>(
        &mut self,
        parser: &P,
        blobs: &B,
        incoming: IncomingMessage<'_>,
    ) -> std::result::Result<MessageId, IngestError<P::Error, B::Error>> {
        self.ingest_with_keywords(parser, blobs, incoming, &[])
    }

    /// Publish bytes, metadata and the complete occurrence keyword set atomically.
    /// Pending local keyword edits override the incoming observation.
    pub fn ingest_with_keywords<P: MimeParser, B: BlobStore>(
        &mut self,
        parser: &P,
        blobs: &B,
        incoming: IncomingMessage<'_>,
        keywords: &[String],
    ) -> std::result::Result<MessageId, IngestError<P::Error, B::Error>> {
        self.ingest_observed(parser, blobs, incoming, keywords, None, Source::Regular)
    }

    /// Check that the inventory which supplied these flags and UID is still
    /// current inside the same transaction that publishes the occurrence.
    pub fn ingest_staged<P: MimeParser, B: BlobStore>(
        &mut self,
        parser: &P,
        blobs: &B,
        incoming: IncomingMessage<'_>,
        keywords: &[String],
        gmail: Option<&crate::GmailMetadata>,
    ) -> std::result::Result<MessageId, IngestError<P::Error, B::Error>> {
        self.ingest_observed(parser, blobs, incoming, keywords, gmail, Source::Staged)
    }

    pub fn ingest_maildir<P: MimeParser, B: BlobStore>(
        &mut self,
        parser: &P,
        blobs: &B,
        incoming: IncomingMessage<'_>,
        location: &crate::MaildirLocation,
    ) -> std::result::Result<MessageId, IngestError<P::Error, B::Error>> {
        self.ingest_observed(
            parser,
            blobs,
            incoming,
            &[],
            None,
            Source::Maildir(location),
        )
    }

    fn ingest_observed<P: MimeParser, B: BlobStore>(
        &mut self,
        parser: &P,
        blobs: &B,
        incoming: IncomingMessage<'_>,
        keywords: &[String],
        gmail: Option<&crate::GmailMetadata>,
        source: Source<'_>,
    ) -> std::result::Result<MessageId, IngestError<P::Error, B::Error>> {
        let keywords = crate::keywords::normalize(keywords)?;
        let stored = StoredMime::prepare(parser, blobs, incoming.raw)?;
        self.insert_parsed(
            IncomingMessage {
                raw: stored,
                account: incoming.account,
                mailbox: incoming.mailbox,
                origin: incoming.origin,
                epoch: incoming.epoch,
                uid: incoming.uid,
                seen: incoming.seen,
                starred: incoming.starred,
                received_at: incoming.received_at,
            },
            &keywords,
            gmail,
            source,
        )
        .map_err(IngestError::Store)
    }

    pub fn ingest_stored_with_keywords(
        &mut self,
        incoming: IncomingMessage<'_, StoredMime>,
        keywords: &[String],
    ) -> Result<MessageId> {
        self.insert_parsed(
            incoming,
            &crate::keywords::normalize(keywords)?,
            None,
            Source::Regular,
        )
    }

    /// Commit an already-prepared staged message without doing blob I/O or MIME
    /// parsing on the SQLite writer thread.
    pub fn ingest_stored_staged(
        &mut self,
        incoming: IncomingMessage<'_, StoredMime>,
        keywords: &[String],
        gmail: Option<&crate::GmailMetadata>,
    ) -> Result<MessageId> {
        self.insert_parsed(
            incoming,
            &crate::keywords::normalize(keywords)?,
            gmail,
            Source::Staged,
        )
    }

    /// Commit an already-prepared staged message against an explicit
    /// `inventory_generation` without requiring connection-local `TEMP`
    /// inventory tables on the shared writer connection.
    pub fn ingest_stored_for_generation(
        &mut self,
        incoming: IncomingMessage<'_, StoredMime>,
        keywords: &[String],
        gmail: Option<&crate::GmailMetadata>,
        generation: i64,
    ) -> Result<MessageId> {
        self.insert_parsed(
            incoming,
            &crate::keywords::normalize(keywords)?,
            gmail,
            Source::StagedGeneration(generation),
        )
    }

    /// Commit an already-prepared Maildir message without doing blob I/O or MIME
    /// parsing on the SQLite writer thread.
    pub fn ingest_stored_maildir(
        &mut self,
        incoming: IncomingMessage<'_, StoredMime>,
        location: &crate::MaildirLocation,
    ) -> Result<MessageId> {
        self.insert_parsed(incoming, &[], None, Source::Maildir(location))
    }

    fn insert_parsed(
        &mut self,
        incoming: IncomingMessage<'_, StoredMime>,
        keywords: &[String],
        gmail: Option<&crate::GmailMetadata>,
        source: Source<'_>,
    ) -> Result<MessageId> {
        let StoredMime {
            mut parsed,
            hash,
            attachments,
            list,
        } = incoming.raw;
        let text = display_text(&mut parsed);
        let snippet = text
            .split_whitespace()
            .flat_map(|word| std::iter::once(' ').chain(word.chars()))
            .skip(1)
            .take(180)
            .collect::<String>();
        let sender = parsed
            .from
            .first()
            .map(|sender| sender.name.as_deref().unwrap_or(&sender.address))
            .unwrap_or("Unknown sender");
        let address = parsed
            .from
            .first()
            .map(|sender| sender.address.as_str())
            .unwrap_or_default();
        let recipients = parsed
            .to
            .iter()
            .map(|recipient| recipient.address.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let thread_key = parsed
            .references
            .first()
            .or(parsed.in_reply_to.as_ref())
            .or(parsed.message_id.as_ref())
            .map(String::as_str)
            .unwrap_or(incoming.origin);
        let transaction = self.connection.transaction()?;
        match source {
            Source::Staged => {
                let current: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sync_scope c JOIN mailboxes m ON m.id=c.mailbox
                    JOIN sync_inventory s ON s.uid=?3 WHERE c.mailbox=?1 AND c.epoch=?2 AND c.complete=1
                    AND s.size IS NOT NULL AND c.generation=m.inventory_generation)",
                    params![incoming.mailbox, incoming.epoch, incoming.uid],
                    |row| row.get(0),
                )?;
                if !current {
                    return Err(Error::Invalid("Download inventory was superseded"));
                }
            },
            Source::StagedGeneration(generation) => {
                let current: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM mailboxes WHERE id=?1 AND epoch=?2 AND inventory_generation=?3)",
                    params![incoming.mailbox, incoming.epoch, generation],
                    |row| row.get(0),
                )?;
                if !current {
                    return Err(Error::Invalid("Download inventory was superseded"));
                }
            },
            Source::Regular | Source::Maildir(_) => {},
        }
        let existing: Option<i64> = transaction
            .query_row(
                "SELECT id FROM messages WHERE account=?1 AND origin=?2",
                params![incoming.account, incoming.origin],
                |row| row.get(0),
            )
            .optional()?;
        let id = if let Some(id) = existing {
            id
        } else {
            transaction.execute(
                "INSERT INTO messages(account,origin,blob,subject,sender,address,recipients,date,snippet,rfc_id,thread_key,references_json,in_reply_to,reply_addresses_json,header_date,received_at,attachments) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
                params![incoming.account,incoming.origin,hash,parsed.subject.as_deref().unwrap_or("(No subject)"),sender,address,recipients,parsed.date.unwrap_or(incoming.received_at),snippet,parsed.message_id,thread_key,serde_json::to_string(&parsed.references)?,parsed.in_reply_to,serde_json::to_string(&ReplyAddresses::from(&parsed))?,parsed.date,if incoming.uid.is_some() || incoming.received_at !=0 {Some(incoming.received_at)} else {None},attachments],
            )?;
            let id = transaction.last_insert_rowid();
            transaction.execute(
                "INSERT INTO bodies VALUES (?1,?2,?3)",
                params![id, text, parsed.html_body],
            )?;
            for (role, addresses) in [
                ("from", &parsed.from),
                ("to", &parsed.to),
                ("cc", &parsed.cc),
            ] {
                for address in addresses {
                    transaction.execute(
                        "INSERT OR IGNORE INTO addresses VALUES (?1,?2,?3)",
                        params![id, role, canonical_address(&address.address)],
                    )?;
                }
            }
            transaction.execute("INSERT INTO changes(message_id) VALUES (?1)", [id])?;
            crate::lists::record(&transaction, id, list.as_ref())?;
            crate::thread_graph::update(&transaction, id)?;
            id
        };
        let present: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM occurrences WHERE mailbox_id=?1 AND message_id=?2)",
            params![incoming.mailbox, id],
            |r| r.get(0),
        )?;
        transaction.execute("INSERT INTO occurrences(mailbox_id,message_id,epoch,uid,seen,flagged) VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(mailbox_id,message_id) DO UPDATE SET seen=excluded.seen,flagged=excluded.flagged", params![incoming.mailbox,id,incoming.epoch,incoming.uid,incoming.seen,incoming.starred])?;
        if let Source::Maildir(location) = source {
            transaction.execute(
                "INSERT INTO maildir_files(message,mailbox,stem,fingerprint) VALUES (?1,?2,?3,?4)",
                params![id, incoming.mailbox, location.stem, location.fingerprint],
            )?;
        }
        if let Some(gmail) = gmail {
            transaction.execute(
                "UPDATE messages SET gm_msgid=?2,gm_thrid=?3,gmail_labels=?4 WHERE id=?1",
                params![
                    id,
                    gmail.msgid.to_be_bytes(),
                    gmail.thrid.to_be_bytes(),
                    serde_json::to_string(&gmail.labels)?
                ],
            )?;
        }
        if !present || incoming.uid.is_some() {
            crate::keywords::replace_observed(&transaction, incoming.mailbox, id, keywords)?;
        }
        if !present {
            crate::rules::on_entry(&transaction, incoming.mailbox, MessageId(id as u64))?;
        }
        transaction.commit()?;
        Ok(MessageId(id as u64))
    }

    pub fn index_work(&self, limit: usize) -> Result<Vec<IndexWork>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT c.seq,m.id,m.subject,b.text,m.sender || ' ' || m.address,m.recipients,
             COALESCE((SELECT group_concat(address,' ') FROM
                 (SELECT address FROM addresses WHERE message_id=m.id AND role='cc' ORDER BY address)), ''), m.blob
             FROM changes c JOIN messages m ON m.id=c.message_id JOIN bodies b ON b.message_id=m.id
             WHERE c.seq>(SELECT cursor FROM projection WHERE name='search') ORDER BY c.seq LIMIT ?1"
        )?;
        let rows = statement.query_map([limit.min(500) as i64], |row| {
            Ok(IndexWork {
                blob: row.get(7)?,
                sequence: row.get(0)?,
                id: MessageId(row.get::<_, i64>(1)? as u64),
                document: SearchDocument {
                    subject: row.get(2)?,
                    body: row.get(3)?,
                    from: row.get(4)?,
                    to: row.get(5)?,
                    cc: row.get(6)?,
                    filenames: String::new(),
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn index_generation(&self) -> Result<i64> {
        Ok(self.connection.query_row(
            "SELECT generation FROM projection WHERE name='search'",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn acknowledge_index(&self, sequence: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE projection SET cursor=MAX(cursor, MIN(?1, COALESCE((SELECT MAX(seq) FROM changes), 0))) WHERE name='search'",
            [sequence],
        )?;
        Ok(())
    }

    /// Advance the search projection cursor only if `reset_index` has not
    /// bumped `generation` since the batch was fetched.
    pub fn acknowledge_index_for(&self, generation: i64, sequence: i64) -> Result<bool> {
        let changed = self.connection.execute(
            "UPDATE projection SET cursor=MAX(cursor, MIN(?2, COALESCE((SELECT MAX(seq) FROM changes), 0)))
             WHERE name='search' AND generation=?1",
            params![generation, sequence],
        )?;
        Ok(changed == 1)
    }

    pub fn reset_index(&self) -> Result<()> {
        self.connection.execute(
            "UPDATE projection SET cursor=0, generation=generation+1 WHERE name='search'",
            [],
        )?;
        Ok(())
    }

    /// The server's current UID set is authoritative only after SELECT succeeded.
    /// Old bytes stay archived, but invalid/expunged occurrences leave live views.
    pub fn reconcile(
        &mut self,
        mailbox: i64,
        epoch: u32,
        flags: &[(u32, bool, bool)],
    ) -> Result<Vec<u32>> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "DELETE FROM occurrences WHERE mailbox_id=?1 AND epoch<>?2",
            params![mailbox, epoch],
        )?;
        transaction.execute(
            "UPDATE mailboxes SET epoch=?2,highest_modseq=NULL,inventory_generation=inventory_generation+1 WHERE id=?1",
            params![mailbox, epoch],
        )?;
        transaction.execute_batch("CREATE TEMP TABLE IF NOT EXISTS live_uids(uid INTEGER PRIMARY KEY); DELETE FROM live_uids;")?;
        for (uid, seen, flagged) in flags {
            transaction.execute("INSERT INTO live_uids VALUES (?1)", [uid])?;
            transaction.execute("UPDATE occurrences SET seen=CASE WHEN EXISTS(SELECT 1 FROM flag_operations WHERE mailbox_id=?1 AND epoch=?2 AND uid=?3 AND kind='seen') THEN seen ELSE ?4 END, flagged=CASE WHEN EXISTS(SELECT 1 FROM flag_operations WHERE mailbox_id=?1 AND epoch=?2 AND uid=?3 AND kind='flagged') THEN flagged ELSE ?5 END WHERE mailbox_id=?1 AND epoch=?2 AND uid=?3",params![mailbox,epoch,uid,seen,flagged])?;
        }
        transaction.execute("DELETE FROM occurrences WHERE mailbox_id=?1 AND uid IS NOT NULL AND uid NOT IN (SELECT uid FROM live_uids)",[mailbox])?;
        let known = {
            let mut statement = transaction.prepare(
                "SELECT uid FROM occurrences WHERE mailbox_id=?1 AND epoch=?2 AND uid IS NOT NULL",
            )?;
            statement
                .query_map(params![mailbox, epoch], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<u32>>>()?
        };
        transaction.commit()?;
        Ok(known)
    }

    pub fn total(&self) -> Result<u64> {
        Ok(self
            .connection
            .query_row("SELECT COUNT(*) FROM messages", [], |row| {
                row.get::<_, i64>(0)
            })? as u64)
    }
}

pub(crate) fn canonical_address(address: &str) -> String {
    match address.rsplit_once('@') {
        Some((local, domain)) => format!("{local}@{}", domain.to_ascii_lowercase()),
        None => address.to_owned(),
    }
}

/// Plain text for reading, quoting and indexing HTML-only messages.
pub fn display_text(parsed: &mut ParsedMessage) -> String {
    parsed.text_body.take().unwrap_or_else(|| {
        parsed
            .html_body
            .as_deref()
            .and_then(|html| html2text::from_read(html.as_bytes(), 100).ok())
            .unwrap_or_default()
    })
}
