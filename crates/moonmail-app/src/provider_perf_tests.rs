//! Click latency: the threaded path the app runs, and a timing probe for a
//! real archive copy.
use {
    super::*,
    std::time::{Duration, Instant},
};

fn add(
    archive: &mut Archive,
    root: &std::path::Path,
    mailbox: i64,
    n: u32,
    body: &str,
) -> Result<MessageId> {
    let raw = format!(
        "From: Sender <s@example.org>\r\nTo: you@example.com\r\nSubject: Synthetic {n}\r\nMessage-ID: <{n}@example.org>\r\nMIME-Version: 1.0\r\n{body}"
    );
    Ok(archive.ingest(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(root),
        moonmail_store::IncomingMessage {
            account: "you@example.com",
            mailbox,
            origin: &n.to_string(),
            epoch: 0,
            uid: None,
            seen: false,
            starred: false,
            received_at: i64::from(n),
            raw: raw.as_bytes(),
        },
    )?)
}

/// Poll background workers, async reader, and inspection thread, as ticks do, until `done`.
pub(super) fn wait(mail: &mut Mail, mut done: impl FnMut(&Mail) -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(mail)? {
        anyhow::ensure!(Instant::now() < deadline, "background work did not arrive");
        if mail.poll_search_indexer() {
            mail.refresh()?;
        }
        mail.poll_background()?;
        mail.poll_reader()?;
        mail.poll_inspection()?;
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[test]
fn clicks_leave_counts_correspondence_and_large_originals_to_threads() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let small = add(&mut archive, dir.path(), inbox, 1, "\r\nShort body")?;
    // Over the inline limit: its files are listed by a thread.
    let file = "A".repeat(1_200_000);
    let large = add(
        &mut archive,
        dir.path(),
        inbox,
        2,
        &format!(
            "Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nSee file\r\n--b\r\nContent-Type: text/plain; name=big.txt\r\nContent-Disposition: attachment; filename=big.txt\r\n\r\n{file}\r\n--b--\r\n"
        ),
    )?;
    drop(archive);
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.start_background();

    mail.count_scope()?;
    wait(&mut mail, |mail| {
        Ok(mail
            .sidebar_mailboxes()?
            .iter()
            .any(|folder| folder.id == inbox && folder.unread == 1)
            && mail.counts_current())
    })?;
    let generation = mail.counts_generation;
    mail.select(small, true)?;
    assert_eq!(
        mail.counts_generation, generation,
        "opening unread mail used the cache"
    );
    assert_eq!(mail.inbox_unread()?, 0);
    assert_eq!(
        mail.sidebar_mailboxes()?
            .iter()
            .find(|folder| folder.id == inbox)
            .map(|folder| folder.unread),
        Some(0)
    );
    // Correspondence is read by the worker, not during the click.
    assert!(mail.related_page()?.is_none());
    wait(&mut mail, |mail| Ok(mail.related_page()?.is_some()))?;
    assert_eq!(mail.related_page()?.map(|page| page.anchor.id), Some(small));
    wait(&mut mail, |mail| {
        Ok(mail.snapshot()?["scope_count"]["total"] == json!(2))
    })?;
    // Opening the window read the newest (large) one; the click read the
    // other, and the worker's count agrees.
    assert_eq!(mail.snapshot()?["scope_count"]["unread"], 0);

    mail.select(large, true)?;
    assert_eq!(
        mail.counts_generation, generation,
        "reopening read mail kept the cache"
    );
    assert!(mail.attachments.is_empty(), "files follow from the thread");
    assert_eq!(
        mail.snapshot()?["selected"]["summary"]["id"],
        json!(large.0)
    );
    wait(&mut mail, |mail| Ok(!mail.attachments.is_empty()))?;
    assert!(serde_json::to_string(&mail.attachments)?.contains("big.txt"));
    Ok(())
}

#[test]
fn opening_unread_mail_removes_one_unthreaded_row_and_recounts_a_search() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let folder = archive.mailbox("you@example.com", "INBOX")?;
    let first = add(&mut archive, dir.path(), folder, 1, "\r\nFirst")?;
    add(&mut archive, dir.path(), folder, 2, "\r\nSecond")?;
    add(&mut archive, dir.path(), folder, 3, "\r\nThird")?;
    drop(archive);
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    while mail.index_pending()? {}
    mail.start_background();
    mail.query.filter = ViewFilter::Unread;
    mail.refresh()?;
    wait(&mut mail, |mail| Ok(mail.counts_current()))?;
    let generation = mail.counts_generation;
    mail.select(first, true)?;
    assert_eq!(mail.counts_generation, generation);
    let counts = mail.snapshot()?["scope_count"].clone();
    assert_eq!(counts["total"], 1);
    assert_eq!(counts["unread"], 1);
    mail.set_search("Synthetic".to_owned(), None, true)?;
    wait(&mut mail, |mail| Ok(mail.counts_current()))?;
    assert_eq!(mail.snapshot()?["scope_count"]["total"], 3);
    Ok(())
}

#[test]
fn background_indexer_and_smart_counts_run_off_provider_thread() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    for n in 1..=5 {
        add(&mut archive, dir.path(), inbox, n, "\r\nQuarterly needle")?;
    }
    archive.save_search(
        "Needles",
        "body:needle",
        &moonmail_search::parse_query("body:needle")?,
    )?;
    drop(archive);

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.start_background();

    // `mailbox_tick` does zero synchronous DB work when background workers are running.
    assert!(!mail.mailbox_tick()?);

    // SearchIndexer indexes all 5 messages in the background and smart-counts worker updates.
    wait(&mut mail, |mail| {
        let smart = &mail.snapshot()?["smart_mailboxes"][0]["count"]["total"];
        Ok(*smart == json!(5))
    })?;
    assert!(mail.archive()?.index_work(10)?.is_empty());
    Ok(())
}

#[test]
fn async_reader_and_search_workers_coalesce_latest_requests() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let m1 = add(&mut archive, dir.path(), inbox, 1, "\r\nAlpha memo")?;
    let m2 = add(&mut archive, dir.path(), inbox, 2, "\r\nBeta memo")?;
    let m3 = add(
        &mut archive,
        dir.path(),
        inbox,
        3,
        "Content-Type: text/html\r\n\r\n<p>Gamma <a href=\"https://example.org/doc\">link</a></p>",
    )?;
    drop(archive);

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.preferences.reader_renderer = crate::reader_backend::Renderer::Native;
    mail.start_background();

    // Wait for background FTS5 indexing to catch up.
    wait(&mut mail, |mail| {
        Ok(mail.archive()?.index_work(10)?.is_empty())
    })?;

    // Rapid clicks coalesce on ReaderWorker (latest-selection-wins) and return immediately.
    mail.select(m1, true)?;
    mail.select(m2, true)?;
    mail.select(m3, true)?;
    assert_eq!(mail.selected.as_ref().map(|d| d.summary.id), Some(m3));
    assert!(
        mail.selected.as_ref().is_some_and(|d| d.blob.is_empty()),
        "select must not block on blob/body loading when ReaderWorker is active"
    );
    wait(&mut mail, |mail| {
        Ok(mail
            .selected
            .as_ref()
            .is_some_and(|d| d.summary.id == m3 && !d.blob.is_empty()))
    })?;
    assert!(
        mail.documents.read(mail.reader_revision, true).is_some(),
        "ReaderWorker must populate DocumentSlot for native reader"
    );
    assert!(
        mail.reader_links
            .items
            .iter()
            .any(|link| link.contains("example.org/doc")),
        "ReaderWorker must extract message links off provider:mail"
    );

    // Rapid searches coalesce on moonmail-search-reader (latest-query-wins).
    mail.handle(tests::data(json!({"action":"search","value":"body:alpha"})))?;
    mail.handle(tests::data(json!({"action":"search","value":"body:beta"})))?;
    mail.handle(tests::data(json!({"action":"search","value":"body:gamma"})))?;
    wait(&mut mail, |mail| {
        Ok(mail.page.rows.len() == 1 && mail.page.rows[0].id == m3)
    })?;
    assert_eq!(mail.snapshot()?["scope_count"]["total"], json!(1));
    Ok(())
}

#[test]
fn sync_slice_and_frame_zero_optimistic_ui_reconcile_cleanly() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let archive_box = archive.mailbox("you@example.com", "Archive")?;
    let m1 = add(&mut archive, dir.path(), inbox, 1, "\r\nFirst message")?;
    let m2 = add(&mut archive, dir.path(), inbox, 2, "\r\nSecond message")?;
    drop(archive);

    let slice = crate::sync_slice::SyncSlice::default();
    let mut mail = Mail::new(dir.path().to_owned(), true).with_sync_slice(slice.clone());
    mail.initialize()?;
    mail.status = "Syncing INBOX…".into();
    mail.push_sync_slice();
    let (v1, snap) = slice.snapshot();
    assert_eq!(snap.status, "Syncing INBOX…");
    assert_eq!(v1, 1);
    // Identical update does not bump the slice version.
    mail.push_sync_slice();
    assert_eq!(slice.snapshot().0, v1);

    // Verify Luau Frame-0 optimistic state + app.sync rendering without diagnostics.
    let mut workspace = tests::ui_workspace()?;
    let mut initial = mail.snapshot()?;
    initial["snapshot_seq"] = json!(1);
    initial["write_generation"] = json!(1);
    initial["unified_inbox"] = json!(true);
    workspace.set_host("mail", tests::data(initial.clone()));
    workspace.set_host(
        "sync",
        tests::data(json!({
            "status": "Syncing INBOX…",
            "syncing": true,
            "sync_schedule": "Every 5 min",
            "account_sync_status": ["you@example.com · Syncing"],
            "busy": false
        })),
    );
    let view = workspace.shell().view().context("No shell view")?;
    let tree = format!("{:?}", view.snapshot().tree);
    assert!(
        tree.contains("Syncing INBOX…"),
        "app.sync status must render"
    );
    assert!(
        tree.contains("mail-sync-active"),
        "app.sync unified sync/stop control must render in active state"
    );
    assert!(
        format!("{view:?}").contains("Stop Sync"),
        "app.sync unified sync/stop tooltip must advertise Stop Sync"
    );

    // Frame-0 optimistic click on a non-1 ID (m2.0 == 2), star/unread/archive,
    // and folder switch before provider:mail responds: optimistic maps must use
    // string keys so Moonframe state persistence never flags sparse integer keys.
    workspace.send(
        "shell",
        "shell",
        tests::data(json!({"action":"select","id":m2.0})),
    );
    workspace.send("shell", "shell", tests::data(json!({"action":"star"})));
    workspace.send("shell", "shell", tests::data(json!({"action":"unread"})));
    workspace.send(
        "shell",
        "shell",
        tests::data(
            json!({"action":"selection_flag","kind":"seen","value":true,"messages":[m1.0, m2.0]}),
        ),
    );
    workspace.send(
        "shell",
        "shell",
        tests::data(json!({"action":"archive_messages"})),
    );
    workspace.send(
        "shell",
        "shell",
        tests::data(json!({"action":"folder","id":archive_box})),
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let diagnostics = workspace.shell().view_diagnostics("shell");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    // Reconcile when provider:mail publishes a newer snapshot_seq + write_generation.
    initial["snapshot_seq"] = json!(2);
    initial["write_generation"] = json!(2);
    initial["mailbox"] = json!(archive_box);
    initial["unified_inbox"] = json!(false);
    initial["anchor"] = json!(m2.0);
    workspace.set_host("mail", tests::data(initial));
    assert!(workspace.shell().view_diagnostics("shell").is_empty());
    Ok(())
}

#[test]
fn interactive_navigation_stays_responsive_under_background_ingest_and_indexing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let archive_box = archive.mailbox("you@example.com", "Archive")?;
    let mut seeded = Vec::new();
    for n in 1..=30u32 {
        let mailbox = if n % 5 == 0 { archive_box } else { inbox };
        seeded.push(add(
            &mut archive,
            dir.path(),
            mailbox,
            n,
            "\r\nSynthetic quarterly update",
        )?);
    }
    drop(archive);

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.start_background();

    // Pre-prepare synthetic sync batches off-writer using an in-memory BlobStore
    // so the background writer saturates SQLite WAL commits rather than disk fsyncs.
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
    let parser = moonmail_mime::StalwartParser::default();
    let mut batches = Vec::new();
    for seq in 100..300u64 {
        let raw = format!(
            "From: Sync <sync@example.org>\r\nTo: you@example.com\r\nSubject: Sync {seq}\r\nMessage-ID: <sync-{seq}@example.org>\r\n\r\nBackground payload {seq}"
        );
        let stored = moonmail_store::StoredMime::prepare(&parser, &MemBlobs, raw.as_bytes())?;
        batches.push((seq, stored));
    }

    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let bg_stop = Arc::clone(&stop);
    let writer = mail.writer_handle()?;
    let sync_thread = std::thread::spawn(move || -> std::result::Result<u64, String> {
        let mut count = 0u64;
        for (seq, stored) in batches {
            if bg_stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            writer
                .write_low_labeled("test_sync_ingest", move |archive| {
                    let origin = format!("bg-{seq}");
                    archive.ingest_stored_with_keywords(
                        moonmail_store::IncomingMessage {
                            account: "you@example.com",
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
                    Ok(())
                })
                .map_err(|error| error.to_string())?;
            count += 1;
        }
        Ok(count)
    });

    std::thread::sleep(Duration::from_millis(5));

    let mut read_latencies = Vec::with_capacity(60);
    let initial_gen = mail.writer_handle()?.generation();
    for i in 0..120usize {
        let id = seeded[i % seeded.len()];
        let start = Instant::now();
        match i % 4 {
            0 => {
                mail.select(id, true)?;
                // Read-your-own-writes: the read-only handle sees the mark-read commit at once.
                assert!(
                    mail.archive()?
                        .live_summary(id)?
                        .is_some_and(|summary| !summary.unread),
                    "select mark_read must be visible immediately on provider:mail's read-only handle"
                );
            },
            1 => {
                let before_starred = mail.selected.as_ref().map(|detail| detail.summary.starred);
                mail.handle(tests::data(json!({"action":"star"})))?;
                if let Some(was_starred) = before_starred {
                    assert_eq!(
                        mail.selected.as_ref().map(|detail| detail.summary.starred),
                        Some(!was_starred),
                        "star toggle must be visible immediately on provider:mail's read-only handle"
                    );
                }
            },
            2 => {
                mail.handle(tests::data(json!({"action":"folder","id":inbox})))?;
                read_latencies.push(start.elapsed());
            },
            _ => {
                mail.handle(tests::data(json!({"action":"folder","id":0})))?;
                read_latencies.push(start.elapsed());
            },
        }
        mail.wake_background_workers();
        if mail.poll_search_indexer() {
            mail.refresh()?;
        }
        mail.poll_background()?;
        mail.poll_reader()?;
    }

    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let ingested = sync_thread
        .join()
        .map_err(|_| anyhow::anyhow!("sync thread panicked"))?
        .map_err(|error| anyhow::anyhow!("sync thread failed: {error}"))?;
    assert!(ingested > 0, "background ingest should have run");
    assert!(
        mail.writer_handle()?.generation() >= initial_gen + 60,
        "ArchiveWriter generation must advance monotonically across all interactive writes"
    );

    read_latencies.sort_unstable();
    let read_p95 = read_latencies[read_latencies.len() * 95 / 100];
    assert!(
        read_p95 < Duration::from_millis(50),
        "interactive read navigation p95 under background load was {read_p95:?} (budget < 50 ms)"
    );
    Ok(())
}

#[test]
fn drop_mail_quits_instantly_with_blocked_network_and_background_workers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    for n in 1..=10u32 {
        add(&mut archive, dir.path(), inbox, n, "\r\nQuit test body")?;
    }
    drop(archive);

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.start_background();

    // Simulate a live IMAP/JMAP account blocked inside a slow network socket read.
    let (net_tx, net_rx) = mpsc::channel::<()>();
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let account = Account::fastmail("you@example.com")?;
    let blocked_live = moonmail_network::LiveAccount::start_with(
        dir.path().to_owned(),
        account.clone(),
        1,
        move |_| {
            let _ = entered_tx.send(());
            let _ = net_rx.recv_timeout(Duration::from_secs(30));
            Err(moonmail_network::Error::Invalid("Simulated network exit"))
        },
    )?;
    mail.workers.attach_test_worker(account, blocked_live);
    let _ = entered_rx.recv_timeout(Duration::from_secs(2));

    // Drop `Mail` as Moonframe does on Cmd-Q; must finish instantly without
    // waiting on the blocked network worker or background FTS5/backfill threads.
    let start = Instant::now();
    drop(mail);
    let elapsed = start.elapsed();
    let _ = net_tx.send(());
    assert!(
        elapsed < Duration::from_millis(100),
        "dropping Mail on Cmd-Q took {elapsed:?} (budget < 100 ms)"
    );
    Ok(())
}

#[test]
fn async_search_navigation_expand_previous_seek_and_partitions_work() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let mut ids = Vec::new();
    for uid in 1..=82u32 {
        let raw = format!(
            "From: Alice <alice@example.org>\r\nTo: you@example.com\r\nSubject: Invoice {uid}\r\nMessage-ID: <inv-{uid}@example.org>\r\n{}\r\nQuarterly invoice payload {uid}",
            if uid == 82 {
                "In-Reply-To: <inv-81@example.org>\r\nReferences: <inv-81@example.org>\r\n"
            } else {
                ""
            }
        );
        let blobs = FileBlobs::new(dir.path());
        let id = archive.ingest(
            &moonmail_mime::StalwartParser::default(),
            &blobs,
            moonmail_store::IncomingMessage {
                account: "you@example.com",
                mailbox: inbox,
                origin: &format!("test:inv:{uid}"),
                epoch: 1,
                uid: Some(uid),
                seen: uid > 5,
                starred: false,
                received_at: 1_700_000_000 + i64::from(uid),
                raw: raw.as_bytes(),
            },
        )?;
        ids.push(id);
    }
    drop(archive);

    let mut mail = Mail::new(dir.path().to_owned(), true).with_page_size(75);
    mail.initialize()?;
    mail.start_background();

    // Wait for SearchIndexer to index all 82 messages and async search to populate page 1.
    mail.handle(tests::data(json!({"action":"search","value":"invoice"})))?;
    wait(&mut mail, |mail| {
        Ok(mail.page.rows.len() == 75 && mail.page.next.is_some())
    })?;
    assert!(
        mail.prepared_search.is_none(),
        "async search must not eagerly prepare temp.search_matches on provider:mail"
    );

    // Next page (still async, prepared_search == None), then previous page (must prepare on demand).
    mail.handle(tests::data(json!({"action":"next"})))?;
    wait(&mut mail, |mail| {
        Ok(!mail.page.rows.is_empty() && mail.page.rows.len() < 75)
    })?;
    assert!(mail.prepared_search.is_none());
    mail.handle(tests::data(json!({"action":"previous"})))?;
    assert_eq!(mail.page.rows.len(), 75);

    // Clear prepared_search and verify expand prepares on demand.
    mail.prepared_search = None;
    let thread_root = mail.page.rows[0].id;
    mail.handle(tests::data(json!({"action":"expand","id":thread_root.0})))?;
    let snap = mail.snapshot()?;
    assert!(snap["error"].as_str().unwrap_or_default().is_empty());

    // Clear prepared_search and verify seek_unread prepares on demand.
    mail.prepared_search = None;
    mail.handle(tests::data(json!({"action":"seek_unread","value":"down"})))?;
    assert!(mail.selected.is_some());

    // Save the search, clear prepared_search, and verify partition_open prepares on demand.
    let predicate = moonmail_search::parse_query("invoice")?;
    let saved_id = mail.write_high("test_save_search", move |archive| {
        archive.save_search("Invoices", "invoice", &predicate)
    })?;
    mail.prepared_search = None;
    mail.handle(tests::data(
        json!({"action":"partition_open","id":saved_id}),
    ))?;
    let key = mail.snapshot()?["partition_key"].clone();
    mail.prepared_search = None;
    mail.handle(tests::data(
        json!({"action":"partition_field","id":saved_id,"key":key,"field":"sender"}),
    ))?;
    let partition_snap = mail.snapshot()?;
    assert!(
        !partition_snap["partition_page"]["rows"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "partition panel must populate under async search"
    );
    Ok(())
}

#[test]
fn reply_forward_and_flag_toggles_work_while_async_reader_is_in_flight() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let id = add(
        &mut archive,
        dir.path(),
        inbox,
        1,
        "\r\nImportant original body paragraph for quoting",
    )?;
    drop(archive);

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.start_background();

    // Selecting dispatches to ReaderWorker; `self.selected` starts as a lightweight
    // placeholder with an empty blob before `poll_reader` delivers the loaded body.
    mail.select(id, true)?;
    assert!(
        mail.selected.as_ref().is_some_and(|d| d.blob.is_empty()),
        "ReaderWorker selection should leave a lightweight placeholder until polled"
    );

    // Reply immediately before ReaderWorker completes: must still quote the real body.
    mail.handle(tests::data(json!({"action":"reply"})))?;
    let reply_body = mail
        .draft
        .as_ref()
        .map(|d| d.body.clone())
        .unwrap_or_default();
    assert!(
        reply_body.contains("Important original body paragraph for quoting"),
        "reply created during async reader load lost quoted body: {reply_body:?}"
    );

    // Toggle star and unread BEFORE ReaderWorker delivers the loaded message.
    mail.handle(tests::data(json!({"action":"star"})))?;
    mail.handle(tests::data(json!({"action":"unread"})))?;
    assert!(mail.selected.as_ref().is_some_and(|d| d.summary.starred));
    assert!(mail.selected.as_ref().is_some_and(|d| d.summary.unread));

    // Wait for ReaderWorker reply to be applied via `poll_reader`.
    wait(&mut mail, |mail| {
        Ok(mail.selected.as_ref().is_some_and(|d| !d.blob.is_empty()))
    })?;
    let selected = mail.selected.as_ref().context("selected message missing")?;
    assert!(
        selected.summary.starred,
        "async reader completion must not overwrite newer starred flag"
    );
    assert!(
        selected.summary.unread,
        "async reader completion must not overwrite newer unread flag"
    );
    Ok(())
}

#[test]
fn reader_source_zoom_and_inspection_warnings_survive_async_reader_completion() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let m1 = add(
        &mut archive,
        dir.path(),
        inbox,
        1,
        "\r\nPlain body for raw source check",
    )?;
    let m2 = add(
        &mut archive,
        dir.path(),
        inbox,
        2,
        "\r\nBody whose original blob will be removed",
    )?;
    let m2_blob = archive.message_blob(m2)?;
    drop(archive);

    // Delete m2's blob on disk so ReaderWorker inspection produces a real warning.
    let blob_path = dir
        .path()
        .join("messages")
        .join(&m2_blob[..2])
        .join(format!("{m2_blob}.eml"));
    std::fs::remove_file(&blob_path)?;

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.start_background();

    // Part 1: Open Raw source and zoom in while m1's ReaderWorker load is in flight.
    mail.select(m1, true)?;
    mail.handle(tests::data(json!({"action":"reader_source","value":"raw"})))?;
    mail.handle(tests::data(json!({"action":"reader_zoom","value":"in"})))?;
    assert!(mail.reader_view_dirty);
    // Wait until poll_reader applies m1's completed load (which clears reader_view_dirty).
    wait(&mut mail, |mail| Ok(!mail.reader_view_dirty))?;
    let snap = mail.snapshot()?;
    assert_eq!(snap["reader_source"], "raw");
    assert_eq!(snap["reader_zoom"], 110);
    let plain_path = url::Url::parse(&mail.plain_url)?
        .to_file_path()
        .map_err(|()| anyhow::anyhow!("WebKit plain_url invalid"))?;
    let rendered = std::fs::read_to_string(plain_path)?;
    assert!(
        rendered.contains("Message-ID: &lt;1@example.org&gt;")
            || rendered.contains("Message-ID: <1@example.org>"),
        "pending ReaderWorker reply must not overwrite active Raw source view"
    );

    // Part 2: Select m2 (missing blob -> inspection warning) and wait for poll_reader.
    mail.select(m2, true)?;
    wait(&mut mail, |mail| {
        Ok(mail.selected.as_ref().is_some_and(|d| !d.blob.is_empty()))
    })?;
    let snap2 = mail.snapshot()?;
    let notice = snap2["reader_notice"].as_str().unwrap_or_default();
    assert!(
        notice.contains("Attachments and headers unavailable"),
        "poll_reader must preserve inspection warnings, got: {notice:?}"
    );
    Ok(())
}

/// Times clicks on a copy of a real archive. Never point it at the live
/// archive: selecting marks messages read.
/// `MOONMAIL_MSGVAULT=0 MOONMAIL_PERF_ROOT=/path/to/copy cargo test --release
/// -p moonmail-app perf_tests -- --ignored --nocapture`
#[test]
#[ignore]
fn select_latency_on_real_archive() -> Result<()> {
    let root: PathBuf = std::env::var("MOONMAIL_PERF_ROOT")?.into();
    let mut mail = Mail::new(root, false);
    mail.initialize()?;
    mail.start_background();
    let ids: Vec<_> = mail
        .page
        .rows
        .iter()
        .skip(1)
        .take(8)
        .map(|row| row.id)
        .collect();
    for id in ids {
        let start = Instant::now();
        mail.select(id, true)?;
        let click = start.elapsed();
        let start = Instant::now();
        mail.snapshot()?;
        let snapshot = start.elapsed();
        let start = Instant::now();
        wait(&mut mail, |mail| Ok(mail.related_page()?.is_some()))?;
        eprintln!(
            "message {}: click {click:.1?}, snapshot {snapshot:.1?}, correspondence after {:.1?}",
            id.0,
            start.elapsed()
        );
    }
    Ok(())
}

#[test]
fn date_ascending_puts_newest_at_bottom_loads_full_inbox_and_correspondence_is_instant()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let mut rare_ids = Vec::new();
    for n in 1..=250u32 {
        let sender = if n % 50 == 0 {
            "rare.peer@example.org"
        } else {
            "bulk.sender@example.org"
        };
        let raw = format!(
            "From: {sender}\r\nTo: you@example.com\r\nSubject: Synthetic #{n}\r\nMessage-ID: <m-{n}@example.org>\r\n\r\nSynthetic body {n}"
        );
        let id = archive.ingest(
            &moonmail_mime::StalwartParser::default(),
            &FileBlobs::new(dir.path()),
            moonmail_store::IncomingMessage {
                account: "you@example.com",
                mailbox: inbox,
                origin: &format!("seq:{n}"),
                epoch: 0,
                uid: Some(n),
                seen: true,
                starred: false,
                received_at: 1_700_000_000 + i64::from(n) * 60,
                raw: raw.as_bytes(),
            },
        )?;
        if n % 50 == 0 {
            rare_ids.push(id);
        }
    }
    drop(archive);

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.start_background();

    // All 250 messages load continuously into one virtualized list (not capped at 75).
    assert_eq!(mail.page.rows.len(), 250);
    assert!(!mail.query.ascending);
    let newest_before = mail.page.rows[0].id;
    let oldest_before = mail.page.rows[249].id;

    // Flip Date sort to ascending (oldest -> newest, most recent at the bottom) in memory.
    mail.refresh_list_source()?;
    mail.handle(tests::data(json!({"action":"sort","field":"date"})))?;
    assert!(mail.query.ascending);
    assert_eq!(mail.page.rows.len(), 250);
    assert_eq!(mail.page.rows.first().map(|r| r.id), Some(oldest_before));
    assert_eq!(mail.page.rows.last().map(|r| r.id), Some(newest_before));
    assert_eq!(mail.scroll_to_row, Some(250));

    // Refresh virtual list source (O(1) reversal), then verify clicking a read message does NOT rebuild it.
    mail.refresh_list_source()?;
    assert_eq!(moonframe::ListSource::len(mail.list_source.as_ref()), 250);
    assert!(matches!(
        mail.list_source.row_at(0),
        Some(crate::list_source::MailListRow::Message(m)) if m.id == oldest_before.0
    ));
    assert!(matches!(
        mail.list_source.row_at(249),
        Some(crate::list_source::MailListRow::Message(m)) if m.id == newest_before.0
    ));
    let version_before_click = mail.list_version;
    let rare_target = rare_ids[0];
    mail.select(rare_target, true)?;
    mail.refresh_list_source()?;
    assert_eq!(
        mail.list_version, version_before_click,
        "clicking a read message must not rebuild the virtual list source"
    );

    // Indexed Correspondence query completes quickly and caches in LRU for 0ms revisits.
    let worker_start = Instant::now();
    wait(&mut mail, |mail| Ok(mail.related_page()?.is_some()))?;
    assert!(
        worker_start.elapsed() < Duration::from_secs(1),
        "correspondence worker should complete quickly"
    );
    let related = mail.related_page()?.context("missing related page")?;
    assert_eq!(related.anchor.id, rare_target);
    assert_eq!(related.rows.len(), 4);

    // Switch away and back: warm LRU hit is available immediately on Frame 0.
    mail.select(rare_ids[1], true)?;
    wait(&mut mail, |mail| Ok(mail.related_page()?.is_some()))?;
    mail.select(rare_target, true)?;
    assert_eq!(
        mail.related_page()?.map(|p| p.anchor.id),
        Some(rare_target),
        "revisiting a recent message must hit the Correspondence LRU cache immediately"
    );

    // A newly arriving message appends at the very bottom in Date-ascending mode.
    let fresh_raw = b"From: fresh@example.org\r\nTo: you@example.com\r\nSubject: Brand new\r\nMessage-ID: <fresh@example.org>\r\n\r\nFresh body";
    let stored = moonmail_store::StoredMime::prepare(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        fresh_raw,
    )?;
    let fresh_id = mail.write_high("test_ingest_fresh", move |archive| {
        archive.ingest_stored_with_keywords(
            moonmail_store::IncomingMessage {
                account: "you@example.com",
                mailbox: inbox,
                origin: "seq:251",
                epoch: 0,
                uid: Some(251),
                seen: false,
                starred: false,
                received_at: 1_700_100_000,
                raw: stored,
            },
            &[],
        )
    })?;
    mail.refresh()?;
    assert_eq!(mail.page.rows.len(), 251);
    assert_eq!(
        mail.page.rows.last().map(|r| r.id),
        Some(fresh_id),
        "new email must append at the bottom when sorted Date ascending"
    );

    // Persisted sort preference survives restart and selects the newest email at the bottom.
    drop(mail);
    let mut reopened = Mail::new(dir.path().to_owned(), true);
    reopened.initialize()?;
    assert!(reopened.query.ascending);
    assert_eq!(
        reopened.selected.as_ref().map(|d| d.summary.id),
        Some(fresh_id)
    );
    assert_eq!(reopened.scroll_to_row, Some(251));
    Ok(())
}

#[test]
fn unlimited_correspondence_and_virtual_list_sources_have_no_cap() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let blobs = FileBlobs::new(dir.path());
    let parser = moonmail_mime::StalwartParser::default();

    // Create 520 messages exchanged with the same correspondent (exceeds old 200 and 500 caps).
    let mut first_id = None;
    for n in 1..=520u32 {
        let raw = format!(
            "From: heavy@example.org\r\nTo: you@example.com\r\nSubject: Heavy #{n}\r\nMessage-ID: <h-{n}@example.org>\r\n\r\nBody {n}"
        );
        let id = archive.ingest(
            &parser,
            &blobs,
            moonmail_store::IncomingMessage {
                account: "you@example.com",
                mailbox: inbox,
                origin: &format!("heavy:{n}"),
                epoch: 0,
                uid: Some(n),
                seen: true,
                starred: false,
                received_at: 1_700_000_000 + i64::from(n) * 60,
                raw: raw.as_bytes(),
            },
        )?;
        if first_id.is_none() {
            first_id = Some(id);
        }
    }
    drop(archive);

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.start_background();

    assert_eq!(mail.page.rows.len(), 520);
    assert!(mail.page.next.is_none());

    let anchor_id = first_id.context("missing first id")?;
    mail.select(anchor_id, true)?;
    wait(&mut mail, |mail| Ok(mail.related_page()?.is_some()))?;

    let related = mail.related_page()?.context("missing related page")?;
    assert_eq!(related.anchor.id, anchor_id);
    assert_eq!(related.rows.len(), 519);
    assert!(
        related.next.is_none(),
        "correspondence must not truncate at 200 or 500"
    );

    let published = mail.publish_data()?;
    assert_eq!(
        published.get("related_count").and_then(Data::as_i64),
        Some(520)
    );
    assert_eq!(
        published.get("related_more").and_then(Data::as_bool),
        Some(false)
    );
    let Some(Data::VirtualList(rows)) = published.get("rows") else {
        anyhow::bail!("published rows must be a Data::VirtualList");
    };
    let Some(Data::VirtualList(related_rows)) = published.get("related_rows") else {
        anyhow::bail!("published related_rows must be a Data::VirtualList");
    };
    assert_eq!(rows.len(), 520);
    assert_eq!(related_rows.len(), 520);
    assert_eq!(
        related_rows.field(0, "id").and_then(|value| value.as_i64()),
        Some(anchor_id.0 as i64)
    );
    assert!(
        rows.field(0, "date_fmt")
            .and_then(|value| value
                .get("compact")
                .and_then(Data::as_str)
                .map(str::to_owned))
            .is_some(),
        "lazy date_fmt must format on demand for visible rows"
    );

    // Scramble Mode stays backed by the full zero-copy VirtualList as well.
    mail.handle(tests::data(json!({"action": "toggle_scramble"})))?;
    let scrambled = mail.publish_data()?;
    assert_eq!(
        scrambled.get("scrambled").and_then(Data::as_bool),
        Some(true)
    );
    let Some(Data::VirtualList(scrambled_rows)) = scrambled.get("rows") else {
        anyhow::bail!("scrambled rows must remain a Data::VirtualList");
    };
    assert_eq!(scrambled_rows.len(), 520);

    // Render the real Moonmail Luau shell against the VirtualList payload and
    // verify scoped ui.list scrolling works without errors or full view() reruns.
    mail.handle(tests::data(json!({"action": "toggle_scramble"})))?;
    mail.handle(tests::data(
        json!({"action": "layout", "value": "mailmate"}),
    ))?;
    let published = mail.publish_data()?;
    let list_key = published
        .get("list_key")
        .and_then(Data::as_str)
        .context("missing list_key")?
        .to_owned();
    let list_id = format!("messages-{list_key}");

    let mut workspace = tests::ui_workspace()?;
    workspace.set_host("mail", published);
    assert!(
        workspace.problems().is_empty(),
        "shell rendered problems with VirtualList: {:?}",
        workspace.problems()
    );
    let initial_list = workspace
        .list("shell", &list_id)
        .context("missing messages ui.list in shell view")?;
    assert_eq!(initial_list.count, 520);
    assert_eq!(
        initial_list.scrollbar,
        moonframe::moonframe_core::ListScrollbar::Always
    );
    let views_before_scroll = workspace.views_run();

    workspace.set_list_window(
        "shell",
        &list_id,
        moonframe::moonframe_core::ListWindow {
            start: 300,
            len: 20,
        },
    );
    assert!(
        workspace.problems().is_empty(),
        "scoped scroll rendered problems: {:?}",
        workspace.problems()
    );
    assert_eq!(
        workspace.views_run(),
        views_before_scroll,
        "scrolling ui.list must evaluate rows in place without re-running shell view()"
    );
    let scrolled_list = workspace
        .list("shell", &list_id)
        .context("missing messages ui.list after scoped scroll")?;
    assert_eq!(scrolled_list.start, 300);
    assert_eq!(scrolled_list.rows.len(), 20);
    let scrolled_tree = format!("{:?}", scrolled_list.rows);
    assert!(
        scrolled_tree.contains("Heavy #220"),
        "expected row 301 (Heavy #220 in date-desc order) in scrolled window"
    );
    Ok(())
}

#[test]
fn opening_next_email_keeps_previous_reader_and_correspondence_until_loaded() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let blobs = FileBlobs::new(dir.path());
    let parser = moonmail_mime::StalwartParser::default();

    let first_raw = concat!(
        "From: alice@example.org\r\n",
        "To: you@example.com\r\n",
        "Subject: First HTML mail\r\n",
        "Message-ID: <first@example.org>\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<html><body><p>First body</p></body></html>"
    );
    let second_raw = concat!(
        "From: bob@example.org\r\n",
        "To: you@example.com\r\n",
        "Subject: Second HTML mail\r\n",
        "Message-ID: <second@example.org>\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<html><body><p>Second body</p></body></html>"
    );
    let first_id = archive.ingest(
        &parser,
        &blobs,
        moonmail_store::IncomingMessage {
            account: "you@example.com",
            mailbox: inbox,
            origin: "smooth:1",
            epoch: 0,
            uid: Some(1),
            seen: true,
            starred: false,
            received_at: 1_700_000_000,
            raw: first_raw.as_bytes(),
        },
    )?;
    let second_id = archive.ingest(
        &parser,
        &blobs,
        moonmail_store::IncomingMessage {
            account: "you@example.com",
            mailbox: inbox,
            origin: "smooth:2",
            epoch: 0,
            uid: Some(2),
            seen: true,
            starred: false,
            received_at: 1_700_000_060,
            raw: second_raw.as_bytes(),
        },
    )?;
    drop(archive);

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.preferences.reader_renderer = crate::reader_backend::Renderer::Native;
    mail.start_background();

    // Load first email + its correspondence completely.
    mail.select(first_id, true)?;
    wait(&mut mail, |mail| {
        Ok(mail
            .loaded_selected
            .as_ref()
            .is_some_and(|d| d.summary.id == first_id)
            && mail.related_page()?.is_some())
    })?;
    let initial = mail.publish_data()?;
    assert_eq!(
        initial
            .get("reader_selected")
            .and_then(|v| v.get("summary"))
            .and_then(|v| v.get("id"))
            .and_then(Data::as_i64),
        Some(first_id.0 as i64)
    );
    assert_eq!(
        initial
            .get("reader_selected")
            .and_then(|v| v.get("html"))
            .and_then(Data::as_bool),
        Some(true)
    );
    let initial_rev = mail.reader_revision;

    // Click second email, then immediately publish BEFORE polling workers:
    // reader_selected and related_rows MUST keep first email intact (no blanking).
    mail.select(second_id, true)?;
    let mid = mail.publish_data()?;
    assert_eq!(
        mid.get("anchor").and_then(Data::as_i64),
        Some(second_id.0 as i64),
        "anchor updates immediately so the clicked row highlights on Frame 0"
    );
    assert_eq!(
        mid.get("reader_selected")
            .and_then(|v| v.get("summary"))
            .and_then(|v| v.get("id"))
            .and_then(Data::as_i64),
        Some(first_id.0 as i64),
        "reader must stay on the previous email instead of flashing a blank stub"
    );
    assert_eq!(
        mid.get("reader_selected")
            .and_then(|v| v.get("html"))
            .and_then(Data::as_bool),
        Some(true),
        "reader html flag must not flip to false before the new document is ready"
    );
    assert_eq!(
        mid.get("related_loading").and_then(Data::as_bool),
        Some(false),
        "correspondence must keep the previous list visible instead of flashing Loading…"
    );
    let Some(Data::VirtualList(mid_related)) = mid.get("related_rows") else {
        anyhow::bail!("missing related_rows VirtualList during transition");
    };
    assert_eq!(mid_related.len(), 1);
    assert_eq!(
        mid_related.field(0, "id").and_then(|v| v.as_i64()),
        Some(first_id.0 as i64)
    );

    // Once workers finish, both reader and correspondence swap atomically to the second email.
    wait(&mut mail, |mail| {
        Ok(mail
            .loaded_selected
            .as_ref()
            .is_some_and(|d| d.summary.id == second_id)
            && mail.related_page()?.is_some())
    })?;
    let after = mail.publish_data()?;
    assert!(mail.reader_revision > initial_rev);
    assert_eq!(
        after
            .get("reader_selected")
            .and_then(|v| v.get("summary"))
            .and_then(|v| v.get("id"))
            .and_then(Data::as_i64),
        Some(second_id.0 as i64)
    );
    assert_eq!(
        after
            .get("reader_selected")
            .and_then(|v| v.get("html"))
            .and_then(Data::as_bool),
        Some(true)
    );
    let Some(Data::VirtualList(after_related)) = after.get("related_rows") else {
        anyhow::bail!("missing related_rows VirtualList after load");
    };
    assert_eq!(after_related.len(), 1);
    assert_eq!(
        after_related.field(0, "id").and_then(|v| v.as_i64()),
        Some(second_id.0 as i64)
    );
    Ok(())
}

#[test]
fn flagged_and_selected_rows_use_custom_flag_icon_and_selection_tiers() -> Result<()> {
    let flag_svg = crate::AppAssets::get("icons/app-flag.svg")
        .context("custom app-flag.svg icon must be embedded in AppAssets")?;
    let flag_svg_text = std::str::from_utf8(&flag_svg.data)?;
    assert!(flag_svg_text.contains("fill=\"currentColor\""));
    assert!(flag_svg_text.contains("<path"));

    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let blobs = FileBlobs::new(dir.path());
    let parser = moonmail_mime::StalwartParser::default();

    let first_raw = concat!(
        "From: alice@example.org\r\n",
        "To: you@example.com\r\n",
        "Subject: Flagged selected row\r\n",
        "Message-ID: <flag-1@example.org>\r\n\r\n",
        "Body 1"
    );
    let second_raw = concat!(
        "From: alice@example.org\r\n",
        "To: you@example.com\r\n",
        "Subject: Flagged unselected row\r\n",
        "Message-ID: <flag-2@example.org>\r\n\r\n",
        "Body 2"
    );
    let first_id = archive.ingest(
        &parser,
        &blobs,
        moonmail_store::IncomingMessage {
            account: "you@example.com",
            mailbox: inbox,
            origin: "flag:1",
            epoch: 0,
            uid: Some(1),
            seen: false,
            starred: true,
            received_at: 1_700_000_000,
            raw: first_raw.as_bytes(),
        },
    )?;
    let _second_id = archive.ingest(
        &parser,
        &blobs,
        moonmail_store::IncomingMessage {
            account: "you@example.com",
            mailbox: inbox,
            origin: "flag:2",
            epoch: 0,
            uid: Some(2),
            seen: true,
            starred: true,
            received_at: 1_700_000_060,
            raw: second_raw.as_bytes(),
        },
    )?;
    drop(archive);

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.start_background();
    mail.handle(tests::data(
        json!({"action": "layout", "value": "mailmate"}),
    ))?;
    mail.select(first_id, true)?;
    wait(&mut mail, |mail| {
        Ok(mail
            .loaded_selected
            .as_ref()
            .is_some_and(|d| d.summary.id == first_id)
            && mail.related_page()?.is_some())
    })?;

    let published = mail.publish_data()?;
    let list_key = published
        .get("list_key")
        .and_then(Data::as_str)
        .context("missing list_key")?
        .to_owned();
    let list_id = format!("messages-{list_key}");

    let mut workspace = tests::ui_workspace()?;
    workspace.set_host("mail", published);
    assert!(
        workspace.problems().is_empty(),
        "shell rendered problems: {:?}",
        workspace.problems()
    );

    let shell_tree = format!("{:?}", workspace.shell().view());
    assert!(
        !shell_tree.contains('⚑'),
        "table view must not render Unicode flag emoji/glyph ⚑"
    );
    assert!(
        shell_tree.contains("app-flag"),
        "table header must render custom app-flag vector icon"
    );

    let flag_normal = format!("light: {}, dark: {}", 0xdc26_26ff_u32, 0xef44_44ff_u32);
    let flag_selected = format!("light: {}, dark: {}", 0xff6b_6bff_u32, 0xff6b_6bff_u32);
    let white_text = format!("light: {}, dark: {}", 0xffff_ffff_u32, 0xffff_ffff_u32);

    let primary_list = workspace
        .list("shell", &list_id)
        .context("missing primary messages ui.list")?;
    let primary_tree = format!("{:?}", primary_list.rows);
    assert!(primary_tree.contains("mail-table-row-primary-selected"));
    assert!(primary_tree.contains("app-flag"));
    assert!(primary_tree.contains(&flag_selected));
    assert!(primary_tree.contains(&flag_normal));
    assert!(primary_tree.contains(&white_text));

    let related_list = workspace
        .list("shell", "related-pairs-date-false")
        .context("missing correspondence ui.list")?;
    let related_tree = format!("{:?}", related_list.rows);
    assert!(
        !related_tree.contains("mail-table-row-primary-selected"),
        "correspondence rows must keep soft blue selection rather than bright primary selection"
    );

    // Card view (Apple Mail layout) also renders custom app-flag icons and selected colors.
    mail.handle(tests::data(json!({"action": "layout", "value": "mail"})))?;
    let card_published = mail.publish_data()?;
    let card_list_key = card_published
        .get("list_key")
        .and_then(Data::as_str)
        .context("missing card list_key")?
        .to_owned();
    let card_list_id = format!("mail-cards-{card_list_key}");
    workspace.set_host("mail", card_published);
    assert!(workspace.problems().is_empty());
    let card_list = workspace
        .list("shell", &card_list_id)
        .context("missing mail-cards ui.list")?;
    let card_tree = format!("{:?}", card_list.rows);
    assert!(card_tree.contains("mail-card-row-selected"));
    assert!(card_tree.contains("app-flag"));
    assert!(card_tree.contains(&flag_selected));
    assert!(card_tree.contains(&flag_normal));
    Ok(())
}

#[test]
fn a_background_write_reads_the_page_on_a_worker_and_a_click_overrides_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let other = archive.mailbox("you@example.com", "Other")?;
    for n in 1..=3 {
        add(&mut archive, dir.path(), inbox, n, "\r\nBody")?;
    }
    let elsewhere = add(&mut archive, dir.path(), other, 10, "\r\nBody")?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.start_background();
    mail.query.mailbox = Some(inbox);
    mail.refresh()?;
    assert_eq!(mail.page.rows.len(), 3);

    // Sync writes on another connection; the tick does not scan the folder.
    add(&mut archive, dir.path(), inbox, 4, "\r\nBody")?;
    assert!(mail.refresh_in_background()?, "the page is queued");
    assert_eq!(
        mail.page.rows.len(),
        3,
        "the page is read off the UI thread"
    );
    wait(&mut mail, |mail| Ok(mail.page.rows.len() == 4))?;
    // The Inbox unread count comes from the worker with the list counts.
    wait(&mut mail, |mail| {
        Ok(mail.snapshot()?["inbox_unread"] == json!(4))
    })?;

    // A click after the request wins over the late background page.
    mail.refresh_in_background()?;
    mail.query.mailbox = Some(other);
    mail.refresh()?;
    let deadline = Instant::now() + Duration::from_millis(300);
    while Instant::now() < deadline {
        mail.poll_background()?;
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        mail.page.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
        [elsewhere]
    );
    Ok(())
}
