use {
    moonmail_core::{IndexChange, MailQuery, MailRepository, SearchDocument, SearchIndex},
    moonmail_mime::StalwartParser,
    moonmail_search::SqliteIndex,
    moonmail_store::{Archive, Error, FileBlobs, IncomingMessage, SCHEMA_VERSION},
    std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    },
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn sample_message<'a>(mailbox: i64, origin: &'a str) -> IncomingMessage<'a> {
    IncomingMessage {
        account: "me@example.org",
        mailbox,
        origin,
        epoch: 1,
        uid: None,
        seen: false,
        starred: false,
        received_at: 1_700_000_000,
        raw: b"From: Alice <alice@example.org>\r\nTo: me@example.org\r\nSubject: WAL Concurrency\r\n\r\nHello concurrent world",
    }
}

#[test]
fn archive_uses_wal_and_synchronous_normal_and_checkpoints() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("me@example.org", "INBOX")?;
    archive.ingest(
        &StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        sample_message(inbox, "m1"),
    )?;
    let inspect = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    let journal: String = inspect.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    assert_eq!(journal.to_ascii_lowercase(), "wal");
    drop(inspect);

    let passive = archive.wal_checkpoint_passive()?;
    assert_eq!(passive.busy, 0);
    let truncated = archive.wal_checkpoint_truncate()?;
    assert_eq!(truncated.busy, 0);
    Ok(())
}

#[test]
fn read_only_handles_reject_writes_and_verify_schema_without_migrating() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("me@example.org", "INBOX")?;
    let id = archive.ingest(
        &StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        sample_message(inbox, "m1"),
    )?;
    drop(archive);

    // Pure read-only handle: reads work, all writes fail.
    let mut ro = Archive::open_read_only(dir.path())?;
    assert_eq!(ro.total()?, 1);
    assert_eq!(ro.page(&MailQuery::default(), 10)?.rows.len(), 1);
    assert_eq!(ro.detail(id)?.summary.subject, "WAL Concurrency");
    assert!(ro.mailbox("me@example.org", "Other").is_err());
    assert!(ro.set_flag(id, "seen", true).is_err());
    assert!(ro.acknowledge_index(1).is_err());
    drop(ro);

    // Search-capable read-only handle: TEMP search tables work, main DB writes fail.
    let mut index = SqliteIndex::in_memory()?;
    index.apply(&[IndexChange::Upsert(
        id,
        &SearchDocument {
            subject: "WAL Concurrency".into(),
            body: "Hello concurrent world".into(),
            ..Default::default()
        },
    )])?;
    let mut searchable = Archive::open_read_only_searchable(dir.path())?;
    searchable.prepare_search(&index, &["WAL"])?;
    let search_query = MailQuery {
        search_matches: true,
        ..Default::default()
    };
    assert_eq!(searchable.page(&search_query, 10)?.rows[0].id, id);
    let predicate = moonmail_search::parse_query("subject:WAL")?;
    searchable.prepare_predicate(&index, &predicate)?;
    assert_eq!(searchable.page(&search_query, 10)?.rows[0].id, id);
    let count = searchable.count_predicate(&index, &predicate, 100)?;
    assert_eq!(count.total, 1);
    assert!(searchable.mailbox("me@example.org", "Other").is_err());
    assert!(searchable.set_flag(id, "seen", true).is_err());
    assert!(searchable.acknowledge_index(1).is_err());
    drop(searchable);

    // Schema mismatch is rejected without modifying the database.
    let raw = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    raw.pragma_update(None, "user_version", SCHEMA_VERSION - 1)?;
    drop(raw);
    assert!(matches!(
        Archive::open_read_only(dir.path()),
        Err(Error::Schema(v)) if v == SCHEMA_VERSION - 1
    ));
    assert!(matches!(
        Archive::open_read_only_searchable(dir.path()),
        Err(Error::Schema(v)) if v == SCHEMA_VERSION - 1
    ));
    let raw = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    let version: i64 = raw.pragma_query_value(None, "user_version", |row| row.get(0))?;
    assert_eq!(version, SCHEMA_VERSION - 1);
    Ok(())
}

#[test]
fn read_only_and_searchable_readers_never_block_while_writer_holds_write_lock() -> Result {
    let dir = tempfile::tempdir()?;
    let mut writer = Archive::open(dir.path())?;
    let inbox = writer.mailbox("me@example.org", "INBOX")?;
    let id = writer.ingest(
        &StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        sample_message(inbox, "initial"),
    )?;
    let mut index = SqliteIndex::open(dir.path().join("search.sqlite3"))?;
    index.apply(&[IndexChange::Upsert(
        id,
        &SearchDocument {
            subject: "WAL Concurrency".into(),
            body: "Hello concurrent world".into(),
            ..Default::default()
        },
    )])?;
    drop(index);

    // Hold an exclusive write reservation on archive.sqlite3.
    let mut locker = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    let tx = locker.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute("UPDATE mailboxes SET active=1 WHERE id=?1", [inbox])?;

    let start = Instant::now();
    let ro = Archive::open_read_only(dir.path())?;
    assert_eq!(ro.page(&MailQuery::default(), 10)?.rows.len(), 1);
    assert_eq!(ro.count(&MailQuery::default(), 100)?.total, 1);
    assert_eq!(ro.mailboxes()?.len(), 1);

    let mut searchable = Archive::open_read_only_searchable(dir.path())?;
    let search_ro = SqliteIndex::open_read_only(dir.path().join("search.sqlite3"))?;
    searchable.prepare_search(&search_ro, &["WAL"])?;
    let predicate = moonmail_search::parse_query("subject:WAL")?;
    searchable.prepare_predicate(&search_ro, &predicate)?;
    let count = searchable.count_predicate(&search_ro, &predicate, 100)?;
    assert_eq!(count.total, 1);
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "read-only queries waited on active writer: {:?}",
        start.elapsed()
    );
    drop(tx);
    drop(locker);

    // Multi-reader concurrency under active writer commits.
    let done = Arc::new(AtomicBool::new(false));
    let mut readers = Vec::new();
    for worker in 0..4 {
        let root = dir.path().to_path_buf();
        let done = done.clone();
        readers.push(std::thread::spawn(
            move || -> std::result::Result<(), String> {
                let mut ro = if worker % 2 == 0 {
                    Archive::open_read_only(&root).map_err(|e| e.to_string())?
                } else {
                    Archive::open_read_only_searchable(&root).map_err(|e| e.to_string())?
                };
                let search = SqliteIndex::open_read_only(root.join("search.sqlite3"))
                    .map_err(|e| e.to_string())?;
                let predicate =
                    moonmail_search::parse_query("subject:WAL").map_err(|e| e.to_string())?;
                while !done.load(Ordering::Acquire) {
                    let page = ro
                        .page(&MailQuery::default(), 20)
                        .map_err(|e| e.to_string())?;
                    if page.rows.is_empty() {
                        return Err("expected at least one message".into());
                    }
                    if worker % 2 == 1 {
                        ro.prepare_predicate(&search, &predicate)
                            .map_err(|e| e.to_string())?;
                        let _ = ro
                            .page(
                                &MailQuery {
                                    search_matches: true,
                                    ..Default::default()
                                },
                                20,
                            )
                            .map_err(|e| e.to_string())?;
                    }
                }
                Ok(())
            },
        ));
    }

    let parser = StalwartParser::default();
    let blobs = FileBlobs::new(dir.path());
    for n in 0..40 {
        writer.ingest(&parser, &blobs, sample_message(inbox, &format!("msg-{n}")))?;
    }
    done.store(true, Ordering::Release);
    for handle in readers {
        handle
            .join()
            .map_err(|_| "reader thread panicked")?
            .map_err(|e| format!("reader failed: {e}"))?;
    }
    Ok(())
}
