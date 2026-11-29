use {
    moonmail_core::{MailboxRole, MessageId},
    moonmail_mime::StalwartParser,
    moonmail_store::{Archive, FileBlobs, IncomingMessage, JunkOutcome, MoveTarget},
    std::path::Path,
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const ME: &str = "me@example.org";

fn ingest(
    archive: &mut Archive,
    root: &Path,
    mailbox: i64,
    uid: Option<u32>,
    raw: &str,
) -> Result<MessageId> {
    Ok(archive.ingest(
        &StalwartParser::default(),
        &FileBlobs::new(root),
        IncomingMessage {
            account: ME,
            mailbox,
            origin: raw,
            epoch: u32::from(uid.is_some()),
            uid,
            seen: false,
            starred: false,
            received_at: 1,
            raw: raw.as_bytes(),
        },
    )?)
}

fn message(id: &str, parent: Option<&str>, to: &str) -> String {
    let parent = parent
        .map(|parent| format!("In-Reply-To: <{parent}>\r\nReferences: <{parent}>\r\n"))
        .unwrap_or_default();
    format!(
        "From: list@example.net\r\nTo: {to}\r\nMessage-ID: <{id}>\r\n{parent}Subject: Thread {id}\r\n\r\nBody {id}"
    )
}

fn seen(root: &Path, id: MessageId) -> Result<bool> {
    let db = rusqlite::Connection::open(root.join("archive.sqlite3"))?;
    Ok(db.query_row(
        "SELECT MIN(seen) FROM occurrences WHERE message_id=?1",
        [id.0 as i64],
        |row| row.get(0),
    )?)
}

fn folders(root: &Path, id: MessageId) -> Result<Vec<i64>> {
    let db = rusqlite::Connection::open(root.join("archive.sqlite3"))?;
    let mut statement =
        db.prepare("SELECT mailbox_id FROM occurrences WHERE message_id=?1 ORDER BY mailbox_id")?;
    Ok(statement
        .query_map([id.0 as i64], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

#[test]
fn junk_sets_keywords_and_queues_a_durable_move_to_the_junk_role() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox(ME, "INBOX")?;
    let junk = archive.mailbox(ME, "Spam")?;
    let other = archive.mailbox(ME, "Lists")?;
    archive.mailbox_server_role(junk, Some(MailboxRole::Junk))?;
    let spam = ingest(
        &mut archive,
        dir.path(),
        inbox,
        Some(5),
        &message("s@x", None, ME),
    )?;
    let ham = ingest(
        &mut archive,
        dir.path(),
        other,
        Some(9),
        &message("h@x", None, ME),
    )?;

    let outcome = archive.set_junk(&[spam], Some(inbox), false, true)?;
    assert_eq!(
        outcome,
        JunkOutcome {
            marked: 1,
            moved: 1,
            unmoved: 0
        }
    );
    assert_eq!(archive.message_keywords(spam)?, ["$junk"]);
    let edits: Vec<_> = archive
        .keyword_operations(ME, 0)?
        .into_iter()
        .map(|op| (op.keyword, op.value, op.uid))
        .collect();
    assert_eq!(
        edits,
        [("$junk".into(), true, 5), ("$notjunk".into(), false, 5)]
    );
    let moves = archive.move_operations()?;
    assert_eq!(moves.len(), 1);
    assert_eq!(
        (moves[0].source_id, moves[0].destination_id, moves[0].uid),
        (inbox, junk, 5)
    );

    // A pending transfer rejects the whole batch, keywords included.
    assert!(archive.set_junk(&[ham, spam], None, false, true).is_err());
    assert!(archive.message_keywords(ham)?.is_empty());

    // Not Junk outside the Junk folder changes only the keywords.
    let outcome = archive.set_junk(&[ham], None, false, false)?;
    assert_eq!((outcome.marked, outcome.moved), (1, 0));
    assert_eq!(archive.message_keywords(ham)?, ["$notjunk"]);
    assert_eq!(archive.move_operations()?.len(), 1);
    Ok(())
}

#[test]
fn local_junk_moves_in_and_out_of_junk_and_reports_missing_folders() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox(ME, "INBOX")?;
    let junk = archive.mailbox(ME, "Junk")?;
    archive.mailbox_server_role(junk, Some(MailboxRole::Junk))?;
    let id = ingest(
        &mut archive,
        dir.path(),
        inbox,
        None,
        &message("l@x", None, ME),
    )?;

    archive.set_junk(&[id], None, true, true)?;
    assert_eq!(folders(dir.path(), id)?, [junk]);
    assert_eq!(archive.message_keywords(id)?, ["$junk"]);
    // Already in Junk: marking again moves nothing.
    assert_eq!(archive.set_junk(&[id], Some(junk), false, true)?.moved, 0);

    let outcome = archive.set_junk(&[id], Some(junk), false, false)?;
    assert_eq!((outcome.moved, outcome.unmoved), (1, 0));
    assert_eq!(folders(dir.path(), id)?, [inbox]);
    assert_eq!(archive.message_keywords(id)?, ["$notjunk"]);

    let bare = archive.mailbox("bare@example.org", "Notes")?;
    let note = archive.ingest(
        &StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        IncomingMessage {
            account: "bare@example.org",
            mailbox: bare,
            origin: "note",
            epoch: 0,
            uid: None,
            seen: false,
            starred: false,
            received_at: 1,
            raw: b"From: a@example.org\r\nSubject: Note\r\n\r\nNote",
        },
    )?;
    let outcome = archive.set_junk(&[note], Some(bare), false, true)?;
    assert_eq!((outcome.marked, outcome.moved, outcome.unmoved), (1, 0, 1));
    assert_eq!(folders(dir.path(), note)?, [bare]);
    Ok(())
}

#[test]
fn muted_threads_mark_new_replies_read_except_direct_subthreads() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox(ME, "INBOX")?;
    let root = ingest(
        &mut archive,
        dir.path(),
        inbox,
        None,
        &message("a@x", None, "list@example.net"),
    )?;
    let reply = ingest(
        &mut archive,
        dir.path(),
        inbox,
        None,
        &message("b@x", Some("a@x"), "list@example.net"),
    )?;
    assert!(!archive.thread_muted(root)?);

    let outcome = archive.set_thread_muted(reply, true)?;
    assert_eq!((outcome.messages, outcome.marked_read), (2, 2));
    assert!(seen(dir.path(), root)? && archive.thread_muted(root)?);

    let late = ingest(
        &mut archive,
        dir.path(),
        inbox,
        None,
        &message("c@x", Some("b@x"), "list@example.net"),
    )?;
    assert!(seen(dir.path(), late)?, "muted reply arrives read");

    // A reply addressed to me starts a visible subthread, and so do its replies.
    let direct = ingest(
        &mut archive,
        dir.path(),
        inbox,
        None,
        &message("d@x", Some("c@x"), ME),
    )?;
    assert!(!seen(dir.path(), direct)?);
    let under = ingest(
        &mut archive,
        dir.path(),
        inbox,
        None,
        &message("e@x", Some("d@x"), "list@example.net"),
    )?;
    assert!(!seen(dir.path(), under)?);

    // An unknown parent is skipped: the nearest known ancestor decides.
    let raw = "From: list@example.net\r\nTo: list@example.net\r\nMessage-ID: <f@x>\r\nIn-Reply-To: <missing@x>\r\nReferences: <a@x> <missing@x>\r\nSubject: Skip\r\n\r\nSkip";
    let skipped = ingest(&mut archive, dir.path(), inbox, None, raw)?;
    assert!(seen(dir.path(), skipped)?);

    // The user's later unread mark survives a local move of muted mail.
    archive.set_flag(late, "seen", false)?;
    let other = archive.mailbox(ME, "Other")?;
    archive.queue_moves(&[late], Some(inbox), MoveTarget::Folder(other))?;
    assert!(!seen(dir.path(), late)?);

    drop(archive);
    let mut archive = Archive::open(dir.path())?;
    assert!(archive.thread_muted(late)?, "mute state is durable");
    archive.set_thread_muted(root, false)?;
    let after = ingest(
        &mut archive,
        dir.path(),
        inbox,
        None,
        &message("g@x", Some("b@x"), "list@example.net"),
    )?;
    assert!(!seen(dir.path(), after)?, "unmuted thread arrives unread");
    Ok(())
}

#[test]
fn muted_replies_can_follow_the_thread_to_the_archive_per_account() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox(ME, "INBOX")?;
    let filed = archive.mailbox(ME, "Archive")?;
    archive.mailbox_server_role(filed, Some(MailboxRole::Archive))?;
    let root = ingest(
        &mut archive,
        dir.path(),
        inbox,
        None,
        &message("a@x", None, "list@example.net"),
    )?;
    archive.set_thread_muted(root, true)?;
    assert!(!archive.mute_archives(ME)?);
    archive.set_mute_archives(ME, true)?;
    assert!(!archive.mute_archives("someone@else.org")?);

    let local = ingest(
        &mut archive,
        dir.path(),
        inbox,
        None,
        &message("b@x", Some("a@x"), "list@example.net"),
    )?;
    assert_eq!(folders(dir.path(), local)?, [filed]);
    let remote = ingest(
        &mut archive,
        dir.path(),
        inbox,
        Some(7),
        &message("c@x", Some("b@x"), "list@example.net"),
    )?;
    let moves = archive.move_operations()?;
    assert_eq!(moves.len(), 1);
    assert_eq!(
        (
            moves[0].message_id,
            moves[0].destination_id,
            moves[0].state.as_str()
        ),
        (remote, filed, "queued")
    );
    assert!(seen(dir.path(), remote)?);
    Ok(())
}
