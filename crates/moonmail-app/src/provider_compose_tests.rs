use {
    super::{tests::data, *},
    moonmail_core::MimeParser,
};

const LIST_MESSAGE: &str = "From: Clara <clara@example.org>\r\nTo: dev@lists.example.org\r\nSubject: Release plan\r\nMessage-ID: <plan@example.org>\r\nList-Post: <mailto:dev@lists.example.org>\r\nDelivered-To: you@example.com\r\n\r\nShall we ship on Friday?\r\n";

fn ingest(mail: &mut Mail, account: &str, origin: &str, raw: &str) -> Result<MessageId> {
    if mail.writer_handle.is_none() {
        let archive = Archive::open(&mail.root)?;
        mail.index = Some(crate::local::open_index(&mail.root, &archive)?);
        mail.attach_test_archive(archive)?;
    }
    let stored = moonmail_store::StoredMime::prepare(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(&mail.root),
        raw.as_bytes(),
    )?;
    let account = account.to_owned();
    let origin = origin.to_owned();
    mail.write_high("test_compose_ingest", move |archive| {
        let inbox = archive.mailbox(&account, "INBOX")?;
        archive.ingest_stored_with_keywords(
            moonmail_store::IncomingMessage {
                account: &account,
                mailbox: inbox,
                origin: &origin,
                epoch: 0,
                uid: None,
                seen: true,
                starred: false,
                received_at: 1,
                raw: stored,
            },
            &[],
        )
    })
}

fn selected(dir: &std::path::Path, raw: &str) -> Result<(Mail, MessageId)> {
    let mut mail = Mail::new(dir.to_owned(), true);
    let id = ingest(&mut mail, "you@example.com", "list", raw)?;
    mail.selected = Some(mail.archive()?.detail(id)?);
    Ok((mail, id))
}

#[test]
fn reply_to_list_goes_to_the_list_post_address_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut mail, _) = selected(dir.path(), LIST_MESSAGE)?;
    mail.handle(data(json!({"action":"reply_list"})))?;
    let draft = mail.draft.as_ref().context("missing list reply")?;
    assert_eq!(draft.recipients, "dev@lists.example.org");
    assert!(draft.cc.is_empty());
    assert_eq!(draft.subject, "Re: Release plan");
    assert_eq!(draft.reply_id, "plan@example.org");
    assert!(draft.body.contains("> Shall we ship on Friday?"));

    let dir = tempfile::tempdir()?;
    let plain = LIST_MESSAGE.replace("List-Post: <mailto:dev@lists.example.org>\r\n", "");
    let (mut mail, _) = selected(dir.path(), &plain)?;
    let error = mail
        .handle(data(json!({"action":"reply_list"})))
        .err()
        .context("a message without List-Post has no list to reply to")?;
    assert!(format!("{error:#}").contains("List-Post"), "{error:#}");
    assert_eq!(mail.archive()?.draft_count()?, 0);
    Ok(())
}

#[test]
fn forward_as_attachment_attaches_the_verified_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut mail, _) = selected(dir.path(), LIST_MESSAGE)?;
    mail.handle(data(json!({"action":"forward_attachment"})))?;
    let mut draft = mail.draft.clone().context("missing forward")?;
    assert_eq!(draft.subject, "Fwd: Release plan");
    assert!(draft.recipients.is_empty() && draft.reply_id.is_empty());
    assert_eq!(draft.attachments.len(), 1);
    assert_eq!(draft.attachments[0].name, "Release plan.eml");
    draft.recipients = "new@example.net".into();
    let (raw, envelope) = moonmail_network::prepare_message_with_attachments(
        &Account::fastmail("you@example.com")?,
        &draft,
        &FileBlobs::attachments(dir.path()),
    )?;
    assert_eq!(envelope, ["new@example.net"]);
    let text = String::from_utf8_lossy(&raw);
    assert!(text.contains("Content-Type: message/rfc822"), "{text}");
    assert!(
        text.contains(LIST_MESSAGE),
        "the original goes in byte for byte: {text}"
    );
    Ok(())
}

#[test]
fn redirect_queues_the_original_with_resent_headers_from_the_account() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut mail, _) = selected(dir.path(), LIST_MESSAGE)?;
    mail.handle(data(json!({"action":"redirect"})))?;
    let draft = mail.draft.clone().context("missing redirect")?;
    let source = draft.redirect.clone().context("not a redirect")?;
    assert_eq!(source.subject, "Release plan");
    assert_eq!(source.from, "clara@example.org");
    assert!(draft.body.is_empty(), "no signature goes into a redirect");
    // Subject and body edits are ignored; recipients are kept.
    for (field, value) in [
        ("body", "typed"),
        ("subject", "changed"),
        ("recipients", "Bea <bea@example.net>"),
        ("bcc", "hidden@example.net"),
    ] {
        mail.handle(data(
            json!({"action":"draft","id":draft.id,"field":field,"value":value}),
        ))?;
    }
    assert!(
        mail.handle(data(json!({"action":"draft_markdown","id":draft.id})))
            .is_err()
    );
    mail.handle(data(json!({"action":"queue_only","id":draft.id})))?;
    let item = mail
        .archive()?
        .outbox()?
        .into_iter()
        .next()
        .context("missing outbox item")?;
    assert_eq!(
        item.sender, "you@example.com",
        "the envelope sender is the account"
    );
    assert_eq!(item.recipients, ["bea@example.net", "hidden@example.net"]);
    assert_eq!(item.sent_status, "untracked");
    let raw = FileBlobs::new(dir.path()).get(&item.blob)?;
    let text = String::from_utf8_lossy(&raw);
    assert!(text.starts_with("Resent-Date: "), "{text}");
    assert!(
        text.contains("Resent-From: <you@example.com>\r\n"),
        "{text}"
    );
    assert!(
        text.contains("Resent-To: \"Bea\" <bea@example.net>\r\n"),
        "{text}"
    );
    assert!(
        !text.contains("hidden@") && !text.contains("Delivered-To"),
        "{text}"
    );
    assert!(
        text.ends_with(&LIST_MESSAGE.replace("Delivered-To: you@example.com\r\n", "")),
        "{text}"
    );
    Ok(())
}

#[test]
fn markdown_adds_an_html_alternative_and_keeps_the_text_as_typed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.handle(data(json!({"action":"compose"})))?;
    let id = mail.draft.as_ref().context("missing draft")?.id.clone();
    let body = "Hello **team**,\n\n- one\n- two\n";
    for (field, value) in [("recipients", "peer@example.org"), ("body", body)] {
        mail.handle(data(
            json!({"action":"draft","id":id,"field":field,"value":value}),
        ))?;
    }
    mail.handle(data(json!({"action":"draft_markdown","id":id})))?;
    let draft = mail.archive()?.draft(&id)?.context("saved draft")?;
    assert!(draft.markdown, "the mode is saved with the draft");
    let (raw, _) =
        moonmail_network::prepare_message(&Account::fastmail("you@example.com")?, &draft)?;
    let parsed = moonmail_mime::StalwartParser::default().parse(&raw)?;
    assert_eq!(
        parsed
            .text_body
            .context("missing text")?
            .replace("\r\n", "\n"),
        body
    );
    let html = parsed.html_body.context("missing HTML alternative")?;
    assert!(
        html.contains("<strong>team</strong>") && html.contains("<li>one</li>"),
        "{html}"
    );
    assert!(String::from_utf8_lossy(&raw).contains("multipart/alternative"));
    mail.handle(data(json!({"action":"draft_markdown","id":id})))?;
    let draft = mail.archive()?.draft(&id)?.context("saved draft")?;
    let (raw, _) =
        moonmail_network::prepare_message(&Account::fastmail("you@example.com")?, &draft)?;
    assert!(!String::from_utf8_lossy(&raw).contains("text/html"));
    Ok(())
}

#[test]
fn a_new_message_is_from_the_selected_mailboxs_account() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for email in ["you@example.com", "alice@example.org"] {
        Account::fastmail(email)?.save(dir.path())?;
    }
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    let id = ingest(&mut mail, "alice@example.org", "alice", LIST_MESSAGE)?;
    let inbox = mail.write_high("test_mailbox", |archive| {
        archive.mailbox("alice@example.org", "INBOX")
    })?;
    let from = |mail: &mut Mail, event: serde_json::Value| -> Result<String> {
        mail.handle(data(event))?;
        mail.handle(data(json!({"action":"compose"})))?;
        Ok(mail
            .draft
            .as_ref()
            .context("missing draft")?
            .account
            .clone())
    };
    assert_eq!(
        from(&mut mail, json!({"action":"folder","id":inbox}))?,
        "alice@example.org"
    );
    assert_eq!(
        from(
            &mut mail,
            json!({"action":"account","account":"alice@example.org"})
        )?,
        "alice@example.org"
    );
    mail.handle(data(json!({"action":"inbox"})))?;
    mail.selected = Some(mail.archive()?.detail(id)?);
    mail.handle(data(json!({"action":"compose"})))?;
    assert_eq!(
        mail.draft.as_ref().context("draft")?.account,
        "alice@example.org"
    );
    // A mailbox of an account that cannot send falls back to the first one.
    let local = mail.write_high("test_mailbox", |archive| {
        archive.mailbox("local", "Imported")
    })?;
    assert_eq!(
        from(&mut mail, json!({"action":"folder","id":local}))?,
        mail.configured_account()?
    );
    Ok(())
}

#[test]
fn recipients_are_suggested_from_correspondence_and_cleared_when_done() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    ingest(
        &mut mail,
        "you@example.com",
        "a",
        "From: Clara Diaz <clara@example.org>\r\nTo: you@example.com\r\nDate: Mon, 2 Nov 2026 10:00:00 +0000\r\nSubject: a\r\n\r\nx\r\n",
    )?;
    ingest(
        &mut mail,
        "you@example.com",
        "b",
        "From: you@example.com\r\nTo: Claude Ng <claude@example.net>\r\nDate: Sun, 1 Nov 2026 10:00:00 +0000\r\nSubject: b\r\n\r\nx\r\n",
    )?;
    mail.handle(data(json!({"action":"compose"})))?;
    let id = mail.draft.as_ref().context("missing draft")?.id.clone();
    let typed = |mail: &mut Mail, value: &str| -> Result<serde_json::Value> {
        mail.handle(data(
            json!({"action":"draft","id":id,"field":"recipients","value":value,"caret":value.len()}),
        ))?;
        Ok(mail.snapshot()?["recipient_suggestions"].clone())
    };
    let found = typed(&mut mail, "cla")?;
    assert_eq!(found["field"], "recipients");
    assert_eq!(found["token"], "cla");
    let addresses: Vec<_> = found["items"]
        .as_array()
        .context("items")?
        .iter()
        .map(|item| item["address"].as_str().unwrap_or_default().to_owned())
        .collect();
    // Written to first, though Clara wrote more recently; own addresses never.
    assert_eq!(addresses, ["claude@example.net", "clara@example.org"]);
    assert_eq!(
        found["items"][1]["insert"],
        "\"Clara Diaz\" <clara@example.org>, "
    );
    let found = typed(&mut mail, "\"Clara Diaz\" <clara@example.org>, diaz")?;
    assert!(
        found.is_null(),
        "an address already in the field is not offered: {found}"
    );
    assert!(typed(&mut mail, "Clara <clara@example.org>, ")?.is_null());
    assert!(typed(&mut mail, "you@exa")?.is_null());
    Ok(())
}
