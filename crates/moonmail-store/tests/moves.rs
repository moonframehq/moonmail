use {
    moonmail_core::{MailQuery, MailRepository, MailboxRole},
    moonmail_mime::StalwartParser,
    moonmail_store::{Archive, FileBlobs, IncomingMessage, MoveTarget},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

#[test]
fn local_copies_preserve_source_destination_flags_and_batch_atomicity() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let source = archive.mailbox("local", "Source")?;
    let destination = archive.mailbox("local", "Destination")?;
    let other = archive.mailbox("other", "Other")?;
    let mut ids = Vec::new();
    for (account, mailbox) in [("local", source), ("other", other)] {
        ids.push(archive.ingest(
            &StalwartParser::default(),
            &FileBlobs::new(dir.path()),
            IncomingMessage {
                account,
                mailbox,
                origin: "copy",
                epoch: 0,
                uid: None,
                seen: false,
                starred: true,
                received_at: 1,
                raw: b"From: test@example.org\r\nSubject: Copy\r\n\r\nOriginal",
            },
        )?);
    }
    assert!(
        archive
            .queue_copies(&ids, None, MoveTarget::Folder(destination))
            .is_err()
    );
    let query = |mailbox| MailQuery {
        mailbox: Some(mailbox),
        ..Default::default()
    };
    assert!(archive.page(&query(destination), 10)?.rows.is_empty());
    archive.queue_copies(
        &[ids[0], ids[0]],
        Some(source),
        MoveTarget::Folder(destination),
    )?;
    let db = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    db.execute(
        "UPDATE occurrences SET seen=1,flagged=0 WHERE mailbox_id=?1",
        [destination],
    )?;
    archive.queue_copies(&[ids[0]], Some(source), MoveTarget::Folder(destination))?;
    assert!(
        archive
            .queue_copies(&[ids[0]], None, MoveTarget::Folder(destination))
            .is_err(),
        "ambiguous origin requires explicit folder"
    );
    drop(archive);
    let archive = Archive::open(dir.path())?;
    let from = archive.page(&query(source), 10)?.rows;
    let to = archive.page(&query(destination), 10)?.rows;
    assert_eq!(from.len(), 1);
    assert_eq!(to.len(), 1);
    assert_eq!(from[0].id, to[0].id);
    assert!(from[0].unread && from[0].starred);
    let destination_flags: (bool, bool) = db.query_row(
        "SELECT seen,flagged FROM occurrences WHERE mailbox_id=?1",
        [destination],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(destination_flags, (true, false));
    assert!(archive.move_operations()?.is_empty());
    Ok(())
}

#[test]
fn version_fifteen_upgrade_keeps_queued_operations_as_moves() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let source = archive.mailbox("a", "Source")?;
    let destination = archive.mailbox("a", "Destination")?;
    let id = archive.ingest(
        &StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        IncomingMessage {
            account: "a",
            mailbox: source,
            origin: "imap:copy",
            epoch: 7,
            uid: Some(1),
            seen: false,
            starred: false,
            received_at: 1,
            raw: b"From: test@example.org\r\n\r\nOriginal",
        },
    )?;
    archive.queue_moves(&[id], Some(source), MoveTarget::Folder(destination))?;
    drop(archive);
    let db = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    db.execute_batch(concat!(
        include_str!("fixtures/remove_after_v19.sql"),
        "DROP TABLE search_partitions; DROP TABLE keyword_rule_runs; DROP TABLE keyword_rules;"
    ))?;
    db.execute_batch("DROP TABLE occurrence_keywords; DROP TABLE keyword_labels; DROP TABLE keyword_operations; ALTER TABLE move_operations DROP COLUMN kind; PRAGMA user_version=15;")?;
    let mut archive = Archive::open(dir.path())?;
    let operation = archive.pending_moves("a")?.remove(0);
    assert_eq!(operation.kind, "move");
    assert!(archive.claim_move(operation.id)?);
    archive.finish_move(operation.id, "done", "acknowledged")?;
    assert!(archive.page(&MailQuery::default(), 10)?.rows.is_empty());
    Ok(())
}

#[test]
fn roles_require_explicit_or_unambiguous_server_identity_and_survive_list_changes() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let a = archive.mailbox("me@example.org", "Conserves")?;
    let b = archive.mailbox("me@example.org", "Personal/Old")?;
    archive.mailbox("me@example.org", "Archive")?;
    assert!(
        archive
            .role_mailbox("me@example.org", MailboxRole::Archive)
            .is_err()
    );
    archive.mailbox_server_role(a, Some(MailboxRole::Archive))?;
    assert_eq!(
        archive.role_mailbox("me@example.org", MailboxRole::Archive)?,
        a
    );
    archive.mailbox_server_role(b, Some(MailboxRole::Archive))?;
    assert!(
        archive
            .role_mailbox("me@example.org", MailboxRole::Archive)
            .is_err()
    );
    archive.set_mailbox_role(b, Some(MailboxRole::Archive))?;
    archive.mailbox_server_role(b, None)?;
    drop(archive);
    let mut archive = Archive::open(dir.path())?;
    assert_eq!(
        archive.role_mailbox("me@example.org", MailboxRole::Archive)?,
        b
    );
    archive.reconcile_mailboxes("me@example.org", ["Conserves"])?;
    assert!(
        archive
            .role_mailbox("me@example.org", MailboxRole::Archive)
            .is_err(),
        "missing explicit mapping must not silently switch targets"
    );
    archive.set_mailbox_role(a, Some(MailboxRole::Archive))?;
    assert_eq!(
        archive.role_mailbox("me@example.org", MailboxRole::Archive)?,
        a
    );
    Ok(())
}

#[test]
fn bulk_moves_are_atomic_account_scoped_and_local_moves_preserve_message_identity() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let blobs = FileBlobs::new(dir.path());
    let source = archive.mailbox("local", "Imported")?;
    let destination = archive.mailbox("local", "Filed")?;
    let other = archive.mailbox("other", "Elsewhere")?;
    let mut ids = Vec::new();
    for (origin, account, mailbox) in [("one", "local", source), ("two", "other", other)] {
        ids.push(archive.ingest(
            &StalwartParser::default(),
            &blobs,
            IncomingMessage {
                account,
                mailbox,
                origin,
                epoch: 0,
                uid: None,
                seen: false,
                starred: true,
                received_at: 1,
                raw: b"From: test@example.org\r\nSubject: Synthetic\r\n\r\nBody",
            },
        )?);
    }
    assert!(
        archive
            .queue_moves(&ids, None, MoveTarget::Folder(destination))
            .is_err()
    );
    assert_eq!(
        archive
            .page(
                &MailQuery {
                    mailbox: Some(source),
                    ..Default::default()
                },
                10
            )?
            .rows[0]
            .id,
        ids[0],
        "partial batch rolled back"
    );
    assert!(
        archive
            .page(
                &MailQuery {
                    mailbox: Some(destination),
                    ..Default::default()
                },
                10
            )?
            .rows
            .is_empty()
    );
    assert_eq!(
        archive.queue_moves(&[ids[0], ids[0]], None, MoveTarget::Folder(destination))?,
        1
    );
    assert_eq!(
        archive
            .page(
                &MailQuery {
                    mailbox: Some(destination),
                    ..Default::default()
                },
                10
            )?
            .rows[0]
            .id,
        ids[0]
    );
    assert!(archive.detail(ids[0])?.summary.starred);
    assert!(
        archive.move_operations()?.is_empty(),
        "local moves never enqueue IMAP work"
    );
    assert_eq!(
        archive.queue_moves(&[ids[0]], None, MoveTarget::Folder(destination))?,
        0
    );
    Ok(())
}

#[test]
fn a_queued_move_shows_filed_at_once_and_a_failed_one_comes_back() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("a", "INBOX")?;
    let filed = archive.mailbox("a", "Archive")?;
    archive.mailbox_server_role(filed, Some(MailboxRole::Archive))?;
    let mut ids = Vec::new();
    for uid in 1..=2 {
        ids.push(archive.ingest(
            &StalwartParser::default(),
            &FileBlobs::new(dir.path()),
            IncomingMessage {
                account: "a",
                mailbox: inbox,
                origin: &format!("imap:{uid}"),
                epoch: 7,
                uid: Some(uid),
                seen: false,
                starred: false,
                received_at: i64::from(uid),
                raw: format!("From: test@example.org\r\nSubject: {uid}\r\n\r\nBody").as_bytes(),
            },
        )?);
    }
    let listed = |archive: &Archive, query: MailQuery| -> Result<Vec<_>> {
        Ok(archive
            .page(&query, 10)?
            .rows
            .iter()
            .map(|row| row.id)
            .collect())
    };
    let folder = |mailbox| MailQuery {
        mailbox: Some(mailbox),
        ..Default::default()
    };
    let unified = MailQuery {
        unified_inbox: true,
        ..Default::default()
    };
    let inbox_count = |archive: &Archive| -> Result<(u64, u64)> {
        let row = archive.mailboxes()?.into_iter().find(|b| b.id == inbox);
        Ok(row.map_or((0, 0), |b| (b.total, b.unread)))
    };

    archive.queue_moves(
        &ids[..1],
        Some(inbox),
        MoveTarget::Role(MailboxRole::Archive),
    )?;
    let queued = &archive.move_operations()?[0];
    let operation = queued.id;
    // Mail Operations shows when it was queued, and when it finished.
    assert!(queued.created > 0);
    assert_eq!(queued.finished, None);
    // Before the server answers: gone from Inbox, listed in Archive.
    for _ in ["queued", "running"] {
        assert_eq!(listed(&archive, folder(inbox))?, [ids[1]]);
        assert_eq!(listed(&archive, unified.clone())?, [ids[1]]);
        assert_eq!(listed(&archive, folder(filed))?, [ids[0]]);
        assert_eq!(inbox_count(&archive)?, (1, 1));
        assert_eq!(archive.unified_inbox_unread()?, 1);
        assert!(archive.claim_move(operation)? || archive.has_pending_move(ids[0])?);
    }
    assert_eq!(archive.move_operations()?[0].finished, None, "running");
    // The server refused it: the message is back where it was.
    archive.finish_move(operation, "failed", "Refused")?;
    let settled = &archive.move_operations()?[0];
    assert!(settled.finished.is_some_and(|at| at >= settled.created));
    assert_eq!(listed(&archive, folder(inbox))?.len(), 2);
    assert!(listed(&archive, folder(filed))?.is_empty());
    assert_eq!(inbox_count(&archive)?, (2, 2));
    assert_eq!(archive.unified_inbox_unread()?, 2);
    Ok(())
}

#[test]
fn undo_cancels_a_queued_move_and_reverses_a_finished_one() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("a", "INBOX")?;
    let trash = archive.mailbox("a", "Trash")?;
    archive.mailbox_server_role(trash, Some(MailboxRole::Trash))?;
    let raw =
        "From: test@example.org\r\nMessage-ID: <undo@example.org>\r\nSubject: Oops\r\n\r\nBody";
    let ingest = |archive: &mut Archive, mailbox, uid, raw: &str| {
        archive.ingest(
            &StalwartParser::default(),
            &FileBlobs::new(dir.path()),
            IncomingMessage {
                account: "a",
                mailbox,
                origin: &format!("imap:{mailbox}:7:{uid}"),
                epoch: 7,
                uid: Some(uid),
                seen: false,
                starred: false,
                received_at: 1,
                raw: raw.as_bytes(),
            },
        )
    };
    let id = ingest(&mut archive, inbox, 1, raw)?;
    let listed = |archive: &Archive, mailbox| -> Result<Vec<_>> {
        Ok(archive
            .page(
                &MailQuery {
                    mailbox: Some(mailbox),
                    ..Default::default()
                },
                10,
            )?
            .rows
            .iter()
            .map(|row| row.id)
            .collect())
    };
    let finish = |archive: &mut Archive, reported: Option<u32>| -> Result<i64> {
        let moved = archive.pending_moves("a")?[0].id;
        assert!(archive.claim_move(moved)?);
        if let Some(uid) = reported {
            archive.record_move_copy(moved, 7, uid)?;
        }
        archive.finish_move(moved, "done", "acknowledged")?;
        Ok(moved)
    };
    let find = |archive: &Archive, id| -> Result<_> {
        Ok(archive
            .move_operations()?
            .into_iter()
            .find(|op| op.id == id)
            .ok_or("operation")?)
    };

    // A queued move is undone by cancelling it: nothing reaches the server.
    archive.queue_moves(&[id], Some(inbox), MoveTarget::Role(MailboxRole::Trash))?;
    let queued = archive.move_operations()?[0].id;
    assert!(listed(&archive, inbox)?.is_empty());
    assert_eq!(archive.undo_move(queued)?, "INBOX");
    assert_eq!(archive.move_operations()?[0].state, "cancelled");
    assert_eq!(listed(&archive, inbox)?, [id]);
    assert!(archive.pending_moves("a")?.is_empty());

    // A finished move without a reported UID. The server copy gets a new
    // UID, which sync records as a new local message in Trash.
    archive.queue_moves(&[id], Some(inbox), MoveTarget::Role(MailboxRole::Trash))?;
    let moved = finish(&mut archive, None)?;
    assert!(
        archive.undo_move(moved).is_err(),
        "not in Trash locally until sync sees it"
    );
    // Another message sharing only its Message-ID is never taken for it.
    let lookalike = ingest(
        &mut archive,
        trash,
        30,
        "From: test@example.org\r\nMessage-ID: <undo@example.org>\r\nSubject: Other\r\n\r\nOther",
    )?;
    assert!(archive.undo_move(moved).is_err());
    let copy = ingest(&mut archive, trash, 40, raw)?;
    assert_ne!(copy, id);
    assert_eq!(archive.undo_move(moved)?, "INBOX");
    let reverse = archive.pending_moves("a")?.remove(0);
    assert_eq!(
        (
            reverse.message_id,
            reverse.source_id,
            reverse.destination_id,
            reverse.uid,
            reverse.undo_of
        ),
        (copy, trash, inbox, 40, Some(moved))
    );
    assert_eq!(find(&archive, moved)?.undone_by, Some(reverse.id));
    // It lists back in the Inbox at once, before the server answers.
    assert!(listed(&archive, inbox)?.contains(&copy));
    assert_eq!(listed(&archive, trash)?, [lookalike]);
    assert!(archive.undo_move(moved).is_err(), "undone only once");

    // Undoing the undo while it is queued makes the original undoable again.
    archive.undo_move(reverse.id)?;
    assert_eq!(find(&archive, moved)?.undone_by, None);
    // Two identical copies in Trash: Undo cannot tell which one moved.
    ingest(&mut archive, trash, 41, raw)?;
    assert!(archive.undo_move(moved).is_err());

    // With the UID the server reported, Undo takes that exact copy even
    // among identical ones.
    let second = ingest(
        &mut archive,
        inbox,
        2,
        "From: test@example.org\r\nSubject: Second\r\n\r\nSecond",
    )?;
    archive.queue_moves(&[second], Some(inbox), MoveTarget::Role(MailboxRole::Trash))?;
    let reported = finish(&mut archive, Some(50))?;
    assert!(archive.undo_move(reported).is_err(), "not synced yet");
    ingest(
        &mut archive,
        trash,
        49,
        "From: test@example.org\r\nSubject: Second\r\n\r\nSecond",
    )?;
    assert!(
        archive.undo_move(reported).is_err(),
        "only the reported UID"
    );
    let exact = ingest(
        &mut archive,
        trash,
        50,
        "From: test@example.org\r\nSubject: Second\r\n\r\nSecond",
    )?;
    archive.undo_move(reported)?;
    let back = archive.pending_moves("a")?.remove(0);
    assert_eq!(
        (back.message_id, back.uid, back.undo_of),
        (exact, 50, Some(reported))
    );
    Ok(())
}
