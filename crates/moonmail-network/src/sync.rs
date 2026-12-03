use {
    crate::{
        Account, Auth, Error, IncomingMail, InventoryBatch, Keychain, RemoteChanges, Result,
        RustImap, ScanError, ScanOutcome, mailbox_schedule::Pass, store::SyncStore,
    },
    moonmail_mime::StalwartParser,
    moonmail_store::{Archive, FileBlobs, IncomingMessage, StoredMime, SyncFlags, SyncMessage},
    std::{
        collections::{HashMap, HashSet, VecDeque},
        path::Path,
    },
};

/// Newest messages hydrated per folder during the breadth-first first stage,
/// so every folder lists recent mail before large archives backfill older mail.
pub(crate) const INITIAL_FOLDER_HYDRATION: usize = 100;

pub(crate) struct FolderSync {
    pub skipped: usize,
    pub epoch: u32,
    pub has_more: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError<E: std::error::Error + 'static> {
    #[error("Sync cancelled at a command boundary; completed durable work is retained")]
    Cancelled,
    #[error("Sync is incomplete: {0} messages exceed the 64 MiB download limit")]
    Incomplete(usize),
    #[error("incoming mail operation failed")]
    Incoming(#[source] E),
    #[error("Remote draft synchronization failed: {0}")]
    Draft(#[source] Box<Error>),
    #[error(transparent)]
    Store(#[from] moonmail_store::Error),
    #[error(transparent)]
    Ingest(
        #[from]
        moonmail_store::IngestError<moonmail_mime::StalwartError, moonmail_store::BlobError>,
    ),
}

pub fn synchronize<I: RemoteChanges>(
    incoming: &mut I,
    account: &Account,
    archive: &mut Archive,
    blobs: &FileBlobs,
    progress: impl FnMut(String),
) -> std::result::Result<(), SyncError<I::Error>> {
    synchronize_cancellable(incoming, account, archive, blobs, progress, || false)
}

pub(crate) fn check_cancel<E: std::error::Error + 'static>(
    cancelled: &impl Fn() -> bool,
) -> std::result::Result<(), SyncError<E>> {
    if cancelled() {
        Err(SyncError::Cancelled)
    } else {
        Ok(())
    }
}

/// Cancellation is checked between blocking commands, never between a remote
/// mutation and recording its outcome. Successful durable work remains resumable.
/// An in-flight command (or credential acquisition) must return before stopping.
pub fn synchronize_cancellable<I: RemoteChanges>(
    incoming: &mut I,
    account: &Account,
    archive: &mut Archive,
    blobs: &FileBlobs,
    progress: impl FnMut(String),
    cancelled: impl Fn() -> bool,
) -> std::result::Result<(), SyncError<I::Error>> {
    let mut store = SyncStore::direct(archive);
    synchronize_prioritized(
        incoming,
        account,
        &mut store,
        blobs,
        progress,
        cancelled,
        || false,
        || None,
        |_| {},
        &mut Pass::all(),
    )
    .map(|_| ())
}

fn folder_rank(folder: &crate::RemoteFolder, focused: Option<&str>) -> u8 {
    if focused.is_some_and(|name| name == folder.name) {
        0
    } else if folder.name.eq_ignore_ascii_case("INBOX")
        || folder.role == Some(moonmail_core::MailboxRole::Inbox)
    {
        1
    } else if folder.role == Some(moonmail_core::MailboxRole::Drafts) {
        2
    } else if folder.role == Some(moonmail_core::MailboxRole::Sent) {
        3
    } else {
        4
    }
}

// The schedule pass joins the existing closures; grouping them would reshape
// every caller of this internal helper.
#[allow(clippy::too_many_arguments)]
fn synchronize_prioritized<I: RemoteChanges>(
    incoming: &mut I,
    account: &Account,
    store: &mut SyncStore<'_>,
    blobs: &FileBlobs,
    mut progress: impl FnMut(String),
    cancelled: impl Fn() -> bool,
    writes_waiting: impl Fn() -> bool,
    focused: impl Fn() -> Option<(u64, String)>,
    complete_focus: impl Fn(u64),
    pass: &mut Pass<'_>,
) -> std::result::Result<Option<String>, SyncError<I::Error>> {
    check_cancel(&cancelled)?;
    let mut folders = incoming.folders().map_err(SyncError::Incoming)?;
    check_cancel(&cancelled)?;
    let gmail = incoming.supports_gmail() || account.provider == crate::Provider::Google;
    publish_folders(store, &account.email, gmail, &folders)?;
    // Only a writable account sends what is queued: folder edits, keywords,
    // moves, flags and draft deletions. A read-only account has no
    // WriteAccess, so none of these can run; it keeps them queued and
    // records what it would have sent.
    let access = account.write_access().ok();
    if let Some(access) = &access {
        if crate::folder_operations::apply(
            incoming,
            access,
            &account.email,
            &folders,
            store,
            &mut progress,
            &cancelled,
        )? {
            check_cancel(&cancelled)?;
            folders = incoming.folders().map_err(SyncError::Incoming)?;
            check_cancel(&cancelled)?;
            publish_folders(store, &account.email, gmail, &folders)?;
        }
        crate::keywords::apply(
            incoming,
            access,
            &account.email,
            store,
            &mut progress,
            &cancelled,
        )?;
        crate::moves::apply_moves(
            incoming,
            access,
            &account.email,
            store,
            &mut progress,
            &cancelled,
        )?;
        // Flush durable writes before downloading any bodies. Probe the exact UID
        // and its epoch on the selected mailbox before issuing STORE.
        for operation in store.reader().pending_flags(&account.email)? {
            check_cancel(&cancelled)?;
            let source = incoming
                .select_uid(&operation.mailbox, operation.uid)
                .map_err(SyncError::Incoming)?;
            if source.epoch == operation.epoch && source.exists {
                incoming
                    .flag(access, operation.uid, &operation.kind, operation.value)
                    .map_err(SyncError::Incoming)?;
            }
            store.write_low("acknowledge_flag", move |archive| {
                archive.acknowledge_flag(&operation)
            })?;
        }
    } else {
        crate::dry_run::record(store, &account.email)?;
    }
    // Yield inventory to writes only after finishing in-flight transfers.
    let cancelled = || cancelled() || writes_waiting();
    let drafts = match store
        .reader()
        .role_mailbox(&account.email, moonmail_core::MailboxRole::Drafts)
    {
        Ok(id) => Some(id),
        Err(moonmail_store::Error::Invalid(_)) => None,
        Err(e) => return Err(e.into()),
    };
    let mut draft_error = None;
    let mut skipped = 0usize;
    let initial_focus = focused().map(|(_, name)| name);
    folders.sort_by_key(|folder| folder_rank(folder, initial_focus.as_deref()));
    let mut inbox_to_watch = None;
    if let Some(access) = &access {
        crate::remote_drafts::deletions(incoming, access, &account.email, store, &cancelled)?;
    }
    let mut enabled = Vec::new();
    let mut stage1 = VecDeque::new();
    for folder in folders {
        let email = account.email.clone();
        let name = folder.name.clone();
        let mailbox = store.write_low("ensure_mailbox", move |archive| {
            archive.mailbox(&email, &name)
        })?;
        if !folder.selectable || !store.reader().sync_enabled(mailbox)? {
            continue;
        }
        // IDLE starts by refreshing INBOX, so it stays watched on passes
        // that skip it for its schedule.
        if folder.name.eq_ignore_ascii_case("INBOX")
            && crate::mailbox_schedule::watch_inbox(account, &folder.name)
        {
            inbox_to_watch = Some(folder.name.clone());
        }
        let due = pass.due(account, &folder.name);
        let idx = enabled.len();
        enabled.push((folder, mailbox));
        if due {
            stage1.push_back(idx);
        }
    }
    let index_by_name: HashMap<String, usize> = enabled
        .iter()
        .enumerate()
        .map(|(idx, (folder, _))| (folder.name.clone(), idx))
        .collect();
    let mut stage2 = VecDeque::new();
    let mut completed = HashSet::new();
    loop {
        check_cancel(&cancelled)?;
        let pending_focus = match focused() {
            Some((generation, name)) => match index_by_name.get(&name).copied() {
                Some(idx) if !completed.contains(&idx) => Some((generation, idx)),
                // Folder was already completed in this pass, disabled, or removed:
                // clear the one-time focus request so it cannot override later schedules.
                _ => {
                    complete_focus(generation);
                    None
                },
            },
            None => None,
        };
        let (idx, limit, from_stage1, focus_generation) =
            if let Some((generation, idx)) = pending_focus {
                stage1.retain(|&i| i != idx);
                stage2.retain(|&i| i != idx);
                (idx, None, false, Some(generation))
            } else if let Some(idx) = stage1.pop_front() {
                if completed.contains(&idx) {
                    continue;
                }
                let limit =
                    (!stage1.is_empty() || !stage2.is_empty()).then_some(INITIAL_FOLDER_HYDRATION);
                (idx, limit, true, None)
            } else if let Some(idx) = stage2.pop_front() {
                if completed.contains(&idx) {
                    continue;
                }
                (idx, None, false, None)
            } else {
                break;
            };
        let (ref folder, mailbox) = enabled[idx];
        let preempted = || {
            focused()
                .and_then(|(_, name)| index_by_name.get(&name).copied())
                .is_some_and(|target| target != idx && !completed.contains(&target))
        };
        let outcome = sync_folder_budgeted(
            incoming,
            account,
            store,
            blobs,
            (&folder.name, drafts == Some(mailbox)),
            limit,
            &mut progress,
            || cancelled() || preempted(),
        );
        match outcome {
            Ok(result) => {
                if result.has_more {
                    stage2.push_back(idx);
                } else {
                    completed.insert(idx);
                    if let Some(generation) = focus_generation {
                        complete_focus(generation);
                    }
                    if let Some((generation, name)) = focused()
                        && name == folder.name
                    {
                        complete_focus(generation);
                    }
                    skipped += result.skipped;
                    pass.refreshed(&folder.name);
                    if drafts == Some(mailbox) {
                        match crate::remote_drafts::sync(
                            incoming,
                            access.as_ref(),
                            account,
                            store,
                            blobs,
                            (&folder.name, mailbox, result.epoch),
                            &cancelled,
                        ) {
                            Err(e @ SyncError::Draft(_)) => draft_error = Some(e),
                            other => other?,
                        }
                        if let Some(access) = &access {
                            crate::remote_drafts::deletions(
                                incoming,
                                access,
                                &account.email,
                                store,
                                &cancelled,
                            )?;
                        }
                    }
                }
            },
            Err(SyncError::Cancelled) if !cancelled() && preempted() => {
                if from_stage1 {
                    stage1.push_front(idx);
                } else {
                    stage2.push_front(idx);
                }
            },
            Err(error) => return Err(error),
        }
    }
    check_cancel(&cancelled)?;
    let email = account.email.clone();
    store.write_low("reconcile_sent", move |archive| {
        archive.reconcile_sent(&email)
    })?;
    if let Some(error) = draft_error {
        return Err(error);
    }
    if skipped > 0 {
        Err(SyncError::Incomplete(skipped))
    } else {
        Ok(inbox_to_watch)
    }
}

enum OwnedInventoryBatch {
    Metadata(u32, u32, Vec<SyncMessage>),
    Live(u32, u32, Vec<u32>),
    Flags(u32, u32, Vec<SyncFlags>),
    Vanished(u32, u32, u32, u32),
}

/// Refresh one user-focused mailbox on demand, including Drafts sync and Sent
/// reconciliation when the focused mailbox holds those roles.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_focused_folder<I: RemoteChanges>(
    incoming: &mut I,
    account: &Account,
    store: &mut SyncStore<'_>,
    blobs: &FileBlobs,
    folder: &str,
    mut progress: impl FnMut(String),
    cancelled: impl Fn() -> bool,
) -> std::result::Result<usize, SyncError<I::Error>> {
    let mailbox = {
        let email = account.email.clone();
        let name = folder.to_owned();
        store.write_low("sync_focused_mailbox", move |archive| {
            archive.mailbox(&email, &name)
        })?
    };
    let drafts = match store
        .reader()
        .role_mailbox(&account.email, moonmail_core::MailboxRole::Drafts)
    {
        Ok(id) => Some(id),
        Err(moonmail_store::Error::Invalid(_)) => None,
        Err(e) => return Err(e.into()),
    };
    let access = account.write_access().ok();
    if drafts == Some(mailbox)
        && let Some(access) = &access
    {
        crate::remote_drafts::deletions(incoming, access, &account.email, store, &cancelled)?;
    }
    let (skipped, epoch) = sync_folder(
        incoming,
        account,
        store,
        blobs,
        (folder, drafts == Some(mailbox)),
        &mut progress,
        &cancelled,
    )?;
    if drafts == Some(mailbox) {
        crate::remote_drafts::sync(
            incoming,
            access.as_ref(),
            account,
            store,
            blobs,
            (folder, mailbox, epoch),
            &cancelled,
        )?;
        if let Some(access) = &access {
            crate::remote_drafts::deletions(incoming, access, &account.email, store, &cancelled)?;
        }
    }
    let email = account.email.clone();
    store.write_low("reconcile_sent", move |archive| {
        archive.reconcile_sent(&email)
    })?;
    Ok(skipped)
}

/// Refresh one selected mailbox after a push using its durable UID inventory.
pub(crate) fn sync_folder<I: IncomingMail>(
    incoming: &mut I,
    account: &Account,
    store: &mut SyncStore<'_>,
    blobs: &FileBlobs,
    (folder, retire_drafts): (&str, bool),
    progress: impl FnMut(String),
    cancelled: impl Fn() -> bool,
) -> std::result::Result<(usize, u32), SyncError<I::Error>> {
    let result = sync_folder_budgeted(
        incoming,
        account,
        store,
        blobs,
        (folder, retire_drafts),
        None,
        progress,
        cancelled,
    )?;
    Ok((result.skipped, result.epoch))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_folder_budgeted<I: IncomingMail>(
    incoming: &mut I,
    account: &Account,
    store: &mut SyncStore<'_>,
    blobs: &FileBlobs,
    (folder, retire_drafts): (&str, bool),
    limit: Option<usize>,
    mut progress: impl FnMut(String),
    cancelled: impl Fn() -> bool,
) -> std::result::Result<FolderSync, SyncError<I::Error>> {
    if store.is_managed() {
        return sync_folder_managed(
            incoming,
            account,
            store,
            blobs,
            (folder, retire_drafts),
            limit,
            progress,
            cancelled,
        );
    }
    let Some(archive) = store.direct_mut() else {
        return Err(SyncError::Store(moonmail_store::Error::Invalid(
            "Direct archive unavailable",
        )));
    };
    let mut skipped = 0;
    let mut processed = 0usize;
    let mut has_more = false;
    let parser = StalwartParser::default();
    progress(format!("Checking {folder}"));
    check_cancel(&cancelled)?;
    let mailbox = archive.mailbox(&account.email, folder)?;
    let (epoch, modseq) = inventory(incoming, archive, mailbox, folder, &cancelled)?;
    let mut before = u64::from(u32::MAX) + 1;
    'pages: loop {
        check_cancel(&cancelled)?;
        let messages = archive.missing_sync_messages(before)?;
        let Some(last) = messages.last() else { break };
        if limit.is_some_and(|max| processed >= max) {
            has_more = true;
            break;
        }
        before = u64::from(last.uid);
        let messages = archive.link_cached_messages(mailbox, epoch, messages)?;
        let mut remaining = messages.as_slice();
        while let Some(first) = remaining.first() {
            check_cancel(&cancelled)?;
            if limit.is_some_and(|max| processed >= max) {
                has_more = true;
                break 'pages;
            }
            if first.size > BODY_LIMIT {
                skipped += 1;
                processed += 1;
                progress(format!("Skipped UID {}: exceeds 64 MiB", first.uid));
                remaining = &remaining[1..];
                continue;
            }
            let budget = limit.map_or(usize::MAX, |max| max.saturating_sub(processed));
            let count = body_batch_len(remaining).min(budget).max(1);
            let (batch, rest) = remaining.split_at(count);
            remaining = rest;
            let uids: Vec<_> = batch.iter().map(|m| m.uid).collect();
            let mut bodies = if count > 1 {
                incoming.fetch_batch(&uids).map_err(SyncError::Incoming)?
            } else {
                Default::default()
            };
            for message in batch {
                check_cancel(&cancelled)?;
                let raw = match bodies.remove(&message.uid) {
                    Some(raw) => raw,
                    None => match incoming.fetch(message.uid).map_err(SyncError::Incoming)? {
                        Some(raw) => raw,
                        None => continue,
                    },
                };
                check_cancel(&cancelled)?;
                let stored = StoredMime::prepare(&parser, blobs, &raw)?;
                archive.ingest_stored_staged(
                    IncomingMessage {
                        account: &account.email,
                        mailbox,
                        origin: &message
                            .gmail
                            .as_ref()
                            .map(|g| format!("imap:gmail:{}", g.msgid))
                            .unwrap_or_else(|| format!("imap:{mailbox}:{epoch}:{}", message.uid)),
                        epoch,
                        uid: Some(message.uid),
                        seen: message.seen,
                        starred: message.starred,
                        received_at: message.received_at,
                        raw: stored,
                    },
                    &message.keywords,
                    message.gmail.as_ref(),
                )?;
                processed += 1;
                progress(format!("Downloaded {} · UID {}", folder, message.uid));
            }
        }
    }
    check_cancel(&cancelled)?;
    if !has_more && let Some(modseq) = modseq {
        archive.publish_sync_checkpoint(mailbox, modseq)?;
    }
    Ok(FolderSync {
        skipped,
        epoch,
        has_more,
    })
}

/// Managed `ArchiveWriterHandle` path: keeps network scans and `StoredMime::prepare`
/// completely off the writer thread and avoids cross-account `TEMP` table collisions.
#[allow(clippy::too_many_arguments)]
fn sync_folder_managed<I: IncomingMail>(
    incoming: &mut I,
    account: &Account,
    store: &mut SyncStore<'_>,
    blobs: &FileBlobs,
    (folder, retire_drafts): (&str, bool),
    limit: Option<usize>,
    mut progress: impl FnMut(String),
    cancelled: impl Fn() -> bool,
) -> std::result::Result<FolderSync, SyncError<I::Error>> {
    let mut skipped = 0;
    let mut processed = 0usize;
    let mut has_more = false;
    let parser = StalwartParser::default();
    progress(format!("Checking {folder}"));
    check_cancel(&cancelled)?;
    let mailbox = {
        let email = account.email.clone();
        let name = folder.to_owned();
        store.write_low("sync_mailbox", move |archive| {
            archive.mailbox(&email, &name)
        })?
    };
    let (base_generation, previous) = store.reader().mailbox_inventory_base(mailbox)?;
    let mut chunks = Vec::new();
    let mut scan_upper = 0u32;
    let outcome = incoming
        .scan_changes(folder, previous, |epoch, upper, batch| {
            check_cancel(&cancelled)?;
            scan_upper = upper;
            match batch {
                InventoryBatch::Metadata(rows) => {
                    chunks.push(OwnedInventoryBatch::Metadata(epoch, upper, rows.to_vec()));
                },
                InventoryBatch::Live(uids) => {
                    chunks.push(OwnedInventoryBatch::Live(epoch, upper, uids.to_vec()));
                },
                InventoryBatch::Flags(flags) => {
                    let owned = flags
                        .iter()
                        .map(|f| SyncFlags {
                            uid: f.uid,
                            seen: f.seen,
                            starred: f.starred,
                            keywords: f.keywords.clone(),
                        })
                        .collect();
                    chunks.push(OwnedInventoryBatch::Flags(epoch, upper, owned));
                },
                InventoryBatch::Vanished(lo, hi) => {
                    chunks.push(OwnedInventoryBatch::Vanished(epoch, upper, lo, hi));
                },
            }
            check_cancel(&cancelled)
        })
        .map_err(|error| match error {
            ScanError::Incoming(error) => SyncError::Incoming(error),
            ScanError::Sink(error) => error,
        })?;
    check_cancel(&cancelled)?;
    let (epoch, modseq, generation, missing_messages) = match outcome {
        ScanOutcome::Unchanged(base) => {
            return Ok(FolderSync {
                skipped: 0,
                epoch: base.epoch,
                has_more: false,
            });
        },
        ScanOutcome::Complete { kind, modseq } => {
            // Stage in bounded 250-row `write_low` tasks keyed by an isolated
            // `scan_id` so `write_high` user clicks preempt between slices and
            // concurrent account syncs never collide on shared TEMP tables.
            const STAGE_SLICE: usize = 250;
            let scan_id = store.write_low("sync_begin_scan", move |archive| {
                archive.begin_managed_sync_scan(mailbox, base_generation)
            })?;
            let mut scanned_metadata = Vec::new();
            let staged: std::result::Result<(u32, i64), SyncError<I::Error>> = (|| {
                for chunk in chunks {
                    check_cancel(&cancelled)?;
                    match chunk {
                        OwnedInventoryBatch::Metadata(epoch, upper, rows) => {
                            if rows.is_empty() {
                                store.write_low("sync_stage_inventory", move |archive| {
                                    archive.stage_managed_sync_inventory(scan_id, epoch, upper, &[])
                                })?;
                            } else {
                                scanned_metadata.extend(rows.iter().cloned());
                                for slice in rows.chunks(STAGE_SLICE) {
                                    check_cancel(&cancelled)?;
                                    let slice = slice.to_vec();
                                    store.write_low("sync_stage_inventory", move |archive| {
                                        archive.stage_managed_sync_inventory(
                                            scan_id, epoch, upper, &slice,
                                        )
                                    })?;
                                }
                            }
                        },
                        OwnedInventoryBatch::Live(epoch, upper, uids) => {
                            if uids.is_empty() {
                                store.write_low("sync_stage_live", move |archive| {
                                    archive.stage_managed_sync_live(scan_id, epoch, upper, &[])
                                })?;
                            } else {
                                for slice in uids.chunks(STAGE_SLICE) {
                                    check_cancel(&cancelled)?;
                                    let slice = slice.to_vec();
                                    store.write_low("sync_stage_live", move |archive| {
                                        archive
                                            .stage_managed_sync_live(scan_id, epoch, upper, &slice)
                                    })?;
                                }
                            }
                        },
                        OwnedInventoryBatch::Flags(epoch, upper, flags) => {
                            if flags.is_empty() {
                                store.write_low("sync_stage_flags", move |archive| {
                                    archive.stage_managed_sync_flags(scan_id, epoch, upper, &[])
                                })?;
                            } else {
                                for slice in flags.chunks(STAGE_SLICE) {
                                    check_cancel(&cancelled)?;
                                    let slice = slice.to_vec();
                                    store.write_low("sync_stage_flags", move |archive| {
                                        archive
                                            .stage_managed_sync_flags(scan_id, epoch, upper, &slice)
                                    })?;
                                }
                            }
                        },
                        OwnedInventoryBatch::Vanished(epoch, upper, lo, hi) => {
                            store.write_low("sync_stage_vanished", move |archive| {
                                archive.stage_managed_sync_vanished(scan_id, epoch, upper, lo, hi)
                            })?;
                        },
                    }
                }
                check_cancel(&cancelled)?;
                Ok(store.write_low("sync_merge_inventory", move |archive| {
                    archive.merge_managed_sync_scan(scan_id, mailbox, kind, retire_drafts)
                })?)
            })();
            let (epoch, generation) = match staged {
                Ok(result) => result,
                Err(error) => {
                    let _ = store.write_low("sync_discard_scan", move |archive| {
                        archive.discard_managed_sync_scan(scan_id)
                    });
                    return Err(error);
                },
            };
            // Compute missing messages off the writer thread on the read-only handle.
            let missing =
                store
                    .reader()
                    .filter_missing_sync_messages(mailbox, epoch, &scanned_metadata)?;
            (epoch, modseq, generation, missing)
        },
    };
    let required_uids: Vec<u32> = missing_messages.iter().map(|m| m.uid).collect();
    'chunks: for chunk in missing_messages.chunks(100) {
        check_cancel(&cancelled)?;
        if limit.is_some_and(|max| processed >= max) {
            has_more = true;
            break;
        }
        let chunk_owned = chunk.to_vec();
        let messages = store.write_low("sync_link_cached", move |archive| {
            archive.link_cached_messages_for_generation(mailbox, epoch, generation, chunk_owned)
        })?;
        let mut remaining = messages.as_slice();
        while let Some(first) = remaining.first() {
            check_cancel(&cancelled)?;
            if limit.is_some_and(|max| processed >= max) {
                has_more = true;
                break 'chunks;
            }
            if first.size > BODY_LIMIT {
                skipped += 1;
                processed += 1;
                progress(format!("Skipped UID {}: exceeds 64 MiB", first.uid));
                remaining = &remaining[1..];
                continue;
            }
            let budget = limit.map_or(usize::MAX, |max| max.saturating_sub(processed));
            let count = body_batch_len(remaining).min(budget).max(1);
            let (batch, rest) = remaining.split_at(count);
            remaining = rest;
            let uids: Vec<_> = batch.iter().map(|m| m.uid).collect();
            let mut bodies = if count > 1 {
                incoming.fetch_batch(&uids).map_err(SyncError::Incoming)?
            } else {
                Default::default()
            };
            for message in batch {
                check_cancel(&cancelled)?;
                let raw = match bodies.remove(&message.uid) {
                    Some(raw) => raw,
                    None => match incoming.fetch(message.uid).map_err(SyncError::Incoming)? {
                        Some(raw) => raw,
                        None => continue,
                    },
                };
                check_cancel(&cancelled)?;
                // Blob I/O, hashing, and MIME parsing stay off the writer thread.
                let stored = StoredMime::prepare(&parser, blobs, &raw)?;
                let email = account.email.clone();
                let origin = message
                    .gmail
                    .as_ref()
                    .map(|g| format!("imap:gmail:{}", g.msgid))
                    .unwrap_or_else(|| format!("imap:{mailbox}:{epoch}:{}", message.uid));
                let uid = message.uid;
                let seen = message.seen;
                let starred = message.starred;
                let received_at = message.received_at;
                let keywords = message.keywords.clone();
                let gmail = message.gmail.clone();
                store.write_low("sync_ingest_staged", move |archive| {
                    archive.ingest_stored_for_generation(
                        IncomingMessage {
                            account: &email,
                            mailbox,
                            origin: &origin,
                            epoch,
                            uid: Some(uid),
                            seen,
                            starred,
                            received_at,
                            raw: stored,
                        },
                        &keywords,
                        gmail.as_ref(),
                        generation,
                    )
                })?;
                processed += 1;
                progress(format!("Downloaded {} · UID {}", folder, message.uid));
            }
        }
    }
    check_cancel(&cancelled)?;
    if !has_more && let Some(modseq) = modseq {
        store.write_low("sync_publish_checkpoint", move |archive| {
            archive.publish_sync_checkpoint_for_generation(
                mailbox,
                epoch,
                scan_upper,
                generation,
                modseq,
                &required_uids,
            )
        })?;
    }
    Ok(FolderSync {
        skipped,
        epoch,
        has_more,
    })
}

fn publish_folders(
    store: &mut SyncStore<'_>,
    account: &str,
    gmail: bool,
    folders: &[crate::RemoteFolder],
) -> moonmail_store::Result<()> {
    struct FolderEntry {
        name: String,
        delimiter: Option<String>,
        selectable: bool,
        role: Option<moonmail_core::MailboxRole>,
        enabled: bool,
    }
    let account = account.to_owned();
    let entries: Vec<FolderEntry> = folders
        .iter()
        .map(|folder| {
            let important = folder.role == Some(moonmail_core::MailboxRole::Important)
                || ["[Gmail]/Important", "[Google Mail]/Important"]
                    .iter()
                    .any(|name| folder.name.eq_ignore_ascii_case(name));
            FolderEntry {
                name: folder.name.clone(),
                delimiter: folder.delimiter.clone(),
                selectable: folder.selectable,
                role: folder.role,
                enabled: !gmail || !important,
            }
        })
        .collect();
    store.write_low("publish_folders", move |archive| {
        archive.discover_mailboxes(
            &account,
            entries
                .iter()
                .map(|entry| (entry.name.as_str(), entry.enabled)),
        )?;
        for entry in &entries {
            let mailbox = archive.mailbox(&account, &entry.name)?;
            archive.mailbox_hierarchy(mailbox, entry.delimiter.as_deref(), entry.selectable)?;
            archive.mailbox_server_role(mailbox, entry.role)?;
        }
        Ok(())
    })
}

const BODY_LIMIT: u32 = 64 * 1024 * 1024;
// The first eligible message may exceed the ordinary 8 MiB batch budget.
fn body_batch_len(messages: &[crate::RemoteMessage]) -> usize {
    let mut bytes = 0u64;
    messages
        .iter()
        .take(32)
        .take_while(|m| {
            bytes += u64::from(m.size);
            bytes <= 8 * 1024 * 1024
        })
        .count()
        .max(1)
}

fn inventory<I: IncomingMail>(
    incoming: &mut I,
    archive: &mut Archive,
    mailbox: i64,
    folder: &str,
    cancelled: &impl Fn() -> bool,
) -> std::result::Result<(u32, Option<u64>), SyncError<I::Error>> {
    let previous = archive.begin_mailbox_inventory(mailbox)?;
    let outcome = incoming
        .scan_changes(folder, previous, |epoch, upper, batch| {
            check_cancel(cancelled)?;
            match batch {
                InventoryBatch::Metadata(rows) => {
                    archive.stage_sync_inventory(epoch, upper, rows)?
                },
                InventoryBatch::Live(uids) => archive.stage_sync_live(epoch, upper, uids)?,
                InventoryBatch::Flags(flags) => archive.stage_sync_flags(epoch, upper, flags)?,
                InventoryBatch::Vanished(lo, hi) => {
                    archive.stage_sync_vanished(epoch, upper, lo, hi)?
                },
            }
            check_cancel(cancelled)
        })
        .map_err(|error| match error {
            ScanError::Incoming(error) => SyncError::Incoming(error),
            ScanError::Sink(error) => error,
        })?;
    check_cancel(cancelled)?;
    match outcome {
        ScanOutcome::Unchanged(base) => Ok((base.epoch, None)),
        ScanOutcome::Complete { kind, modseq } => {
            Ok((archive.merge_sync_inventory(mailbox, kind)?, modseq))
        },
    }
}

pub fn sync_account(root: &Path, progress: impl FnMut(String)) -> Result<()> {
    sync_account_cancellable(root, progress, || false)
}

pub fn sync_account_cancellable(
    root: &Path,
    progress: impl FnMut(String),
    cancelled: impl Fn() -> bool,
) -> Result<()> {
    sync_accounts_with(root, &Auth::new(Keychain), progress, cancelled)
}

/// Sync every registered account with credentials from `auth`. The app uses
/// macOS Keychain; tests substitute a disposable store.
pub fn sync_accounts_with<C>(
    root: &Path,
    auth: &Auth<C>,
    mut progress: impl FnMut(String),
    cancelled: impl Fn() -> bool,
) -> Result<()>
where
    C: crate::CredentialStore + Sync,
    Error: From<crate::AuthError<C::Error>>,
{
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let accounts = Account::load_all(root)?;
    if accounts.is_empty() {
        return Err(Error::Invalid("Connect an account first"));
    }
    let accounts: Vec<_> = accounts.into_iter().filter(|a| !a.offline).collect();
    if accounts.is_empty() {
        return Err(Error::Invalid("Every account is offline"));
    }
    // Ensure schema and WAL journal mode are initialized once before parallel
    // account threads open connections to a fresh archive.
    Archive::open(root)?;
    use std::{
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread,
        time::Duration,
    };
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let (sender, events) = mpsc::sync_channel(64);
        for account in accounts {
            let sender = sender.clone();
            let stop = &stop;
            thread::Builder::new()
                .name("moonmail-sync".into())
                .spawn_scoped(scope, move || {
                    let report = |message| {
                        let _ = sender.send(Ok(format!("{} · {message}", account.email)));
                    };
                    let result = sync_connected_account(root, auth, &account, report, || {
                        stop.load(Ordering::Acquire)
                    });
                    if let Err(source) = result {
                        let _ = sender.send(Err(Error::AccountSync {
                            account: account.email,
                            source: Box::new(source),
                        }));
                    }
                })?;
        }
        drop(sender);
        let mut failure = None;
        loop {
            if cancelled() {
                stop.store(true, Ordering::Release);
            }
            match events.recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(message)) => progress(message),
                Ok(Err(error)) => {
                    progress(error.to_string());
                    failure.get_or_insert(error);
                },
                Err(mpsc::RecvTimeoutError::Timeout) => {},
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        failure.map_or(Ok(()), Err)
    })
}

fn sync_connected_account<C>(
    root: &Path,
    auth: &Auth<C>,
    account: &Account,
    progress: impl FnMut(String),
    cancelled: impl Fn() -> bool,
) -> Result<()>
where
    C: crate::CredentialStore,
    Error: From<crate::AuthError<C::Error>>,
{
    let secret = auth.credentials_for(account)?;
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let mut archive = Archive::open(root)?;
    if account.transport == crate::Transport::Jmap {
        return crate::jmap::Client::connect(account, &secret)?.sync(
            &account.email,
            &mut archive,
            &FileBlobs::new(root),
            progress,
            cancelled,
        );
    }
    let mut incoming = RustImap::connect(account, &secret)?;
    archive.invalidate_jmap(&account.email)?;
    let mut store = SyncStore::direct(&mut archive);
    sync_session(
        root,
        account,
        &mut incoming,
        &mut store,
        progress,
        cancelled,
        || false,
        || None,
        |_| {},
        &mut Pass::all(),
    )
    .map(|_| ())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_session(
    root: &Path,
    account: &Account,
    incoming: &mut RustImap,
    store: &mut SyncStore<'_>,
    progress: impl FnMut(String),
    cancelled: impl Fn() -> bool,
    writes_waiting: impl Fn() -> bool,
    focused: impl Fn() -> Option<(u64, String)>,
    complete_focus: impl Fn(u64),
    pass: &mut Pass<'_>,
) -> Result<Option<String>> {
    let inbox_to_watch = synchronize_prioritized(
        incoming,
        account,
        store,
        &FileBlobs::new(root),
        progress,
        &cancelled,
        writes_waiting,
        focused,
        complete_focus,
        pass,
    )?;
    // A read-only account appends no Sent copy.
    let Ok(access) = account.write_access() else {
        return Ok(inbox_to_watch);
    };
    // A copy awaiting read-back stays pending; check each entry once per Sync.
    let mut checked = std::collections::BTreeSet::new();
    loop {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let pending: Vec<_> = store
            .reader()
            .pending_sent_copies(&account.email)?
            .into_iter()
            .filter(|id| checked.insert(*id))
            .collect();
        if pending.is_empty() {
            break;
        }
        for id in pending {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            crate::sent_copy::save_native_store(
                incoming,
                &access,
                account,
                store,
                &FileBlobs::new(root),
                id,
            )
            .map_err(|error| Error::SentCopyPending(Box::new(error)))?;
        }
    }
    Ok(inbox_to_watch)
}

impl From<SyncError<Error>> for Error {
    fn from(error: SyncError<Error>) -> Self {
        match error {
            SyncError::Incoming(error) => error,
            SyncError::Draft(error) => *error,
            SyncError::Store(error) => error.into(),
            SyncError::Ingest(error) => error.into(),
            SyncError::Cancelled => Error::Cancelled,
            SyncError::Incomplete(count) => Error::IncompleteSync(count),
        }
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::{RemoteFolder, RemoteMessage, RemoteSnapshot, WriteAccess},
        moonmail_core::{MailQuery, MailRepository, MailboxRole},
        moonmail_store::{InventoryKind, SyncCheckpoint},
        std::cell::RefCell,
    };

    type FetchHook = Box<dyn FnMut(&str, u32)>;

    struct MultiFolder {
        folders: Vec<(RemoteFolder, u32)>,
        current: String,
        fetched: Vec<(String, u32)>,
        on_fetch: Option<FetchHook>,
    }

    impl IncomingMail for MultiFolder {
        type Error = std::io::Error;

        fn folders(&mut self) -> std::result::Result<Vec<RemoteFolder>, Self::Error> {
            Ok(self
                .folders
                .iter()
                .map(|(f, _)| RemoteFolder {
                    name: f.name.clone(),
                    delimiter: f.delimiter.clone(),
                    selectable: f.selectable,
                    role: f.role,
                })
                .collect())
        }

        fn snapshot(&mut self, folder: &str) -> std::result::Result<RemoteSnapshot, Self::Error> {
            self.current = folder.to_owned();
            let count = self
                .folders
                .iter()
                .find(|(f, _)| f.name == folder)
                .map_or(0, |(_, count)| *count);
            Ok(RemoteSnapshot {
                epoch: 11,
                messages: (1..=count)
                    .map(|uid| RemoteMessage {
                        gmail: None,
                        keywords: Vec::new(),
                        uid,
                        seen: false,
                        starred: false,
                        size: 80,
                        received_at: 1_700_000_000 + i64::from(uid),
                    })
                    .collect(),
            })
        }

        fn scan_changes<S>(
            &mut self,
            folder: &str,
            _previous: Option<SyncCheckpoint>,
            mut sink: impl FnMut(u32, u32, InventoryBatch<'_>) -> std::result::Result<(), S>,
        ) -> std::result::Result<ScanOutcome, ScanError<Self::Error, S>> {
            let snap = self.snapshot(folder).map_err(ScanError::Incoming)?;
            let upper = snap.messages.last().map_or(0, |m| m.uid);
            sink(snap.epoch, upper, InventoryBatch::Metadata(&[])).map_err(ScanError::Sink)?;
            for batch in snap.messages.chunks(1000) {
                sink(snap.epoch, upper, InventoryBatch::Metadata(batch))
                    .map_err(ScanError::Sink)?;
            }
            Ok(ScanOutcome::Complete {
                kind: InventoryKind::Full,
                modseq: Some(42),
            })
        }

        fn fetch(&mut self, uid: u32) -> std::result::Result<Option<Vec<u8>>, Self::Error> {
            let folder = self.current.clone();
            self.fetched.push((folder.clone(), uid));
            if let Some(hook) = &mut self.on_fetch {
                hook(&folder, uid);
            }
            Ok(Some(
                format!(
                    "From: sender@example.org\r\nTo: me@example.com\r\nSubject: {folder} {uid}\r\n\r\nBody {uid}"
                )
                .into_bytes(),
            ))
        }
    }

    impl RemoteChanges for MultiFolder {
        fn flag(
            &mut self,
            _access: &WriteAccess,
            _: u32,
            _: &str,
            _: bool,
        ) -> std::result::Result<(), Self::Error> {
            Ok(())
        }
    }

    fn folder(name: &str, role: Option<MailboxRole>) -> RemoteFolder {
        RemoteFolder {
            name: name.into(),
            delimiter: Some("/".into()),
            selectable: true,
            role,
        }
    }

    #[test]
    fn breadth_first_hydrates_every_folder_before_backfilling_large_archives()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut archive = Archive::open(dir.path())?;
        let blobs = FileBlobs::new(dir.path());
        let account = Account::fastmail("me@example.com")?;
        let mut server = MultiFolder {
            folders: vec![
                (folder("Archive", Some(MailboxRole::Archive)), 150),
                (folder("INBOX", Some(MailboxRole::Inbox)), 5),
                (folder("cardinalmercier", None), 12),
            ],
            current: String::new(),
            fetched: Vec::new(),
            on_fetch: None,
        };
        synchronize_prioritized(
            &mut server,
            &account,
            &mut SyncStore::direct(&mut archive),
            &blobs,
            |_| {},
            || false,
            || false,
            || None,
            |_| {},
            &mut Pass::all(),
        )?;
        // Stage 1: INBOX (5), newest 100 of Archive, all 12 of cardinalmercier.
        // Stage 2: remaining 50 older messages of Archive.
        let first_cardinal = server
            .fetched
            .iter()
            .position(|(name, _)| name == "cardinalmercier")
            .ok_or("cardinalmercier not fetched")?;
        let last_archive = server
            .fetched
            .iter()
            .rposition(|(name, _)| name == "Archive")
            .ok_or("Archive not fetched")?;
        let archive_before_cardinal = server.fetched[..first_cardinal]
            .iter()
            .filter(|(name, _)| name == "Archive")
            .count();
        assert_eq!(archive_before_cardinal, INITIAL_FOLDER_HYDRATION);
        assert!(
            first_cardinal < last_archive,
            "cardinalmercier must hydrate before Archive finishes backfilling"
        );
        assert_eq!(archive.total()?, 167);
        let cardinal_id = archive.mailbox(&account.email, "cardinalmercier")?;
        assert_eq!(
            archive
                .page(
                    &MailQuery {
                        mailbox: Some(cardinal_id),
                        ..Default::default()
                    },
                    50
                )?
                .rows
                .len(),
            12
        );
        let archive_id = archive.mailbox(&account.email, "Archive")?;
        assert!(
            archive.sync_checkpoint(archive_id)?.is_some(),
            "checkpoint publishes once backfill completes"
        );
        Ok(())
    }

    #[test]
    fn focusing_a_folder_preempts_large_archive_and_completes_selected_folder_first()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut archive = Archive::open(dir.path())?;
        let blobs = FileBlobs::new(dir.path());
        let account = Account::fastmail("me@example.com")?;
        let focus = std::rc::Rc::new(RefCell::new(None::<(u64, String)>));
        let triggered = std::rc::Rc::new(std::cell::Cell::new(false));
        let trigger = focus.clone();
        let flag = triggered.clone();
        let mut server = MultiFolder {
            folders: vec![
                (folder("Archive", Some(MailboxRole::Archive)), 150),
                (folder("cardinalmercier", None), 120),
            ],
            current: String::new(),
            fetched: Vec::new(),
            on_fetch: Some(Box::new(move |name, _| {
                if name == "Archive" && !flag.replace(true) {
                    *trigger.borrow_mut() = Some((1, "cardinalmercier".into()));
                }
            })),
        };
        let complete = focus.clone();
        synchronize_prioritized(
            &mut server,
            &account,
            &mut SyncStore::direct(&mut archive),
            &blobs,
            |_| {},
            || false,
            || false,
            || focus.borrow().clone(),
            move |generation| {
                let mut guard = complete.borrow_mut();
                if guard.as_ref().is_some_and(|(g, _)| *g == generation) {
                    *guard = None;
                }
            },
            &mut Pass::all(),
        )?;
        assert!(
            focus.borrow().is_none(),
            "satisfied focus request must be cleared"
        );
        let first_cardinal = server
            .fetched
            .iter()
            .position(|(name, _)| name == "cardinalmercier")
            .ok_or("cardinalmercier not fetched")?;
        let last_cardinal = server
            .fetched
            .iter()
            .rposition(|(name, _)| name == "cardinalmercier")
            .ok_or("cardinalmercier not fetched")?;
        assert_eq!(
            first_cardinal, 1,
            "Archive yields right after the user clicks cardinalmercier"
        );
        let cardinal_in_window = server.fetched[first_cardinal..=last_cardinal]
            .iter()
            .filter(|(name, _)| name == "cardinalmercier")
            .count();
        assert_eq!(
            cardinal_in_window, 120,
            "focused folder downloads all 120 messages uninterrupted before Archive resumes"
        );
        assert_eq!(archive.total()?, 270);
        Ok(())
    }

    #[test]
    fn completed_focus_request_does_not_override_later_mailbox_schedules()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut archive = Archive::open(dir.path())?;
        let blobs = FileBlobs::new(dir.path());
        let mut account = Account::fastmail("me@example.com")?;
        account.mailbox_schedules.insert("Archive".into(), 0);
        let focus = std::rc::Rc::new(RefCell::new(Some((1_u64, "Archive".to_owned()))));
        let mut server = MultiFolder {
            folders: vec![
                (folder("INBOX", Some(MailboxRole::Inbox)), 1),
                (folder("Archive", Some(MailboxRole::Archive)), 2),
            ],
            current: String::new(),
            fetched: Vec::new(),
            on_fetch: None,
        };
        let mut refreshes = crate::mailbox_schedule::Refreshes::default();
        let complete = focus.clone();
        synchronize_prioritized(
            &mut server,
            &account,
            &mut SyncStore::direct(&mut archive),
            &blobs,
            |_| {},
            || false,
            || false,
            || focus.borrow().clone(),
            move |generation| {
                let mut guard = complete.borrow_mut();
                if guard.as_ref().is_some_and(|(g, _)| *g == generation) {
                    *guard = None;
                }
            },
            &mut Pass::scheduled(&mut refreshes, crate::mailbox_schedule::Trigger::Timer, 15),
        )?;
        assert!(focus.borrow().is_none(), "one-time focus is cleared");
        assert!(
            server.fetched.iter().any(|(name, _)| name == "Archive"),
            "explicit focus overrides manual schedule once"
        );
        // Add a new message to Archive and run a later automatic timer pass
        // with no new focus request: Archive's manual schedule (0) must hold.
        server.folders[1].1 = 3;
        server.fetched.clear();
        synchronize_prioritized(
            &mut server,
            &account,
            &mut SyncStore::direct(&mut archive),
            &blobs,
            |_| {},
            || false,
            || false,
            || focus.borrow().clone(),
            |_| {},
            &mut Pass::scheduled(&mut refreshes, crate::mailbox_schedule::Trigger::Timer, 15),
        )?;
        assert!(
            !server.fetched.iter().any(|(name, _)| name == "Archive"),
            "later automatic pass must honor Archive's manual schedule"
        );
        Ok(())
    }
}
