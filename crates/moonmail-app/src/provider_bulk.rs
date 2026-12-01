//! Select All and bulk filing for whichever list was clicked last: the main
//! message list or Correspondence / Reply Thread.

use super::*;

/// Select All checks at most this many messages. Every snapshot carries the
/// selection, so it stays bounded; filing more needs another Select All.
pub(super) const MAX_SELECT_ALL: usize = 500;

/// The store queues at most this many transfers in one transaction.
const TRANSFER_BATCH: usize = 100;

/// What a bulk transfer did: messages queued or moved locally, and messages
/// left where they were with the first reason one was refused.
pub(super) struct BulkTransfer {
    pub(super) queued: usize,
    pub(super) skipped: usize,
    pub(super) first_error: Option<anyhow::Error>,
}

impl Mail {
    /// The ids the related list shows: the anchor and its page, in any order.
    pub(super) fn related_message_ids(&self) -> Result<Vec<MessageId>> {
        let Some(page) = self.related_page()? else {
            return Ok(Vec::new());
        };
        let mut ids = Vec::with_capacity(page.rows.len() + 1);
        ids.push(page.anchor.id);
        ids.extend(page.rows.iter().map(|row| row.id));
        Ok(ids)
    }

    /// Checks every message of the list clicked last, up to
    /// [`MAX_SELECT_ALL`].
    pub(super) fn select_all(&mut self) -> Result<()> {
        let mut ids = if self.related_focus {
            self.related_message_ids()?
        } else {
            self.visible_message_ids()?
        };
        let total = ids.len();
        ids.truncate(MAX_SELECT_ALL);
        self.checked = ids.into_iter().collect();
        self.mark_list_dirty();
        self.related_dirty = true;
        let list = if self.related_focus {
            "Correspondence"
        } else {
            "the list"
        };
        self.status = if total > MAX_SELECT_ALL {
            format!("Selected the first {MAX_SELECT_ALL} of {total} messages in {list}")
        } else {
            format!("Selected {total} message(s) in {list}")
        };
        Ok(())
    }

    /// Queues `ids` in store-sized batches, each one transaction. A main-list
    /// selection that fits one batch stays all-or-nothing. A Correspondence
    /// selection, or one larger than a batch, is best effort: a refused batch
    /// (a message with several source folders, a pending move) is retried one
    /// message at a time so the rest still file. That fails only when nothing
    /// could be queued and something was refused.
    pub(super) fn queue_transfers_in_batches(
        &mut self,
        ids: &[MessageId],
        source: Option<i64>,
        target: moonmail_store::MoveTarget,
        copying: bool,
        unified_inbox: bool,
    ) -> Result<BulkTransfer> {
        let mut outcome = BulkTransfer {
            queued: 0,
            skipped: 0,
            first_error: None,
        };
        if !self.related_focus && ids.len() <= TRANSFER_BATCH {
            outcome.queued =
                self.queue_transfer_batch(ids, source, target, copying, unified_inbox)?;
            return Ok(outcome);
        }
        for chunk in ids.chunks(TRANSFER_BATCH) {
            match self.queue_transfer_batch(chunk, source, target, copying, unified_inbox) {
                Ok(count) => outcome.queued += count,
                Err(error) if chunk.len() == 1 => {
                    outcome.skipped += 1;
                    outcome.first_error.get_or_insert(error);
                },
                Err(_) => {
                    for id in chunk {
                        match self.queue_transfer_batch(
                            std::slice::from_ref(id),
                            source,
                            target,
                            copying,
                            unified_inbox,
                        ) {
                            Ok(count) => outcome.queued += count,
                            Err(error) => {
                                outcome.skipped += 1;
                                outcome.first_error.get_or_insert(error);
                            },
                        }
                    }
                },
            }
        }
        if outcome.queued == 0
            && let Some(error) = outcome.first_error.take()
        {
            return Err(error);
        }
        Ok(outcome)
    }

    fn queue_transfer_batch(
        &mut self,
        ids: &[MessageId],
        source: Option<i64>,
        target: moonmail_store::MoveTarget,
        copying: bool,
        unified_inbox: bool,
    ) -> Result<usize> {
        let ids = ids.to_vec();
        self.write_high("queue_transfers", move |archive| {
            if unified_inbox {
                archive.queue_inbox_transfers(&ids, target, copying)
            } else if copying {
                archive.queue_copies(&ids, source, target)
            } else {
                archive.queue_moves(&ids, source, target)
            }
        })
    }
}
