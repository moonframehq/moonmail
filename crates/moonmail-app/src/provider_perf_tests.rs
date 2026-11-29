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

/// Poll background workers and inspection thread, as ticks do, until `done`.
fn wait(mail: &mut Mail, mut done: impl FnMut(&Mail) -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(mail)? {
        anyhow::ensure!(Instant::now() < deadline, "background work did not arrive");
        mail.poll_search_indexer();
        mail.poll_background()?;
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
