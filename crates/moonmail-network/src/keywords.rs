use crate::{IncomingMail, KeywordOutcome, SyncError, store::SyncStore};

pub(crate) fn apply<I: IncomingMail>(
    incoming: &mut I,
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
                incoming.gmail_label(&op.mailbox, op.epoch, op.uid, &op.keyword, op.value)
            } else {
                incoming.keyword(&op.mailbox, op.epoch, op.uid, &op.keyword, op.value)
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
                        archive.block_keyword(op_id, "Server does not permit this tag operation")
                    })?;
                    progress(format!(
                        "Keyword {} is unsupported in {}; review Tags",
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
