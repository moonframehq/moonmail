use {
    crate::{Error, Result},
    moonmail_core::{IndexChange, MessageId, SearchIndex, SearchQuery, TextField, TextTerm},
    rusqlite::{Connection, OpenFlags, TransactionBehavior, params},
    std::{path::Path, time::Duration},
};

/// Current `search.sqlite3` schema version (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = 2;

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

fn enable_wal(connection: &Connection) -> rusqlite::Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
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

/// Owns one blocking connection; move the adapter to a dedicated worker.
///
/// Disk databases use WAL and synchronous=NORMAL. `apply` commits both the stored
/// searchable text and FTS changes in one transaction. This does not atomically
/// commit a separate authoritative metadata database or its synchronization cursor.
pub struct SqliteIndex {
    connection: Connection,
}

impl SqliteIndex {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let connection = Connection::open(path)?;
        Self::initialize(connection)
    }

    /// Open an existing `search.sqlite3` strictly read-only (`SQLITE_OPEN_READ_ONLY`,
    /// `PRAGMA query_only = ON`, and `Deferred` transactions). Verifies
    /// `user_version == 2` without starting a write transaction or running
    /// migrations.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut connection = Connection::open_with_flags(path, flags)?;
        connection.set_transaction_behavior(TransactionBehavior::Deferred);
        connection.busy_timeout(Duration::from_secs(5))?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != SCHEMA_VERSION {
            return Err(Error::SchemaVersion(version));
        }
        connection.pragma_update(None, "query_only", "ON")?;
        Ok(Self { connection })
    }

    /// Bounded smart-mailbox lookup. None means this incoming original has
    /// not reached the projection yet, including during a rebuild.
    pub fn document_terms(&self, id: MessageId, terms: &[TextTerm]) -> Result<Option<Vec<usize>>> {
        let db = self.connection.unchecked_transaction()?;
        let id = sqlite_id(id)?;
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM search_documents WHERE id=?1)",
            [id],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(None);
        }
        let mut q = db.prepare(
            "SELECT EXISTS(SELECT 1 FROM documents_fts WHERE rowid=?1 AND documents_fts MATCH ?2)",
        )?;
        let mut hits = Vec::new();
        for (index, term) in terms.iter().enumerate() {
            if !term.value.trim().is_empty()
                && q.query_row(params![id, term_expression(term)], |r| r.get::<_, bool>(0))?
            {
                hits.push(index);
            }
        }
        Ok(Some(hits))
    }

    /// An ephemeral index. Keep temporary SQLite structures in RAM as well.
    pub fn in_memory() -> Result<Self> {
        let connection = Connection::open_in_memory()?;
        connection.pragma_update(None, "temp_store", "MEMORY")?;
        Self::initialize(connection)
    }

    /// Run a non-blocking `PRAGMA wal_checkpoint(PASSIVE)` on this connection.
    pub fn wal_checkpoint_passive(&self) -> Result<()> {
        let _: (i64, i64, i64) =
            self.connection
                .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?;
        Ok(())
    }

    /// Run `PRAGMA wal_checkpoint(TRUNCATE)` on this connection (clean shutdown).
    pub fn wal_checkpoint_truncate(&self) -> Result<()> {
        let _: (i64, i64, i64) =
            self.connection
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?;
        Ok(())
    }

    /// Run `PRAGMA wal_checkpoint(TRUNCATE)` without blocking on `busy_timeout`,
    /// falling back to `PASSIVE` if a read-only handle is still exiting.
    pub fn wal_checkpoint_truncate_nowait(&self) -> Result<()> {
        let _ = self.connection.busy_timeout(Duration::ZERO);
        let result: rusqlite::Result<(i64, i64, i64)> =
            self.connection
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                });
        let _ = self.connection.busy_timeout(Duration::from_secs(5));
        match result {
            Ok((0, _, _)) => Ok(()),
            Ok(_) | Err(_) => self.wal_checkpoint_passive(),
        }
    }

    fn initialize(mut connection: Connection) -> Result<Self> {
        connection.busy_timeout(Duration::from_secs(5))?;
        enable_wal(&connection)?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match version {
            0 => transaction.execute_batch(include_str!("schema.sql"))?,
            1 => {
                transaction.execute_batch(
                    "DROP TRIGGER documents_insert; DROP TRIGGER documents_update;
                    DROP TRIGGER documents_delete; DROP TABLE documents_fts;
                    ALTER TABLE search_documents RENAME TO old_documents;",
                )?;
                transaction.execute_batch(include_str!("schema.sql"))?;
                transaction.execute_batch(
                    "INSERT INTO search_documents SELECT *, '' FROM old_documents;
                    DROP TABLE old_documents;",
                )?;
            },
            2 => {},
            version => return Err(Error::SchemaVersion(version)),
        }
        transaction.commit()?;
        Ok(Self { connection })
    }
}

impl SearchIndex for SqliteIndex {
    type Error = Error;

    fn visit_terms(
        &self,
        terms: &[TextTerm],
        mut visitor: impl FnMut(usize, MessageId) -> bool,
    ) -> Result<()> {
        let transaction = self.connection.unchecked_transaction()?;
        {
            let mut query = transaction.prepare(
                "SELECT rowid FROM documents_fts WHERE documents_fts MATCH ?1 ORDER BY rowid",
            )?;
            'terms: for (slot, term) in terms.iter().enumerate() {
                if term.value.trim().is_empty() {
                    continue;
                }
                let expression = term_expression(term);
                let mut rows = query.query([expression])?;
                while let Some(row) = rows.next()? {
                    let id: i64 = row.get(0)?;
                    let id = u64::try_from(id)
                        .map(MessageId)
                        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, id))?;
                    if !visitor(slot, id) {
                        break 'terms;
                    }
                }
            }
        }
        transaction.commit()?;
        Ok(())
    }

    fn apply(&mut self, changes: &[IndexChange<'_>]) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let transaction = self.connection.transaction()?;
        {
            let mut upsert = transaction.prepare_cached(
                "INSERT INTO search_documents(id, subject, body, from_addr, to_addr, cc_addr, filenames)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET subject=excluded.subject, body=excluded.body,
                 from_addr=excluded.from_addr, to_addr=excluded.to_addr, cc_addr=excluded.cc_addr, filenames=excluded.filenames",
            )?;
            let mut delete =
                transaction.prepare_cached("DELETE FROM search_documents WHERE id=?1")?;
            for change in changes {
                match change {
                    IndexChange::Upsert(id, document) => {
                        upsert.execute(params![
                            sqlite_id(*id)?,
                            document.subject,
                            document.body,
                            document.from,
                            document.to,
                            document.cc,
                            document.filenames,
                        ])?;
                    },
                    IndexChange::Delete(id) => {
                        delete.execute([sqlite_id(*id)?])?;
                    },
                }
            }
        }
        transaction.commit()?;
        Ok(())
    }

    fn search(&self, query: SearchQuery<'_>) -> Result<Vec<MessageId>> {
        let expression = expression(query.phrases);
        if expression.is_empty() {
            return Ok(Vec::new());
        }
        let limit = i64::try_from(query.limit.get()).map_err(|_| Error::LimitOutOfRange)?;
        let mut statement = self.connection.prepare_cached(
            "SELECT rowid FROM documents_fts WHERE documents_fts MATCH ?1
             ORDER BY bm25(documents_fts, 10.0, 1.0, 4.0, 1.0, 1.0), rowid ASC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![expression, limit], |row| {
            let id: i64 = row.get(0)?;
            u64::try_from(id)
                .map(MessageId)
                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, id))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn visit_matches(
        &self,
        phrases: &[&str],
        mut visitor: impl FnMut(MessageId) -> bool,
    ) -> Result<()> {
        let expression = expression(phrases);
        if expression.is_empty() {
            return Ok(());
        }
        // One statement holds a consistent SQLite read snapshot for the walk.
        let mut statement = self.connection.prepare_cached(
            "SELECT rowid FROM documents_fts WHERE documents_fts MATCH ?1 ORDER BY rowid",
        )?;
        let mut rows = statement.query([expression])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let id = u64::try_from(id)
                .map(MessageId)
                .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, id))?;
            if !visitor(id) {
                break;
            }
        }
        Ok(())
    }
}

fn term_expression(term: &TextTerm) -> String {
    let phrase = expression(&[&term.value]);
    let field = match term.field {
        TextField::Any => None,
        TextField::Subject => Some("subject"),
        TextField::Body => Some("body"),
        TextField::From => Some("from_addr"),
        TextField::To => Some("to_addr"),
        TextField::Cc => Some("cc_addr"),
        TextField::Filename => Some("filenames"),
    };
    field.map_or_else(|| phrase.clone(), |field| format!("{field} : {phrase}"))
}

fn expression(phrases: &[&str]) -> String {
    phrases
        .iter()
        .map(|phrase| phrase.trim())
        .filter(|phrase| !phrase.is_empty())
        .map(|phrase| format!("\"{}\"", phrase.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn sqlite_id(id: MessageId) -> Result<i64> {
    i64::try_from(id.0).map_err(|_| Error::MessageIdOutOfRange(id))
}
