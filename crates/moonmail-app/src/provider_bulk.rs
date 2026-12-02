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
    /// Marks both list sources dirty and bumps the checked revision so neither
    /// the main list nor Correspondence skips redrawing selection highlights.
    pub(super) fn mark_selection_dirty(&mut self) {
        self.checked_version = self.checked_version.wrapping_add(1);
        self.mark_list_dirty();
        self.related_dirty = true;
    }

    /// Clears the multi-selection set and its Shift-click anchor.
    pub(super) fn clear_checked(&mut self) {
        let had = !self.checked.is_empty();
        self.checked.clear();
        self.selection_anchor = None;
        if had {
            self.mark_selection_dirty();
        }
    }

    /// The ids the related list shows, in visual display order.
    pub(super) fn related_message_ids(&self) -> Result<Vec<MessageId>> {
        let Some(page) = self.related_page()? else {
            return Ok(Vec::new());
        };
        let mut ids = Vec::with_capacity(page.rows.len() + 1);
        if self.is_related_date_ascending() {
            ids.extend(page.rows.iter().map(|row| row.id));
            ids.push(page.anchor.id);
        } else {
            ids.push(page.anchor.id);
            ids.extend(page.rows.iter().map(|row| row.id));
        }
        Ok(ids)
    }

    fn list_message_ids(&self, related: bool) -> Result<Vec<MessageId>> {
        if related {
            self.related_message_ids()
        } else {
            self.visible_message_ids()
        }
    }

    fn current_single_in(&self, related: bool, ids: &[MessageId]) -> Option<MessageId> {
        let selected = self.selected.as_ref().map(|detail| detail.summary.id)?;
        if related {
            return ids.contains(&selected).then_some(selected);
        }
        [self.anchor, Some(selected)]
            .into_iter()
            .flatten()
            .find(|candidate| ids.contains(candidate))
    }

    fn range_anchor_in(&self, related: bool, ids: &[MessageId]) -> Option<MessageId> {
        if self.related_focus == related
            && let Some(anchor) = self.selection_anchor
            && ids.contains(&anchor)
        {
            return Some(anchor);
        }
        self.current_single_in(related, ids)
    }

    /// Handles a row click in the main message list (`related == false`) or
    /// Correspondence / Reply Thread (`related == true`) with optional Shift
    /// (range) and Cmd/Secondary (toggle/extend) modifiers.
    pub(super) fn click_message(
        &mut self,
        id: MessageId,
        related: bool,
        shift: bool,
        secondary: bool,
    ) -> Result<()> {
        if !shift && !secondary {
            let had_checked = !self.checked.is_empty();
            let focus_changed = self.related_focus != related;
            if had_checked {
                self.checked.clear();
                self.status.clear();
            }
            self.related_focus = related;
            self.selection_anchor = Some(id);
            if had_checked || focus_changed {
                self.mark_selection_dirty();
            }
            return self.select(id, !related);
        }

        let ids = self.list_message_ids(related)?;
        let Some(target_idx) = ids.iter().position(|row_id| *row_id == id) else {
            bail!("Choose a visible message");
        };

        if shift {
            let anchor_id = self.range_anchor_in(related, &ids);
            if self.related_focus != related {
                self.checked.clear();
                self.related_focus = related;
            }
            let Some(anchor_id) = anchor_id else {
                self.checked.clear();
                self.selection_anchor = Some(id);
                self.mark_selection_dirty();
                return self.select(id, !related);
            };
            let Some(anchor_idx) = ids.iter().position(|row_id| *row_id == anchor_id) else {
                self.checked.clear();
                self.selection_anchor = Some(id);
                self.mark_selection_dirty();
                return self.select(id, !related);
            };
            self.selection_anchor = Some(anchor_id);
            let (lo, hi) = if anchor_idx <= target_idx {
                (anchor_idx, target_idx)
            } else {
                (target_idx, anchor_idx)
            };
            let total = hi - lo + 1;
            let range = if total > MAX_SELECT_ALL {
                if anchor_idx <= target_idx {
                    &ids[lo..lo + MAX_SELECT_ALL]
                } else {
                    &ids[hi + 1 - MAX_SELECT_ALL..=hi]
                }
            } else {
                &ids[lo..=hi]
            };

            if secondary {
                if self.checked.is_empty()
                    && let Some(existing) = self.current_single_in(related, &ids)
                {
                    self.checked.insert(existing);
                }
                let mut truncated = false;
                for &msg_id in range {
                    if self.checked.len() >= MAX_SELECT_ALL && !self.checked.contains(&msg_id) {
                        truncated = true;
                        break;
                    }
                    self.checked.insert(msg_id);
                }
                self.status = if truncated || total > MAX_SELECT_ALL {
                    format!("Selected up to {MAX_SELECT_ALL} messages")
                } else {
                    format_selected_status(self.checked.len())
                };
            } else if range.len() == 1 {
                self.checked.clear();
                self.status.clear();
                let need_select = self
                    .selected
                    .as_ref()
                    .is_none_or(|detail| detail.summary.id != id)
                    || (!related && self.anchor != Some(id));
                if need_select {
                    self.select(id, !related)?;
                }
            } else {
                self.checked = range.iter().copied().collect();
                self.status = if total > MAX_SELECT_ALL {
                    format!("Selected the first {MAX_SELECT_ALL} of {total} messages in range")
                } else {
                    format_selected_status(self.checked.len())
                };
            }
            self.mark_selection_dirty();
            return Ok(());
        }

        // Secondary (Cmd on macOS / Ctrl elsewhere) click without Shift.
        if self.related_focus != related {
            self.checked.clear();
            self.related_focus = related;
        }
        if self.checked.is_empty() {
            match self.current_single_in(related, &ids) {
                Some(existing) if existing == id => {
                    self.clear_reader();
                    if !related {
                        self.anchor = None;
                    }
                    self.selection_anchor = None;
                    self.status.clear();
                    self.mark_selection_dirty();
                },
                Some(existing) => {
                    self.checked.insert(existing);
                    self.checked.insert(id);
                    self.selection_anchor = Some(id);
                    self.status = format_selected_status(self.checked.len());
                    self.mark_selection_dirty();
                },
                None => {
                    self.selection_anchor = Some(id);
                    self.mark_selection_dirty();
                    self.select(id, !related)?;
                },
            }
            return Ok(());
        }

        if self.checked.remove(&id) {
            if self.checked.is_empty() {
                self.clear_reader();
                if !related {
                    self.anchor = None;
                }
                self.selection_anchor = None;
                self.status.clear();
            } else {
                self.status = format_selected_status(self.checked.len());
            }
        } else {
            if self.checked.len() >= MAX_SELECT_ALL {
                bail!("Select at most {MAX_SELECT_ALL} messages at a time");
            }
            self.checked.insert(id);
            self.selection_anchor = Some(id);
            self.status = format_selected_status(self.checked.len());
        }
        self.mark_selection_dirty();
        Ok(())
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
        self.mark_selection_dirty();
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

fn format_selected_status(count: usize) -> String {
    if count == 1 {
        "Selected 1 message".into()
    } else {
        format!("Selected {count} messages")
    }
}

#[cfg(test)]
mod tests {
    use {
        super::{
            super::tests::{data, ui_workspace},
            *,
        },
        moonframe::moonframe_core::{Node, Workspace},
    };

    fn seed_inbox(count: usize, seen: bool) -> Result<(tempfile::TempDir, Mail, Vec<MessageId>)> {
        let dir = tempfile::tempdir()?;
        let mut archive = Archive::open(dir.path())?;
        let inbox = archive.mailbox("you@example.com", "INBOX")?;
        let trash = archive.mailbox("you@example.com", "Trash")?;
        archive.mailbox_server_role(trash, Some(MailboxRole::Trash))?;
        let parser = moonmail_mime::StalwartParser::default();
        let blobs = FileBlobs::new(dir.path());
        for n in 0..count {
            let raw = format!(
                "From: peer@example.org\r\nTo: you@example.com\r\nSubject: Row {n}\r\nMessage-ID: <row-{n}@example.org>\r\n\r\nBody {n}"
            );
            archive.ingest(
                &parser,
                &blobs,
                moonmail_store::IncomingMessage {
                    account: "you@example.com",
                    mailbox: inbox,
                    origin: &format!("row-{n}"),
                    epoch: 0,
                    uid: None,
                    seen,
                    starred: false,
                    received_at: 1_700_000_000 + n as i64 * 60,
                    raw: raw.as_bytes(),
                },
            )?;
        }
        drop(archive);
        let mut mail = Mail::new(dir.path().to_owned(), true);
        mail.initialize()?;
        mail.handle(data(json!({"action":"folder","id":inbox})))?;
        let visible = mail.visible_message_ids()?;
        assert_eq!(visible.len(), count);
        Ok((dir, mail, visible))
    }

    fn highlighted_keys(rows: &[Node], required_class: Option<&str>) -> Vec<String> {
        rows.iter()
            .filter_map(|node| {
                let Node::Stack(stack) = node else {
                    return None;
                };
                let class_ok = required_class
                    .is_none_or(|cls| stack.look.class.iter().any(|existing| existing == cls));
                if stack.selected && class_ok {
                    stack.key.clone()
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn shift_click_selects_forward_and_backward_ranges_without_marking_unread() -> Result<()> {
        let (_dir, mut mail, rows) = seed_inbox(6, false)?;

        // Plain click establishes the anchor and marks only that row read.
        mail.handle(data(json!({"action":"select","id":rows[1].0})))?;
        assert!(mail.checked.is_empty());
        assert_eq!(mail.move_selection(), vec![rows[1]]);
        assert!(!mail.archive()?.detail(rows[1])?.summary.unread);
        assert!(mail.archive()?.detail(rows[4])?.summary.unread);

        // Shift-click forward selects rows[1..=4] without marking rows[2..=4] read.
        mail.handle(data(json!({"action":"select","id":rows[4].0,"shift":true})))?;
        assert_eq!(
            mail.checked,
            HashSet::from([rows[1], rows[2], rows[3], rows[4]])
        );
        for &id in &rows[2..=4] {
            assert!(
                mail.archive()?.detail(id)?.summary.unread,
                "shift-click must not mark range targets read"
            );
        }

        // Subsequent Shift-click extends from the same anchor (rows[1]).
        mail.handle(data(json!({"action":"select","id":rows[5].0,"shift":true})))?;
        assert_eq!(
            mail.checked,
            HashSet::from([rows[1], rows[2], rows[3], rows[4], rows[5]])
        );

        // Shift-click above the anchor replaces the range backward from rows[1] to rows[0].
        mail.handle(data(json!({"action":"select","id":rows[0].0,"shift":true})))?;
        assert_eq!(mail.checked, HashSet::from([rows[0], rows[1]]));

        // Shift-click on the anchor itself collapses back to a single selection.
        mail.handle(data(json!({"action":"select","id":rows[1].0,"shift":true})))?;
        assert!(mail.checked.is_empty());
        assert_eq!(mail.move_selection(), vec![rows[1]]);

        // Plain click drops a Shift-range selection.
        mail.handle(data(json!({"action":"select","id":rows[3].0,"shift":true})))?;
        assert_eq!(mail.checked.len(), 3);
        mail.handle(data(json!({"action":"select","id":rows[5].0})))?;
        assert!(mail.checked.is_empty());
        assert_eq!(mail.move_selection(), vec![rows[5]]);
        Ok(())
    }

    #[test]
    fn cmd_click_adds_toggles_and_deselects_including_opened_and_last_row() -> Result<()> {
        let (_dir, mut mail, rows) = seed_inbox(6, true)?;

        // Plain click selects rows[1]; Cmd-click on rows[3] keeps rows[1] and adds rows[3].
        mail.handle(data(json!({"action":"select","id":rows[1].0})))?;
        mail.handle(data(
            json!({"action":"select","id":rows[3].0,"secondary":true}),
        ))?;
        assert_eq!(mail.checked, HashSet::from([rows[1], rows[3]]));

        // Cmd-click adds rows[5].
        mail.handle(data(
            json!({"action":"select","id":rows[5].0,"secondary":true}),
        ))?;
        assert_eq!(mail.checked, HashSet::from([rows[1], rows[3], rows[5]]));

        // Cmd+Shift-click extends with a contiguous range from the last Cmd-clicked anchor (rows[5] -> rows[4]).
        mail.handle(data(
            json!({"action":"select","id":rows[4].0,"shift":true,"secondary":true}),
        ))?;
        assert_eq!(
            mail.checked,
            HashSet::from([rows[1], rows[3], rows[4], rows[5]])
        );

        // Cmd-click removes the originally opened row (rows[1]).
        mail.handle(data(
            json!({"action":"select","id":rows[1].0,"secondary":true}),
        ))?;
        assert_eq!(mail.checked, HashSet::from([rows[3], rows[4], rows[5]]));

        // Trashing acts on the exact remaining Cmd-selected rows.
        mail.handle(data(json!({"action":"trash_messages"})))?;
        assert!(mail.checked.is_empty());
        let remaining = mail.visible_message_ids()?;
        assert_eq!(remaining, vec![rows[0], rows[1], rows[2]]);

        // Cmd-clicking the only selected row deselects it completely.
        mail.handle(data(json!({"action":"select","id":rows[0].0})))?;
        assert_eq!(mail.move_selection(), vec![rows[0]]);
        mail.handle(data(
            json!({"action":"select","id":rows[0].0,"secondary":true}),
        ))?;
        assert!(mail.checked.is_empty());
        assert!(mail.selected.is_none());
        assert!(mail.anchor.is_none());
        assert!(mail.move_selection().is_empty());

        // Cmd-A then Cmd-click removes one row from Select All.
        mail.handle(data(json!({"action":"select","id":rows[0].0})))?;
        mail.handle(data(json!({"action":"select_all"})))?;
        assert_eq!(mail.checked, HashSet::from([rows[0], rows[1], rows[2]]));
        mail.handle(data(
            json!({"action":"select","id":rows[0].0,"secondary":true}),
        ))?;
        assert_eq!(mail.checked, HashSet::from([rows[1], rows[2]]));
        // Cmd-clicking the last two off clears selection and reader cleanly.
        mail.handle(data(
            json!({"action":"select","id":rows[1].0,"secondary":true}),
        ))?;
        mail.handle(data(
            json!({"action":"select","id":rows[2].0,"secondary":true}),
        ))?;
        assert!(mail.checked.is_empty());
        assert!(mail.selected.is_none());
        assert!(mail.anchor.is_none());
        Ok(())
    }

    #[test]
    fn correspondence_shift_and_cmd_click_follow_display_order_and_stay_scoped() -> Result<()> {
        let (_dir, mut mail, rows) = seed_inbox(5, true)?;
        mail.handle(data(json!({"action":"select","id":rows[0].0})))?;
        let related = mail.related_message_ids()?;
        assert_eq!(related.len(), 5);

        // Shift-click in Correspondence selects a contiguous range in visual order.
        mail.handle(data(json!({"action":"related","id":related[1].0})))?;
        mail.handle(data(
            json!({"action":"related","id":related[3].0,"shift":true}),
        ))?;
        assert!(mail.related_focus);
        assert_eq!(
            mail.checked,
            HashSet::from([related[1], related[2], related[3]])
        );
        // Main list rows must not show as checked while Correspondence owns selection.
        let main_rows = mail.build_list_rows()?;
        assert!(main_rows.iter().all(|row| match row {
            crate::list_source::MailListRow::Message(m) => !m.checked,
            crate::list_source::MailListRow::ThreadPager { .. } => true,
        }));

        // Cmd-click adds another Correspondence row.
        mail.handle(data(
            json!({"action":"related","id":related[4].0,"secondary":true}),
        ))?;
        assert_eq!(
            mail.checked,
            HashSet::from([related[1], related[2], related[3], related[4]])
        );

        // Ascending date order puts anchor last; Shift-click still matches visual order.
        mail.handle(data(
            json!({"action":"related_sort","field":"date","anchor":rows[0].0}),
        ))?;
        assert!(mail.is_related_date_ascending());
        let asc = mail.related_message_ids()?;
        assert_eq!(asc.last().copied(), Some(rows[0]));
        mail.handle(data(json!({"action":"related","id":asc[2].0})))?;
        mail.handle(data(json!({"action":"related","id":asc[4].0,"shift":true})))?;
        assert_eq!(mail.checked, HashSet::from([asc[2], asc[3], asc[4]]));
        Ok(())
    }

    #[test]
    fn deselecting_pinned_anchor_in_correspondence_never_reselects_it_on_next_cmd_or_shift_click()
    -> Result<()> {
        let (_dir, mut mail, rows) = seed_inbox(5, true)?;
        let anchor = rows[0];
        mail.handle(data(json!({"action":"select","id":anchor.0})))?;
        let related = mail.related_message_ids()?;
        let other = related
            .iter()
            .copied()
            .find(|id| *id != anchor)
            .context("expected another related message")?;

        // Cmd-click the pinned anchor in Correspondence to deselect it.
        mail.handle(data(
            json!({"action":"related","id":anchor.0,"secondary":true}),
        ))?;
        assert!(mail.selected.is_none(), "reader must blank on deselection");
        assert!(mail.checked.is_empty());
        assert!(mail.move_selection().is_empty());
        assert_eq!(
            mail.anchor,
            Some(anchor),
            "Correspondence pane keeps its pinned anchor"
        );

        // Next Cmd-click on B in Correspondence must select only B, never re-selecting A.
        mail.handle(data(
            json!({"action":"related","id":other.0,"secondary":true}),
        ))?;
        assert!(mail.checked.is_empty());
        assert_eq!(mail.move_selection(), vec![other]);
        assert!(!mail.move_selection().contains(&anchor));

        // Deselect B, then Shift-click another row: must also select only that row, never A..target.
        mail.handle(data(
            json!({"action":"related","id":other.0,"secondary":true}),
        ))?;
        assert!(mail.selected.is_none());
        let third = related
            .iter()
            .copied()
            .find(|id| *id != anchor && *id != other)
            .context("expected third related message")?;
        mail.handle(data(json!({"action":"related","id":third.0,"shift":true})))?;
        assert!(mail.checked.is_empty());
        assert_eq!(mail.move_selection(), vec![third]);
        assert!(!mail.move_selection().contains(&anchor));
        Ok(())
    }

    #[test]
    fn ui_highlights_all_selected_rows_for_shift_cmd_and_select_all_in_table_and_card_views()
    -> Result<()> {
        let (_dir, mut mail, rows) = seed_inbox(5, true)?;
        mail.handle(data(json!({"action":"layout","value":"mailmate"})))?;
        mail.handle(data(json!({"action":"select","id":rows[1].0})))?;

        let mut workspace = ui_workspace()?;
        let publish = |mail: &mut Mail, workspace: &mut Workspace| -> Result<String> {
            let published = mail.publish_data()?;
            let list_key = published
                .get("list_key")
                .and_then(Data::as_str)
                .context("missing list_key")?
                .to_owned();
            workspace.set_host("mail", published);
            assert!(
                workspace.problems().is_empty(),
                "shell problems: {:?}",
                workspace.problems()
            );
            Ok(list_key)
        };

        // 1. Single selection highlights only rows[1] in table view.
        let list_key = publish(&mut mail, &mut workspace)?;
        let list_id = format!("messages-{list_key}");
        let primary = workspace
            .list("shell", &list_id)
            .context("missing messages ui.list")?;
        assert_eq!(
            highlighted_keys(&primary.rows, Some("mail-table-row-primary-selected")),
            vec![rows[1].0.to_string()]
        );

        // 2. Shift-click via Luau pointer event forwards shift=true and highlights rows[1..=3].
        workspace.take_outbox();
        workspace.send(
            "shell",
            "shell",
            data(json!({
                "row_click": rows[3].0,
                "related": false,
                "phase": "down",
                "button": "left",
                "shift": true
            })),
        );
        let shift_msg = workspace
            .take_outbox()
            .into_iter()
            .find_map(|(target, _, msg)| (target == "mail").then_some(msg))
            .context("expected shell to forward shift row_click to provider:mail")?;
        assert_eq!(
            shift_msg.get("action").and_then(Data::as_str),
            Some("select")
        );
        assert_eq!(shift_msg.get("shift").and_then(Data::as_bool), Some(true));
        mail.handle(shift_msg)?;
        let list_key = publish(&mut mail, &mut workspace)?;
        let primary = workspace
            .list("shell", &format!("messages-{list_key}"))
            .context("missing messages ui.list after shift")?;
        assert_eq!(
            highlighted_keys(&primary.rows, Some("mail-table-row-primary-selected")),
            vec![
                rows[1].0.to_string(),
                rows[2].0.to_string(),
                rows[3].0.to_string()
            ]
        );

        // 3. Cmd-click adds rows[4], then Cmd-click removes opened rows[1] (no longer highlighted!).
        workspace.take_outbox();
        workspace.send(
            "shell",
            "shell",
            data(json!({
                "row_click": rows[4].0,
                "related": false,
                "phase": "down",
                "button": "left",
                "cmd": true
            })),
        );
        let cmd_add = workspace
            .take_outbox()
            .into_iter()
            .find_map(|(target, _, msg)| (target == "mail").then_some(msg))
            .context("expected shell to forward cmd row_click")?;
        mail.handle(cmd_add)?;
        let list_key = publish(&mut mail, &mut workspace)?;
        let primary = workspace
            .list("shell", &format!("messages-{list_key}"))
            .context("missing messages ui.list after cmd add")?;
        assert_eq!(
            highlighted_keys(&primary.rows, Some("mail-table-row-primary-selected")),
            vec![
                rows[1].0.to_string(),
                rows[2].0.to_string(),
                rows[3].0.to_string(),
                rows[4].0.to_string()
            ]
        );

        mail.handle(data(
            json!({"action":"select","id":rows[1].0,"secondary":true}),
        ))?;
        let list_key = publish(&mut mail, &mut workspace)?;
        let primary = workspace
            .list("shell", &format!("messages-{list_key}"))
            .context("missing messages ui.list after cmd remove")?;
        assert_eq!(
            highlighted_keys(&primary.rows, Some("mail-table-row-primary-selected")),
            vec![
                rows[2].0.to_string(),
                rows[3].0.to_string(),
                rows[4].0.to_string()
            ],
            "deselected opened row must not stay highlighted"
        );

        // 4. Cmd-A (Select All) highlights every row in table view.
        mail.handle(data(json!({"action":"select_all"})))?;
        let list_key = publish(&mut mail, &mut workspace)?;
        let primary = workspace
            .list("shell", &format!("messages-{list_key}"))
            .context("missing messages ui.list after select_all")?;
        let all_keys: Vec<String> = rows.iter().map(|id| id.0.to_string()).collect();
        assert_eq!(
            highlighted_keys(&primary.rows, Some("mail-table-row-primary-selected")),
            all_keys
        );

        // 5. Mail.app card view also highlights every row on Cmd-A and Shift-click.
        mail.handle(data(json!({"action":"layout","value":"mail"})))?;
        let list_key = publish(&mut mail, &mut workspace)?;
        let cards = workspace
            .list("shell", &format!("mail-cards-{list_key}"))
            .context("missing mail-cards ui.list after select_all")?;
        assert_eq!(
            highlighted_keys(&cards.rows, Some("mail-card-row-selected")),
            all_keys
        );

        mail.handle(data(json!({"action":"select","id":rows[0].0})))?;
        mail.handle(data(json!({"action":"select","id":rows[2].0,"shift":true})))?;
        let list_key = publish(&mut mail, &mut workspace)?;
        let cards = workspace
            .list("shell", &format!("mail-cards-{list_key}"))
            .context("missing mail-cards ui.list after shift")?;
        assert_eq!(
            highlighted_keys(&cards.rows, Some("mail-card-row-selected")),
            vec![
                rows[0].0.to_string(),
                rows[1].0.to_string(),
                rows[2].0.to_string()
            ]
        );

        // 6. Correspondence Shift-click & Select All highlight related rows with soft selection
        //    without hijacking the main list's highlight.
        mail.handle(data(json!({"action":"layout","value":"mailmate"})))?;
        mail.handle(data(json!({"action":"select","id":rows[0].0})))?;
        let rel = mail.related_message_ids()?;
        mail.handle(data(json!({"action":"related","id":rel[1].0})))?;
        mail.handle(data(json!({"action":"related","id":rel[3].0,"shift":true})))?;
        let list_key = publish(&mut mail, &mut workspace)?;
        let related_list = workspace
            .list("shell", "related-pairs-date-false")
            .context("missing correspondence ui.list")?;
        assert_eq!(
            highlighted_keys(&related_list.rows, None),
            vec![
                rel[1].0.to_string(),
                rel[2].0.to_string(),
                rel[3].0.to_string()
            ]
        );
        assert!(
            highlighted_keys(&related_list.rows, Some("mail-table-row-primary-selected"))
                .is_empty(),
            "correspondence rows must keep soft blue selection"
        );
        let primary = workspace
            .list("shell", &format!("messages-{list_key}"))
            .context("missing primary list during correspondence shift")?;
        assert_eq!(
            highlighted_keys(&primary.rows, Some("mail-table-row-primary-selected")),
            vec![rows[0].0.to_string()],
            "main list must keep only its pinned anchor highlighted while Correspondence owns selection"
        );

        mail.handle(data(json!({"action":"select_all"})))?;
        let _ = publish(&mut mail, &mut workspace)?;
        let related_list = workspace
            .list("shell", "related-pairs-date-false")
            .context("missing correspondence ui.list after select_all")?;
        let all_rel_keys: Vec<String> = rel.iter().map(|id| id.0.to_string()).collect();
        assert_eq!(highlighted_keys(&related_list.rows, None), all_rel_keys);
        Ok(())
    }
}
