use {
    super::*,
    crate::provider::tests::data,
    std::time::{Duration, Instant},
};

fn fixture(name: &str) -> Result<Vec<u8>> {
    Ok(std::fs::read(format!(
        "{}/../../fixtures/crypto/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))?)
}

fn mail_with(raw: &[u8]) -> Result<(tempfile::TempDir, Mail, MessageId)> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let id = archive.ingest(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        moonmail_store::IncomingMessage {
            account: "you@example.com",
            mailbox: inbox,
            origin: "security",
            epoch: 0,
            uid: None,
            seen: true,
            starred: false,
            received_at: 1,
            raw,
        },
    )?;
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    mail.reader_dir = Some(tempfile::tempdir_in(dir.path())?);
    Ok((dir, mail, id))
}

fn settle(mail: &mut Mail) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while mail.security.job.is_some() || mail.security.protect.is_some() {
        anyhow::ensure!(Instant::now() < deadline, "security worker timed out");
        mail.poll_security()?;
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// Every file under `dir`, so tests can prove content never reached disk.
fn disk_contains(dir: &std::path::Path, needle: &[u8]) -> Result<bool> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            if disk_contains(&path, needle)? {
                return Ok(true);
            }
        } else if std::fs::read(&path)?
            .windows(needle.len())
            .any(|w| w == needle)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(target_os = "macos")]
#[test]
fn signed_mail_shows_status_and_unwrapped_content_stays_in_memory() -> Result<()> {
    let raw = fixture("smime-opaque.eml")?;
    let (dir, mut mail, id) = mail_with(&raw)?;
    mail.select(id, true)?;
    assert!(mail.security.snapshot()["checking"] == json!(true));
    settle(&mut mail)?;
    let snapshot = mail.security.snapshot();
    // The synthetic CA is not a system anchor, so the app reports it honestly.
    assert_eq!(snapshot["verdict"], json!("untrusted"), "{snapshot}");
    assert_eq!(snapshot["in_memory"], json!(true));
    let shown = mail
        .security
        .view(mail.selected.as_ref().context("no selection")?);
    assert!(shown.is_some_and(|detail| detail.text.contains("Synthetic signed body.")));
    // The native document holds it; no WebKit reader file was written.
    assert!(mail.html_url.is_empty() && mail.plain_url.is_empty());
    assert!(!disk_contains(dir.path(), b"Synthetic signed body.")?);
    // The stored original is untouched.
    let blob = mail.archive()?.message_blob(id)?;
    assert_eq!(FileBlobs::new(dir.path()).get(&blob)?, raw);
    mail.clear_reader();
    assert!(!mail.security.in_memory());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn encrypted_mail_waits_for_decrypt_and_reports_a_missing_key() -> Result<()> {
    let (_dir, mut mail, id) = mail_with(&fixture("smime-encrypted.eml")?)?;
    mail.select(id, true)?;
    settle(&mut mail)?;
    let snapshot = mail.security.snapshot();
    assert_eq!(snapshot["encrypted"], json!(true));
    assert_eq!(snapshot["can_decrypt"], json!(true));
    assert_eq!(snapshot["label"], json!("Encrypted with S/MIME"));
    assert!(mail.security.opened.is_none());
    mail.handle(data(json!({"action":"reader_decrypt","message":id})))?;
    settle(&mut mail)?;
    // No keychain holds the synthetic recipient key.
    assert!(!mail.security.error.is_empty());
    assert!(mail.security.opened.is_none());
    Ok(())
}

#[test]
fn plain_mail_has_no_security_notice_and_no_worker() -> Result<()> {
    let (_dir, mut mail, id) =
        mail_with(b"From: a@example.org\r\nSubject: Hi\r\n\r\nPlain body\r\n")?;
    mail.select(id, true)?;
    assert!(mail.security.job.is_none());
    assert_eq!(mail.security.snapshot()["protected"], json!(false));
    Ok(())
}

fn fake_protect(
    raw: &[u8],
    _: &str,
    _: &[String],
    protection: Protection,
) -> std::result::Result<Vec<u8>, String> {
    if protection.encrypt {
        return Err("no key for peer@example.org".into());
    }
    let mut out = b"X-Test-Signed: yes\r\n".to_vec();
    out.extend_from_slice(raw);
    Ok(out)
}

#[test]
fn protection_happens_before_freezing_and_failures_queue_nothing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    let archive = Archive::open(dir.path())?;
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    mail.security.test_protect = Some(fake_protect);
    mail.handle(data(json!({"action":"compose"})))?;
    let id = mail.draft.as_ref().context("missing draft")?.id.clone();
    mail.handle(data(
        json!({"action":"draft","id":id,"field":"recipients","value":"peer@example.org"}),
    ))?;
    // Either protocol goes through the same path; a build without gpg has
    // only S/MIME.
    let protocol = if cfg!(feature = "openpgp") {
        "openpgp"
    } else {
        "smime"
    };
    mail.handle(data(
        json!({"action":"draft_protection","id":id,"field":"protocol","value":protocol}),
    ))?;
    let choice = mail.security.draft_snapshot(mail.draft.as_ref());
    assert_eq!(choice["protocol"], json!(protocol));
    assert_eq!(choice["sign"], json!(true));

    // Encryption fails: nothing is queued and the draft stays open.
    mail.handle(data(
        json!({"action":"draft_protection","id":id,"field":"encrypt"}),
    ))?;
    mail.handle(data(json!({"action":"queue_only","id":id})))?;
    settle(&mut mail)?;
    assert!(
        mail.error.contains("no key for peer@example.org"),
        "{}",
        mail.error
    );
    assert_eq!(mail.archive()?.outbox_count()?, 0);
    assert!(mail.draft.is_some());

    // Signing succeeds: the Outbox blob is the protected message itself.
    mail.error.clear();
    mail.handle(data(
        json!({"action":"draft_protection","id":id,"field":"encrypt"}),
    ))?;
    mail.handle(data(json!({"action":"queue_only","id":id})))?;
    settle(&mut mail)?;
    assert!(mail.error.is_empty(), "{}", mail.error);
    let item = mail.archive()?.outbox()?.remove(0);
    let frozen = FileBlobs::new(dir.path()).get(&item.blob)?;
    assert!(frozen.starts_with(b"X-Test-Signed: yes\r\n"));
    assert!(mail.draft.is_none());
    Ok(())
}
