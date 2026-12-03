use {
    crate::{CopyOutcome, MoveOutcome, RemoteChanges, SyncError, WriteAccess, store::SyncStore},
    moonmail_store::MoveOperation,
};

pub(crate) fn apply_moves<I: RemoteChanges>(
    incoming: &mut I,
    access: &WriteAccess,
    account: &str,
    store: &mut SyncStore<'_>,
    progress: &mut impl FnMut(String),
    cancelled: &impl Fn() -> bool,
) -> Result<(), SyncError<I::Error>> {
    use moonmail_core::MailRepository;
    let mut batch = store.reader().pending_moves(account)?;
    if batch.is_empty() {
        return Ok(());
    }
    let folders = store.reader().mailboxes()?;
    while !batch.is_empty() {
        apply_batch(
            incoming, access, account, store, progress, cancelled, &folders, batch,
        )?;
        crate::sync::check_cancel(cancelled)?;
        batch = store.reader().pending_moves(account)?;
    }
    Ok(())
}

// The write permission joins the existing batch context.
#[allow(clippy::too_many_arguments)]
fn apply_batch<I: RemoteChanges>(
    incoming: &mut I,
    access: &WriteAccess,
    account: &str,
    store: &mut SyncStore<'_>,
    progress: &mut impl FnMut(String),
    cancelled: &impl Fn() -> bool,
    folders: &[moonmail_core::Mailbox],
    batch: Vec<MoveOperation>,
) -> Result<(), SyncError<I::Error>> {
    for operation in batch {
        crate::sync::check_cancel(cancelled)?;
        let op_id = operation.id;
        if !folders
            .iter()
            .any(|folder| folder.id == operation.source_id && folder.selectable)
            || !folders
                .iter()
                .any(|folder| folder.id == operation.destination_id && folder.selectable)
        {
            store.write_low("fail_queued_move", move |archive| {
                archive.fail_queued_move(
                    op_id,
                    "Source or destination disappeared; choose an active folder",
                )
            })?;
            continue;
        }
        // Nothing mutating has been dispatched: a failed SELECT leaves queued
        if store
            .reader()
            .has_keyword_intent(operation.source_id, operation.epoch, operation.uid)?
        {
            store.write_low("fail_queued_move", move |archive| {
                archive.fail_queued_move(
                    op_id,
                    "Resolve pending or blocked keyword edits before transferring this message",
                )
            })?;
            continue;
        }
        // Nothing mutating has been dispatched: a failed SELECT leaves queued
        // intent retryable on the next connection.
        let source = incoming
            .select_uid(&operation.source, operation.uid)
            .map_err(SyncError::Incoming)?;
        if source.epoch != operation.epoch {
            store.write_low("fail_queued_move", move |archive| {
                archive.fail_queued_move(
                    op_id,
                    "Source UIDVALIDITY changed; nothing was sent. Sync shows where the message is now",
                )
            })?;
            continue;
        }
        if !source.exists {
            // Another app moved or deleted it after this was queued. Nothing
            // has been sent; look in the destination before calling it failed.
            let presence = match store.reader().message_rfc_id(operation.message_id)? {
                Some(rfc) => incoming
                    .find_message_id(&operation.destination, &rfc)
                    .map_err(SyncError::Incoming)?,
                None => crate::Presence::Unknown,
            };
            let (state, detail) = if presence == crate::Presence::Found {
                (
                    "done",
                    format!(
                        "Already in {} on the server (another app filed it); nothing was sent",
                        operation.destination
                    ),
                )
            } else {
                (
                    "failed",
                    format!(
                        "No longer in {} on the server (another app moved or deleted it); nothing was sent",
                        operation.source
                    ),
                )
            };
            store.write_low("settle_vanished_move", move |archive| {
                archive.settle_vanished_move(op_id, state, &detail)
            })?;
            continue;
        }
        // Preserve all durable flags that preceded the move. New flag edits are
        // excluded while a move is queued/running/unknown.
        for flag in store
            .reader()
            .pending_flags(account)?
            .into_iter()
            .filter(|flag| {
                flag.mailbox == operation.source
                    && flag.epoch == operation.epoch
                    && flag.uid == operation.uid
            })
        {
            crate::sync::check_cancel(cancelled)?;
            incoming
                .flag(access, flag.uid, &flag.kind, flag.value)
                .map_err(SyncError::Incoming)?;
            store.write_low("acknowledge_flag", move |archive| {
                archive.acknowledge_flag(&flag)
            })?;
        }
        progress(format!(
            "{} message to {}",
            if operation.kind == "copy" {
                "Copying"
            } else {
                "Moving"
            },
            operation.destination
        ));
        crate::sync::check_cancel(cancelled)?;
        if !store.write_low("claim_move", move |archive| archive.claim_move(op_id))? {
            continue;
        }
        if operation.kind == "copy" {
            match incoming.copy_message(access, operation.uid, &operation.destination) {
                Ok(CopyOutcome::Unsupported) => {
                    store.write_low("finish_move", move |archive| {
                        archive.finish_move(
                            op_id,
                            "failed",
                            "Adapter does not support COPY; no copy was sent",
                        )
                    })?;
                },
                Ok(CopyOutcome::Copied { epoch, uid }) => {
                    store.write_low("finish_copy", move |archive| {
                        archive.record_move_copy(op_id, epoch, uid)?;
                        archive.finish_move(op_id, "done", "Server acknowledged COPY; source retained and destination refresh follows")
                    })?;
                },
                Ok(CopyOutcome::Unverified) => {
                    store.write_low("finish_move", move |archive| {
                        archive.finish_move(op_id, "done", "Server acknowledged COPY without a UID mapping; source retained and destination refresh follows")
                    })?;
                },
                Err(error) => {
                    store.write_low("finish_move", move |archive| {
                        archive.finish_move(op_id, "unknown", "COPY response failed or was lost. Source retained; sync and inspect the destination before dismissing. No automatic retry.")
                    })?;
                    return Err(SyncError::Incoming(error));
                },
            }
            continue;
        }
        match incoming.move_message(access, operation.uid, &operation.destination) {
            Ok(MoveOutcome::Moved) => {
                store.write_low("finish_move", move |archive| {
                    archive.finish_move(
                        op_id,
                        "done",
                        "Server acknowledged UID MOVE; destination refresh follows",
                    )
                })?;
            },
            Ok(MoveOutcome::MovedTo { epoch, uid }) => {
                // The destination UID lets Undo move back this exact copy.
                store.write_low("finish_move", move |archive| {
                    archive.record_move_copy(op_id, epoch, uid)?;
                    archive.finish_move(
                        op_id,
                        "done",
                        "Server acknowledged UID MOVE; destination refresh follows",
                    )
                })?;
            },
            Ok(MoveOutcome::Unsupported) => {
                if cancelled() {
                    store.write_low("finish_move", move |archive| {
                        archive.finish_move(
                            op_id,
                            "failed",
                            "Stopped before COPY; no move was sent",
                        )
                    })?;
                    return Err(SyncError::Cancelled);
                }
                let result = copy_move(incoming, access, store, &operation, cancelled);
                match result {
                    Ok((state, detail)) => {
                        store.write_low("finish_move", move |archive| {
                            archive.finish_move(op_id, state, detail)
                        })?;
                    },
                    Err(SyncError::Incoming(error)) => {
                        store.write_low("finish_move", move |archive| {
                            archive.finish_move(op_id, "unknown", "Copy fallback interrupted. Source removal may be incomplete; sync and inspect both folders. No automatic retry.")
                        })?;
                        return Err(SyncError::Incoming(error));
                    },
                    Err(SyncError::Cancelled) => {
                        store.write_low("finish_move", move |archive| {
                            archive.finish_move(op_id, "unknown", "Stopped after copying; source was retained. Inspect both folders before dismissing.")
                        })?;
                        return Err(SyncError::Cancelled);
                    },
                    Err(error) => return Err(error),
                }
            },
            Err(error) => {
                store.write_low("finish_move", move |archive| {
                    archive.finish_move(op_id, "unknown", "MOVE response was lost or failed. Sync and inspect both folders before dismissing; no automatic retry.")
                })?;
                return Err(SyncError::Incoming(error));
            },
        }
    }
    Ok(())
}

fn copy_move<I: RemoteChanges>(
    incoming: &mut I,
    access: &WriteAccess,
    store: &mut SyncStore<'_>,
    operation: &MoveOperation,
    cancelled: &impl Fn() -> bool,
) -> Result<(&'static str, &'static str), SyncError<I::Error>> {
    let receipt = incoming
        .copy_for_move(access, operation.uid, &operation.destination)
        .map_err(SyncError::Incoming)?;
    let (epoch, uid) = match receipt {
        CopyOutcome::Unsupported => {
            return Ok((
                "failed",
                "Server supports neither MOVE nor a UIDPLUS copy fallback; no copy/delete command was sent",
            ));
        },
        CopyOutcome::Unverified => {
            return Ok((
                "unknown",
                "COPY acknowledged without a usable destination UID mapping. Source retained; inspect both folders.",
            ));
        },
        CopyOutcome::Copied { epoch, uid } => (epoch, uid),
    };
    let op_id = operation.id;
    store.write_low("record_move_copy", move |archive| {
        archive.record_move_copy(op_id, epoch, uid)
    })?;
    crate::sync::check_cancel(cancelled)?;
    let destination = incoming
        .select_uid(&operation.destination, uid)
        .map_err(SyncError::Incoming)?;
    if destination.epoch != epoch || !destination.exists {
        return Ok((
            "unknown",
            "Copied destination UID could not be verified. Source retained; inspect both folders.",
        ));
    }
    let expected = store.reader().message_blob(operation.message_id)?;
    if incoming
        .message_digest(uid)
        .map_err(SyncError::Incoming)?
        .as_deref()
        != Some(expected.as_str())
    {
        return Ok((
            "unknown",
            "Destination bytes differ, are missing, or exceed the verification limit. Source retained; inspect both folders.",
        ));
    }
    crate::sync::check_cancel(cancelled)?;
    let source = incoming
        .select_uid(&operation.source, operation.uid)
        .map_err(SyncError::Incoming)?;
    if source.epoch != operation.epoch {
        return Ok((
            "unknown",
            "Destination verified, but source UIDVALIDITY changed. Source retained; inspect both folders.",
        ));
    }
    crate::sync::check_cancel(cancelled)?;
    if source.exists
        && matches!(
            incoming
                .remove_copied_source(access, operation.uid)
                .map_err(SyncError::Incoming)?,
            MoveOutcome::Unsupported
        )
    {
        return Ok((
            "unknown",
            "Destination verified, but targeted source removal is unavailable. Source retained; inspect both folders.",
        ));
    }
    // No cancellation boundary may separate source removal from durable outcome.
    Ok((
        "done",
        "Destination bytes verified; source UID removed. Destination refresh follows.",
    ))
}
