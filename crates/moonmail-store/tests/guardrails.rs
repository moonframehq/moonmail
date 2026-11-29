//! Permanent performance and contention guardrails for Moonmail's single-writer
//! + multi-reader SQLite WAL architecture.

use {
    moonmail_core::{
        BlobStore, MailQuery, MailRepository, RelatedQuery, Relationship, SearchIndex, SortField,
    },
    moonmail_mime::StalwartParser,
    moonmail_search::SqliteIndex,
    moonmail_store::{Archive, ArchiveWriter, IncomingMessage, StoredMime},
    std::{
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        time::{Duration, Instant},
    },
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

struct MemBlobs;

impl BlobStore for MemBlobs {
    type Error = moonmail_store::BlobError;

    fn put(&self, bytes: &[u8]) -> std::result::Result<String, Self::Error> {
        Ok(moonmail_store::content_digest(bytes))
    }

    fn get(&self, _: &str) -> std::result::Result<Vec<u8>, Self::Error> {
        Err(moonmail_store::BlobError::ExternalMissing)
    }
}

fn prepare_message(parser: &StalwartParser, seq: u64) -> Result<StoredMime> {
    let sender = format!("alice-{}@example.org", seq % 12);
    let raw = format!(
        "From: Alice <{sender}>\r\nTo: me@example.org\r\nSubject: Guardrail thread {seq}\r\nMessage-ID: <g-{seq}@example.org>\r\n\r\nSynthetic quarterly report payload number {seq} with searchable terms."
    );
    Ok(StoredMime::prepare(parser, &MemBlobs, raw.as_bytes())?)
}

fn p99(samples: &mut [Duration]) -> Duration {
    samples.sort_unstable();
    let idx = (samples.len() * 99 / 100).min(samples.len() - 1);
    samples[idx]
}

/// Reader-under-write-load guardrail:
/// Under sustained synthetic sync ingest (`write_low`) + concurrent FTS5 indexing,
/// interactive navigation reads (`page`, `mailboxes`, `detail`, `related_page`)
/// and interactive `write_high` mutations stay `< 50 ms` p99 with zero `SQLITE_BUSY`.
#[test]
fn interactive_reads_and_high_writes_stay_under_50ms_p99_under_sync_and_fts_load() -> Result {
    let dir = tempfile::tempdir()?;
    let writer = ArchiveWriter::start(dir.path())?;
    let handle = writer.handle();
    let search_path = dir.path().join("search.sqlite3");
    let mut index = SqliteIndex::open(&search_path)?;

    let inbox = handle.write_high(|archive| archive.mailbox("me@example.org", "INBOX"))?;
    let archive_box = handle.write_high(|archive| archive.mailbox("me@example.org", "Archive"))?;

    let parser = StalwartParser::default();
    let mut seeded_ids = Vec::new();
    for seq in 0..120u64 {
        let stored = prepare_message(&parser, seq)?;
        let mailbox = if seq % 3 == 0 { archive_box } else { inbox };
        let origin = format!("seed-{seq}");
        let id = handle.write_low(move |archive| {
            archive.ingest_stored_with_keywords(
                IncomingMessage {
                    account: "me@example.org",
                    mailbox,
                    origin: &origin,
                    epoch: 1,
                    uid: None,
                    seen: seq % 2 == 0,
                    starred: false,
                    received_at: 1_700_000_000 + seq as i64,
                    raw: stored,
                },
                &[],
            )
        })?;
        seeded_ids.push(id);
    }

    // Pre-prepare 400 sync messages off-writer so the sync thread continuously
    // exercises bounded `write_low` commits during the interactive benchmark.
    let mut sync_payloads = Vec::with_capacity(400);
    for seq in 1000..1400u64 {
        sync_payloads.push((seq, prepare_message(&parser, seq)?));
    }

    let stop = Arc::new(AtomicBool::new(false));
    let sync_ingested = Arc::new(AtomicU64::new(0));
    let fts_indexed = Arc::new(AtomicU64::new(0));

    // Background thread 1: sustained synthetic sync ingest on `write_low`.
    let sync_handle = handle.clone();
    let sync_stop = Arc::clone(&stop);
    let sync_count = Arc::clone(&sync_ingested);
    let sync_thread = std::thread::spawn(move || -> std::result::Result<(), String> {
        let mut iter = sync_payloads.into_iter().peekable();
        while !sync_stop.load(Ordering::Relaxed) && iter.peek().is_some() {
            let chunk: Vec<_> = iter.by_ref().take(5).collect();
            let count = chunk.len() as u64;
            sync_handle
                .write_low_labeled("guardrail_sync_batch", move |archive| {
                    for (seq, stored) in chunk {
                        let origin = format!("sync-{seq}");
                        archive.ingest_stored_with_keywords(
                            IncomingMessage {
                                account: "me@example.org",
                                mailbox: inbox,
                                origin: &origin,
                                epoch: 1,
                                uid: None,
                                seen: false,
                                starred: false,
                                received_at: 1_700_000_000 + seq as i64,
                                raw: stored,
                            },
                            &[],
                        )?;
                    }
                    Ok(())
                })
                .map_err(|error| error.to_string())?;
            sync_count.fetch_add(count, Ordering::Relaxed);
        }
        Ok(())
    });

    // Background thread 2: sustained FTS5 indexing on `search.sqlite3` + cursor ack on `write_low`.
    let fts_root = dir.path().to_owned();
    let fts_handle = handle.clone();
    let fts_stop = Arc::clone(&stop);
    let fts_count = Arc::clone(&fts_indexed);
    let fts_thread = std::thread::spawn(move || -> std::result::Result<(), String> {
        let reader = Archive::open_read_only(&fts_root).map_err(|error| error.to_string())?;
        while !fts_stop.load(Ordering::Relaxed) {
            let work = reader.index_work(32).map_err(|error| error.to_string())?;
            if work.is_empty() {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            let Some(last) = work.last() else {
                continue;
            };
            let through = last.sequence;
            let batch_len = work.len() as u64;
            let changes: Vec<_> = work
                .iter()
                .map(|item| moonmail_core::IndexChange::Upsert(item.id, &item.document))
                .collect();
            index.apply(&changes).map_err(|error| error.to_string())?;
            fts_handle
                .write_low_labeled("guardrail_ack_index", move |archive| {
                    archive.acknowledge_index(through)
                })
                .map_err(|error| error.to_string())?;
            fts_count.fetch_add(batch_len, Ordering::Relaxed);
        }
        Ok(())
    });

    // Wait briefly so both background writers are actively running.
    std::thread::sleep(Duration::from_millis(10));

    // Interactive reader thread: 120 mixed navigation queries on read-only handle.
    let reader_root = dir.path().to_owned();
    let reader_ids = seeded_ids.clone();
    let reader_thread =
        std::thread::spawn(move || -> std::result::Result<Vec<Duration>, String> {
            let reader =
                Archive::open_read_only(&reader_root).map_err(|error| error.to_string())?;
            let mut latencies = Vec::with_capacity(120);
            for i in 0..120usize {
                let id = reader_ids[i % reader_ids.len()];
                let start = Instant::now();
                match i % 4 {
                    0 => {
                        let query = MailQuery {
                            mailbox: Some(inbox),
                            ..MailQuery::default()
                        };
                        let page = reader.page(&query, 75).map_err(|error| error.to_string())?;
                        assert!(!page.rows.is_empty());
                    },
                    1 => {
                        let boxes = reader.mailboxes().map_err(|error| error.to_string())?;
                        assert!(boxes.len() >= 2);
                    },
                    2 => {
                        let detail = reader.detail(id).map_err(|error| error.to_string())?;
                        assert_eq!(detail.summary.id, id);
                    },
                    _ => {
                        let query = RelatedQuery {
                            anchor: id,
                            relationship: Relationship::Correspondence,
                            sort: SortField::Date,
                            ascending: false,
                            before: None,
                        };
                        let _ = reader
                            .related_page(&query, 50)
                            .map_err(|error| error.to_string())?;
                    },
                }
                latencies.push(start.elapsed());
            }
            Ok(latencies)
        });

    // Interactive high-priority writer: 100 user mutations interleaved with background load.
    let mut high_latencies = Vec::with_capacity(100);
    for i in 0..100usize {
        let id = seeded_ids[i % seeded_ids.len()];
        let starred = i % 2 == 0;
        let start = Instant::now();
        handle.write_high_labeled("guardrail_user_star", move |archive| {
            archive.set_flag(id, "flagged", starred)
        })?;
        high_latencies.push(start.elapsed());
        std::thread::sleep(Duration::from_millis(1));
    }

    let mut read_latencies = reader_thread
        .join()
        .map_err(|_| "reader thread panicked")?
        .map_err(|error| format!("interactive reader failed: {error}"))?;

    stop.store(true, Ordering::Relaxed);
    sync_thread
        .join()
        .map_err(|_| "sync thread panicked")?
        .map_err(|error| format!("sync thread failed: {error}"))?;
    fts_thread
        .join()
        .map_err(|_| "fts thread panicked")?
        .map_err(|error| format!("fts thread failed: {error}"))?;

    let read_p99 = p99(&mut read_latencies);
    let high_p99 = p99(&mut high_latencies);

    assert!(
        sync_ingested.load(Ordering::Relaxed) > 0,
        "sync worker should have ingested batches during the test"
    );
    assert!(
        fts_indexed.load(Ordering::Relaxed) > 0,
        "FTS5 worker should have indexed batches during the test"
    );
    assert!(
        read_p99 < Duration::from_millis(50),
        "interactive reader p99 was {read_p99:?} (budget < 50 ms)"
    );
    assert!(
        high_p99 < Duration::from_millis(50),
        "interactive write_high p99 was {high_p99:?} (budget < 50 ms)"
    );

    writer.shutdown();
    Ok(())
}

/// WAL growth guardrail:
/// Under sustained ingest + concurrent short-lived readers, `archive.sqlite3-wal`
/// stays strictly bounded (< 8 MiB) during load and truncates to 0 bytes on clean shutdown.
#[test]
fn wal_file_stays_bounded_under_sustained_ingest_and_concurrent_readers() -> Result {
    const MAX_WAL_BYTES: u64 = 8 * 1024 * 1024;

    let dir = tempfile::tempdir()?;
    let writer = ArchiveWriter::start(dir.path())?;
    let handle = writer.handle();
    let inbox = handle.write_high(|archive| archive.mailbox("me@example.org", "INBOX"))?;

    let parser = StalwartParser::default();
    let payloads: Vec<_> = (0..600u64)
        .map(|seq| Ok((seq, prepare_message(&parser, seq)?)))
        .collect::<Result<Vec<_>>>()?;

    let stop = Arc::new(AtomicBool::new(false));
    let mut readers = Vec::new();
    for _ in 0..2 {
        let reader_root = dir.path().to_owned();
        let reader_stop = Arc::clone(&stop);
        readers.push(std::thread::spawn(
            move || -> std::result::Result<u64, String> {
                let reader =
                    Archive::open_read_only(&reader_root).map_err(|error| error.to_string())?;
                let mut reads = 0u64;
                while !reader_stop.load(Ordering::Relaxed) {
                    let query = MailQuery {
                        mailbox: Some(inbox),
                        ..MailQuery::default()
                    };
                    let _ = reader.page(&query, 50).map_err(|error| error.to_string())?;
                    let _ = reader.mailboxes().map_err(|error| error.to_string())?;
                    reads += 1;
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(reads)
            },
        ));
    }

    let wal_path = dir.path().join("archive.sqlite3-wal");
    let mut max_wal_bytes = 0u64;

    for (i, (seq, stored)) in payloads.into_iter().enumerate() {
        let origin = format!("wal-{seq}");
        handle.write_low_labeled("wal_ingest", move |archive| {
            archive.ingest_stored_with_keywords(
                IncomingMessage {
                    account: "me@example.org",
                    mailbox: inbox,
                    origin: &origin,
                    epoch: 1,
                    uid: None,
                    seen: false,
                    starred: false,
                    received_at: 1_700_000_000 + seq as i64,
                    raw: stored,
                },
                &[],
            )
        })?;
        if i % 64 == 63
            && let Ok(meta) = std::fs::metadata(&wal_path)
        {
            max_wal_bytes = max_wal_bytes.max(meta.len());
        }
    }

    // Trigger an explicit passive checkpoint while short-lived readers are active.
    let _ = handle.wal_checkpoint_passive()?;
    if let Ok(meta) = std::fs::metadata(&wal_path) {
        max_wal_bytes = max_wal_bytes.max(meta.len());
    }

    assert!(
        max_wal_bytes < MAX_WAL_BYTES,
        "archive.sqlite3-wal grew to {max_wal_bytes} bytes (limit {MAX_WAL_BYTES} bytes)"
    );

    stop.store(true, Ordering::Relaxed);
    for reader in readers {
        let reads = reader
            .join()
            .map_err(|_| "reader thread panicked")?
            .map_err(|error| format!("concurrent reader failed: {error}"))?;
        assert!(reads > 0, "concurrent reader should have completed reads");
    }

    // Clean shutdown runs `wal_checkpoint(TRUNCATE)` once readers are closed.
    writer.shutdown();
    let final_wal = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    assert_eq!(
        final_wal, 0,
        "archive.sqlite3-wal should truncate to 0 bytes on clean shutdown"
    );
    Ok(())
}
