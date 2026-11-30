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
fn wait(mail: &mut Mail, mut done: impl FnMut(&Mail) -> Result<bool>) -> Result<()> {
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

    mail.select(small, true)?;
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

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let bg_stop = std::sync::Arc::clone(&stop);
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

    let mut mail = Mail::new(dir.path().to_owned(), true);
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
