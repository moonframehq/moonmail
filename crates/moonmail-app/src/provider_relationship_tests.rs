use super::{tests::data, *};

#[test]
fn expanded_threads_page_all_members_skip_controls_and_reject_stale_pages() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let elsewhere = archive.mailbox("you@example.com", "Elsewhere")?;
    let mut expected = HashSet::new();
    for n in 0..240 {
        let raw = format!(
            "From: peer@example.org\r\nTo: you@example.com\r\nSubject: Synthetic {n}\r\nMessage-ID: <{n}@example.org>\r\nReferences: <root@example.org>\r\n\r\nBody"
        );
        let id = archive.ingest(
            &moonmail_mime::StalwartParser::default(),
            &FileBlobs::new(dir.path()),
            moonmail_store::IncomingMessage {
                account: "you@example.com",
                mailbox: if n < 237 { inbox } else { elsewhere },
                origin: &n.to_string(),
                epoch: 0,
                uid: None,
                seen: true,
                starred: n % 2 == 0,
                received_at: n / 3,
                raw: raw.as_bytes(),
            },
        )?;
        if n < 237 {
            expected.insert(id.0);
        }
    }
    drop(archive);
    let mut mail = Mail::new(dir.path().to_owned(), true).with_related_page_size(50);
    mail.initialize()?;
    mail.query.mailbox = Some(inbox);
    mail.query.threaded = true;
    mail.refresh()?;
    let representative = mail.page.rows[0].id;
    mail.handle(data(json!({"action":"expand","id":representative})))?;
    let first = mail.listing()?;
    assert_eq!(first[1]["thread_pager"], true);
    mail.select(representative, true)?;
    mail.handle(data(json!({"action":"move","value":"down"})))?;
    assert_eq!(
        mail.selected.as_ref().context("selection")?.summary.id.0,
        first[2]["id"].as_u64().context("child")?
    );
    let mut found = HashSet::from([representative.0]);
    let mut pages = 0;
    loop {
        let rows = mail.listing()?;
        for row in rows
            .iter()
            .filter(|row| row["depth"] == 1 && row["thread_pager"] != true)
        {
            let id = row["id"].as_u64().context("child id")?;
            assert_ne!(id, representative.0);
            assert!(found.insert(id));
        }
        pages += 1;
        let pager = rows
            .iter()
            .find(|row| row["thread_pager"] == true)
            .context("pager")?;
        if pager["thread_more"] != true {
            break;
        }
        let event =
            json!({"action":"thread_next","id":representative,"cursor":pager["thread_cursor"]});
        mail.checked.insert(representative);
        mail.handle(data(event.clone()))?;
        assert!(mail.checked.is_empty());
        assert!(
            mail.handle(data(event)).is_err(),
            "duplicate Next must not skip a page"
        );
    }
    assert_eq!(pages, 3);
    assert_eq!(found, expected);
    let cursor = mail
        .expanded_query(representative)
        .before
        .context("last cursor")?
        .id;
    mail.handle(data(
        json!({"action":"thread_first","id":representative,"cursor":cursor}),
    ))?;
    assert_eq!(mail.listing()?, first);
    mail.handle(data(json!({"action":"expand","id":representative})))?;
    assert!(
        mail.handle(data(
            json!({"action":"thread_next","id":representative,"cursor":0})
        ))
        .is_err()
    );
    mail.query.filter = ViewFilter::Starred;
    mail.refresh()?;
    let representative = mail.page.rows[0].id;
    mail.handle(data(json!({"action":"expand","id":representative})))?;
    assert!(
        mail.listing()?
            .iter()
            .filter(|row| row["thread_pager"] != true)
            .all(|row| row["starred"] == true)
    );
    mail.handle(data(json!({"action":"folder","id":elsewhere})))?;
    assert!(mail.expanded.is_empty());
    assert!(
        mail.handle(data(
            json!({"action":"thread_next","id":representative,"cursor":0})
        ))
        .is_err()
    );
    Ok(())
}

#[test]
fn related_navigation_keeps_anchor_and_resets_cursors_on_query_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    for n in 0..110 {
        let raw = format!(
            "From: peer@example.org\r\nTo: you@example.com\r\nSubject: Synthetic {n}\r\nMessage-ID: <{n}@example.org>\r\nReferences: <root@example.org>\r\n\r\nBody"
        );
        archive.ingest(
            &moonmail_mime::StalwartParser::default(),
            &FileBlobs::new(dir.path()),
            moonmail_store::IncomingMessage {
                account: "you@example.com",
                mailbox: inbox,
                origin: &n.to_string(),
                epoch: 0,
                uid: None,
                seen: true,
                starred: false,
                received_at: n,
                raw: raw.as_bytes(),
            },
        )?;
    }
    drop(archive);
    let mut mail = Mail::new(dir.path().to_owned(), true).with_related_page_size(50);
    mail.initialize()?;
    let anchor = mail.anchor.context("missing anchor")?;
    let first = mail
        .archive()?
        .related_page(&mail.related_query().context("missing query")?, 50)?;
    assert_eq!(first.rows.len(), 50);
    mail.handle(data(json!({"action":"related_next","anchor":anchor})))?;
    assert!(mail.related_before.is_some());
    let second = mail
        .archive()?
        .related_page(&mail.related_query().context("missing query")?, 50)?;
    assert!(
        second
            .rows
            .iter()
            .all(|row| first.rows.iter().all(|old| old.id != row.id))
    );
    mail.handle(data(json!({"action":"related","id":second.rows[0].id})))?;
    assert_eq!(mail.anchor, Some(anchor));
    assert!(mail.related_before.is_some());
    assert!(
        mail.handle(data(
            json!({"action":"related_next","anchor":second.rows[0].id})
        ))
        .is_err()
    );
    mail.handle(data(
        json!({"action":"related_sort","anchor":anchor,"field":"subject"}),
    ))?;
    assert!(mail.related_before.is_none());
    assert_eq!(mail.related_sort, SortField::Subject);
    assert!(mail.related_ascending);
    mail.handle(data(json!({"action":"related_next","anchor":anchor})))?;
    mail.handle(data(json!({"action":"related_mode","anchor":anchor})))?;
    assert!(mail.related_before.is_none());
    assert_eq!(mail.relationship, Relationship::Thread);
    mail.handle(data(json!({"action":"related_next","anchor":anchor})))?;
    mail.handle(data(json!({"action":"select","id":second.rows[0].id})))?;
    assert_eq!(mail.anchor, Some(second.rows[0].id));
    assert!(mail.related_before.is_none());
    Ok(())
}

#[test]
fn reply_branches_collapse_independently_and_restore_their_descendants() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("me@example.com", "Inbox")?;
    let blobs = FileBlobs::new(dir.path());
    let mut ids = Vec::new();
    for (n, parent) in [None, Some(0), Some(0), Some(1)].into_iter().enumerate() {
        let reference = parent.map_or_else(String::new, |p| {
            format!("In-Reply-To: <m{p}@example.test>\r\n")
        });
        let raw = format!(
            "From: peer@example.test\r\nTo: me@example.com\r\nMessage-ID: <m{n}@example.test>\r\n{reference}Subject: Review {n}\r\n\r\nHello"
        );
        ids.push(archive.ingest(
            &moonmail_mime::StalwartParser::default(),
            &blobs,
            moonmail_store::IncomingMessage {
                account: "me@example.com",
                mailbox: inbox,
                origin: &n.to_string(),
                epoch: 0,
                uid: None,
                seen: true,
                starred: false,
                received_at: n as i64,
                raw: raw.as_bytes(),
            },
        )?);
    }
    drop(archive);
    let mut mail = Mail::new(dir.path().into(), false);
    mail.initialize()?;
    mail.query.threaded = true;
    mail.refresh()?;
    let group = mail.page.rows[0].id;
    mail.handle(data(json!({"action":"expand","id":group})))?;
    let rows = mail.listing()?;
    assert_eq!(
        rows.iter().map(|r| r["id"].as_u64()).collect::<Vec<_>>(),
        [
            Some(ids[0].0),
            Some(ids[1].0),
            Some(ids[3].0),
            Some(ids[2].0)
        ]
    );
    assert_eq!(rows[2]["depth"], 2);
    let toggle = json!({"action":"thread_branch","id":ids[1],"group":group});
    mail.handle(data(toggle.clone()))?;
    assert_eq!(mail.listing()?.len(), 3);
    mail.handle(data(toggle))?;
    assert_eq!(mail.listing()?, rows);
    Ok(())
}

#[test]
fn select_all_in_correspondence_trashes_every_related_message_across_folders() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let sent = archive.mailbox("you@example.com", "Sent")?;
    let elsewhere = archive.mailbox("you@example.com", "Elsewhere")?;
    let trash = archive.mailbox("you@example.com", "Trash")?;
    archive.mailbox_server_role(trash, Some(MailboxRole::Trash))?;
    let mut ingest = |n: usize, from: &str, to: &str, mailbox: i64| {
        let raw = format!(
            "From: {from}\r\nTo: {to}\r\nSubject: Synthetic {n}\r\nMessage-ID: <{n}@example.org>\r\n\r\nBody"
        );
        archive.ingest(
            &moonmail_mime::StalwartParser::default(),
            &FileBlobs::new(dir.path()),
            moonmail_store::IncomingMessage {
                account: "you@example.com",
                mailbox,
                origin: &format!("{mailbox}-{n}"),
                epoch: 0,
                uid: None,
                seen: true,
                starred: false,
                received_at: n as i64,
                raw: raw.as_bytes(),
            },
        )
    };
    // More than one store batch, split across Inbox and Sent.
    let mut related = Vec::new();
    for n in 0..130 {
        related.push(ingest(n, "peer@example.org", "you@example.com", inbox)?);
    }
    for n in 130..135 {
        related.push(ingest(n, "you@example.com", "peer@example.org", sent)?);
    }
    let unrelated = ingest(200, "other@example.org", "you@example.com", inbox)?;
    // The same message in two folders has no single source: it is skipped
    // rather than blocking the rest.
    let doubled = ingest(300, "peer@example.org", "you@example.com", inbox)?;
    archive.queue_copies(
        &[doubled],
        Some(inbox),
        moonmail_store::MoveTarget::Folder(elsewhere),
    )?;
    drop(archive);

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.query.mailbox = Some(inbox);
    mail.refresh()?;
    mail.handle(data(json!({"action":"select","id":related[0].0})))?;
    mail.handle(data(json!({"action":"related","id":related[132].0})))?;
    mail.handle(data(json!({"action":"select_all"})))?;
    assert_eq!(mail.checked.len(), related.len() + 1);
    assert!(mail.checked.contains(&doubled));
    assert!(!mail.checked.contains(&unrelated));

    mail.handle(data(json!({"action":"trash_messages"})))?;
    assert!(mail.checked.is_empty());
    assert!(mail.status.contains("1 skipped"), "{}", mail.status);
    let in_folder = |mail: &Mail, mailbox: i64| -> Result<HashSet<MessageId>> {
        let mut query = mail.query.clone();
        query.mailbox = Some(mailbox);
        Ok(mail
            .archive()?
            .page(&query, 1000)?
            .rows
            .iter()
            .map(|r| r.id)
            .collect())
    };
    assert_eq!(in_folder(&mail, trash)?, related.iter().copied().collect());
    assert_eq!(
        in_folder(&mail, inbox)?,
        HashSet::from([unrelated, doubled])
    );
    assert!(in_folder(&mail, sent)?.is_empty());
    Ok(())
}

#[test]
fn a_main_list_click_drops_a_correspondence_select_all() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let mut ids = Vec::new();
    for n in 0..3 {
        let raw = format!(
            "From: peer@example.org\r\nTo: you@example.com\r\nSubject: Synthetic {n}\r\nMessage-ID: <{n}@example.org>\r\n\r\nBody"
        );
        ids.push(archive.ingest(
            &moonmail_mime::StalwartParser::default(),
            &FileBlobs::new(dir.path()),
            moonmail_store::IncomingMessage {
                account: "you@example.com",
                mailbox: inbox,
                origin: &n.to_string(),
                epoch: 0,
                uid: None,
                seen: true,
                starred: false,
                received_at: n,
                raw: raw.as_bytes(),
            },
        )?);
    }
    drop(archive);
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    mail.query.mailbox = Some(inbox);
    mail.refresh()?;
    mail.handle(data(json!({"action":"select","id":ids[0].0})))?;
    mail.handle(data(json!({"action":"related","id":ids[1].0})))?;
    mail.handle(data(json!({"action":"select_all"})))?;
    assert_eq!(mail.checked.len(), 3);
    // Delete would otherwise file messages no longer highlighted anywhere.
    mail.handle(data(json!({"action":"select","id":ids[2].0})))?;
    assert!(mail.checked.is_empty());
    assert!(mail.status.is_empty(), "{}", mail.status);
    assert_eq!(mail.move_selection(), [ids[2]]);
    Ok(())
}
