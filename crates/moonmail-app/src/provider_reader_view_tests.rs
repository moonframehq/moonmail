use {
    super::{tests::data, *},
    base64::{Engine, engine::general_purpose::STANDARD},
    serde_json::Value,
};

fn png() -> Result<String> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2).write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(STANDARD.encode(bytes.into_inner()))
}

fn fixture() -> Result<Vec<u8>> {
    Ok(format!("From: \"Bob Fixture\" <bob@stal.test>\r\nTo: \"Alice Fixture\" <alice@stal.test>\r\nCc: carol@stal.test\r\nReply-To: list@stal.test\r\nBcc: secret@stal.test\r\nList-Unsubscribe: <mailto:leave@lists.example.org?subject=bye>, <https://lists.example.org/u/1>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\nSubject: Quarterly invoice\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n--outer\r\nContent-Type: multipart/related; boundary=rel\r\n\r\n--rel\r\nContent-Type: text/html\r\n\r\n<p>Your invoice <img src=\"cid:logo@stal.test\"></p>\r\n--rel\r\nContent-Type: image/png\r\nContent-ID: <logo@stal.test>\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--rel--\r\n--outer\r\nContent-Type: text/calendar; method=REQUEST\r\n\r\nBEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:fixture\r\nORGANIZER:mailto:host@example.com\r\nATTENDEE:mailto:you@example.com\r\nSUMMARY:Budget review\r\nDTSTART:20261201T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n--outer\r\nContent-Type: message/rfc822\r\n\r\nFrom: inner@stal.test\r\nSubject: Inner note\r\n\r\nInner invoice body\r\n--outer\r\nContent-Type: application/pdf; name=report.pdf\r\nContent-Disposition: attachment\r\n\r\n%PDF\r\n--outer--\r\n", png()?).into_bytes())
}

fn page(url: &str) -> Result<String> {
    let mut url = url::Url::parse(url)?;
    url.set_query(None);
    Ok(std::fs::read_to_string(
        url.to_file_path()
            .map_err(|_| anyhow::anyhow!("invalid reader URL"))?,
    )?)
}

#[test]
fn reader_shows_full_headers_files_cid_images_invites_and_attached_messages() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let raw = fixture()?;
    let id = archive.ingest(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        moonmail_store::IncomingMessage {
            account: "you@example.com",
            mailbox: inbox,
            origin: "reader-view",
            epoch: 0,
            uid: None,
            seen: true,
            starred: false,
            received_at: 1,
            raw: &raw,
        },
    )?;
    assert!(archive.detail(id)?.summary.attachments, "ingest flag");
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    mail.reader_dir = Some(tempfile::tempdir_in(dir.path())?);
    while mail.index_pending()? {}
    mail.search = "invoice".into();
    mail.refresh()?;
    mail.select(id, true)?;
    let snapshot = mail.snapshot()?;
    let fields: Vec<_> = snapshot["reader_fields"]
        .as_array()
        .context("fields")?
        .iter()
        .map(|field| {
            format!(
                "{}: {}",
                field["label"].as_str().unwrap_or(""),
                field["value"].as_str().unwrap_or("")
            )
        })
        .collect();
    assert_eq!(
        fields,
        [
            "To: Alice Fixture <alice@stal.test>",
            "Cc: carol@stal.test",
            "Reply-To: list@stal.test"
        ],
        "Bcc stays hidden outside Sent/Drafts"
    );
    let strip: Vec<_> = snapshot["reader_attachments"]
        .as_array()
        .context("strip")?
        .iter()
        .filter_map(|item| item["name"].as_str())
        .collect();
    assert_eq!(strip, ["invite.ics", "message.eml", "report.pdf"]);
    assert_eq!(snapshot["rows"][0]["attachments"], json!(true));
    assert_eq!(snapshot["invitation_organizer"], json!("host@example.com"));
    assert!(
        mail.handle(data(
            json!({"action":"calendar_mail_accept","message":id.0+1})
        ))
        .is_err()
    );
    assert_eq!(snapshot["unsubscribe"]["mail"], json!(true));
    assert_eq!(
        snapshot["unsubscribe"]["one_click"],
        json!(false),
        "demo is offline"
    );
    let html = page(&mail.html_url)?;
    assert!(
        html.contains("src=\"data:image/png;base64,"),
        "CID image shown by default"
    );
    assert!(html.contains("Budget review") && html.contains("mm-event"));
    assert!(html.contains("Inner invoice body"));
    assert!(html.contains("<mark>invoice</mark>"));

    mail.handle(data(json!({"action":"reader_source","value":"raw"})))?;
    let raw_page = page(&mail.html_url)?;
    assert!(
        raw_page.contains("List-Unsubscribe-Post") && raw_page.contains("&lt;p&gt;Your invoice")
    );
    assert_eq!(mail.snapshot()?["reader_source"], json!("raw"));
    mail.handle(data(
        json!({"action":"reader_source","value":"raw","message":id}),
    ))?;
    assert_eq!(mail.snapshot()?["reader_source"], Value::Null);

    let before = page(&mail.html_url)?;
    mail.handle(data(json!({"action":"reader_zoom","value":"in"})))?;
    assert_eq!(mail.snapshot()?["reader_zoom"], json!(110));
    assert_ne!(page(&mail.html_url)?, before);
    mail.handle(data(json!({"action":"reader_zoom","value":"actual"})))?;
    assert_eq!(mail.snapshot()?["reader_zoom"], json!(100));

    assert!(
        mail.handle(data(json!({"action":"reader_unsubscribe","method":"one_click","confirmed":true,"message":id})))
            .is_err()
    );
    assert!(
        mail.handle(data(
            json!({"action":"reader_unsubscribe","method":"mail","message":id.0 + 1})
        ))
        .is_err(),
        "bound to the selected message"
    );
    mail.handle(data(
        json!({"action":"reader_unsubscribe","method":"mail","message":id}),
    ))?;
    let draft = mail.draft.clone().context("unsubscribe draft")?;
    assert_eq!(
        (draft.recipients.as_str(), draft.subject.as_str()),
        ("leave@lists.example.org", "bye")
    );
    assert_eq!(
        mail.archive()?.outbox_count()?,
        0,
        "never sent automatically"
    );
    Ok(())
}

#[test]
fn bcc_is_shown_for_sent_copies_and_old_rows_get_their_flag_when_opened() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    let mut archive = Archive::open(dir.path())?;
    let sent = archive.mailbox("you@example.com", "Sent")?;
    archive.set_mailbox_role(sent, Some(MailboxRole::Sent))?;
    let raw = fixture()?;
    let id = archive.ingest(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        moonmail_store::IncomingMessage {
            account: "you@example.com",
            mailbox: sent,
            origin: "sent-copy",
            epoch: 0,
            uid: None,
            seen: true,
            starred: false,
            received_at: 1,
            raw: &raw,
        },
    )?;
    // Simulate a row archived before the flag existed.
    assert!(archive.record_attachments(id, false)?);
    assert!(!archive.detail(id)?.summary.attachments);
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    mail.reader_dir = Some(tempfile::tempdir_in(dir.path())?);
    mail.select(id, true)?;
    let snapshot = mail.snapshot()?;
    assert_eq!(snapshot["reader_fields"][3]["label"], json!("Bcc"));
    assert!(mail.archive()?.detail(id)?.summary.attachments);
    Ok(())
}
