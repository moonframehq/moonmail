use crate::{KeywordOutcome, RemoteChanges, SyncError, WriteAccess, store::SyncStore};

pub(crate) fn apply<I: RemoteChanges>(
    incoming: &mut I,
    access: &WriteAccess,
    account: &str,
    store: &mut SyncStore<'_>,
    progress: &mut impl FnMut(String),
    cancelled: &impl Fn() -> bool,
) -> Result<(), SyncError<I::Error>> {
    let mut after = 0;
    loop {
        crate::sync::check_cancel(cancelled)?;
        let operations = store.reader().keyword_operations(account, after)?;
        if operations.is_empty() {
            return Ok(());
        }
        for op in operations {
            after = op.id;
            if op.state != "queued" {
                continue;
            }
            if !store.reader().keyword_source_exists(op.id)? {
                let op_id = op.id;
                store.write_low("block_keyword", move |archive| {
                    archive.block_keyword(op_id, "Source UID/UIDVALIDITY no longer exists")
                })?;
                continue;
            }
            crate::sync::check_cancel(cancelled)?;
            let outcome = if op.gmail {
                incoming.gmail_label(access, &op.mailbox, op.epoch, op.uid, &op.keyword, op.value)
            } else {
                incoming.keyword(access, &op.mailbox, op.epoch, op.uid, &op.keyword, op.value)
            };
            let op_id = op.id;
            match outcome.map_err(SyncError::Incoming)? {
                KeywordOutcome::Applied => {
                    store.write_low("acknowledge_keyword", move |archive| {
                        archive.acknowledge_keyword(op_id)
                    })?;
                },
                KeywordOutcome::Unsupported => {
                    store.write_low("block_keyword", move |archive| {
                        archive.reject_keyword(op_id, "Server does not permit this tag operation")
                    })?;
                    progress(format!(
                        "Server does not support keyword {} in {}",
                        op.keyword, op.mailbox
                    ));
                },
                KeywordOutcome::Stale => {
                    store.write_low("block_keyword", move |archive| {
                        archive.block_keyword(op_id, "Source UID/UIDVALIDITY no longer exists")
                    })?;
                },
            }
        }
    }
}
