use {
    moonmail_core::MailRepository,
    moonmail_mime::StalwartParser,
    moonmail_store::{Archive, ArchiveWriter, FileBlobs, IncomingMessage, StoredMime},
    std::{
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        time::{Duration, Instant},
    },
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

#[test]
fn four_low_writers_never_starve_high_priority_writes_or_produce_sqlite_busy() -> Result {
    let dir = tempfile::tempdir()?;
    let writer = ArchiveWriter::start(dir.path())?;
    let handle = writer.handle();
    let inbox = handle.write_high(|archive| archive.mailbox("me@example.org", "INBOX"))?;

    // Seed one interactive target message.
    let parser = StalwartParser::default();
    let blobs = FileBlobs::new(dir.path());
    let stored = StoredMime::prepare(
        &parser,
        &blobs,
        b"From: Alice <alice@example.org>\r\nTo: me@example.org\r\nSubject: Interactive\r\n\r\nTarget",
    )?;
    let target = handle.write_high(move |archive| {
        archive.ingest_stored_with_keywords(
            IncomingMessage {
                account: "me@example.org",
                mailbox: inbox,
                origin: "interactive-target",
                epoch: 1,
                uid: None,
                seen: false,
                starred: false,
                received_at: 1_700_000_000,
                raw: stored,
            },
            &[],
        )
    })?;

    // Pre-prepare payloads off-writer so the 4 low threads truly saturate the
    // ArchiveWriter low queue with back-to-back SQLite commits rather than
    // spending their time in macOS APFS fsync barriers for blob creation.
    let mut prepared_batches: Vec<Vec<(String, StoredMime)>> = (0..4)
        .map(|worker_id| {
            (0..200u64)
                .map(|seq| {
                    let raw = format!(
                        "From: Sync <sync-{worker_id}@example.org>\r\nTo: me@example.org\r\nSubject: Batch {worker_id}-{seq}\r\n\r\nSynthetic payload"
                    );
                    // Reuse a single pre-stored blob content via an in-memory BlobStore
                    // so StoredMime::prepare runs full MIME parsing without 4x APFS fsyncs.
                    struct MemBlobs;
                    impl moonmail_core::BlobStore for MemBlobs {
                        type Error = moonmail_store::BlobError;
                        fn put(&self, bytes: &[u8]) -> std::result::Result<String, Self::Error> {
                            Ok(moonmail_store::content_digest(bytes))
                        }
                        fn get(&self, _: &str) -> std::result::Result<Vec<u8>, Self::Error> {
                            Err(moonmail_store::BlobError::ExternalMissing)
                        }
                    }
                    let stored = StoredMime::prepare(&parser, &MemBlobs, raw.as_bytes())?;
                    Ok((format!("low-{worker_id}-{seq}"), stored))
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?;

    let stop = Arc::new(AtomicBool::new(false));
    let low_commits = Arc::new(AtomicU64::new(0));
    let mut low_workers = Vec::new();
    for (worker_id, items) in prepared_batches.drain(..).enumerate() {
        let handle = handle.clone();
        let stop = stop.clone();
        let low_commits = low_commits.clone();
        low_workers.push(std::thread::spawn(
            move || -> std::result::Result<(), String> {
                for (seq, (origin, stored)) in items.into_iter().enumerate() {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    handle
                        .write_low(move |archive| {
                            archive.ingest_stored_with_keywords(
                                IncomingMessage {
                                    account: "me@example.org",
                                    mailbox: inbox,
                                    origin: &origin,
                                    epoch: 1,
                                    uid: None,
                                    seen: false,
                                    starred: false,
                                    received_at: 1_700_000_000 + (worker_id * 1000 + seq) as i64,
                                    raw: stored,
                                },
                                &[],
                            )
                        })
                        .map_err(|e| e.to_string())?;
                    low_commits.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            },
        ));
    }

    // Let low writers saturate the queue briefly.
    while low_commits.load(Ordering::Relaxed) < 8 {
        std::thread::sleep(Duration::from_millis(2));
    }

    let reader = Archive::open_read_only(dir.path())?;
    let mut latencies = Vec::with_capacity(100);
    for i in 0..100usize {
        let flagged = i % 2 == 0;
        let start = Instant::now();
        handle.write_high(move |archive| archive.set_flag(target, "flagged", flagged))?;
        let elapsed = start.elapsed();
        latencies.push(elapsed);
        // Read-your-own-writes immediately visible on a read-only handle.
        assert_eq!(reader.detail(target)?.summary.starred, flagged);
        std::thread::sleep(Duration::from_millis(2));
    }

    stop.store(true, Ordering::Release);
    for worker in low_workers {
        worker
            .join()
            .map_err(|_| "low writer thread panicked")?
            .map_err(|e| format!("low writer failed: {e}"))?;
    }

    latencies.sort_unstable();
    let p99_index = ((latencies.len() as f64) * 0.99).floor() as usize - 1;
    let p99 = latencies[p99_index.min(latencies.len() - 1)];
    assert!(
        p99 < Duration::from_millis(25),
        "write_high p99 latency {p99:?} exceeded 25 ms under 4 saturating low writers (all: {latencies:?})"
    );
    assert!(low_commits.load(Ordering::Relaxed) >= 8);
    writer.shutdown();
    Ok(())
}

#[test]
fn strict_priority_generation_subscribers_and_clean_shutdown_truncate() -> Result {
    let dir = tempfile::tempdir()?;
    let writer = ArchiveWriter::start(dir.path())?;
    let handle = writer.handle();

    let seen_generations = Arc::new(Mutex::new(Vec::new()));
    let cb_generations = seen_generations.clone();
    let sub_id = handle.subscribe(move |generation| {
        if let Ok(mut list) = cb_generations.lock() {
            list.push(generation);
        }
    });

    assert_eq!(handle.generation(), 0);
    let _inbox = handle.write_high(|archive| archive.mailbox("me@example.org", "INBOX"))?;
    assert_eq!(handle.generation(), 1);

    // Failed write must not advance generation or notify subscribers.
    let err = handle.write_high(|_| Err::<(), _>(moonmail_store::Error::NotFound));
    assert!(err.is_err());
    assert_eq!(handle.generation(), 1);

    // Block the writer inside one low task while queuing more low tasks and a high task;
    // verify the high task runs ahead of the queued low tasks.
    let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();

    let blocker_handle = handle.clone();
    let blocker = std::thread::spawn(move || {
        blocker_handle.write_low(move |_| {
            let _ = entered_tx.send(());
            let _ = gate_rx.recv();
            Ok(())
        })
    });
    entered_rx.recv()?;

    let low_order = order.clone();
    let low_handle = handle.clone();
    let low_thread = std::thread::spawn(move || {
        low_handle.write_low(move |_| {
            if let Ok(mut list) = low_order.lock() {
                list.push("low-queued");
            }
            Ok(())
        })
    });
    // Give the low task time to enter the low queue before queuing the high task.
    std::thread::sleep(Duration::from_millis(10));

    let high_order = order.clone();
    let high_handle = handle.clone();
    let high_thread = std::thread::spawn(move || {
        high_handle.write_high(move |_| {
            if let Ok(mut list) = high_order.lock() {
                list.push("high-preempt");
            }
            Ok(())
        })
    });
    std::thread::sleep(Duration::from_millis(10));

    // Release the blocker.
    gate_tx.send(())?;
    blocker.join().map_err(|_| "blocker panicked")??;
    high_thread.join().map_err(|_| "high panicked")??;
    low_thread.join().map_err(|_| "low panicked")??;

    let recorded = order.lock().map_err(|_| "lock poisoned")?.clone();
    assert_eq!(
        recorded,
        vec!["high-preempt", "low-queued"],
        "high-priority write must drain ahead of queued low-priority writes"
    );

    handle.unsubscribe(sub_id);
    let _other = handle.write_high(|archive| archive.mailbox("me@example.org", "Archive"))?;
    let notified = seen_generations
        .lock()
        .map_err(|_| "lock poisoned")?
        .clone();
    assert_eq!(notified, vec![1, 2, 3, 4]);
    assert_eq!(handle.generation(), 5);

    // Clean shutdown runs TRUNCATE checkpoint so WAL is empty.
    writer.shutdown();
    let wal_path = dir.path().join("archive.sqlite3-wal");
    let wal_len = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    assert_eq!(wal_len, 0, "clean shutdown must truncate WAL");

    // Submissions after shutdown fail cleanly.
    assert!(handle.write_high(|archive| archive.total()).is_err());
    Ok(())
}

#[test]
fn external_archive_open_interoperates_with_archive_writer_under_wal() -> Result {
    let dir = tempfile::tempdir()?;
    let writer = ArchiveWriter::start(dir.path())?;
    let handle = writer.handle();
    let inbox = handle.write_high(|archive| archive.mailbox("me@example.org", "INBOX"))?;

    // Separate RW handle modeling CLI/MCP process interoperability.
    let external = Archive::open(dir.path())?;
    let folder = external.mailbox("me@example.org", "External")?;
    assert_ne!(inbox, folder);

    let mailboxes = Archive::open_read_only(dir.path())?.mailboxes()?;
    assert_eq!(mailboxes.len(), 2);
    writer.shutdown();
    Ok(())
}

#[test]
fn shutdown_fast_drops_queued_low_work_and_never_blocks_on_active_readers() -> Result {
    let dir = tempfile::tempdir()?;
    let mut writer = ArchiveWriter::start(dir.path())?;
    let handle = writer.handle();
    let _inbox = handle.write_high(|archive| archive.mailbox("me@example.org", "INBOX"))?;

    // Hold an open read-only connection to ensure `wal_checkpoint_truncate_nowait`
    // does not block for `busy_timeout` during interactive app quit.
    let reader = Archive::open_read_only(dir.path())?;
    let _ = reader.mailboxes()?;

    // Queue a burst of background `write_low` tasks on separate threads while
    // one low task briefly holds the writer.
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let h_block = handle.clone();
    let blocker = std::thread::spawn(move || {
        let _ = h_block.write_low(move |_| {
            let _ = entered_tx.send(());
            let _ = gate_rx.recv_timeout(Duration::from_secs(2));
            Ok(())
        });
    });
    entered_rx.recv_timeout(Duration::from_secs(2))?;

    let mut queued_low = Vec::new();
    for _ in 0..8 {
        let h = handle.clone();
        queued_low.push(std::thread::spawn(move || {
            let _ = h.write_low(|_| {
                std::thread::sleep(Duration::from_millis(200));
                Ok(())
            });
        }));
    }
    std::thread::sleep(Duration::from_millis(10));
    let _ = gate_tx.send(());

    let start = Instant::now();
    writer.shutdown_fast(Duration::from_millis(50));
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(100),
        "shutdown_fast took {elapsed:?}; Cmd-Q must never wait on queued low writes or busy_timeout"
    );

    let _ = blocker.join();
    for t in queued_low {
        let _ = t.join();
    }
    drop(reader);
    Ok(())
}
