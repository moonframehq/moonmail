use {
    super::*,
    crate::provider::tests::data,
    std::time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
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
    while mail.security.job.is_some()
        || mail.security.protect.is_some()
        || mail.security.auxiliary.is_some()
    {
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

/// A detached signature's covered entity is what the reader shows, unless the
/// user turns that off and keeps the stored body in their own renderer.
#[cfg(target_os = "macos")]
#[test]
fn signed_mail_is_shown_from_the_covered_bytes_when_enabled() -> Result<()> {
    let raw = fixture("smime-signed.eml")?;
    for verified in [true, false] {
        let (dir, mut mail, id) = mail_with(&raw)?;
        mail.preferences.security.verified_rendering = verified;
        mail.select(id, true)?;
        settle(&mut mail)?;
        assert!(!mail.security.snapshot()["verdict"].is_null());
        let selected = mail.selected.clone().context("no selection")?;
        let shown = mail.security.view(&selected);
        assert_eq!(shown.is_some(), verified);
        assert_eq!(mail.security.in_memory(), verified);
        if let Some(shown) = shown {
            assert!(!shown.text.trim().is_empty());
            // The verified entity renders natively; no WebKit file is written.
            assert!(mail.html_url.is_empty() && mail.plain_url.is_empty());
        }
        drop(dir);
    }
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
    _: &crate::security_settings::SecuritySettings,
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
    mail.handle(data(
        json!({"action":"draft_protection","id":id,"field":"protocol","value":"openpgp"}),
    ))?;
    let choice = mail
        .security
        .draft_snapshot(mail.draft.as_ref(), &mail.preferences.security);
    assert_eq!(choice["protocol"], json!("openpgp"));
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

#[test]
fn hidden_deliveries_restore_only_their_own_recipients_and_protection() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().into(), true);
    let archive = Archive::open(dir.path())?;
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    mail.security.test_protect = Some(|raw, _, recipients, _, _| {
        if recipients == ["c@example.org"] {
            return Err("missing last hidden key".into());
        }
        Ok(raw.to_vec())
    });
    mail.preferences.security = serde_json::from_value(
        json!({"rules":[{"recipient":"*@example.org","protocol":"openpgp","encrypt":true}]}),
    )?;
    mail.handle(data(json!({"action":"compose"})))?;
    let id = mail.draft.as_ref().context("draft")?.id.clone();
    for (field, value) in [
        ("recipients", "a@example.org"),
        ("bcc", "b@example.org,c@example.org"),
    ] {
        mail.handle(data(
            json!({"action":"draft","id":id,"field":field,"value":value}),
        ))?;
    }
    mail.handle(data(json!({"action":"queue_only","id":id})))?;
    settle(&mut mail)?;
    assert!(mail.error.contains("missing last hidden key"));
    assert_eq!(mail.archive()?.outbox_count()?, 0);
    assert!(mail.archive()?.draft(&id)?.is_some());
    mail.error.clear();
    mail.security.test_protect = Some(|raw, _, recipients, protection, _| {
        assert!(protection.encrypt);
        assert_eq!(recipients.len(), 1);
        Ok(raw.to_vec())
    });
    mail.handle(data(json!({"action":"queue_only","id":id})))?;
    settle(&mut mail)?;
    let rows = mail.archive()?.outbox()?;
    assert_eq!(rows.len(), 3, "{}", mail.error);
    let mut ids = HashSet::new();
    for row in rows {
        assert!(ids.insert(row.rfc_id.clone().context("Message-ID")?));
        let bytes = FileBlobs::new(dir.path()).get(&row.blob)?;
        let body = String::from_utf8(bytes)?;
        assert!(!body.contains("b@example.org") && !body.contains("c@example.org"));
        mail.handle(data(json!({"action":"outbox_edit","id":row.id})))?;
        let draft = mail.draft.as_ref().context("restored draft")?;
        assert!(
            draft
                .protection
                .is_some_and(|p| p.encrypt && p.protocol == Some(Protocol::OpenPgp))
        );
        if row.recipients == ["a@example.org"] {
            assert!(draft.bcc.is_empty());
        } else {
            assert!(draft.recipients.is_empty());
            assert_eq!(draft.bcc, row.recipients[0]);
        }
        assert_eq!(
            Archive::open_read_only(dir.path())?
                .draft(&draft.id)?
                .as_ref(),
            Some(draft)
        );
    }
    Ok(())
}

#[test]
fn decrypted_text_is_searchable_and_quotable_without_persisting_the_body() -> Result<()> {
    let (dir,mut mail,id) = mail_with(b"From: Peer <peer@example.org>\r\nTo: you@example.com\r\nMessage-ID: <enc@example.org>\r\nSubject: Original\r\n\r\nsealed")?;
    mail.select(id, true)?;
    let mut opened = mail.loaded_selected()?;
    let needle = "privatelyrecoveredword";
    opened.text = needle.into();
    mail.security.report = SecurityReport {
        protocol: Some(Protocol::OpenPgp),
        encrypted: true,
        decrypted: true,
        ..Default::default()
    };
    mail.security.opened = Some(opened.clone());
    mail.handle(data(json!({"action":"reply"})))?;
    let draft = mail.draft.as_ref().context("reply")?;
    assert_eq!(draft.quote_blob.as_deref(), Some(opened.blob.as_str()));
    assert!(!draft.body.contains(needle));
    let draft_id = draft.id.clone();
    // The composer shows the quote the encrypted reply will carry.
    assert!(
        mail.snapshot()?["draft_quote"]
            .as_str()
            .is_some_and(|quote| quote.contains(&format!("> {needle}")))
    );
    assert!(
        mail.handle(data(
            json!({"action":"draft_protection","id":draft_id,"field":"encrypt"})
        ))
        .is_err()
    );
    mail.handle(data(json!({"action":"security_index","message":id})))?;
    settle(&mut mail)?;
    mail.handle(data(
        json!({"action":"search","value":format!("body:{needle}")}),
    ))?;
    assert_eq!(mail.page.rows.first().map(|r| r.id), Some(id));
    assert!(!disk_contains(dir.path(), needle.as_bytes())?);
    Ok(())
}

#[cfg(unix)]
#[test]
fn encrypted_reply_round_trip_keeps_recovered_quote_off_disk() -> Result<()> {
    use std::process::Command;
    let Ok(engine) = Gpg::discover() else {
        return Ok(());
    };
    // A child test gets its own GnuPG home, without changing the environment
    // used by concurrently running provider and credential tests.
    if std::env::var_os("MOONMAIL_QUOTE_TEST_CHILD").is_none() {
        let home = tempfile::Builder::new()
            .prefix("mm-quote")
            .tempdir_in("/tmp")?;
        for uid in ["Peer <peer@example.org>", "You <you@example.com>"] {
            let output = Command::new(engine.program())
                .arg("--homedir")
                .arg(home.path())
                .args([
                    "--batch",
                    "--pinentry-mode",
                    "loopback",
                    "--passphrase",
                    "",
                    "--quick-gen-key",
                    uid,
                    "default",
                    "default",
                    "never",
                ])
                .output()?;
            anyhow::ensure!(output.status.success(), "Could not create fixture key");
        }
        let output=Command::new(std::env::current_exe()?).env("GNUPGHOME",home.path()).env("MOONMAIL_QUOTE_TEST_CHILD","1").args(["--exact","provider::security::tests::encrypted_reply_round_trip_keeps_recovered_quote_off_disk","--nocapture"]).output()?;
        let _ = Command::new("gpgconf")
            .arg("--homedir")
            .arg(home.path())
            .args(["--kill", "gpg-agent"])
            .status();
        anyhow::ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return Ok(());
    }
    let raw=b"From: Peer <peer@example.org>\r\nTo: you@example.com\r\nMessage-ID: <original@example.org>\r\nSubject: Private\r\nContent-Type: text/plain\r\n\r\nconfidentialfixturetext\r\n";
    let protection = Protection {
        protocol: Some(Protocol::OpenPgp),
        sign: true,
        encrypt: true,
    };
    let sealed = moonmail_crypto::protect(
        raw,
        "peer@example.org",
        &["you@example.com".into()],
        protection,
        &engine,
        &engine,
    )?;
    let (dir, mut mail, id) = mail_with(&sealed)?;
    mail.select(id, true)?;
    settle(&mut mail)?;
    mail.handle(data(json!({"action":"reader_decrypt","message":id})))?;
    settle(&mut mail)?;
    mail.handle(data(json!({"action":"reply"})))?;
    mail.handle(data(json!({"action":"security_index","message":id})))?;
    settle(&mut mail)?;
    assert_eq!(mail.archive()?.encrypted_search_sources()?.len(), 1);
    // Simulate a fresh session. Only ciphertext references survived. Unlock
    // rebuilds text through the normal crypto worker and search path.
    mail.session_search = Default::default();
    mail.handle(data(
        json!({"action":"search","value":"body:confidentialfixturetext"}),
    ))?;
    assert!(mail.page.rows.is_empty());
    mail.handle(data(json!({"action":"security_unlock_search"})))?;
    settle(&mut mail)?;
    assert_eq!(mail.page.rows.first().map(|r| r.id), Some(id));
    mail.handle(data(json!({"action":"security_clear_search"})))?;
    settle(&mut mail)?;
    assert!(mail.page.rows.is_empty());
    assert!(mail.archive()?.encrypted_search_sources()?.is_empty());
    let draft = mail.draft.clone().context("reply")?;
    assert!(draft.quote_blob.is_some() && !draft.body.contains("confidentialfixturetext"));
    mail.handle(data(json!({"action":"queue_only","id":draft.id})))?;
    settle(&mut mail)?;
    let row = mail
        .archive()?
        .outbox()?
        .into_iter()
        .next()
        .with_context(|| mail.error.clone())?;
    let frozen = FileBlobs::new(dir.path()).get(&row.blob)?;
    let opened = moonmail_crypto::analyze(
        &frozen,
        &["you@example.com".into()],
        &AppleSmime::new(),
        &engine,
        true,
    )?;
    let body = moonmail_mime::MailparseParser.parse(&opened.content.context("reply content")?)?;
    assert!(
        body.text_body
            .context("quoted text")?
            .contains("> confidentialfixturetext")
    );
    assert!(!disk_contains(dir.path(), b"confidentialfixturetext")?);
    Ok(())
}

/// A rule that encrypts is recorded on the draft, which keeps it out of the
/// server's Drafts folder while it is still being written.
#[test]
fn rule_encryption_is_pinned_to_the_draft_and_never_uploaded() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().into(), true);
    let archive = Archive::open(dir.path())?;
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    mail.preferences.security = serde_json::from_value(
        json!({"rules":[{"recipient":"*@example.org","protocol":"openpgp","encrypt":true}]}),
    )?;
    mail.handle(data(json!({"action":"compose"})))?;
    let draft = mail.draft.clone().context("draft")?;
    assert!(draft.protection.is_none());
    mail.handle(data(
        json!({"action":"draft","id":draft.id,"field":"recipients","value":"a@example.org"}),
    ))?;
    let saved = Archive::open_read_only(dir.path())?
        .draft(&draft.id)?
        .context("saved draft")?;
    assert!(saved.protection.is_some_and(|p| p.encrypt));
    assert!(
        Archive::open(dir.path())?
            .dirty_draft(&saved.account, 0)?
            .is_none()
    );
    Ok(())
}
