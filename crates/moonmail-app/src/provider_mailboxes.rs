//! Mailbox-level state for the provider: true list counts, smart mailbox
//! counts, the Mailing Lists view, whole-folder commands, mailbox styles and
//! the unread badges shown outside the window.

use {
    super::*,
    moonmail_store::{MailingList, ScopeCount},
    std::time::{Duration, Instant},
};

/// Counts stop here; the UI shows a capped figure as "10000000+".
pub(super) const COUNT_CAP: u64 = 10_000_000;
/// Smart mailbox counts re-run their searches at most this often.
const SMART_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Boxes {
    /// Every page of the current list, not the loaded page.
    scope: ScopeCount,
    /// All Messages, as the sidebar's first row shows it.
    all: ScopeCount,
    flagged: ScopeCount,
    /// Sidebar folders as the worker last counted them.
    folders: Option<Vec<moonmail_core::Mailbox>>,
    counts_applied: u64,
    folders_applied: u64,
    search_applied: u64,
    ready: bool,
    smart: Vec<(i64, ScopeCount)>,
    smart_at: Option<Instant>,
    lists: Vec<MailingList>,
    pub(super) styles: crate::mailbox_styles::Styles,
    badges_sent: Option<serde_json::Value>,
    /// Unified Inbox unread count with the archive version it was read at
    /// (`data_version` for others' writes, writer generation for ours).
    inbox_unread: std::cell::Cell<Option<((i64, u64), u64)>>,
    /// The worker's latest Inbox unread count; preferred over counting here.
    inbox_unread_counted: Option<u64>,
}

#[cfg(test)]
impl Mail {
    pub(super) fn counts_current(&self) -> bool {
        self.boxes.ready
            && self.boxes.counts_applied == self.counts_generation
            && (!self.query.search_matches || self.boxes.search_applied == self.search_generation)
    }
}

impl Mail {
    fn count_scope_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        // Key the reply by the inputs that determine its counts. Saved-search
        // and partition actions prepare their resolved predicate before the UI
        // records which saved search or bucket is open.
        (
            self.query.mailbox,
            &self.query.account,
            self.query.unified_inbox,
            self.query.filter,
            self.query.threaded,
            self.query.unread_only,
            &self.query.ids,
            self.query.thread,
            self.preferences.badges.menu_bar,
        )
            .hash(&mut hasher);
        self.query.search_matches.hash(&mut hasher);
        if self.query.search_matches {
            self.search.hash(&mut hasher);
            self.saved_predicate.hash(&mut hasher);
        }
        hasher.finish()
    }
    /// Recount the list scope. Called after every page refresh, so the header
    /// and the list can never describe different scopes.
    pub(super) fn count_scope(&mut self) -> Result<()> {
        self.boxes.ready = false;
        if let Some(worker) = &self.background {
            // Counting scans the whole scope; the worker does it so a click
            // never waits. The header keeps its figures until the reply.
            self.counts_generation += 1;
            let request = background::CountRequest {
                generation: self.counts_generation,
                scope: self.count_scope_key(),
                query: self.query.clone(),
                flagged: self.preferences.badges.menu_bar,
            };
            if worker.send(background::Request::Counts(request)) {
                return Ok(());
            }
            tracing::warn!("query worker stopped; counting inline");
            self.background = None;
        }
        let start = Instant::now();
        let archive = self.archive()?;
        let all_query = MailQuery::default();
        let all = archive.count(&all_query, COUNT_CAP)?;
        let scope = if self.query == all_query {
            all
        } else {
            archive.count(&self.query, COUNT_CAP)?
        };
        let flagged = if self.preferences.badges.menu_bar {
            archive.count(
                &MailQuery {
                    filter: ViewFilter::Starred,
                    ..MailQuery::default()
                },
                COUNT_CAP,
            )?
        } else {
            ScopeCount::default()
        };
        self.boxes.ready = true;
        self.boxes.scope = scope;
        self.boxes.all = all;
        self.boxes.flagged = flagged;
        crate::perf::ui("count_scope.inline", start);
        Ok(())
    }

    /// Take newer counts for the active scope; replies from a different
    /// folder/filter/search are ignored, while live sync refreshes keep landing.
    pub(super) fn apply_counts(
        &mut self,
        generation: u64,
        scope: u64,
        result: std::result::Result<background::Counts, String>,
    ) -> bool {
        if scope != self.count_scope_key() || generation <= self.boxes.counts_applied {
            return false;
        }
        self.boxes.counts_applied = generation;
        match result {
            Ok(counts) => {
                let next_scope = counts.scope.unwrap_or(self.boxes.scope);
                let changed = (next_scope, counts.all, counts.flagged)
                    != (self.boxes.scope, self.boxes.all, self.boxes.flagged)
                    || self.boxes.inbox_unread_counted != Some(counts.inbox_unread);
                self.boxes.inbox_unread_counted = Some(counts.inbox_unread);
                self.boxes.ready = generation == self.counts_generation;
                self.boxes.scope = next_scope;
                self.boxes.all = counts.all;
                self.boxes.flagged = counts.flagged;
                changed
            },
            Err(error) => {
                tracing::warn!(%error, "list count failed");
                false
            },
        }
    }

    pub(super) fn apply_search_scope(&mut self, generation: u64, scope: ScopeCount) {
        self.boxes.scope = scope;
        self.boxes.search_applied = generation;
    }

    /// Take newer sidebar folder counts from the worker; folder counts do not
    /// depend on the active list scope, so sync refreshes always land.
    pub(super) fn apply_folders(
        &mut self,
        generation: u64,
        result: std::result::Result<Vec<moonmail_core::Mailbox>, String>,
    ) -> bool {
        if generation <= self.boxes.folders_applied {
            return false;
        }
        self.boxes.folders_applied = generation;
        match result {
            Ok(folders) => {
                let changed = self.boxes.folders.as_ref() != Some(&folders);
                self.boxes.folders = Some(folders);
                changed
            },
            Err(error) => {
                tracing::warn!(%error, "folder counts failed");
                false
            },
        }
    }

    /// The sidebar's folders: the worker's last count while it runs (counting
    /// every folder takes a while on a large archive), else read now.
    pub(super) fn sidebar_mailboxes(&self) -> Result<Vec<moonmail_core::Mailbox>> {
        match (&self.background, &self.boxes.folders) {
            (Some(_), Some(folders)) => Ok(folders.clone()),
            _ => Ok(self.archive()?.mailboxes()?),
        }
    }

    /// An unread message was just read: show it in the counts at once.
    pub(super) fn counted_read(
        &mut self,
        id: MessageId,
        change: &moonmail_store::ReadChange,
    ) -> bool {
        // Supersede any in-flight count requested before this local read so it
        // cannot briefly restore the old unread figure before the recount lands.
        self.boxes.counts_applied = self.counts_generation;
        self.boxes.folders_applied = self.counts_generation;
        if let Some(folders) = &mut self.boxes.folders {
            for (id, count) in &change.folders {
                if let Some(folder) = folders.iter_mut().find(|folder| folder.id == *id) {
                    folder.unread = folder.unread.saturating_sub(*count);
                }
            }
        }
        if change.inbox
            && let Some(value) = &mut self.boxes.inbox_unread_counted
        {
            *value = value.saturating_sub(1);
        }
        let visible = self.page.rows.iter().any(|row| row.id == id);
        let in_scope = visible && (!self.query.unified_inbox || change.inbox);
        if change.all && !self.boxes.all.unread_more {
            self.boxes.all.unread = self.boxes.all.unread.saturating_sub(1);
        }
        if in_scope && !self.boxes.scope.unread_more {
            self.boxes.scope.unread = self.boxes.scope.unread.saturating_sub(1);
        }
        let unread_list = self.query.unread_only || self.query.filter == ViewFilter::Unread;
        let removes_row =
            unread_list && in_scope && !self.query.threaded && !self.query.search_matches;
        if removes_row && !self.boxes.scope.total_more {
            self.boxes.scope.total = self.boxes.scope.total.saturating_sub(1);
        }
        // Capped values can cross their display boundary. An unread thread
        // can remain visible through another member; searches can change membership.
        self.boxes.ready
            && (self.background.is_none() || self.boxes.folders.is_some())
            && visible
            && !self.query.search_matches
            && (!unread_list || (removes_row && !self.boxes.scope.total_more))
            && !self.boxes.all.unread_more
            && !self.boxes.scope.unread_more
    }

    /// The worker recorded another List-Id batch; reload an open Lists view.
    pub(super) fn lists_backfilled(&mut self) -> Result<bool> {
        if self.boxes.lists.is_empty() {
            return Ok(false);
        }
        self.boxes.lists = self.archive()?.mailing_lists(200)?;
        Ok(true)
    }

    /// The list scope changed (a folder, a search, a view): a message the new
    /// list does not show must not stay in the reader or anchor Correspondence.
    pub(super) fn retarget_reader(&mut self) {
        let visible: HashSet<MessageId> = self.page.rows.iter().map(|row| row.id).collect();
        if self
            .selected
            .as_ref()
            .is_some_and(|detail| !visible.contains(&detail.summary.id))
        {
            self.clear_reader();
        }
        if self.anchor.is_some_and(|id| !visible.contains(&id)) {
            self.anchor = None;
            self.related_before = None;
        }
    }

    /// Apply saved search counts computed on the background smart-counts thread.
    pub(super) fn apply_smart_counts(&mut self, counts: Vec<(i64, ScopeCount)>) -> bool {
        let changed = counts != self.boxes.smart;
        self.boxes.smart = counts;
        changed
    }

    /// Re-run saved searches for their sidebar counts when due or forced.
    /// Returns whether a count changed. One unusable search shows no count
    /// instead of failing the others.
    pub(super) fn refresh_smart_counts(&mut self, force: bool) -> Result<bool> {
        if !force
            && self
                .boxes
                .smart_at
                .is_some_and(|at| at.elapsed() < SMART_INTERVAL)
        {
            return Ok(false);
        }
        self.boxes.smart_at = Some(Instant::now());
        let (Some(archive), Some(index)) = (&mut self.archive, &self.index) else {
            return Ok(false);
        };
        let counts = background::compute_smart_counts(
            archive,
            index,
            self.session_search.lock().index.as_ref(),
        )?;
        Ok(self.apply_smart_counts(counts))
    }

    /// Index List-Id for older messages, one bounded batch per call, when
    /// no query worker does it.
    pub(super) fn backfill_lists(&mut self) -> Result<bool> {
        let blobs = FileBlobs::new(&self.root);
        let (Some(archive), Some(writer)) = (&self.archive, &self.writer_handle) else {
            return Ok(false);
        };
        Ok(background::backfill_lists_via_writer(
            archive, writer, &blobs,
        )?)
    }

    pub(super) fn mailbox_tick(&mut self) -> Result<bool> {
        // With the background worker running, List-Id backfill and smart mailbox
        // counts both run on their own dedicated threads.
        if self.background.is_some() {
            return Ok(false);
        }
        let lists = self.backfill_lists()? && self.lists_backfilled()?;
        let start = Instant::now();
        let smart = self.refresh_smart_counts(false)?;
        if smart {
            crate::perf::ui("smart_counts", start);
        }
        Ok(smart || lists)
    }

    /// Unread messages across Inboxes. The badge asks every 250 ms and each
    /// snapshot asks too. With the worker running, its count (taken with the
    /// list counts after every refresh) is used: during sync the archive
    /// changes on nearly every tick, and the count takes tens of milliseconds.
    /// Without it, the count runs again only after a write (another
    /// connection's, by `data_version`, or ours, by writer generation).
    pub(super) fn inbox_unread(&self) -> Result<u64> {
        if self.background.is_some()
            && let Some(unread) = self.boxes.inbox_unread_counted
        {
            return Ok(unread);
        }
        let archive = self.archive()?;
        let version = (
            archive.data_version()?,
            self.writer_handle
                .as_ref()
                .map_or(0, ArchiveWriterHandle::generation),
        );
        if let Some((seen, unread)) = self.boxes.inbox_unread.get()
            && seen == version
        {
            return Ok(unread);
        }
        let unread = archive.unified_inbox_unread()?;
        self.boxes.inbox_unread.set(Some((version, unread)));
        Ok(unread)
    }

    /// Tell the shell what the Dock badge and menu bar item show, on change.
    pub(super) fn publish_badges(&mut self, host: &Handle) -> Result<()> {
        let counts = crate::unread_badges::Counts {
            inbox_unread: self.inbox_unread()?,
            flagged: self.boxes.flagged.total,
            flagged_more: self.boxes.flagged.total_more,
        };
        let message = crate::unread_badges::message(self.preferences.badges, counts);
        if self.boxes.badges_sent.as_ref() != Some(&message) {
            host.send("shell", outside::data_from_json(message.clone()));
            self.boxes.badges_sent = Some(message);
        }
        Ok(())
    }

    fn current_mailbox(&self, message: &Data) -> Result<Vec<i64>> {
        if let Some(id) = message.get("id").and_then(Data::as_i64) {
            return Ok(vec![id]);
        }
        if let Some(id) = self.query.mailbox {
            return Ok(vec![id]);
        }
        anyhow::ensure!(
            self.query.unified_inbox,
            "Select a folder or the Inbox to mark all as read"
        );
        Ok(self
            .archive()?
            .mailboxes()?
            .into_iter()
            .filter(|folder| folder.selectable && folder.role == Some(MailboxRole::Inbox))
            .map(|folder| folder.id)
            .collect())
    }

    pub(super) fn handle_mailbox(&mut self, action: &str, message: &Data) -> Result<()> {
        let text = |key| {
            message
                .get(key)
                .and_then(Data::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        match action {
            "mark_mailbox_read" => {
                let folders = self.current_mailbox(message)?;
                let mut total = moonmail_store::MarkedRead::default();
                let mailboxes = self.archive()?.mailboxes()?;
                for id in folders {
                    let marked = self.write_high("mark_mailbox_read", move |archive| {
                        archive.mark_mailbox_read(id)
                    })?;
                    total.marked += marked.marked;
                    total.skipped += marked.skipped;
                    if let Some(folder) = mailboxes.iter().find(|folder| folder.id == id)
                        && self.workers.running()
                    {
                        self.workers.flush(&folder.account);
                    }
                }
                self.refresh()?;
                if let Some(detail) = &self.selected {
                    self.selected = Some(self.archive()?.detail(detail.summary.id)?);
                }
                self.status = if total.skipped > 0 {
                    format!(
                        "{} message(s) marked read; {} with a pending move left unread",
                        total.marked, total.skipped
                    )
                } else {
                    format!("{} message(s) marked read", total.marked)
                };
            },
            "confirm_empty_mailbox" => {
                let account = text("account");
                let name = text("name");
                anyhow::ensure!(
                    !self.demo
                        && Account::load_for(&self.root, &account)?.is_some()
                        && message.get("confirmed").and_then(Data::as_bool) == Some(true),
                    "Confirm deletion for a connected account"
                );
                anyhow::ensure!(
                    text("confirm") == name,
                    "Type the full folder name to empty it"
                );
                let number = |key| {
                    message
                        .get(key)
                        .and_then(Data::as_i64)
                        .context("Missing confirmation scope")
                };
                let id = number("id")?;
                let epoch: u32 = number("epoch")?.try_into()?;
                let upper: u32 = number("upper")?.try_into()?;
                let account_for_write = account.clone();
                let count = self.write_high("queue_empty_mailbox", move |archive| {
                    archive.queue_empty_mailbox(&account_for_write, id, &name, epoch, upper)
                })?;
                self.workers.flush(&account);
                self.status = format!("{count} permanent deletions queued for Sync");
            },
            "mailing_lists" => self.boxes.lists = self.archive()?.mailing_lists(200)?,
            "mailbox_style" => {
                let id = message
                    .get("id")
                    .and_then(Data::as_i64)
                    .context("Choose a folder")?;
                anyhow::ensure!(
                    self.archive()?
                        .mailboxes()?
                        .iter()
                        .any(|folder| folder.id == id),
                    "This folder is no longer available"
                );
                let root = self.root.clone();
                self.boxes
                    .styles
                    .set(&root, id, &text("part"), &text("value"))?;
            },
            "unread_badges" => {
                let mut settings = self.preferences.clone();
                if let Some(dock) = message.get("dock").and_then(Data::as_bool) {
                    settings.badges.dock = dock;
                }
                if let Some(menu_bar) = message.get("menu_bar").and_then(Data::as_bool) {
                    settings.badges.menu_bar = menu_bar;
                }
                settings.save(&self.root)?;
                self.preferences = settings;
                self.count_scope()?;
            },
            _ => {},
        }
        Ok(())
    }

    pub(super) fn mailbox_snapshot(
        &self,
        snapshot: &mut serde_json::Value,
        mailboxes: &[moonmail_core::Mailbox],
        searches: &[moonmail_store::SavedSearch],
    ) -> Result<()> {
        let mut laps = crate::perf::Laps::new("mailbox_snapshot");
        snapshot["scope_count"] = json!(self.boxes.scope);
        snapshot["all_count"] = json!(self.boxes.all);
        snapshot["smart_mailboxes"] = json!(
            searches
                .iter()
                .map(|saved| {
                    let count = self
                        .boxes
                        .smart
                        .iter()
                        .find(|(id, _)| *id == saved.id)
                        .map(|(_, count)| *count);
                    json!({"id":saved.id,"name":saved.name,"source":saved.source,"sources":saved.sources,"count":count})
                })
                .collect::<Vec<_>>()
        );
        snapshot["mailing_lists"] = json!(self.boxes.lists);
        snapshot["mailbox_styles"] = self.boxes.styles.snapshot();
        laps.lap("lists+styles");
        snapshot["mailbox_colors"] = json!(
            crate::mailbox_styles::COLORS
                .iter()
                .map(|(name, hex)| json!({"name":name,"hex":hex}))
                .collect::<Vec<_>>()
        );
        snapshot["mailbox_symbols"] = json!(crate::mailbox_styles::SYMBOLS);
        // Empty Mailbox for the selected server folder; Trash and Junk keep
        // their own Empty Trash/Junk entries in `deletion_folders`.
        let mut empty = serde_json::Value::Null;
        if let Some(id) = self.query.mailbox
            && !self.demo
            && let Some(folder) = mailboxes.iter().find(|folder| folder.id == id)
            && folder.account != "local"
            && folder.epoch > 0
            && folder.selectable
            && !matches!(folder.role, Some(MailboxRole::Trash | MailboxRole::Junk))
        {
            let (upper, _) = self
                .archive()?
                .deletion_bounds(folder.id, folder.epoch, None)?;
            empty = json!({"id":folder.id,"name":folder.name,"account":folder.account,"epoch":folder.epoch,"upper":upper,"total":folder.total});
        }
        laps.lap("empty folder");
        snapshot["empty_folder"] = empty;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::{super::tests::data, *},
        moonframe::moonframe_core::Workspace,
    };

    fn add(
        archive: &mut Archive,
        root: &std::path::Path,
        mailbox: i64,
        n: u32,
        list: &str,
    ) -> Result<MessageId> {
        let raw = format!(
            "From: Sender <s{n}@example.org>\r\nTo: you@example.com\r\nSubject: Synthetic {n}\r\nMessage-ID: <{n}@example.org>\r\n{list}\r\nSynthetic body {n}"
        );
        Ok(archive.ingest(
            &moonmail_mime::StalwartParser::default(),
            &FileBlobs::new(root),
            moonmail_store::IncomingMessage {
                account: "you@example.com",
                mailbox,
                origin: &n.to_string(),
                epoch: 0,
                uid: None,
                seen: n.is_multiple_of(2),
                starred: false,
                received_at: i64::from(n),
                raw: raw.as_bytes(),
            },
        )?)
    }

    #[test]
    fn header_counts_cover_every_page_and_search_from_outbox_retargets_the_reader() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut archive = Archive::open(dir.path())?;
        let inbox = archive.mailbox("you@example.com", "INBOX")?;
        let other = archive.mailbox("you@example.com", "Projects")?;
        for n in 1..=80 {
            add(&mut archive, dir.path(), inbox, n, "")?;
        }
        let stray = add(&mut archive, dir.path(), other, 100, "")?;
        drop(archive);
        let mut mail = Mail::new(dir.path().to_owned(), true).with_page_size(75);
        mail.initialize()?;
        while mail.index_pending()? {}
        mail.handle(data(json!({"action":"folder","id":inbox})))?;
        let snapshot = mail.snapshot()?;
        assert_eq!(snapshot["page_count"], 75, "one page is loaded");
        assert_eq!(snapshot["scope_count"]["total"], 80);
        assert_eq!(snapshot["scope_count"]["unread"], 40);
        assert_eq!(snapshot["all_count"]["unread"], 40);
        // A message outside the next scope is open, as after a Correspondence click.
        mail.handle(data(json!({"action":"related","id":stray.0})))?;
        assert!(mail.selected.is_some());
        mail.anchor = Some(stray);
        // Search from the Outbox searches All Messages (scope = all).
        mail.handle(data(
            json!({"action":"search","value":"subject:Synthetic","scope":"all"}),
        ))?;
        assert_eq!(mail.query.mailbox, None, "the Outbox has no mail scope");
        assert_eq!(mail.snapshot()?["scope_count"]["total"], 81);
        assert!(
            mail.selected
                .as_ref()
                .is_some_and(|detail| detail.summary.id == stray)
        );
        // Within a folder, the search keeps the folder and drops the stray.
        mail.handle(data(json!({"action":"folder","id":inbox})))?;
        mail.handle(data(json!({"action":"related","id":stray.0})))?;
        mail.anchor = Some(stray);
        mail.handle(data(json!({"action":"search","value":"subject:Synthetic"})))?;
        assert_eq!(mail.query.mailbox, Some(inbox));
        assert!(
            mail.selected.is_none(),
            "the reader shows no message outside the results"
        );
        assert!(
            mail.anchor.is_none(),
            "Correspondence is not anchored outside them"
        );
        Ok(())
    }

    #[test]
    fn mark_all_read_smart_counts_and_mailing_lists() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut archive = Archive::open(dir.path())?;
        let inbox = archive.mailbox("you@example.com", "INBOX")?;
        for n in 1..=6 {
            let list = if n <= 4 {
                "List-Id: Dev <dev.example.org>\r\n"
            } else {
                ""
            };
            add(&mut archive, dir.path(), inbox, n, list)?;
        }
        drop(archive);
        let mut mail = Mail::new(dir.path().to_owned(), true).with_page_size(75);
        mail.initialize()?;
        while mail.index_pending()? {}
        mail.handle(data(
            json!({"action":"search","value":"list:dev.example.org"}),
        ))?;
        mail.handle(data(json!({"action":"search_save","name":"Dev list"})))?;
        mail.refresh_smart_counts(true)?;
        let smart = &mail.snapshot()?["smart_mailboxes"][0];
        assert_eq!(smart["name"], "Dev list");
        assert_eq!(smart["count"]["total"], 4);
        assert_eq!(smart["count"]["unread"], 2);
        // The smart count used its own term table: the list still shows the search.
        assert_eq!(mail.page.rows.len(), 4);
        mail.handle(data(json!({"action":"mailing_lists"})))?;
        let lists = mail.snapshot()?["mailing_lists"].clone();
        assert_eq!(lists[0]["list_id"], "dev.example.org");
        assert_eq!(lists[0]["total"], 4);
        mail.handle(data(json!({"action":"folder","id":inbox})))?;
        assert!(
            mail.handle(data(json!({"action":"mark_mailbox_read","id":-5})))
                .is_err()
        );
        mail.handle(data(json!({"action":"mark_mailbox_read"})))?;
        assert_eq!(mail.snapshot()?["scope_count"]["unread"], 0);
        assert_eq!(mail.status, "3 message(s) marked read");
        mail.handle(data(json!({"action":"folder","id":0})))?;
        assert!(
            mail.handle(data(json!({"action":"mark_mailbox_read"})))
                .is_err(),
            "All Messages is not one mailbox"
        );
        Ok(())
    }

    #[test]
    fn shell_draws_smart_mailboxes_lists_styles_and_the_empty_confirmation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut archive = Archive::open(dir.path())?;
        let inbox = archive.mailbox("you@example.com", "INBOX")?;
        for n in 1..=3 {
            add(
                &mut archive,
                dir.path(),
                inbox,
                n,
                "List-Id: Dev <dev.example.org>\r\n",
            )?;
        }
        drop(archive);
        let mut mail = Mail::new(dir.path().to_owned(), true).with_page_size(75);
        mail.initialize()?;
        while mail.index_pending()? {}
        mail.handle(data(
            json!({"action":"search","value":"list:dev.example.org"}),
        ))?;
        mail.handle(data(json!({"action":"search_save","name":"Dev list"})))?;
        mail.handle(data(json!({"action":"mailing_lists"})))?;
        mail.handle(data(json!({"action":"folder","id":inbox})))?;
        mail.handle(data(
            json!({"action":"mailbox_style","id":inbox,"part":"color","value":"green"}),
        ))?;
        mail.handle(data(
            json!({"action":"mailbox_style","id":inbox,"part":"symbol","value":"rocket"}),
        ))?;
        assert!(
            mail.handle(data(
                json!({"action":"mailbox_style","id":inbox,"part":"color","value":"#000"})
            ))
            .is_err()
        );
        let mut snapshot = mail.snapshot()?;
        snapshot["empty_folder"] = json!({"id":inbox,"name":"INBOX","account":"you@example.com","epoch":3,"upper":3,"total":3});
        let mut workspace = super::super::tests::ui_workspace()?;
        workspace.set_host("mail", data(snapshot.clone()));
        let tree = |workspace: &Workspace| -> Result<String> {
            let shell = workspace.shell();
            let diagnostics = shell.view_diagnostics("shell");
            anyhow::ensure!(diagnostics.is_empty(), "{diagnostics:?}");
            Ok(format!(
                "{:?}",
                shell.view().context("No shell view")?.snapshot().tree
            ))
        };
        let sidebar = tree(&workspace)?;
        assert!(sidebar.contains("Smart Mailboxes") && sidebar.contains("Dev list"));
        assert!(sidebar.contains("3 messages"), "true header count");
        assert!(sidebar.contains("rocket"), "custom symbol in the sidebar");
        for pane in ["lists", "mailbox-style", "organize"] {
            workspace.send("shell", "shell", pane.into());
            assert!(
                workspace.problems().is_empty(),
                "{pane}: {:?}",
                workspace.problems()
            );
            tree(&workspace)?;
        }
        assert!(tree(&workspace)?.contains("Empty “INBOX”"));
        workspace.send(
            "shell",
            "shell",
            data(json!({"empty_prompt":snapshot["empty_folder"]})),
        );
        let confirm = tree(&workspace)?;
        assert!(confirm.contains("Type the folder name to confirm"));
        workspace.send("shell", "shell", "lists".into());
        assert!(tree(&workspace)?.contains("dev.example.org"));
        // A search typed while the Outbox is open searches All Messages.
        workspace.send("shell", "shell", "outbox".into());
        workspace.take_outbox();
        workspace.send(
            "shell",
            "shell",
            data(json!({"action":"search","value":"quarterly"})),
        );
        let (_, _, search) = workspace
            .take_outbox()
            .into_iter()
            .find(|(_, _, msg)| msg.get("action").and_then(Data::as_str) == Some("search"))
            .context("search was not forwarded")?;
        assert_eq!(search.get("scope").and_then(Data::as_str), Some("all"));
        workspace.send(
            "shell",
            "shell",
            data(json!({"action":"search","value":"quarterly"})),
        );
        let (_, _, search) = workspace
            .take_outbox()
            .into_iter()
            .find(|(_, _, msg)| msg.get("action").and_then(Data::as_str) == Some("search"))
            .context("search was not forwarded")?;
        assert!(
            search.get("scope").is_none(),
            "a mail list keeps its own scope"
        );
        workspace.send(
            "provider:mail",
            "shell",
            data(json!({"unread_badges":{"dock":"3","status":false}})),
        );
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        Ok(())
    }

    #[test]
    fn empty_mailbox_needs_a_connected_account_and_the_typed_folder_name() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let account = "me@example.org";
        Account::fastmail(account)?.save(dir.path())?;
        let mut archive = Archive::open(dir.path())?;
        let folder = archive.mailbox(account, "Projects")?;
        archive.reconcile(folder, 9, &[])?;
        drop(archive);
        let mut mail = Mail::new(dir.path().to_owned(), false);
        mail.initialize()?;
        mail.handle(data(json!({"action":"folder","id":folder})))?;
        let prompt = mail.snapshot()?["empty_folder"].clone();
        assert_eq!(prompt["name"], "Projects");
        let mut request = json!({"action":"confirm_empty_mailbox","id":folder,"account":account,"name":"Projects","epoch":9,"upper":0,"confirm":"Projects"});
        assert!(mail.handle(data(request.clone())).is_err(), "unconfirmed");
        request["confirmed"] = json!(true);
        request["confirm"] = json!("projects");
        assert!(
            mail.handle(data(request.clone())).is_err(),
            "name typed exactly"
        );
        request["confirm"] = json!("Projects");
        mail.handle(data(request.clone()))?;
        request["account"] = json!("other@example.org");
        assert!(mail.handle(data(request)).is_err());
        Ok(())
    }

    #[test]
    fn counts_and_folders_update_during_sync_while_rejecting_stale_scopes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut archive = Archive::open(dir.path())?;
        let inbox = archive.mailbox("you@example.com", "INBOX")?;
        let folder = archive.mailbox("you@example.com", "cardinalmercier")?;
        add(&mut archive, dir.path(), inbox, 1, "")?;
        drop(archive);
        let mut mail = Mail::new(dir.path().to_owned(), true).with_page_size(75);
        mail.initialize()?;
        mail.handle(data(json!({"action":"folder","id":folder})))?;
        let folder_scope = mail.count_scope_key();
        // Simulate newer generations already queued by live sync ticks.
        mail.counts_generation = 10;
        assert!(mail.apply_counts(
            5,
            folder_scope,
            Ok(background::Counts {
                scope: Some(ScopeCount {
                    total: 42,
                    total_more: false,
                    unread: 3,
                    unread_more: false,
                }),
                all: ScopeCount {
                    total: 43,
                    total_more: false,
                    unread: 4,
                    unread_more: false,
                },
                flagged: ScopeCount::default(),
                inbox_unread: 1,
            }),
        ));
        assert_eq!(mail.snapshot()?["scope_count"]["total"], 42);
        assert!(!mail.boxes.ready, "newer generation is still pending");
        // An older generation is ignored.
        assert!(!mail.apply_counts(
            4,
            folder_scope,
            Ok(background::Counts {
                scope: Some(ScopeCount {
                    total: 1,
                    total_more: false,
                    unread: 0,
                    unread_more: false,
                }),
                all: ScopeCount::default(),
                flagged: ScopeCount::default(),
                inbox_unread: 0,
            }),
        ));
        assert_eq!(mail.snapshot()?["scope_count"]["total"], 42);
        // Folder counts update even when a newer count generation is in flight.
        let mut updated = mail.archive()?.mailboxes()?;
        if let Some(box_row) = updated.iter_mut().find(|m| m.id == folder) {
            box_row.total = 42;
            box_row.unread = 3;
        }
        assert!(mail.apply_folders(5, Ok(updated)));
        // Switching scope rejects any reply carrying the previous folder's scope.
        mail.handle(data(json!({"action":"folder","id":inbox})))?;
        assert!(!mail.apply_counts(
            11,
            folder_scope,
            Ok(background::Counts {
                scope: Some(ScopeCount {
                    total: 99,
                    total_more: false,
                    unread: 9,
                    unread_more: false,
                }),
                all: ScopeCount::default(),
                flagged: ScopeCount::default(),
                inbox_unread: 1,
            }),
        ));
        Ok(())
    }
}
