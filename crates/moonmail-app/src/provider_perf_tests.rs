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

/// Poll the worker and the inspection thread, as ticks do, until `done`.
pub(super) fn wait(mail: &mut Mail, mut done: impl FnMut(&Mail) -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(mail)? {
        anyhow::ensure!(Instant::now() < deadline, "background work did not arrive");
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

    mail.count_scope()?;
    wait(&mut mail, |mail| {
        Ok(mail
            .sidebar_mailboxes()?
            .iter()
            .any(|folder| folder.id == inbox && folder.unread == 1)
            && mail.boxes.counts_current(mail.counts_generation))
    })?;
    let generation = mail.counts_generation;
    mail.select(small, true)?;
    assert_eq!(
        mail.counts_generation, generation,
        "opening unread mail used the cache"
    );
    assert_eq!(mail.inbox_count()?, 0);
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
    wait(&mut mail, |mail| {
        Ok(mail.boxes.counts_current(mail.counts_generation))
    })?;
    let generation = mail.counts_generation;
    mail.select(first, true)?;
    assert_eq!(mail.counts_generation, generation);
    let counts = mail.snapshot()?["scope_count"].clone();
    assert_eq!(counts["total"], 1);
    assert_eq!(counts["unread"], 1);
    mail.set_search("Synthetic".to_owned(), None, true)?;
    wait(&mut mail, |mail| {
        Ok(mail.boxes.counts_current(mail.counts_generation))
    })?;
    assert_eq!(mail.snapshot()?["scope_count"]["total"], 3);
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
