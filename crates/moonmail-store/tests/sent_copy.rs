use {
    moonmail_core::BlobStore,
    moonmail_store::{Archive, Draft, FileBlobs},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

#[test]
fn version_nineteen_migration_preserves_outbox_without_inventing_append_intent() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let draft = Draft {
        id: "legacy".into(),
        account: "me@example.org".into(),
        ..Default::default()
    };
    let blob = FileBlobs::new(dir.path()).put(b"Synthetic original")?;
    let id = archive.queue(&draft, &draft.account, &blob, &["peer@example.org".into()])?;
    drop(archive);
    let db = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    db.execute_batch(include_str!("fixtures/remove_after_v19.sql"))?;
    db.execute_batch("PRAGMA user_version=19;")?;
    let archive = Archive::open(dir.path())?;
    let item = archive.outbox_item(id)?;
    assert_eq!(item.state, "queued");
    assert_eq!(item.blob, blob);
    assert_eq!(item.sent_copy_state, "server");
    assert!(archive.pending_sent_copies(&draft.account)?.is_empty());
    archive.prepare_sent_copy(id, true)?;
    assert!(!archive.claim_sent_copy(id, "Sent")?);
    assert!(archive.claim_send(id)?);
    archive.send_result(id, "sent", "Accepted")?;
    assert_eq!(archive.pending_sent_copies(&draft.account)?, vec![id]);
    assert!(archive.claim_sent_copy(id, "Sent")?);
    assert!(!archive.claim_sent_copy(id, "Other")?);
    assert!(archive.prepare_sent_copy(id, false).is_err());
    Ok(())
}

#[test]
fn verified_sent_copy_leaves_the_default_outbox_but_stays_in_history() -> Result {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let blobs = FileBlobs::new(dir.path());
    let mut queue = |name: &str| -> Result<i64> {
        let draft = Draft {
            id: name.into(),
            account: "me@example.org".into(),
            ..Default::default()
        };
        let blob = blobs.put(name.as_bytes())?;
        Ok(archive.queue_with_message_id(
            &draft,
            &draft.account,
            &blob,
            &["peer@example.org".into()],
            Some(&format!("{name}@example.org")),
        )?)
    };
    let (verified, filed, queued) = (queue("verified")?, queue("filed")?, queue("queued")?);
    for id in [verified, filed] {
        archive.prepare_sent_copy(id, true)?;
        assert!(archive.claim_send(id)?);
        archive.send_result(id, "sent", "Accepted")?;
        assert!(archive.claim_sent_copy(id, "Sent")?);
        archive.sent_copy_result(id, "confirm", "Filed on server; awaiting read-back")?;
    }
    archive.observed_sent_copy(verified, "Sent")?;
    let ids = |history| -> Result<Vec<i64>> {
        Ok(archive
            .outbox_view(None, 50, history)?
            .rows
            .into_iter()
            .map(|item| item.id)
            .collect())
    };
    // An unverified filing still needs attention; a verified one is history.
    assert_eq!(ids(false)?, vec![queued, filed]);
    assert_eq!(ids(true)?, vec![queued, filed, verified]);
    assert_eq!(archive.outbox_pending_count()?, 2);
    assert_eq!(archive.outbox_count()?, 3);
    archive.cancel_outbox(queued)?;
    assert_eq!(ids(false)?, vec![filed]);
    Ok(())
}
