//! The read-only dry-run log: one row per queued server change.
use {
    moonmail_core::{MailQuery, MailRepository, MailboxRole},
    moonmail_mime::StalwartParser,
    moonmail_store::{Archive, FileBlobs, IncomingMessage, MoveTarget},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

#[test]
fn queued_changes_are_logged_once_with_their_server_commands() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("me@example.org", "INBOX")?;
    let filed = archive.mailbox("me@example.org", "Archive")?;
    archive.mailbox_server_role(filed, Some(MailboxRole::Archive))?;
    archive.ingest(
        &StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        IncomingMessage {
            account: "me@example.org",
            mailbox: inbox,
            origin: "dry-run",
            epoch: 7,
            uid: Some(12),
            seen: false,
            starred: false,
            received_at: 1,
            raw: b"From: peer@example.org\r\nSubject: Lunch\r\n\r\nSynthetic",
        },
    )?;
    let id = archive.page(&MailQuery::default(), 10)?.rows[0].id;
    archive.set_flag(id, "seen", true)?;
    archive.queue_moves(&[id], Some(inbox), MoveTarget::Role(MailboxRole::Archive))?;

    assert_eq!(archive.record_dry_run("me@example.org")?, 2);
    // A later pass only refreshes what is already logged.
    assert_eq!(archive.record_dry_run("me@example.org")?, 0);
    // Another account's queue is not this account's dry run.
    assert_eq!(archive.record_dry_run("other@example.org")?, 0);

    let mut logged: Vec<_> = archive
        .dry_runs(10)?
        .into_iter()
        .map(|entry| (entry.kind, entry.action, entry.command, entry.target))
        .collect();
    logged.sort();
    assert_eq!(
        logged,
        [
            (
                "flag".to_owned(),
                "Mark read".to_owned(),
                "UID STORE 12 +FLAGS.SILENT (\\Seen) in INBOX".to_owned(),
                "Lunch".to_owned()
            ),
            (
                "move".to_owned(),
                "Move INBOX to Archive".to_owned(),
                "UID MOVE 12 \"Archive\" from INBOX".to_owned(),
                "Lunch".to_owned()
            ),
        ]
    );
    archive.clear_dry_runs()?;
    assert!(archive.dry_runs(10)?.is_empty());
    Ok(())
}

#[test]
fn counts_and_logs_every_queued_change_beyond_a_display_page() -> Result {
    let dir = tempfile::tempdir()?;
    let archive = Archive::open(dir.path())?;
    let db = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    for uid in 1..=250 {
        db.execute(
            "INSERT INTO expunge_operations(account,mailbox,epoch,uid) VALUES ('me@example.org','Trash',7,?1)",
            [uid],
        )?;
    }
    // Another account's queue counts for that account only.
    db.execute(
        "INSERT INTO expunge_operations(account,mailbox,epoch,uid) VALUES ('other@example.org','Trash',7,1)",
        [],
    )?;
    assert_eq!(archive.held_back("me@example.org")?, 250);
    assert_eq!(archive.held_messages("me@example.org")?, 0);
    assert_eq!(archive.record_dry_run("me@example.org")?, 250);
    assert_eq!(archive.dry_runs(1000)?.len(), 250);
    Ok(())
}
