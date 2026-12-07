use {
    moonmail_core::{MailPredicate, MailQuery, MailRepository, MessageId, ViewFilter},
    moonmail_store::{Archive, FileBlobs, IncomingMessage, MoveTarget},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const ACCOUNT: &str = "me@example.org";

fn add(
    archive: &mut Archive,
    blobs: &FileBlobs,
    mailbox: i64,
    n: u32,
    seen: bool,
    list: Option<&str>,
) -> Result<MessageId> {
    let header = list.map_or(String::new(), |list| format!("List-Id: {list}\r\n"));
    let raw = format!(
        "From: Sender {n} <s{n}@example.org>\r\nTo: me@example.org\r\nSubject: Synthetic {n}\r\nMessage-ID: <{n}@example.org>\r\n{header}\r\nSynthetic body {n}"
    );
    Ok(archive.ingest(
        &moonmail_mime::StalwartParser::default(),
        blobs,
        IncomingMessage {
            account: ACCOUNT,
            mailbox,
            origin: &n.to_string(),
            epoch: 7,
            uid: Some(n),
            seen,
            starred: false,
            received_at: i64::from(n),
            raw: raw.as_bytes(),
        },
    )?)
}

#[test]
fn scope_counts_report_every_page_not_the_loaded_one_and_stop_at_the_cap() -> Result {
    let dir = tempfile::tempdir()?;
    let blobs = FileBlobs::new(dir.path());
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox(ACCOUNT, "INBOX")?;
    let other = archive.mailbox(ACCOUNT, "Projects")?;
    for n in 1..=90 {
        add(&mut archive, &blobs, inbox, n, n > 10, None)?;
    }
    add(&mut archive, &blobs, other, 91, false, None)?;
    let query = MailQuery {
        mailbox: Some(inbox),
        ..Default::default()
    };
    assert_eq!(archive.page(&query, 75)?.rows.len(), 75);
    let count = archive.count(&query, 10_000)?;
    assert_eq!((count.total, count.unread), (90, 10));
    assert!(!count.total_more && !count.unread_more);
    let all = archive.count(&MailQuery::default(), 10_000)?;
    assert_eq!((all.total, all.unread), (91, 11));
    let unread = archive.count(
        &MailQuery {
            filter: ViewFilter::Unread,
            ..query.clone()
        },
        10_000,
    )?;
    assert_eq!((unread.total, unread.unread), (10, 10));
    let capped = archive.count(&query, 50)?;
    assert_eq!((capped.total, capped.total_more), (50, true));
    assert_eq!((capped.unread, capped.unread_more), (10, false));
    Ok(())
}

#[test]
fn mark_mailbox_read_journals_every_unread_uid_and_skips_pending_transfers() -> Result {
    let dir = tempfile::tempdir()?;
    let blobs = FileBlobs::new(dir.path());
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox(ACCOUNT, "INBOX")?;
    let archive_folder = archive.mailbox(ACCOUNT, "Archive")?;
    let other = archive.mailbox(ACCOUNT, "Projects")?;
    let mut ids = Vec::new();
    for n in 1..=120 {
        ids.push(add(&mut archive, &blobs, inbox, n, false, None)?);
    }
    let untouched = add(&mut archive, &blobs, other, 200, false, None)?;
    archive.queue_moves(&ids[..1], Some(inbox), MoveTarget::Folder(archive_folder))?;
    // A queued move stays visible in its source until Sync; it is skipped.
    let marked = archive.mark_mailbox_read(inbox)?;
    assert_eq!(marked.marked, 119, "beyond a 100-message selection limit");
    assert_eq!(marked.skipped, 1);
    assert!(archive.detail(ids[0])?.summary.unread);
    let pending = archive.pending_flags(ACCOUNT)?;
    assert_eq!(pending.len(), 119);
    assert!(
        pending
            .iter()
            .all(|flag| flag.kind == "seen" && flag.value && flag.mailbox == "INBOX")
    );
    assert!(archive.detail(untouched)?.summary.unread);
    assert_eq!(archive.mark_mailbox_read(inbox)?.marked, 0, "idempotent");
    assert!(archive.mark_mailbox_read(-1).is_err());
    Ok(())
}

#[test]
fn empty_mailbox_freezes_the_confirmed_inventory_and_rejects_a_changed_folder() -> Result {
    let dir = tempfile::tempdir()?;
    let blobs = FileBlobs::new(dir.path());
    let mut archive = Archive::open(dir.path())?;
    let folder = archive.mailbox(ACCOUNT, "Projects")?;
    archive.reconcile(folder, 7, &[])?;
    for n in 1..=4 {
        add(&mut archive, &blobs, folder, n, true, None)?;
    }
    assert!(
        archive
            .queue_empty_mailbox(ACCOUNT, folder, "Projects", 8, 4)
            .is_err(),
        "a new UIDVALIDITY needs a new confirmation"
    );
    assert!(
        archive
            .queue_empty_mailbox(ACCOUNT, folder, "Renamed", 7, 4)
            .is_err()
    );
    assert!(
        archive
            .queue_empty_mailbox("other@example.org", folder, "Projects", 7, 4)
            .is_err()
    );
    // A message that arrives after the confirmation is above its bound.
    add(&mut archive, &blobs, folder, 5, true, None)?;
    assert_eq!(
        archive.queue_empty_mailbox(ACCOUNT, folder, "Projects", 7, 4)?,
        4
    );
    let queued = archive.remote_operations(Some(ACCOUNT))?;
    assert_eq!(
        queued.iter().map(|op| op.uid).collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert_eq!(
        archive.queue_empty_mailbox(ACCOUNT, folder, "Projects", 7, 4)?,
        0,
        "a repeated confirmation adds nothing"
    );
    Ok(())
}

#[test]
fn list_ids_index_at_ingest_backfill_older_blobs_and_filter_by_list() -> Result {
    let dir = tempfile::tempdir()?;
    let blobs = FileBlobs::new(dir.path());
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox(ACCOUNT, "INBOX")?;
    add(
        &mut archive,
        &blobs,
        inbox,
        1,
        false,
        Some("Dev <dev.example.org>"),
    )?;
    add(
        &mut archive,
        &blobs,
        inbox,
        2,
        true,
        Some("<DEV.example.org>"),
    )?;
    add(
        &mut archive,
        &blobs,
        inbox,
        3,
        true,
        Some("\"Announce\" <announce.example.org>"),
    )?;
    add(&mut archive, &blobs, inbox, 4, true, None)?;
    let lists = archive.mailing_lists(50)?;
    assert_eq!(
        lists
            .iter()
            .map(|list| (list.list_id.as_str(), list.total, list.unread))
            .collect::<Vec<_>>(),
        [("dev.example.org", 2, 1), ("announce.example.org", 1, 0)]
    );
    assert!(
        archive.list_backfill_work(10)?.is_empty(),
        "a new archive has nothing stored before indexing"
    );
    // Simulate messages stored before List-Id indexing existed.
    rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?.execute_batch(
        "DELETE FROM message_lists; UPDATE list_backfill SET cursor=0,upper=(SELECT MAX(id) FROM messages);",
    )?;
    assert!(archive.mailing_lists(50)?.is_empty());
    let work = archive.list_backfill_work(3)?;
    assert_eq!(work.len(), 3, "bounded batch");
    let batch = work
        .iter()
        .map(|(id, blob)| {
            Ok((
                *id,
                moonmail_store::extract_list_id(&moonmail_core::BlobStore::get(&blobs, blob)?),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    archive.record_list_backfill(&batch)?;
    let rest = archive.list_backfill_work(3)?;
    assert_eq!(rest.len(), 1);
    archive.record_list_backfill(&[(rest[0].0, None)])?;
    assert!(archive.list_backfill_work(3)?.is_empty());
    assert_eq!(archive.mailing_lists(50)?.len(), 2);
    let index = moonmail_search::SqliteIndex::open(dir.path().join("index.sqlite3"))?;
    archive.prepare_predicate(&index, &MailPredicate::List("<Dev.Example.org>".into()))?;
    let page = archive.page(
        &MailQuery {
            search_matches: true,
            ..Default::default()
        },
        50,
    )?;
    assert_eq!(page.rows.len(), 2);
    Ok(())
}

#[test]
fn empty_mailbox_skips_moving_deletion_inventory_and_dismissed_expunge_is_retryable() -> Result {
    let dir = tempfile::tempdir()?;
    let blobs = FileBlobs::new(dir.path());
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox(ACCOUNT, "INBOX")?;
    let trash = archive.mailbox(ACCOUNT, "Trash")?;
    archive.set_mailbox_role(trash, Some(moonmail_core::MailboxRole::Trash))?;
    archive.reconcile(trash, 7, &[])?;
    let msg = add(&mut archive, &blobs, trash, 42, true, None)?;
    // Populate deletion_inventory for UID 42 as IMAP sync does (epoch 7).
    rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?.execute(
        "INSERT OR IGNORE INTO deletion_inventory(mailbox_id,epoch,uid) VALUES (?1,7,42)",
        [trash],
    )?;
    // Queue a move of UID 42 back to INBOX, then run Empty Trash.
    archive.queue_moves(&[msg], Some(trash), MoveTarget::Folder(inbox))?;
    assert_eq!(
        archive.queue_empty_mailbox(ACCOUNT, trash, "Trash", 7, 50)?,
        0,
        "UID with active move must never be queued for expunge via deletion_inventory"
    );
    assert_eq!(
        archive.queue_expunge(
            ACCOUNT,
            trash,
            "Trash",
            7,
            moonmail_core::MailboxRole::Trash,
            moonmail_store::DeletionTarget::Through(50)
        )?,
        0
    );
    // Cancel the move, queue expunge, claim -> stale -> ensure stale cannot become done.
    let mv_id = archive.pending_moves(ACCOUNT)?[0].id;
    archive.cancel_move(mv_id)?;
    assert_eq!(
        archive.queue_empty_mailbox(ACCOUNT, trash, "Trash", 7, 50)?,
        1
    );
    let exp_id = archive.remote_operations(Some(ACCOUNT))?[0].id;
    assert!(archive.claim_expunge(exp_id)?);
    archive.finish_expunge(exp_id, "unsupported")?;
    archive.finish_expunge(exp_id, "queued")?;
    assert!(archive.claim_expunge(exp_id)?);
    archive.finish_expunge(exp_id, "stale")?;
    archive.finish_expunge(exp_id, "done")?;
    assert_eq!(
        archive.total()?,
        1,
        "stale expunge must not transition to done and delete local occurrence"
    );
    // Dismissing allows re-queueing expunge later.
    archive.finish_expunge(exp_id, "dismissed")?;
    assert_eq!(
        archive.queue_empty_mailbox(ACCOUNT, trash, "Trash", 7, 50)?,
        1,
        "dismissed expunge must not permanently block future expunge retries"
    );
    Ok(())
}
