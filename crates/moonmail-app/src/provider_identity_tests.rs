use super::{tests::data, *};

#[test]
fn account_selection_preserves_content_and_freezes_the_selected_sender() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for email in ["you@example.com", "work@example.org"] {
        Account::fastmail(email)?.save(dir.path())?;
    }
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    let mut identity = moonmail_store::Identity {
        id: "work-alias".into(),
        account: "work@example.org".into(),
        name: "Work team".into(),
        address: "team@example.org".into(),
        reply_to: "replies@example.org".into(),
        signature: "Configured signature".into(),
        ..Default::default()
    };
    let identity_to_save = identity.clone();
    mail.write_high("test_save_identity", move |archive| {
        archive.save_identity(&identity_to_save)
    })?;
    mail.handle(data(json!({"action":"compose"})))?;
    let mut original = mail.draft.clone().context("missing draft")?;
    original.recipients = "peer@example.org".into();
    original.cc = "copy@example.org".into();
    original.bcc = "hidden@example.org".into();
    original.subject = "Account selection".into();
    original.body = "Hand-edited body and signature".into();
    original.reply_id = "parent@example.org".into();
    original.references = vec!["ancestor@example.org".into()];
    let original_to_save = original.clone();
    mail.write_high("test_save_draft", move |archive| {
        archive.save_draft(&original_to_save)
    })?;
    mail.handle(data(json!({"action":"draft_open","id":original.id})))?;
    let file = dir.path().join("synthetic.txt");
    std::fs::write(&file, b"Synthetic attachment")?;
    mail.handle(data(
        json!({"action":"draft_attach","id":original.id,"paths":[file]}),
    ))?;
    original = mail.draft.clone().context("missing attached draft")?;
    for event in [
        json!({"action":"draft_account","id":"stale","account":"work@example.org"}),
        json!({"action":"draft_account","id":original.id,"account":"missing@example.org"}),
        json!({"action":"draft_account","id":original.id,"account":"you@example.com","identity":identity.id}),
    ] {
        assert!(mail.handle(data(event)).is_err());
        assert_eq!(serde_json::to_value(&mail.draft)?, json!(original));
        assert_eq!(
            serde_json::to_value(mail.archive()?.draft(&original.id)?)?,
            json!(original)
        );
    }
    mail.handle(data(json!({"action":"draft_account","id":original.id,"account":identity.account,"identity":identity.id})))?;
    let mut expected = original.clone();
    expected.account = identity.account.clone();
    expected.identity = Some(identity.clone());
    assert_eq!(serde_json::to_value(&mail.draft)?, json!(expected));
    assert!(
        mail.snapshot()?["from_accounts"]
            .as_array()
            .context("choices")?
            .iter()
            .any(|choice| choice["identity"] == identity.id && choice["current"] == true)
    );
    // Editing or deleting configuration never changes the frozen draft sender,
    // and the menu must not check a row that now represents a different sender.
    identity.address = "changed@example.org".into();
    let identity_to_save = identity.clone();
    mail.write_high("test_save_identity", move |archive| {
        archive.save_identity(&identity_to_save)
    })?;
    assert!(
        mail.snapshot()?["from_accounts"]
            .as_array()
            .context("choices")?
            .iter()
            .all(|choice| choice["current"] == false)
    );
    let del_account = identity.account.clone();
    let del_id = identity.id.clone();
    mail.write_high("test_delete_identity", move |archive| {
        archive.delete_identity(&del_account, &del_id)
    })?;
    drop(mail);
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.handle(data(json!({"action":"draft_open","id":expected.id})))?;
    assert_eq!(serde_json::to_value(&mail.draft)?, json!(expected));
    Account::remove(dir.path(), &expected.account)?;
    assert!(
        mail.handle(data(json!({"action":"queue_only","id":expected.id})))
            .is_err()
    );
    assert!(mail.archive()?.outbox()?.is_empty());
    Account::fastmail(&expected.account)?.save(dir.path())?;
    mail.handle(data(json!({"action":"queue_only","id":expected.id})))?;
    let item = mail.archive()?.outbox()?.remove(0);
    assert_eq!(item.account, "work@example.org");
    assert_eq!(item.sender, "team@example.org");
    let raw = FileBlobs::new(dir.path()).get(&item.blob)?;
    let mime = String::from_utf8(raw)?;
    assert!(
        mime.lines()
            .any(|line| line.starts_with("From:") && line.contains("team@example.org"))
    );
    assert!(
        mime.lines()
            .any(|line| line.starts_with("Reply-To:") && line.contains("replies@example.org"))
    );
    Ok(())
}

#[test]
fn legacy_blank_account_requires_an_explicit_from_selection() -> Result<()> {
    let dir = tempfile::tempdir()?;
    Account::fastmail("you@example.com")?.save(dir.path())?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    let draft = Draft {
        id: "legacy".into(),
        recipients: "peer@example.org".into(),
        ..Default::default()
    };
    let draft_to_save = draft.clone();
    mail.write_high("test_save_draft", move |archive| {
        archive.save_draft(&draft_to_save)
    })?;
    mail.handle(data(json!({"action":"draft_open","id":draft.id})))?;
    assert!(
        mail.handle(data(json!({"action":"queue_only","id":draft.id})))
            .is_err()
    );
    assert!(mail.archive()?.outbox()?.is_empty());
    mail.handle(data(
        json!({"action":"draft_account","id":draft.id,"account":"you@example.com"}),
    ))?;
    mail.handle(data(json!({"action":"queue_only","id":draft.id})))?;
    assert_eq!(mail.archive()?.outbox()?[0].account, "you@example.com");
    Ok(())
}

#[test]
fn identity_events_are_account_and_draft_bound_and_signatures_do_not_rewrite_edits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    let identity = mail.identity_new_id.clone();
    let event = json!({"action":"identity_save","id":identity,"account":"you@example.com","name":"You at work","address":"work@example.org","reply_to":"reply@example.org","signature":"You\nWork team"});
    mail.handle(data(event.clone()))?;
    mail.handle(data(event))?;
    assert_eq!(mail.archive()?.identities("you@example.com")?.len(), 1);
    assert_ne!(mail.identity_new_id, identity);
    mail.handle(data(
        json!({"action":"identity_default","id":identity,"account":"you@example.com"}),
    ))?;
    mail.handle(data(json!({"action":"compose"})))?;
    let draft = mail.draft.clone().context("missing draft")?;
    assert_eq!(draft.sender(), "work@example.org");
    assert_eq!(draft.body.matches("Work team").count(), 1);
    mail.handle(data(json!({"action":"draft","id":draft.id,"field":"body","value":"Hand-edited signature and text"})))?;
    mail.handle(data(json!({"action":"draft_open","id":draft.id})))?;
    mail.handle(data(
        json!({"action":"draft_identity","id":draft.id,"identity":""}),
    ))?;
    assert_eq!(
        mail.draft.as_ref().context("missing draft")?.body,
        "Hand-edited signature and text"
    );
    assert!(
        mail.handle(data(
            json!({"action":"draft_identity","id":"stale","identity":identity})
        ))
        .is_err()
    );
    mail.handle(data(
        json!({"action":"draft_identity","id":draft.id,"identity":identity}),
    ))?;
    mail.handle(data(json!({"action":"draft_signature","id":draft.id})))?;
    assert!(
        mail.draft
            .as_ref()
            .context("missing draft")?
            .body
            .ends_with("Hand-edited signature and text")
    );
    assert!(
        mail.handle(data(
            json!({"action":"identity_delete","id":identity,"account":"other@example.org"})
        ))
        .is_err()
    );
    mail.handle(data(
        json!({"action":"identity_delete","id":identity,"account":"you@example.com"}),
    ))?;
    mail.handle(data(
        json!({"action":"draft","id":draft.id,"field":"recipients","value":"peer@example.org"}),
    ))?;
    mail.handle(data(json!({"action":"queue_only","id":draft.id})))?;
    let item = mail.archive()?.outbox()?.remove(0);
    assert_eq!(item.sender, "work@example.org");
    assert_eq!(item.sent_status, "pending");
    Ok(())
}

#[test]
fn address_pattern_sets_reply_from_and_appears_in_from_menu() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut account = Account::fastmail("fabien@pen.so")?;
    account.name = "Fabien Penso".into();
    account.address_pattern = r"*@pen\.so".into();
    account.save(dir.path())?;
    let mut mail = Mail::new(dir.path().to_owned(), false);
    mail.initialize()?;
    let stored = moonmail_store::StoredMime::prepare(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        b"From: Bob <bob@example.org>\r\nTo: github@pen.so, carol@example.org\r\nCc: ops@pen.so, dave@example.org\r\nMessage-ID: <p1@example.org>\r\nSubject: Deploy\r\n\r\nReady?",
    )?;
    let msg_id = mail.write_high("ingest_pattern_msg", move |archive| {
        let inbox = archive.mailbox("fabien@pen.so", "INBOX")?;
        archive.ingest_stored_with_keywords(
            moonmail_store::IncomingMessage {
                account: "fabien@pen.so",
                mailbox: inbox,
                origin: "p1",
                epoch: 0,
                uid: None,
                seen: true,
                starred: false,
                received_at: 1,
                raw: stored,
            },
            &[],
        )
    })?;
    mail.select(msg_id, false)?;
    mail.handle(data(json!({"action":"reply_all"})))?;
    let draft = mail.draft.clone().context("missing reply draft")?;
    assert_eq!(draft.account, "fabien@pen.so");
    assert_eq!(draft.sender(), "github@pen.so");
    assert_eq!(
        draft.identity.as_ref().context("missing identity")?.name,
        "Fabien Penso"
    );
    assert_eq!(
        draft.recipients,
        "\"Bob\" <bob@example.org>, carol@example.org"
    );
    assert_eq!(draft.cc, "dave@example.org");

    // The From menu displays and checks the pattern-matched sender, and re-selecting it succeeds.
    let choices = mail.snapshot()?["from_accounts"]
        .as_array()
        .context("missing choices")?
        .clone();
    assert!(choices.iter().any(|choice| {
        choice["account"] == "fabien@pen.so"
            && choice["identity"] == "pattern:github@pen.so"
            && choice["label"] == "Fabien Penso <github@pen.so>"
            && choice["current"] == true
    }));
    mail.handle(data(json!({
        "action": "draft_account",
        "id": draft.id,
        "account": "fabien@pen.so",
        "identity": "pattern:github@pen.so"
    })))?;
    assert_eq!(
        mail.draft.as_ref().context("missing draft")?.sender(),
        "github@pen.so"
    );

    // Queuing freezes the matched From header and envelope sender under the owning account.
    mail.handle(data(json!({"action":"queue_only","id":draft.id})))?;
    let item = mail.archive()?.outbox()?.remove(0);
    assert_eq!(item.account, "fabien@pen.so");
    assert_eq!(item.sender, "github@pen.so");
    let raw = FileBlobs::new(dir.path()).get(&item.blob)?;
    let mime = String::from_utf8(raw)?;
    assert!(
        mime.lines().any(|line| line.starts_with("From:")
            && line.contains("github@pen.so")
            && line.contains("Fabien Penso")),
        "{mime}"
    );

    // Mailing list message with X-Delivered-To picks the delivered alias on Reply to List.
    let stored_list = moonmail_store::StoredMime::prepare(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        b"From: Clara <clara@example.org>\r\nTo: dev@lists.example.org\r\nList-Post: <mailto:dev@lists.example.org>\r\nX-Delivered-To: rust-list@pen.so\r\nDelivered-To: fabien@pen.so\r\nMessage-ID: <l1@example.org>\r\nSubject: Release\r\n\r\nShip it",
    )?;
    let list_id = mail.write_high("ingest_list_msg", move |archive| {
        let inbox = archive.mailbox("fabien@pen.so", "INBOX")?;
        archive.ingest_stored_with_keywords(
            moonmail_store::IncomingMessage {
                account: "fabien@pen.so",
                mailbox: inbox,
                origin: "l1",
                epoch: 0,
                uid: None,
                seen: true,
                starred: false,
                received_at: 2,
                raw: stored_list,
            },
            &[],
        )
    })?;
    mail.select(list_id, false)?;
    mail.handle(data(json!({"action":"reply_list"})))?;
    let list_draft = mail.draft.clone().context("missing list reply draft")?;
    assert_eq!(list_draft.sender(), "rust-list@pen.so");
    assert_eq!(list_draft.recipients, "dev@lists.example.org");
    Ok(())
}
