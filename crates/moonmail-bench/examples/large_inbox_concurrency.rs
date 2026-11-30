// Panics belong to the benchmark harness, not library error handling.
#![allow(clippy::expect_used)]

//! Synthetic large-inbox (default 20,000 messages) SQLite WAL concurrency
//! benchmark measuring interactive navigation reads, interactive FTS5 search,
//! and interactive high-priority writes under concurrent background sync ingest
//! and FTS5 indexing.
//!
//! Run in release mode:
//! `cargo run --release --locked -p moonmail-bench --example large_inbox_concurrency`
//!
//! Optionally pass `--messages 20000` or `--seed-app-archive /tmp/dir` to also
//! materialize a synthetic archive with real `FileBlobs` for `provider_perf_tests`.

use {
    moonmail_core::{
        BlobStore, IndexChange, MailQuery, MailRepository, RelatedQuery, Relationship, SearchIndex,
        SortField,
    },
    moonmail_mime::StalwartParser,
    moonmail_search::SqliteIndex,
    moonmail_store::{Archive, ArchiveWriter, FileBlobs, IncomingMessage, StoredMime},
    std::{
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        time::{Duration, Instant},
    },
};

struct MemBlobs;

impl BlobStore for MemBlobs {
    type Error = moonmail_store::BlobError;

    fn put(&self, bytes: &[u8]) -> Result<String, Self::Error> {
        Ok(moonmail_store::content_digest(bytes))
    }

    fn get(&self, _: &str) -> Result<Vec<u8>, Self::Error> {
        Err(moonmail_store::BlobError::ExternalMissing)
    }
}

fn synthetic_raw(seq: u64) -> String {
    let sender = seq % 80;
    let thread = seq / 4;
    let topic = match seq % 5 {
        0 => "quarterly checkpoint roadmap",
        1 => "invoice reconciliation summary",
        2 => "architecture review notes",
        3 => "release readiness status",
        _ => "incident follow-up report",
    };
    let reply = if seq.is_multiple_of(4) {
        String::new()
    } else {
        format!("In-Reply-To: <t-{thread}-0@bench.test>\r\n")
    };
    format!(
        "From: Person {sender} <person{sender}@bench.test>\r\n\
         To: you@bench.test\r\n\
         Subject: Re: {topic} #{thread}\r\n\
         Message-ID: <t-{thread}-{}@bench.test>\r\n\
         {reply}\
         Content-Type: text/plain; charset=utf-8\r\n\r\n\
         Synthetic benchmark message {seq} covering {topic}. \
         Contains searchable token benchmarker{} and steady prose for realistic indexing.",
        seq % 4,
        seq % 200
    )
}

fn percentile(sorted: &[Duration], pct: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let idx = ((sorted.len() as f64) * pct).ceil() as usize;
    sorted[idx.saturating_sub(1).min(sorted.len() - 1)]
}

fn format_stats(label: &str, samples: &mut [Duration], busy: u64) {
    samples.sort_unstable();
    let p50 = percentile(samples, 0.50).as_secs_f64() * 1000.0;
    let p95 = percentile(samples, 0.95).as_secs_f64() * 1000.0;
    let p99 = percentile(samples, 0.99).as_secs_f64() * 1000.0;
    let max = samples.last().copied().unwrap_or_default().as_secs_f64() * 1000.0;
    println!(
        "{label:<28} n={:<4} p50={p50:6.2}ms  p95={p95:6.2}ms  p99={p99:6.2}ms  max={max:6.2}ms  busy={busy}",
        samples.len()
    );
}

fn seed_app_archive(dir: &std::path::Path, count: u64) {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).expect("create seed dir");
    let parser = StalwartParser::default();
    let blobs = FileBlobs::new(dir);
    let mut archive = Archive::open(dir).expect("open seed archive");
    let mut index = SqliteIndex::open(dir.join("search.sqlite3")).expect("open seed search");
    let inbox = archive
        .mailbox("you@bench.test", "INBOX")
        .expect("create INBOX");
    let archive_box = archive
        .mailbox("you@bench.test", "Archive")
        .expect("create Archive");
    let sent = archive
        .mailbox("you@bench.test", "Sent")
        .expect("create Sent");

    // Put 20 shared payloads into FileBlobs once; subsequent StoredMime::prepare
    // calls with MemBlobs compute identical SHA-256 digests already on disk,
    // keeping seeding fast while every row points to a verified on-disk blob.
    let seed_start = Instant::now();
    let mut template_raws = Vec::new();
    for t in 0..20u64 {
        let raw = synthetic_raw(t);
        blobs.put(raw.as_bytes()).expect("store template blob");
        template_raws.push(raw);
    }

    let bulk = count.saturating_sub(12);
    for seq in 0..bulk {
        let mailbox = match seq % 10 {
            0..=5 => inbox,
            6..=8 => archive_box,
            _ => sent,
        };
        let stored = StoredMime::prepare(
            &parser,
            &MemBlobs,
            template_raws[(seq % 20) as usize].as_bytes(),
        )
        .expect("prepare template");
        let origin = format!("seed-{seq}");
        archive
            .ingest_stored_with_keywords(
                IncomingMessage {
                    account: "you@bench.test",
                    mailbox,
                    origin: &origin,
                    epoch: 1,
                    uid: None,
                    seen: !seq.is_multiple_of(3),
                    starred: seq.is_multiple_of(17),
                    received_at: 1_700_000_000 + seq as i64,
                    raw: stored,
                },
                &[],
            )
            .expect("ingest seed");
    }

    // Newest 12 messages in INBOX: rich HTML + one 1.2 MiB attachment message.
    for i in 0..12u64 {
        let seq = bulk + i;
        let raw = if i == 4 {
            let big = "A".repeat(1_200_000);
            format!(
                "From: Reports <reports@bench.test>\r\n\
                 To: you@bench.test\r\n\
                 Subject: Quarterly attachment bundle #{seq}\r\n\
                 Message-ID: <big-{seq}@bench.test>\r\n\
                 MIME-Version: 1.0\r\n\
                 Content-Type: multipart/mixed; boundary=b\r\n\r\n\
                 --b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
                 <html><body><h1>Quarterly Report</h1><p>Attached bundle {seq} with <a href=\"https://example.org/report/{seq}\">link</a>.</p></body></html>\r\n\
                 --b\r\nContent-Type: text/plain; name=report.txt\r\nContent-Disposition: attachment; filename=report.txt\r\n\r\n\
                 {big}\r\n--b--\r\n"
            )
        } else {
            format!(
                "From: Person {} <person{}@bench.test>\r\n\
                 To: you@bench.test\r\n\
                 Subject: Quarterly update #{seq}\r\n\
                 Message-ID: <newest-{seq}@bench.test>\r\n\
                 Content-Type: text/html; charset=utf-8\r\n\r\n\
                 <html><body><p>Hello from synthetic message {seq} with <a href=\"https://example.org/{seq}\">details</a>.</p></body></html>",
                i % 6,
                i % 6
            )
        };
        let stored = StoredMime::prepare(&parser, &blobs, raw.as_bytes()).expect("prepare newest");
        let origin = format!("seed-{seq}");
        archive
            .ingest_stored_with_keywords(
                IncomingMessage {
                    account: "you@bench.test",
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
            .expect("ingest newest");
    }

    // Index all seeded messages so search.sqlite3 is warm.
    loop {
        let work = archive.index_work(512).expect("read index work");
        if work.is_empty() {
            break;
        }
        let through = work.last().expect("nonempty").sequence;
        let changes: Vec<_> = work
            .iter()
            .map(|item| IndexChange::Upsert(item.id, &item.document))
            .collect();
        index.apply(&changes).expect("apply fts batch");
        archive.acknowledge_index(through).expect("ack index");
    }
    let _ = archive.wal_checkpoint_truncate();
    let _ = index.wal_checkpoint_truncate();
    println!(
        "Seeded {count} messages + FTS5 index at {} in {:.2}s",
        dir.display(),
        seed_start.elapsed().as_secs_f64()
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut messages: u64 = 20_000;
    let mut seed_dir: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--messages" if i + 1 < args.len() => {
                messages = args[i + 1].parse().expect("valid --messages");
                i += 2;
            },
            "--seed-app-archive" if i + 1 < args.len() => {
                seed_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            },
            _ => i += 1,
        }
    }

    if let Some(dir) = seed_dir {
        seed_app_archive(&dir, messages);
        return;
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let parser = StalwartParser::default();
    let seed_start = Instant::now();

    let writer = ArchiveWriter::start(dir.path()).expect("start archive writer");
    let handle = writer.handle();
    let search_path = dir.path().join("search.sqlite3");
    let mut index = SqliteIndex::open(&search_path).expect("open search index");

    let inbox = handle
        .write_high(|a| a.mailbox("you@bench.test", "INBOX"))
        .expect("create INBOX");
    let mut folders = vec![inbox];
    for name in [
        "Archive", "Sent", "Receipts", "Lists", "Work", "Alerts", "Projects", "Finance", "Notes",
    ] {
        let name = name.to_owned();
        folders.push(
            handle
                .write_high(move |a| a.mailbox("you@bench.test", &name))
                .expect("create folder"),
        );
    }

    // Seed `messages` synthetic rows in bounded low-lane batches.
    let mut seeded_ids = Vec::with_capacity(512);
    let mut seq = 0u64;
    while seq < messages {
        let end = (seq + 250).min(messages);
        let mut batch = Vec::with_capacity((end - seq) as usize);
        for s in seq..end {
            let raw = synthetic_raw(s);
            let stored = StoredMime::prepare(&parser, &MemBlobs, raw.as_bytes()).expect("prepare");
            let mailbox = if s % 10 < 6 {
                inbox
            } else {
                folders[(s as usize) % folders.len()]
            };
            batch.push((s, mailbox, stored));
        }
        let ids = handle
            .write_low(move |archive| {
                let mut out = Vec::new();
                for (s, mailbox, stored) in batch {
                    let origin = format!("seed-{s}");
                    let id = archive.ingest_stored_with_keywords(
                        IncomingMessage {
                            account: "you@bench.test",
                            mailbox,
                            origin: &origin,
                            epoch: 1,
                            uid: None,
                            seen: !s.is_multiple_of(3),
                            starred: s.is_multiple_of(19),
                            received_at: 1_700_000_000 + s as i64,
                            raw: stored,
                        },
                        &[],
                    )?;
                    if s.is_multiple_of(40) {
                        out.push(id);
                    }
                }
                Ok(out)
            })
            .expect("seed batch");
        seeded_ids.extend(ids);
        seq = end;
    }

    // Warm FTS5 index across the seeded corpus.
    let reader_seed = Archive::open_read_only(dir.path()).expect("open ro for seed index");
    loop {
        let work = reader_seed.index_work(512).expect("seed index_work");
        if work.is_empty() {
            break;
        }
        let through = work.last().expect("nonempty").sequence;
        let changes: Vec<_> = work
            .iter()
            .map(|item| IndexChange::Upsert(item.id, &item.document))
            .collect();
        index.apply(&changes).expect("apply seed fts");
        handle
            .write_low(move |a| a.acknowledge_index(through))
            .expect("ack seed fts");
    }
    drop(reader_seed);
    let _ = handle.wal_checkpoint_passive();
    println!("=== AFTER (sqlite-wal-concurrency: ArchiveWriter + multi-reader WAL NORMAL) ===");
    println!(
        "Corpus: {messages} synthetic messages across {} folders (seeded + indexed in {:.2}s)",
        folders.len(),
        seed_start.elapsed().as_secs_f64()
    );

    // Pre-prepare 1,200 incoming messages across 3 background sync threads.
    let mut worker_payloads: Vec<Vec<(u64, StoredMime)>> = (0..3u64)
        .map(|w| {
            (0..400u64)
                .map(|k| {
                    let s = messages + w * 1000 + k;
                    let raw = synthetic_raw(s);
                    let stored =
                        StoredMime::prepare(&parser, &MemBlobs, raw.as_bytes()).expect("prepare");
                    (s, stored)
                })
                .collect()
        })
        .collect();

    let stop = Arc::new(AtomicBool::new(false));
    let bg_ingested = Arc::new(AtomicU64::new(0));
    let bg_indexed = Arc::new(AtomicU64::new(0));
    let bg_busy = Arc::new(AtomicU64::new(0));
    let peak_wal = Arc::new(AtomicU64::new(0));

    let mut bg_threads = Vec::new();
    for payloads in worker_payloads.drain(..) {
        let h = handle.clone();
        let s = Arc::clone(&stop);
        let c = Arc::clone(&bg_ingested);
        let b = Arc::clone(&bg_busy);
        bg_threads.push(std::thread::spawn(move || {
            for (seq, stored) in payloads {
                if s.load(Ordering::Relaxed) {
                    break;
                }
                let origin = format!("live-{seq}");
                match h.write_low_labeled("bench_sync_ingest", move |archive| {
                    archive.ingest_stored_with_keywords(
                        IncomingMessage {
                            account: "you@bench.test",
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
                }) {
                    Ok(_) => {
                        c.fetch_add(1, Ordering::Relaxed);
                    },
                    Err(_) => {
                        b.fetch_add(1, Ordering::Relaxed);
                    },
                }
            }
        }));
    }

    // Background FTS5 indexer thread.
    let fts_root = dir.path().to_owned();
    let fts_handle = handle.clone();
    let fts_stop = Arc::clone(&stop);
    let fts_count = Arc::clone(&bg_indexed);
    let fts_busy = Arc::clone(&bg_busy);
    let fts_thread = std::thread::spawn(move || {
        let reader = Archive::open_read_only(&fts_root).expect("fts ro archive");
        while !fts_stop.load(Ordering::Relaxed) {
            let work = match reader.index_work(64) {
                Ok(w) => w,
                Err(_) => {
                    fts_busy.fetch_add(1, Ordering::Relaxed);
                    continue;
                },
            };
            if work.is_empty() {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            let through = work.last().expect("nonempty").sequence;
            let n = work.len() as u64;
            let changes: Vec<_> = work
                .iter()
                .map(|item| IndexChange::Upsert(item.id, &item.document))
                .collect();
            if index.apply(&changes).is_err() {
                fts_busy.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            if fts_handle
                .write_low_labeled("bench_ack_index", move |a| a.acknowledge_index(through))
                .is_ok()
            {
                fts_count.fetch_add(n, Ordering::Relaxed);
            } else {
                fts_busy.fetch_add(1, Ordering::Relaxed);
            }
        }
    });

    // WAL size monitor thread.
    let wal_path = dir.path().join("archive.sqlite3-wal");
    let wal_stop = Arc::clone(&stop);
    let wal_peak = Arc::clone(&peak_wal);
    let wal_thread = std::thread::spawn(move || {
        while !wal_stop.load(Ordering::Relaxed) {
            if let Ok(meta) = std::fs::metadata(&wal_path) {
                wal_peak.fetch_max(meta.len(), Ordering::Relaxed);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    std::thread::sleep(Duration::from_millis(15));
    let bench_start = Instant::now();

    // Thread A: 200 interactive navigation reads on pure read-only Archive.
    let nav_root = dir.path().to_owned();
    let nav_ids = seeded_ids.clone();
    let nav_thread = std::thread::spawn(move || {
        let reader = Archive::open_read_only(&nav_root).expect("nav ro archive");
        let mut latencies = Vec::with_capacity(200);
        let mut busy = 0u64;
        for i in 0..200usize {
            let id = nav_ids[i % nav_ids.len()];
            let start = Instant::now();
            let res: moonmail_store::Result<()> = match i % 4 {
                0 => reader
                    .page(
                        &MailQuery {
                            mailbox: Some(inbox),
                            ..MailQuery::default()
                        },
                        75,
                    )
                    .map(|_| ()),
                1 => reader.mailboxes().map(|_| ()),
                2 => reader.detail(id).map(|_| ()),
                _ => reader
                    .related_page(
                        &RelatedQuery {
                            anchor: id,
                            relationship: Relationship::Correspondence,
                            sort: SortField::Date,
                            ascending: false,
                            before: None,
                        },
                        50,
                    )
                    .map(|_| ()),
            };
            latencies.push(start.elapsed());
            if res.is_err() {
                busy += 1;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        (latencies, busy)
    });

    // Thread B: 60 interactive FTS5 searches on searchable read-only Archive + read-only SqliteIndex.
    let search_root = dir.path().to_owned();
    let search_path_ro = search_path.clone();
    let search_thread = std::thread::spawn(move || {
        let mut reader =
            Archive::open_read_only_searchable(&search_root).expect("search ro archive");
        let ro_index = SqliteIndex::open_read_only(&search_path_ro).expect("search ro index");
        let terms = [
            "body:quarterly",
            "body:invoice",
            "body:architecture",
            "body:benchmarker42",
        ];
        let mut latencies = Vec::with_capacity(60);
        let mut busy = 0u64;
        for i in 0..60usize {
            let pred = moonmail_search::parse_query(terms[i % terms.len()]).expect("parse");
            let query = MailQuery {
                search_matches: true,
                ..MailQuery::default()
            };
            let start = Instant::now();
            let res = reader
                .prepare_predicate(&ro_index, &pred)
                .and_then(|()| Ok(reader.page(&query, 75)?))
                .map(|_| ());
            latencies.push(start.elapsed());
            if res.is_err() {
                busy += 1;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        (latencies, busy)
    });

    // Main thread: 200 interactive `write_high` user flag mutations.
    let mut high_latencies = Vec::with_capacity(200);
    let mut high_busy = 0u64;
    for i in 0..200usize {
        let id = seeded_ids[i % seeded_ids.len()];
        let value = i.is_multiple_of(2);
        let start = Instant::now();
        let res =
            handle.write_high_labeled("bench_user_flag", move |a| a.set_flag(id, "flagged", value));
        high_latencies.push(start.elapsed());
        if res.is_err() {
            high_busy += 1;
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    let (mut nav_latencies, nav_busy) = nav_thread.join().expect("nav thread");
    let (mut search_latencies, search_busy) = search_thread.join().expect("search thread");
    let bench_elapsed = bench_start.elapsed();

    stop.store(true, Ordering::Relaxed);
    for t in bg_threads {
        t.join().expect("bg writer");
    }
    fts_thread.join().expect("fts thread");
    wal_thread.join().expect("wal thread");

    let ingested = bg_ingested.load(Ordering::Relaxed);
    let indexed = bg_indexed.load(Ordering::Relaxed);
    let bg_err = bg_busy.load(Ordering::Relaxed);
    let peak = peak_wal.load(Ordering::Relaxed);

    writer.shutdown();
    let final_wal = std::fs::metadata(dir.path().join("archive.sqlite3-wal"))
        .map(|m| m.len())
        .unwrap_or(0);

    format_stats("interactive write_high", &mut high_latencies, high_busy);
    format_stats("interactive nav reads", &mut nav_latencies, nav_busy);
    format_stats(
        "interactive FTS5 search",
        &mut search_latencies,
        search_busy,
    );
    println!(
        "background progress: ingested={ingested} msgs ({:.0} msg/s), indexed={indexed} docs, bg_errors={bg_err}",
        ingested as f64 / bench_elapsed.as_secs_f64()
    );
    println!(
        "archive.sqlite3-wal: peak={:.2} MiB, post-shutdown={final_wal} bytes",
        peak as f64 / (1024.0 * 1024.0)
    );
}
