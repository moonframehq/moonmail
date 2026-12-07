use {
    anyhow::{Context, Result, bail},
    moonframe::{Data, Handle, Native},
    moonmail_core::{
        BlobStore, MailDetail, MailPage, MailQuery, MailRepository, MailboxRole, MessageId,
        PageCursor, RelatedQuery, Relationship, SortField, ViewFilter,
    },
    moonmail_network::{Account, Auth, Keychain},
    moonmail_search::SqliteIndex,
    moonmail_store::{Archive, ArchiveWriter, ArchiveWriterHandle, Draft, DraftCursor, FileBlobs},
    serde_json::json,
    std::{
        collections::{HashMap, HashSet},
        path::PathBuf,
        sync::{
            Arc,
            mpsc::{self, Receiver},
        },
    },
};

#[path = "provider_account_settings.rs"]
mod account_settings;
#[path = "provider_accounts.rs"]
mod accounts;
#[path = "provider_attachments.rs"]
mod attachments;
#[path = "provider_background.rs"]
mod background;
#[path = "provider_bulk.rs"]
mod bulk;
#[path = "provider_calendar.rs"]
mod calendar;
pub use calendar::{CalendarProvider, CalendarSlot};
#[cfg(feature = "capture")]
#[path = "provider_capture.rs"]
mod capture;
#[path = "provider_compose.rs"]
mod compose;
#[cfg(test)]
#[path = "provider_compose_tests.rs"]
mod compose_tests;
#[path = "provider_drafts.rs"]
mod drafts;
#[cfg(test)]
#[path = "provider_export_tests.rs"]
mod export_tests;
#[path = "provider_folders.rs"]
mod folders;
#[path = "provider_history.rs"]
mod history;
#[path = "provider_identities.rs"]
mod identities;
#[path = "provider_junk.rs"]
mod junk;
#[path = "provider_keywords.rs"]
mod keywords;
#[path = "provider_mailboxes.rs"]
mod mailboxes;
#[path = "provider_navigation.rs"]
mod navigation;
#[cfg(test)]
#[path = "provider_navigation_tests.rs"]
mod navigation_tests;
#[path = "provider_outbox.rs"]
mod outbox;
#[path = "provider_outside.rs"]
mod outside;
#[path = "provider_spamsieve.rs"]
mod spamsieve;
pub(crate) use outside::AGENT_ACTIONS;
#[path = "provider_partitions.rs"]
mod partitions;
#[path = "provider_reader.rs"]
mod reader;
#[cfg(all(feature = "capture", target_os = "macos"))]
#[path = "provider_reader_bench.rs"]
pub(crate) mod reader_bench;
#[path = "provider_reader_view.rs"]
mod reader_view;
#[path = "provider_relationships.rs"]
mod relationships;
#[path = "provider_rules.rs"]
mod rules;
#[path = "provider_safety.rs"]
mod safety;
#[path = "provider_search.rs"]
mod search;
#[path = "provider_security.rs"]
mod security;
#[path = "session_search.rs"]
mod session_search;
#[path = "provider_sync.rs"]
mod sync;
#[path = "provider_toolbar.rs"]
mod toolbar;

#[cfg(test)]
#[path = "provider_forward_tests.rs"]
mod forward_tests;
#[cfg(test)]
#[path = "provider_identity_tests.rs"]
mod identity_tests;
#[cfg(test)]
#[path = "provider_reader_tests.rs"]
mod reader_tests;
#[cfg(test)]
#[path = "provider_reader_view_tests.rs"]
mod reader_view_tests;
#[cfg(test)]
#[path = "provider_relationship_tests.rs"]
mod relationship_tests;

enum Event {
    Progress(String),
    Done(std::result::Result<(), String>),
    /// Setup failed on a certificate the system refused.
    CertificateRefused,
    /// Certificates fetched for the account being set up.
    Certificates(String, Vec<moonmail_network::CertificateDetails>),
}

#[derive(Clone, Copy)]
enum QueueSource {
    SavedDraft { approval: Option<i64> },
    CalendarReply,
}

/// Default message list window size: unlimited (`usize::MAX`) so All Messages,
/// Inbox, folders, and searches show every message like MailMate via
/// Moonframe's virtualized `ui.list` backed by [`moonframe::ListSource`].
pub const DEFAULT_PAGE_SIZE: usize = usize::MAX;

/// Match SQLite's built-in `COLLATE NOCASE` (ASCII case-insensitive byte comparison).
fn cmp_nocase(a: &str, b: &str) -> std::cmp::Ordering {
    for (ba, bb) in a.bytes().zip(b.bytes()) {
        let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

/// Fetch a message list page. When sorting Date ascending (oldest → newest,
/// most recent at the bottom like MailMate), query the newest `limit` rows
/// descending and reverse them so the newest messages always sit at the bottom
/// and newly arrived mail appends at the bottom.
pub(super) fn fetch_page(
    archive: &Archive,
    query: &MailQuery,
    limit: usize,
) -> moonmail_store::Result<MailPage> {
    if query.sort == SortField::Date && query.ascending {
        let mut tail_query = query.clone();
        tail_query.ascending = false;
        let mut page = archive.page(&tail_query, limit)?;
        page.rows.reverse();
        std::mem::swap(&mut page.first, &mut page.last);
        return Ok(page);
    }
    archive.page(query, limit)
}

pub struct Mail {
    root: PathBuf,
    demo: bool,
    scrambled: bool,
    archive: Option<Archive>,
    writer: Option<ArchiveWriter>,
    writer_handle: Option<ArchiveWriterHandle>,
    index: Option<SqliteIndex>,
    query: MailQuery,
    session_search: session_search::SessionSearch,
    search: String,
    saved_predicate: Option<moonmail_core::MailPredicate>,
    active_saved_search: Option<i64>,
    partition_selection: Option<(moonmail_store::PartitionField, String)>,
    partition_after: Option<String>,
    partition_panel: bool,
    people: Vec<moonmail_store::Correspondent>,
    prepared_search: Option<(String, Option<moonmail_core::MailPredicate>)>,
    page: MailPage,
    collapsed_branches: std::collections::BTreeSet<(MessageId, MessageId)>,
    expanded: HashMap<MessageId, Option<PageCursor>>,
    checked: HashSet<MessageId>,
    /// Anchor row for Shift-click range selection in the currently focused list.
    selection_anchor: Option<MessageId>,
    /// Monotonic counter bumped on every selection mutation so virtual list
    /// caches redraw even when the number of selected rows stays the same.
    checked_version: u64,
    /// The last message click was in Correspondence / Reply Thread rather
    /// than the main list: Select All and filing act on that list.
    related_focus: bool,
    selected: Option<MailDetail>,
    /// Last message whose reader document (`documents` / `html_url` / `plain_url`)
    /// is actually loaded, so the reader transitions directly old -> new without
    /// flashing a blank frame while `ReaderWorker` decodes the next click.
    loaded_selected: Option<MailDetail>,
    attachments: Vec<moonmail_core::Attachment>,
    attachment_message: Option<MessageId>,
    anchor: Option<MessageId>,
    related_before: Option<PageCursor>,
    related_sort: SortField,
    related_ascending: bool,
    relationship: Relationship,
    composers: Option<crate::composer_windows::Windows>,
    draft: Option<Draft>,
    draft_before: Option<DraftCursor>,
    suggestions: Option<compose::Suggestions>,
    outbox_before: Option<i64>,
    outbox_history: Vec<Option<i64>>,
    outbox_show_history: bool,
    outbox_reader: outbox::OutboxReader,
    keyword_account: Option<String>,
    keyword_after: i64,
    rule_before: Option<i64>,
    rule_preview: Option<serde_json::Value>,
    identity_new_id: String,
    certificates: account_settings::Certificates,
    identity_account: Option<String>,
    job: Option<Receiver<Event>>,
    calendar_slot: CalendarSlot,
    cached_snapshot: Option<serde_json::Value>,
    spamsieve: spamsieve::Filter,
    last_slow_tick: Option<std::time::Instant>,
    last_calendar_mail_publish: Option<std::time::Instant>,
    deferred_mail_refresh: bool,
    workers: sync::Workers,
    maildir: Option<crate::live_maildir::Worker>,
    msgvault: Option<crate::msgvault::Worker>,
    status: String,
    error: String,
    html_url: String,
    plain_url: String,
    reader_links: crate::reader_resources::ReaderLinks,
    reader_images: String,
    image_state: reader::ImageState,
    view: reader_view::ReaderView,
    security: security::SecurityState,
    reader_dir: Option<tempfile::TempDir>,
    preferences: crate::fonts::Preferences,
    font_config: PathBuf,
    reader_revision: u64,
    documents: crate::reader_backend::DocumentSlot,
    font_families: Vec<String>,
    font_preview_url: String,
    font_preview_revision: u64,
    discovery: Option<crate::account_setup::Discovery>,
    discovery_job: Option<Receiver<std::result::Result<crate::account_setup::Discovery, String>>>,
    discovery_error: String,
    outside: outside::Outside,
    boxes: mailboxes::Boxes,
    history: crate::history::History,
    /// Display-only queries, interactive search, smart counts, and backfill off
    /// the UI thread; None works inline (tests, or when the worker could not start).
    background: Option<background::Worker>,
    /// Dedicated background FTS5 indexer owning the single RW `search.sqlite3`.
    search_indexer: Option<crate::search_worker::SearchIndexer>,
    /// Dedicated read-only message reader worker for body/blob/MIME/HTML loading.
    reader_worker: Option<crate::reader_worker::ReaderWorker>,
    /// Lightweight shared sync status slice backing `provider:sync` (`app.sync`).
    sync_slice: Option<crate::sync_slice::SyncSlice>,
    /// Zero-copy [`moonframe::ListSource`] backing the message list (`mail.rows`).
    list_source: Arc<crate::list_source::MailListSource>,
    /// Zero-copy [`moonframe::ListSource`] backing the correspondence list (`mail.related_rows`).
    related_source: Arc<crate::list_source::MailListSource>,
    page_size: usize,
    related_page_size: usize,
    list_version: u64,
    list_dirty: bool,
    list_reverse_only: bool,
    related_version: u64,
    related_dirty: bool,
    related_slot_key: String,
    related_slot_loaded: bool,
    /// Selection version when the related rows were built, so any change in
    /// checked membership redraws the highlighted rows.
    related_slot_checked_version: u64,
    scroll_seq: u64,
    scroll_to_row: Option<usize>,
    counts_generation: u64,
    search_generation: u64,
    /// Bumped whenever the main list's page is replaced or requested, so a
    /// background page read that a click overtook is dropped.
    page_generation: u64,
    reader_generation: u64,
    reader_pending_gen: Option<u64>,
    reader_view_dirty: bool,
    snapshot_seq: u64,
    related_cache: relationships::RelatedCache,
}

impl Mail {
    pub fn new(root: PathBuf, demo: bool) -> Self {
        let calendar_slot = CalendarSlot::new(root.clone(), demo);
        Self {
            root,
            demo,
            scrambled: false,
            archive: None,
            writer: None,
            writer_handle: None,
            index: None,
            query: MailQuery::default(),
            session_search: Default::default(),
            search: String::new(),
            saved_predicate: None,
            active_saved_search: None,
            partition_selection: None,
            partition_after: None,
            partition_panel: false,
            people: Vec::new(),
            prepared_search: None,
            page: MailPage {
                rows: Vec::new(),
                next: None,
                first: None,
                last: None,
            },
            expanded: HashMap::new(),
            collapsed_branches: Default::default(),
            checked: HashSet::new(),
            selection_anchor: None,
            checked_version: 0,
            related_focus: false,
            selected: None,
            loaded_selected: None,
            attachments: Vec::new(),
            attachment_message: None,
            anchor: None,
            related_before: None,
            related_sort: SortField::Date,
            related_ascending: false,
            relationship: Relationship::Correspondence,
            composers: None,
            draft: None,
            draft_before: None,
            suggestions: None,
            outbox_before: None,
            outbox_history: Vec::new(),
            outbox_show_history: false,
            outbox_reader: Default::default(),
            keyword_account: None,
            keyword_after: 0,
            rule_before: None,
            rule_preview: None,
            identity_new_id: uuid::Uuid::new_v4().to_string(),
            certificates: Default::default(),
            identity_account: None,
            job: None,
            calendar_slot,
            cached_snapshot: None,
            spamsieve: Default::default(),
            last_slow_tick: None,
            last_calendar_mail_publish: None,
            deferred_mail_refresh: false,
            workers: sync::Workers::default(),
            maildir: None,
            msgvault: None,
            status: if moonmail_network::READ_ONLY_BUILD {
                "Read-only build: nothing changes your mail servers".into()
            } else {
                "Local mail, at your pace".into()
            },
            error: String::new(),
            html_url: String::new(),
            plain_url: String::new(),
            reader_links: crate::reader_resources::ReaderLinks::default(),
            reader_images: String::new(),
            image_state: Default::default(),
            view: Default::default(),
            security: Default::default(),
            reader_dir: None,
            preferences: crate::fonts::Preferences::default(),
            font_config: crate::fonts::path(demo),
            reader_revision: 0,
            documents: Default::default(),
            font_families: Vec::new(),
            font_preview_url: String::new(),
            font_preview_revision: 0,
            discovery: None,
            discovery_job: None,
            discovery_error: String::new(),
            outside: outside::Outside::default(),
            boxes: Default::default(),
            history: Default::default(),
            background: None,
            search_indexer: None,
            reader_worker: None,
            sync_slice: None,
            list_source: Arc::new(crate::list_source::MailListSource::empty()),
            related_source: Arc::new(crate::list_source::MailListSource::empty()),
            page_size: DEFAULT_PAGE_SIZE,
            related_page_size: usize::MAX,
            list_version: 0,
            list_dirty: true,
            list_reverse_only: false,
            related_version: 0,
            related_dirty: true,
            related_slot_key: String::new(),
            related_slot_loaded: false,
            related_slot_checked_version: 0,
            scroll_seq: 0,
            scroll_to_row: None,
            counts_generation: 0,
            search_generation: 0,
            page_generation: 0,
            reader_generation: 0,
            reader_pending_gen: None,
            reader_view_dirty: false,
            snapshot_seq: 0,
            related_cache: Default::default(),
        }
    }
    pub fn with_composers(mut self, windows: crate::composer_windows::Windows) -> Self {
        self.composers = Some(windows);
        self
    }

    pub fn with_calendar(mut self, slot: CalendarSlot) -> Self {
        self.calendar_slot = slot;
        self
    }

    pub fn with_font_config(mut self, path: PathBuf) -> Self {
        self.font_config = path;
        self
    }

    pub fn with_sync_slice(mut self, slice: crate::sync_slice::SyncSlice) -> Self {
        self.sync_slice = Some(slice);
        self
    }

    #[cfg(test)]
    pub fn with_page_size(mut self, size: usize) -> Self {
        self.page_size = size.max(1);
        self
    }

    #[cfg(test)]
    pub fn with_related_page_size(mut self, size: usize) -> Self {
        self.related_page_size = size.max(1);
        self
    }

    pub(super) fn is_date_ascending(&self) -> bool {
        self.query.sort == SortField::Date && self.query.ascending
    }

    pub(super) fn newest_row(&self) -> Option<&moonmail_core::MailSummary> {
        if self.is_date_ascending() {
            self.page.rows.last()
        } else {
            self.page.rows.first()
        }
    }

    pub(super) fn mark_list_dirty(&mut self) {
        self.list_dirty = true;
        self.list_reverse_only = false;
    }

    pub(super) fn scroll_to_row_index(&mut self, row: Option<usize>) {
        self.scroll_to_row = row;
        if row.is_some() {
            self.scroll_seq = self.scroll_seq.wrapping_add(1);
            self.list_dirty = true;
        }
    }

    pub(super) fn scroll_to_edge(&mut self) {
        let target = if self.page.rows.is_empty() {
            None
        } else if self.is_date_ascending() {
            Some(self.page.rows.len())
        } else {
            Some(1)
        };
        self.scroll_to_row_index(target);
    }

    pub(super) fn scroll_to_message(&mut self, id: MessageId) {
        let row = self.visible_row_position(id);
        self.scroll_to_row_index(row);
    }

    fn visible_row_position(&self, id: MessageId) -> Option<usize> {
        if !self.query.threaded || self.expanded.is_empty() {
            return self
                .page
                .rows
                .iter()
                .position(|r| r.id == id)
                .map(|idx| idx + 1);
        }
        let mut idx = 0usize;
        for summary in &self.page.rows {
            idx += 1;
            if summary.id == id {
                return Some(idx);
            }
            if self.expanded.contains_key(&summary.id) {
                let query = self.expanded_query(summary.id);
                let Ok(archive) = self.archive() else {
                    return None;
                };
                let Ok(children) = archive.page(&query, 100) else {
                    return None;
                };
                if children.next.is_some() || query.before.is_some() {
                    idx += 1;
                }
                let mut outlined = Vec::new();
                if self
                    .outline_list_rows(summary.id, &children.rows, &mut outlined)
                    .is_ok()
                {
                    for row in outlined {
                        idx += 1;
                        if matches!(row, crate::list_source::MailListRow::Message(m) if m.id == id.0)
                        {
                            return Some(idx);
                        }
                    }
                }
            }
        }
        None
    }

    pub(super) fn visible_message_ids(&self) -> Result<Vec<MessageId>> {
        if !self.query.threaded || self.expanded.is_empty() {
            return Ok(self.page.rows.iter().map(|r| r.id).collect());
        }
        let mut ids = Vec::with_capacity(self.page.rows.len());
        for summary in &self.page.rows {
            ids.push(summary.id);
            if self.expanded.contains_key(&summary.id) {
                let query = self.expanded_query(summary.id);
                let children = self.archive()?.page(&query, 100)?;
                let mut outlined = Vec::new();
                self.outline_list_rows(summary.id, &children.rows, &mut outlined)?;
                for row in outlined {
                    if let crate::list_source::MailListRow::Message(m) = row {
                        ids.push(MessageId(m.id));
                    }
                }
            }
        }
        Ok(ids)
    }

    fn is_visible_message(&self, id: MessageId) -> Result<bool> {
        if self.page.rows.iter().any(|r| r.id == id) {
            return Ok(true);
        }
        if !self.query.threaded || self.expanded.is_empty() {
            return Ok(false);
        }
        for summary in &self.page.rows {
            if self.expanded.contains_key(&summary.id) {
                let query = self.expanded_query(summary.id);
                let children = self.archive()?.page(&query, 100)?;
                let mut outlined = Vec::new();
                self.outline_list_rows(summary.id, &children.rows, &mut outlined)?;
                if outlined
                    .iter()
                    .any(|row| matches!(row, crate::list_source::MailListRow::Message(m) if m.id == id.0))
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn has_visible_branch(&self, group: MessageId, id: MessageId) -> Result<bool> {
        if !self.query.threaded
            || !self.expanded.contains_key(&group)
            || !self.page.rows.iter().any(|r| r.id == group)
        {
            return Ok(false);
        }
        let query = self.expanded_query(group);
        let children = self.archive()?.page(&query, 100)?;
        let mut outlined = Vec::new();
        self.outline_list_rows(group, &children.rows, &mut outlined)?;
        Ok(outlined.iter().any(|row| {
            matches!(
                row,
                crate::list_source::MailListRow::Message(m)
                    if m.group == group.0 && m.id == id.0 && m.branch
            )
        }))
    }

    fn compute_list_key(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut list_hash = std::hash::DefaultHasher::new();
        format!("{:?}-{}", self.query, self.search).hash(&mut list_hash);
        // Hash column visibility and order, but not pixel widths, so resizing a
        // column does not reset the message list scroll position on commit.
        for column in &self.preferences.columns.0 {
            (column.field as u8, column.visible).hash(&mut list_hash);
        }
        let mut expanded: Vec<_> = self
            .expanded
            .iter()
            .map(|(id, cursor)| (id.0, cursor.as_ref().map(|cursor| cursor.id.0)))
            .collect();
        expanded.sort_unstable();
        expanded.hash(&mut list_hash);
        self.collapsed_branches.hash(&mut list_hash);
        format!("{:016x}", list_hash.finish())
    }

    fn refresh_list_source(&mut self) -> Result<()> {
        if !self.list_dirty {
            return Ok(());
        }
        self.list_version = self.list_version.wrapping_add(1);
        if self.list_reverse_only
            && !self.query.threaded
            && moonframe::ListSource::len(self.list_source.as_ref()) == self.page.rows.len()
        {
            self.list_source = Arc::new(self.list_source.reversed_clone(self.list_version));
        } else {
            let rows = self.build_list_rows()?;
            self.list_source = Arc::new(crate::list_source::MailListSource::new(
                rows,
                self.list_version,
            ));
        }
        self.list_dirty = false;
        self.list_reverse_only = false;
        Ok(())
    }

    fn build_list_rows(&self) -> Result<Vec<crate::list_source::MailListRow>> {
        let mut rows = Vec::with_capacity(self.page.rows.len());
        for summary in &self.page.rows {
            let expanded = self.query.threaded && self.expanded.contains_key(&summary.id);
            rows.push(crate::list_source::MailListRow::Message(
                crate::list_source::MailMessageRow {
                    id: summary.id.0,
                    sender: summary.sender.clone().into(),
                    subject: summary.subject.clone().into(),
                    recipients: summary.recipients.clone().into(),
                    date: summary.date,
                    unread: summary.unread,
                    starred: summary.starred,
                    attachments: summary.attachments,
                    checked: !self.related_focus && self.checked.contains(&summary.id),
                    thread_count: summary.thread_count,
                    depth: 0,
                    group: summary.id.0,
                    branch: false,
                    expanded,
                    spamsieve_score: None,
                },
            ));
            if expanded {
                let query = self.expanded_query(summary.id);
                let children = self.archive()?.page(&query, 100)?;
                if children.next.is_some() || query.before.is_some() {
                    rows.push(crate::list_source::MailListRow::ThreadPager {
                        id: summary.id.0,
                        thread_more: children.next.is_some(),
                        thread_cursor: query.before.as_ref().map_or(0, |cursor| cursor.id.0),
                    });
                }
                self.outline_list_rows(summary.id, &children.rows, &mut rows)?;
            }
        }
        if self
            .preferences
            .columns
            .0
            .iter()
            .any(|c| c.visible && c.field == crate::columns::Field::SpamsieveScore)
        {
            let ids = rows
                .iter()
                .filter_map(|row| match row {
                    crate::list_source::MailListRow::Message(m) => Some(MessageId(m.id)),
                    crate::list_source::MailListRow::ThreadPager { .. } => None,
                })
                .collect::<Vec<_>>();
            let scores = self.archive()?.spamsieve_scores(&ids)?;
            for row in &mut rows {
                if let crate::list_source::MailListRow::Message(m) = row
                    && let Some(score) = scores.get(&MessageId(m.id))
                {
                    m.spamsieve_score = Some(score.to_string().into());
                }
            }
        }
        Ok(rows)
    }

    fn compute_related_key(&self) -> String {
        format!(
            "{:x}-{:x}-{:?}-{}-{}",
            self.anchor.map_or(0, |id| id.0),
            self.related_before.as_ref().map_or(0, |cursor| cursor.id.0),
            self.related_sort,
            u8::from(self.related_ascending),
            u8::from(self.relationship == Relationship::Thread),
        )
    }

    fn is_related_date_ascending(&self) -> bool {
        self.related_sort == SortField::Date && self.related_ascending
    }

    fn refresh_related_source(&mut self, related: Option<&moonmail_core::RelatedPage>) {
        // Keep the previous correspondence visible while the next anchor's
        // background query is still in flight so the pane transitions directly
        // old -> new instead of flashing empty/"Loading…".
        if self.anchor.is_some() && related.is_none() {
            return;
        }
        let key = self.compute_related_key();
        let loaded = related.is_some();
        if !self.related_dirty
            && self.related_slot_key == key
            && self.related_slot_loaded == loaded
            && self.related_slot_checked_version == self.checked_version
        {
            return;
        }
        let date_ascending = self.is_related_date_ascending();
        let checked = &self.checked;
        let related_focus = self.related_focus;
        let to_row = |summary: &moonmail_core::MailSummary| {
            crate::list_source::MailListRow::Message(crate::list_source::MailMessageRow {
                id: summary.id.0,
                sender: summary.sender.clone().into(),
                subject: summary.subject.clone().into(),
                recipients: summary.recipients.clone().into(),
                date: summary.date,
                unread: summary.unread,
                starred: summary.starred,
                attachments: summary.attachments,
                checked: related_focus && checked.contains(&summary.id),
                thread_count: summary.thread_count,
                depth: 0,
                group: summary.id.0,
                branch: false,
                expanded: false,
                spamsieve_score: None,
            })
        };
        let rows = if let Some(page) = related {
            let mut out = Vec::with_capacity(page.rows.len() + 1);
            if date_ascending {
                out.extend(page.rows.iter().map(to_row));
                out.push(to_row(&page.anchor));
            } else {
                out.push(to_row(&page.anchor));
                out.extend(page.rows.iter().map(to_row));
            }
            out
        } else {
            Vec::new()
        };
        self.related_version = self.related_version.wrapping_add(1);
        self.related_source = Arc::new(crate::list_source::MailListSource::new(
            rows,
            self.related_version,
        ));
        self.related_slot_key = key;
        self.related_slot_loaded = loaded;
        self.related_slot_checked_version = self.checked_version;
        self.related_dirty = false;
    }

    pub(super) fn push_sync_slice(&self) {
        if let Some(slice) = &self.sync_slice {
            slice.update(crate::sync_slice::SyncStatusSnapshot {
                status: self.status.clone(),
                syncing: self.workers.running(),
                sync_active: self.workers.active(),
                sync_schedule: self.workers.label(),
                account_sync_status: self.workers.details(),
                busy: self.job.is_some(),
            });
        }
    }
    fn archive(&self) -> Result<&Archive> {
        self.archive.as_ref().context("Archive is starting")
    }

    /// Return the fully loaded detail for the currently selected message.
    ///
    /// When `ReaderWorker` is active, `self.selected` initially holds a
    /// lightweight placeholder (`blob.is_empty()`) so clicks never block on
    /// blob/MIME/HTML work. Body-dependent actions (Reply, Forward, Raw/HTML
    /// source, Zoom) call this helper so they always receive the real message
    /// text, HTML, and blob instead of an empty placeholder.
    pub(super) fn loaded_selected(&self) -> Result<MailDetail> {
        let detail = self.selected.as_ref().context("Select a message")?;
        if !detail.blob.is_empty() {
            return Ok(detail.clone());
        }
        Ok(self.archive()?.detail(detail.summary.id)?)
    }

    /// Ensure `self.archive`'s connection-local `temp.search_matches` table is
    /// populated for the active search/saved-search predicate.
    ///
    /// Interactive search pages run off-thread on `moonmail-search-reader`, but
    /// secondary navigation queries (`previous_page`, `seek_message`, expanded
    /// thread pages, and saved-search `partition_page`) read from `self.archive`
    /// and call this helper on demand.
    pub(super) fn ensure_prepared_search(&mut self) -> Result<()> {
        if !self.query.search_matches || self.search.trim().is_empty() {
            return Ok(());
        }
        let key = (self.search.clone(), self.saved_predicate.clone());
        if self.prepared_search.as_ref() == Some(&key) {
            return Ok(());
        }
        let predicate = match &self.saved_predicate {
            Some(predicate) => predicate.clone(),
            None => moonmail_search::parse_query(&self.search)?,
        };
        self.archive
            .as_mut()
            .context("Archive is starting")?
            .prepare_predicate_with_session(
                self.index.as_ref().context("Index is starting")?,
                self.session_search.lock().index.as_ref(),
                &predicate,
            )?;
        self.prepared_search = Some(key);
        Ok(())
    }

    pub(super) fn writer_handle(&self) -> Result<ArchiveWriterHandle> {
        self.writer_handle
            .clone()
            .context("Archive writer is starting")
    }

    /// Execute an interactive user mutation on the strict high-priority lane
    /// of the single in-process `ArchiveWriter` thread.
    ///
    /// Advances `outside.version` when no concurrent writer committed alongside
    /// us so `outside_changes()` does not mistake our own commit for an outside
    /// client edit.
    pub(super) fn write_high<T, F>(&mut self, label: &'static str, op: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Archive) -> moonmail_store::Result<T> + Send + 'static,
    {
        let handle = self.writer_handle()?;
        let before_gen = handle.generation();
        let before_dv = self
            .archive
            .as_ref()
            .and_then(|archive| archive.data_version().ok());
        let result = handle.write_high_labeled(label, op)?;
        if !matches!(
            label,
            "record_attachments"
                | "cache_reply_headers"
                | "save_draft"
                | "discard_draft"
                | "save_draft_attachments"
                | "save_identity"
                | "delete_identity"
                | "save_search"
                | "delete_search"
                | "set_search_partition"
                | "save_keyword_rule"
                | "delete_keyword_rule"
                | "folder_sync"
                | "set_mute_archives"
                | "expire_request"
                | "settle_request"
                | "deny_agent_request"
                | "settle_agent_send"
                | "settle_protected_send"
                | "save_unsubscribe_draft"
                | "reindex"
        ) {
            self.related_cache.invalidate();
            self.related_dirty = true;
        }
        let after_gen = handle.generation();
        if before_dv == Some(self.outside.version)
            && after_gen == before_gen + 1
            && let Some(after_dv) = self
                .archive
                .as_ref()
                .and_then(|archive| archive.data_version().ok())
        {
            self.outside.version = after_dv;
        }
        Ok(result)
    }

    #[cfg(test)]
    pub(super) fn attach_test_archive(&mut self, archive: Archive) -> Result<()> {
        let writer = ArchiveWriter::from_archive(archive)?;
        self.writer_handle = Some(writer.handle());
        self.writer = Some(writer);
        self.archive = Some(Archive::open_read_only_searchable(&self.root)?);
        Ok(())
    }

    fn refresh(&mut self) -> Result<()> {
        if self.refresh_page()? {
            return Ok(());
        }
        self.count_scope()
    }

    /// Refresh the current list page. Returns `true` when an async search or
    /// saved-search change already scheduled `count_scope()`.
    fn refresh_page(&mut self) -> Result<bool> {
        if let Some(id) = self.active_saved_search {
            let resolved = match self.archive()?.resolve_search(id) {
                Ok(resolved) => Some(resolved),
                Err(moonmail_store::Error::NotFound) => {
                    self.active_saved_search = None;
                    self.saved_predicate = None;
                    self.partition_selection = None;
                    self.partition_panel = false;
                    self.search.clear();
                    self.query.search_matches = false;
                    self.prepared_search = None;
                    None
                },
                Err(error) => return Err(error.into()),
            };
            if let Some((saved, mut predicate)) = resolved {
                let field = self.archive()?.search_partition(id)?;
                let partition = self
                    .partition_selection
                    .clone()
                    .filter(|(selected, _)| field == Some(*selected));
                if let Some((field, value)) = &partition {
                    predicate =
                        moonmail_core::MailPredicate::All(vec![predicate, field.predicate(value)]);
                }
                if self.saved_predicate.as_ref() != Some(&predicate) || self.search != saved.source
                {
                    let panel = self.partition_panel;
                    let result = self.set_search(saved.source, Some(predicate), false);
                    self.active_saved_search = Some(id);
                    self.partition_selection = partition;
                    self.partition_panel = panel;
                    return result.map(|()| true);
                }
            }
        }
        if self.search.trim().is_empty() {
            self.query.search_matches = false;
            if let Some(worker) = &self.background {
                self.search_generation = self.search_generation.wrapping_add(1);
                worker.cancel_search(self.search_generation);
            }
        } else {
            let predicate = match &self.saved_predicate {
                Some(predicate) => predicate.clone(),
                None => moonmail_search::parse_query(&self.search)?,
            };
            self.query.search_matches = true;
            let key = (self.search.clone(), self.saved_predicate.clone());
            if self.background.is_some() && self.prepared_search.as_ref() != Some(&key) {
                self.dispatch_async_search(predicate, false)?;
                return Ok(true);
            }
            if let Some(worker) = &self.background {
                self.search_generation = self.search_generation.wrapping_add(1);
                worker.cancel_search(self.search_generation);
            }
            self.ensure_prepared_search()?;
        }
        let start = std::time::Instant::now();
        self.page_generation = self.page_generation.wrapping_add(1);
        self.page = fetch_page(self.archive()?, &self.query, self.page_size)?;
        crate::perf::reader("refresh.page", start);
        if self.query.search_matches && self.background.is_some() {
            let scope = self.archive()?.count(&self.query, mailboxes::COUNT_CAP)?;
            self.apply_search_scope(self.search_generation, scope);
        }
        self.mark_list_dirty();
        self.expanded
            .retain(|id, _| self.page.rows.iter().any(|row| row.id == *id));
        self.request_related();
        Ok(false)
    }

    /// Re-reads the main list after a write from elsewhere (sync, Maildir,
    /// msgvault, List-Id backfill). The page is read on `moonmail-pages` and
    /// applied when it arrives, so the UI thread never scans the folder.
    /// Searches keep their prepared per-connection matches and refresh inline.
    /// Returns whether the page was queued, so publishing can wait for it.
    fn refresh_in_background(&mut self) -> Result<bool> {
        let searching = !self.search.trim().is_empty() || self.active_saved_search.is_some();
        if searching || self.background.is_none() {
            return self.refresh().map(|()| false);
        }
        self.page_generation = self.page_generation.wrapping_add(1);
        let sent = self.background.as_ref().is_some_and(|worker| {
            worker.page(self.page_generation, self.query.clone(), self.page_size)
        });
        if !sent {
            tracing::warn!("page worker stopped; refreshing inline");
            self.background = None;
            return self.refresh().map(|()| false);
        }
        self.request_related();
        self.count_scope()?;
        Ok(true)
    }

    pub(super) fn dispatch_async_search(
        &mut self,
        predicate: moonmail_core::MailPredicate,
        retarget_reader: bool,
    ) -> Result<()> {
        if !self.expanded.is_empty() || self.partition_panel {
            self.ensure_prepared_search()?;
        }
        if let Some(worker) = &self.background {
            self.search_generation = self.search_generation.wrapping_add(1);
            let request = background::SearchRequest {
                generation: self.search_generation,
                predicate,
                query: self.query.clone(),
                limit: self.page_size,
                retarget_reader,
            };
            if worker.search(request) {
                self.request_related();
                return self.count_scope();
            }
            tracing::warn!("search reader stopped; searching inline");
            self.background = None;
        }
        self.refresh()
    }

    /// Start background query, interactive search reader, message reader,
    /// smart-count, backfill, and FTS5 indexing threads.
    /// On failure, affected work falls back inline.
    pub(super) fn start_background(&mut self) {
        let Some(writer) = self.writer_handle.clone() else {
            tracing::warn!("archive writer unavailable; background workers not started");
            return;
        };
        match crate::search_worker::SearchIndexer::start(self.root.clone(), writer.clone()) {
            Ok(indexer) => {
                // Switch provider:mail's own search.sqlite3 handle to strictly read-only
                // so `SearchIndexer` owns the single RW connection to search.sqlite3.
                self.index = None;
                match SqliteIndex::open_read_only(self.root.join("search.sqlite3")) {
                    Ok(ro) => self.index = Some(ro),
                    Err(error) => {
                        tracing::warn!(%error, "could not reopen search.sqlite3 read-only");
                    },
                }
                self.search_indexer = Some(indexer);
            },
            Err(error) => {
                tracing::warn!(%error, "search indexer did not start; indexing inline");
            },
        }
        match background::Worker::start(self.root.clone(), writer, self.session_search.clone()) {
            Ok(worker) => self.background = Some(worker),
            Err(error) => tracing::warn!(%error, "query worker did not start; querying inline"),
        }
        match crate::reader_worker::ReaderWorker::start(self.root.clone()) {
            Ok(worker) => self.reader_worker = Some(worker),
            Err(error) => tracing::warn!(%error, "reader worker did not start; loading inline"),
        }
    }

    /// Wake background index/smart-count/backfill workers after archive mutations.
    pub(super) fn wake_background_workers(&self) {
        if let Some(indexer) = &self.search_indexer {
            indexer.wake();
        }
        if let Some(worker) = &self.background {
            worker.wake_smart_counts();
            worker.wake_backfill();
        }
    }

    /// Poll finished batches from the dedicated `SearchIndexer` thread.
    /// Only triggers a list refresh when an active search or saved search is open.
    fn poll_search_indexer(&mut self) -> bool {
        let Some(indexer) = &self.search_indexer else {
            return false;
        };
        let events: Vec<_> = indexer.events.try_iter().collect();
        let mut refresh_active_search = false;
        let mut indexed = false;
        for event in events {
            match event {
                crate::search_worker::IndexerEvent::Indexed => {
                    indexed = true;
                    self.prepared_search = None;
                    if !self.search.trim().is_empty() || self.active_saved_search.is_some() {
                        refresh_active_search = true;
                    }
                },
                crate::search_worker::IndexerEvent::Error(error) => {
                    self.error = error;
                    refresh_active_search = true;
                },
            }
        }
        if indexed && let Some(worker) = &self.background {
            worker.wake_smart_counts();
        }
        refresh_active_search
    }

    /// Apply finished background queries. Returns whether the view changed;
    /// the caller republishes without refreshing, which would ask again.
    fn poll_background(&mut self) -> Result<bool> {
        let Some(worker) = &self.background else {
            return Ok(false);
        };
        let replies: Vec<_> = worker.replies.try_iter().collect();
        let mut changed = false;
        for reply in replies {
            match reply {
                background::Reply::Counts {
                    generation,
                    scope,
                    result,
                } => {
                    changed |= self.apply_counts(generation, scope, result);
                },
                background::Reply::Related { generation, result } => {
                    changed |= self.apply_related(generation, result);
                },
                background::Reply::Search {
                    generation,
                    retarget_reader,
                    result,
                } => {
                    if generation != self.search_generation {
                        continue;
                    }
                    match result {
                        Ok((page, scope)) => {
                            self.page_generation = self.page_generation.wrapping_add(1);
                            self.page = page;
                            self.mark_list_dirty();
                            self.scroll_to_edge();
                            self.apply_search_scope(generation, scope);
                            self.expanded
                                .retain(|id, _| self.page.rows.iter().any(|row| row.id == *id));
                            if !self.expanded.is_empty() || self.partition_panel {
                                self.ensure_prepared_search()?;
                            }
                            if retarget_reader {
                                self.retarget_reader();
                            }
                            changed = true;
                        },
                        Err(error) => {
                            self.error = error;
                            changed = true;
                        },
                    }
                },
                background::Reply::Page { generation, result } => {
                    if generation != self.page_generation {
                        continue;
                    }
                    match result {
                        Ok(page) => {
                            self.page = page;
                            self.mark_list_dirty();
                            self.expanded
                                .retain(|id, _| self.page.rows.iter().any(|row| row.id == *id));
                        },
                        Err(error) => self.error = error,
                    }
                    changed = true;
                },
                background::Reply::Folders { generation, result } => {
                    changed |= self.apply_folders(generation, result);
                },
                background::Reply::SmartCounts(counts) => {
                    changed |= self.apply_smart_counts(counts);
                },
                background::Reply::ListsBackfilled => changed |= self.lists_backfilled()?,
            }
        }
        Ok(changed)
    }

    /// Apply finished async message loads from `moonmail-reader`. Drops stale
    /// replies superseded by a newer click.
    pub(super) fn poll_reader(&mut self) -> Result<bool> {
        let Some(worker) = &self.reader_worker else {
            return Ok(false);
        };
        let replies: Vec<_> = worker.replies.try_iter().collect();
        let mut changed = false;
        for reply in replies {
            if reply.generation != self.reader_generation {
                continue;
            }
            changed = true;
            self.reader_pending_gen = None;
            match reply.result {
                Ok(mut loaded) => {
                    let id = loaded.detail.summary.id;
                    // Refresh live summary before applying so a flag/unread
                    // mutation made while ReaderWorker was decoding is never
                    // overwritten by the earlier snapshot.
                    let Some(fresh_summary) = self.archive()?.live_summary(id)? else {
                        self.clear_reader();
                        continue;
                    };
                    loaded.detail.summary = fresh_summary;
                    let switching = self
                        .loaded_selected
                        .as_ref()
                        .is_none_or(|current| current.summary.id != id);
                    if switching {
                        self.image_state.reset();
                        if !self.reader_view_dirty {
                            self.reset_reader_view();
                        }
                    }
                    // Clear any previous notice before applying inspection so any
                    // attachment, header, or embedded-image warning is preserved.
                    self.view.set_notice("");
                    self.apply_inspection(id, loaded.inspection);
                    // Re-read summary if `apply_inspection` recorded a legacy attachment flag.
                    if let Some(fresh_summary) = self.archive()?.live_summary(id)? {
                        loaded.detail.summary = fresh_summary;
                    }
                    if self.security.view(&loaded.detail).is_none() {
                        self.security.reset();
                    }
                    if self.reader_view_dirty || self.security.view(&loaded.detail).is_some() {
                        self.prepare_reader(&loaded.detail)?;
                    } else {
                        match loaded.document {
                            crate::reader_worker::PreparedDocument::Native(pages) => {
                                self.documents.replace(pages);
                                self.plain_url.clear();
                                self.html_url.clear();
                            },
                            crate::reader_worker::PreparedDocument::Webkit {
                                plain_url,
                                html_url,
                            } => {
                                self.plain_url = plain_url;
                                self.html_url = html_url;
                                self.documents.replace(Default::default());
                            },
                        }
                        self.reader_revision = loaded.revision;
                    }
                    self.reader_view_dirty = false;
                    let security = match loaded.original {
                        Some(raw) => self.start_security_with(&loaded.detail, false, raw),
                        None => self.start_security(&loaded.detail, false),
                    };
                    if let Err(error) = security {
                        tracing::warn!(error = %error, "security check did not start");
                    }
                    self.loaded_selected = Some(loaded.detail.clone());
                    self.selected = Some(loaded.detail);
                    self.reader_links = loaded.links;
                    self.auto_load_images();
                    self.reader_images.clear();
                },
                Err(error) => {
                    self.view.set_notice("");
                    self.error = error;
                },
            }
        }
        Ok(changed)
    }

    fn index_pending(&mut self) -> Result<bool> {
        let (Some(archive), Some(index), Some(writer)) =
            (&self.archive, &mut self.index, &self.writer_handle)
        else {
            return Ok(false);
        };
        // A failed journal acknowledgment can still follow a successful index
        // commit, so discard the cached match set on errors as well.
        let result = crate::local::index_batch_with_writer(&self.root, archive, writer, index);
        if !matches!(result, Ok(false)) {
            self.prepared_search = None;
        }
        result
    }

    fn select(&mut self, id: MessageId, anchor: bool) -> Result<()> {
        let mut laps = crate::perf::Laps::new("select").detail(format!("message {}", id.0));
        let result = self.select_inner(id, anchor, &mut laps);
        laps.lap("refresh");
        result
    }

    fn select_inner(
        &mut self,
        id: MessageId,
        anchor: bool,
        laps: &mut crate::perf::Laps,
    ) -> Result<()> {
        let mut was_unread = false;
        let mut recount = false;
        if self.preferences.mark_read
            && self.archive()?.has_unread(id)?
            && !self.archive()?.has_pending_move(id)?
            && let Some(change) =
                self.write_high("select_mark_read", move |archive| archive.mark_opened(id))?
        {
            was_unread = true;
            recount = !self.counted_read(id, &change);
            self.flush_messages(&[id])?;
        }
        laps.lap("mark read");
        if self.reader_worker.is_some() {
            let mut summary = self
                .page
                .rows
                .iter()
                .find(|row| row.id == id)
                .cloned()
                .or_else(|| {
                    self.archive
                        .as_ref()
                        .and_then(|a| a.live_summary(id).ok())
                        .flatten()
                })
                .context("Message not found")?;
            if self.preferences.mark_read {
                summary.unread = false;
            }
            if self
                .selected
                .as_ref()
                .is_none_or(|current| current.summary.id != id)
            {
                self.attachments.clear();
                self.attachment_message = None;
            }
            self.selected = Some(MailDetail {
                summary,
                text: String::new(),
                html: None,
                blob: String::new(),
                rfc_message_id: None,
                header_date: None,
                received_at: None,
            });
            self.reader_generation = self.reader_generation.wrapping_add(1);
            self.reader_pending_gen = Some(self.reader_generation);
            self.reader_view_dirty = false;
            let revision = self.reader_revision.wrapping_add(1);
            let request = crate::reader_worker::ReaderRequest {
                generation: self.reader_generation,
                id,
                renderer: self.preferences.reader_renderer,
                font: self.reader_font(),
                reader_dir: self.reader_dir.as_ref().map(|dir| dir.path().to_owned()),
                revision,
                search_terms: self.search_terms(),
            };
            let dispatched = self
                .reader_worker
                .as_ref()
                .is_some_and(|worker| worker.request(request));
            if dispatched {
                laps.lap("dispatch reader");
                if anchor {
                    if self.anchor != Some(id) {
                        self.related_before = None;
                    }
                    self.anchor = Some(id);
                }
                let unread_list = self.query.unread_only || self.query.filter == ViewFilter::Unread;
                if was_unread && self.query.search_matches {
                    let predicate = match &self.saved_predicate {
                        Some(predicate) => predicate.clone(),
                        None => moonmail_search::parse_query(&self.search)?,
                    };
                    return self.dispatch_async_search(predicate, false);
                }
                if was_unread && (unread_list || self.query.threaded) {
                    let counted = self.refresh_page()?;
                    if recount && !counted {
                        self.count_scope()?;
                    }
                    return Ok(());
                }
                if was_unread {
                    if let Some(row) = self.page.rows.iter_mut().find(|row| row.id == id) {
                        row.unread = false;
                        self.mark_list_dirty();
                    }
                    self.request_related();
                    if recount {
                        self.count_scope()?;
                    }
                    return Ok(());
                }
                self.request_related();
                return Ok(());
            }
            tracing::warn!("reader worker stopped; loading inline");
            self.reader_worker = None;
        }
        let detail = self.archive()?.detail(id)?;
        laps.lap("detail");
        let shown = self.security.view(&detail);
        let effective = shown.as_ref().unwrap_or(&detail);
        let links = crate::reader_resources::links(&effective.text, effective.html.as_deref())?;
        if self
            .selected
            .as_ref()
            .is_none_or(|current| current.summary.id != id)
        {
            self.image_state.reset();
            self.reset_reader_view();
        }
        laps.lap("links");
        let raw = self.read_original(&detail);
        laps.lap("read original");
        let original = raw.as_ref().ok().cloned();
        self.inspect_message(&detail, raw);
        laps.lap("inspect");
        if self.security.view(&detail).is_none() {
            self.security.reset();
        }
        self.prepare_reader(&detail)?;
        laps.lap("prepare reader");
        let security = match original {
            Some(raw) => self.start_security_with(&detail, false, raw),
            None => self.start_security(&detail, false),
        };
        if let Err(error) = security {
            tracing::warn!(error = %error, "security check did not start");
        }
        laps.lap("security");
        self.loaded_selected = Some(detail.clone());
        self.selected = Some(detail);
        self.reader_pending_gen = None;
        self.reader_links = links;
        self.auto_load_images();
        self.reader_images.clear();
        if anchor {
            if self.anchor != Some(id) {
                self.related_before = None;
            }
            self.anchor = Some(id);
        }
        if was_unread && self.query.search_matches && self.background.is_some() {
            let predicate = match &self.saved_predicate {
                Some(predicate) => predicate.clone(),
                None => moonmail_search::parse_query(&self.search)?,
            };
            return self.dispatch_async_search(predicate, false);
        }
        let counted = self.refresh_page()?;
        if recount && !counted {
            self.count_scope()?;
        }
        Ok(())
    }

    fn clear_reader(&mut self) {
        self.reader_generation = self.reader_generation.wrapping_add(1);
        self.reader_pending_gen = None;
        self.reader_view_dirty = false;
        if let Some(worker) = &self.reader_worker {
            worker.cancel(self.reader_generation);
        }
        self.selected = None;
        self.loaded_selected = None;
        self.image_state.reset();
        self.reset_reader_view();
        self.attachments.clear();
        self.attachment_message = None;
        self.reader_links = Default::default();
        self.reader_images.clear();
        self.security.reset();
        self.documents.replace(Default::default());
        self.html_url.clear();
        self.plain_url.clear();
    }

    #[cfg(any(test, feature = "capture"))]
    fn snapshot(&self) -> Result<serde_json::Value> {
        self.snapshot_with_related(self.related_page()?, true)
    }

    fn snapshot_with_related(
        &self,
        related: Option<moonmail_core::RelatedPage>,
        include_rows: bool,
    ) -> Result<serde_json::Value> {
        let mut laps = crate::perf::Laps::new("snapshot");
        let archive = self.archive()?;
        let outbox = archive.outbox_view(self.outbox_before, 50, self.outbox_show_history)?;
        laps.lap("outbox");
        let mailboxes = self.sidebar_mailboxes()?;
        laps.lap("mailboxes");
        let list_key = self.compute_list_key();
        let rows = if include_rows {
            self.listing()?
        } else {
            Vec::new()
        };
        let cached_related_len = moonframe::ListSource::len(self.related_source.as_ref());
        let keeping_previous_related =
            !include_rows && related.is_none() && self.anchor.is_some() && cached_related_len > 0;
        let related_count = related.as_ref().map_or(
            if keeping_previous_related {
                cached_related_len
            } else {
                0
            },
            |page| page.rows.len() + 1,
        );
        let related_loading =
            related.is_none() && self.anchor.is_some() && !keeping_previous_related;
        let related_more = related.as_ref().is_some_and(|page| page.next.is_some());
        let related_payload = if include_rows { related } else { None };
        let reader_detail = self.loaded_selected.as_ref().or(self.selected.as_ref());
        let (more, previous) = if self.is_date_ascending() {
            (self.query.before.is_some(), self.page.next.is_some())
        } else {
            (self.page.next.is_some(), self.query.before.is_some())
        };
        let mut snapshot = json!({
            "rows":rows,"more":more,"previous":previous,"mailboxes":mailboxes,
            "folder_tree":crate::navigation::folders(&mailboxes),
            "sort":self.query.sort,"ascending":self.query.ascending,"threaded":self.query.threaded,
            "page_count":self.page.rows.len(),
            "checked_count":self.checked.len(),
            "move_operations":archive.move_operations()?,
            "unresolved_operations":archive.unresolved_move_count()? + archive.unresolved_folder_count()? + archive.unresolved_keyword_count()? + archive.unresolved_remote_count()?,
            "selected_moving":self.selected.as_ref().map(|detail|archive.has_pending_move(detail.summary.id)).transpose()?.unwrap_or(false),
            "list_key":list_key,"anchor":self.anchor,
            "selected":self.selected.as_ref().map(|detail| {
                let effective = self.security.view(detail);
                let has_html = effective.as_ref().unwrap_or(detail).html.is_some();
                json!({"summary":detail.summary,"html":has_html})
            }),"related":related_payload,
            "mailbox":self.query.mailbox,"search":self.search,"draft":self.draft,"outbox":outbox.rows,
            "drafts":archive.drafts(self.draft_before.as_ref(),50)?,"draft_count":archive.draft_count()?,
            "attachments":self.attachments,"attachment_message":self.attachment_message,
            "filter":match self.query.filter {ViewFilter::All=>"all",ViewFilter::Unread=>"unread",ViewFilter::Starred=>"starred"},
            "account":Account::load(&self.root)?.map(|account|account.email),"demo":self.demo,
            "busy":self.job.is_some(),"status":self.status,"error":self.error,"html_url":self.html_url,"plain_url":self.plain_url,
            "root":self.root.display().to_string(),
            "font_config":self.font_config.display().to_string(),
            "preferences":self.preferences,
            "font_families":self.font_families,"font_preview_url":self.font_preview_url,
            "discovery":self.discovery,"discovering":self.discovery_job.is_some(),"discovery_error":self.discovery_error,
        });
        if !self.calendar_slot.has_provider() {
            self.calendar_slot.with(|cal| {
                snapshot["calendar"] = json!(cal.view);
                snapshot["calendar_writing"] = json!(cal.remote.writing());
                snapshot["calendar_sync_status"] = json!(cal.remote.status(cal.view.as_ref()));
            });
        }
        laps.lap("core");
        snapshot["reader_selected"] = json!(reader_detail.map(|detail| {
            let effective = self.security.view(detail);
            let has_html = effective.as_ref().unwrap_or(detail).html.is_some();
            let summary = match &self.selected {
                Some(live) if live.summary.id == detail.summary.id => &live.summary,
                _ => &detail.summary,
            };
            json!({"summary": summary, "html": has_html})
        }));
        snapshot["action_scope"] = json!(self.action_scope());
        snapshot["related_focus"] = json!(self.related_focus);
        snapshot["recipient_suggestions"] = json!(self.suggestions);
        snapshot["unified_inbox"] = json!(self.query.unified_inbox);
        snapshot["google_oauth_packaged"] = json!(moonmail_network::has_packaged_google_client());
        snapshot["list_version"] = json!(self.list_version);
        snapshot["related_version"] = json!(self.related_version);
        snapshot["related_count"] = json!(related_count);
        snapshot["related_loading"] = json!(related_loading);
        snapshot["related_more"] = json!(related_more);
        snapshot["scroll_to_row"] = json!(self.scroll_to_row);
        snapshot["scroll_seq"] = json!(self.scroll_seq);
        snapshot["inbox_unread"] = json!(self.inbox_unread()?);
        snapshot["scrambled"] = json!(self.scrambled);
        snapshot["account"] = json!(self.query.account);
        snapshot["msgvault_accounts"] =
            json!(archive
            .msgvault_accounts()?
            .into_iter()
            .map(|account| json!({"account":account.account,"importing":account.backfill != 0}))
            .collect::<Vec<_>>());
        // What read-only accounts held back, newest first.
        snapshot["dry_runs"] = json!(archive.dry_runs(200)?);
        snapshot["read_only_build"] = json!(moonmail_network::READ_ONLY_BUILD);
        // Per read-only account: changes that allowing changes sends, and
        // Outbox messages that still wait for an explicit Send.
        let mut held_back = serde_json::Map::new();
        let mut held_messages = serde_json::Map::new();
        for account in Account::load_all(&self.root)? {
            if account.read_only {
                held_back.insert(
                    account.email.clone(),
                    json!(archive.held_back(&account.email)?),
                );
                held_messages.insert(
                    account.email.clone(),
                    json!(archive.held_messages(&account.email)?),
                );
            }
        }
        snapshot["held_back"] = json!(held_back);
        snapshot["held_messages"] = json!(held_messages);
        snapshot["outbox_reader"] = json!(self.outbox_reader);
        snapshot["outbox_previous"] = json!(!self.outbox_history.is_empty());
        snapshot["outbox_show_history"] = json!(self.outbox_show_history);
        let now = chrono::Local::now().fixed_offset();
        if let Some(related_val) = snapshot["related"].as_object_mut() {
            if let Some(anchor) = related_val.get_mut("anchor")
                && let Some(ts) = anchor["date"].as_i64()
                && let Some(fmt) = crate::date_format::format_local(ts, now)
            {
                anchor["date_fmt"] = json!(fmt);
            }
            if let Some(rows) = related_val
                .get_mut("rows")
                .and_then(serde_json::Value::as_array_mut)
            {
                for row in rows {
                    if let Some(ts) = row["date"].as_i64()
                        && let Some(fmt) = crate::date_format::format_local(ts, now)
                    {
                        row["date_fmt"] = json!(fmt);
                    }
                }
            }
        }
        if let Some(rows) = snapshot["outbox"].as_array_mut() {
            let accounts = Account::load_all(&self.root)?;
            for row in rows {
                row["can_verify"] = json!(
                    row["state"] == "sent"
                        && row["rfc_id"].is_string()
                        && accounts.iter().any(|a| row["account"] == a.email
                            && a.transport == moonmail_network::Transport::Imap)
                );
                row["date_label"] = json!(reader::date_label(row["created"].as_i64()));
                if let Some(ts) = row["created"].as_i64()
                    && let Some(fmt) = crate::date_format::format_local(ts, now)
                {
                    row["date_fmt"] = json!(fmt);
                }
            }
        }
        snapshot["outbox_more"] = json!(outbox.next.is_some());
        laps.lap("inbox+outbox rows");
        self.outside_snapshot(&mut snapshot)?;
        self.sender_snapshot(&mut snapshot)?;
        self.certificates.snapshot(&mut snapshot);
        laps.lap("outside+sender");
        if let Some(rows) = snapshot["drafts"]["rows"].as_array_mut() {
            for row in rows {
                row["updated_label"] = json!(reader::date_label(
                    row["updated"]
                        .as_i64()
                        .map(|milliseconds| milliseconds / 1000)
                ));
            }
        }
        snapshot["remote_operations"] = json!(archive.remote_operations(None)?);
        let mut deletion_folders = Vec::new();
        for folder in &mailboxes {
            if !self.demo
                && folder.account != "local"
                && let Some(role @ (MailboxRole::Trash | MailboxRole::Junk)) = folder.role
                && archive.role_mailbox(&folder.account, role).ok() == Some(folder.id)
                && (folder.epoch > 0
                    || Account::load_for(&self.root, &folder.account)?
                        .is_some_and(|a| a.transport == moonmail_network::Transport::Jmap)
                        && archive.is_jmap_folder(folder.id)?)
            {
                let (upper, selected_uid) = archive.deletion_bounds(
                    folder.id,
                    folder.epoch,
                    self.selected.as_ref().map(|s| s.summary.id),
                )?;
                deletion_folders.push(json!({"id":folder.id,"name":folder.name,"epoch":folder.epoch,"role":role,"account":folder.account,"upper":upper,"selected_uid":selected_uid}));
            }
        }
        snapshot["deletion_folders"] = json!(deletion_folders);
        snapshot["folder_operations"] = json!(archive.folder_operations()?);
        snapshot["all_keyword_operations"] = json!(archive.all_keyword_operations()?);
        laps.lap("operations");
        let saved_searches = archive.saved_searches()?;
        self.keyword_snapshot(&mut snapshot)?;
        laps.lap("keywords");
        self.mailbox_snapshot(&mut snapshot, &mailboxes, &saved_searches)?;
        laps.lap("mailbox views");
        self.junk_snapshot(&mut snapshot)?;
        self.toolbar_snapshot(&mut snapshot)?;
        self.history_snapshot(&mut snapshot);
        laps.lap("junk+toolbar+history");
        self.rule_snapshot(&mut snapshot)?;
        laps.lap("rules");
        self.partition_snapshot(&mut snapshot)?;
        laps.lap("partitions");
        snapshot["columns_key"] = json!(serde_json::to_string(&self.preferences.columns)?);
        snapshot["outbox_pending_count"] = json!(archive.outbox_pending_count()?);
        snapshot["outbox_count"] = json!(archive.outbox_count()?);
        snapshot["syncing"] = json!(self.workers.running());
        snapshot["sync_active"] = json!(self.workers.active());
        snapshot["account_sync_status"] = json!(self.workers.details());
        snapshot["sync_schedule"] = json!(self.workers.label());
        snapshot["write_generation"] = json!(
            self.writer_handle
                .as_ref()
                .map_or(0, ArchiveWriterHandle::generation)
        );
        snapshot["snapshot_seq"] = json!(self.snapshot_seq);
        snapshot["saved_searches"] = json!(saved_searches);
        snapshot["people"] = json!(self.people);
        snapshot["active_saved_search"] = json!(self.active_saved_search);
        laps.lap("counts+searches");
        let move_selection = self.move_selection();
        snapshot["move_account"] = json!(self.move_account(&move_selection)?);
        snapshot["move_selection"] = json!(move_selection);
        laps.lap("move selection");
        snapshot["reader_revision"] = json!(self.reader_revision);
        snapshot["reader_links"] = json!(self.reader_links);
        snapshot["remote_images"] = self
            .image_state
            .notice(&self.reader_links.image_urls, self.demo);
        if !self.reader_links.image_urls.is_empty()
            && self.selected.is_some()
            && self.selected_image_policy()?.0
        {
            snapshot["remote_images"]["can_load"] = json!(false);
            snapshot["remote_images"]["status"] =
                json!("Remote images blocked for junk and deleted mail");
        }
        snapshot["reader_images"] = json!(self.reader_images);
        self.reader_view_snapshot(&mut snapshot);
        laps.lap("reader view");
        snapshot["security"] = self.security.snapshot();
        snapshot["safety"] = self.safety_snapshot();
        snapshot["draft_protection"] = self
            .security
            .draft_snapshot(self.draft.as_ref(), &self.preferences.security);
        snapshot["draft_quote"] = json!(
            self.draft
                .as_ref()
                .filter(|draft| draft.quote_blob.is_some())
                .and_then(|draft| self.security.quote(&draft.id))
        );
        snapshot["thread_warnings"] = json!(
            self.selected
                .as_ref()
                .map(|selected| archive.thread_warnings(selected.summary.id))
                .transpose()?
                .unwrap_or_default()
        );
        laps.lap("security+thread warnings");
        snapshot["received_date"] = json!(reader::date_label(
            reader_detail.and_then(|detail| detail.received_at)
        ));
        snapshot["date_header"] =
            json!(reader_detail.is_some_and(|detail| detail.header_date.is_some()));
        let account = self.identity_settings_account()?;
        snapshot["identities"] = json!(archive.identities(&account)?);
        snapshot["draft_identities"] = json!(
            self.draft
                .as_ref()
                .map(|draft| archive.identities(&draft.account))
                .transpose()?
                .unwrap_or_default()
        );
        snapshot["identity_account"] = json!(account);
        snapshot["identity_new_id"] = json!(self.identity_new_id);
        snapshot["related_sort"] = json!(self.related_sort);
        snapshot["related_ascending"] = json!(self.related_ascending);
        snapshot["related_previous"] = json!(self.related_before.is_some());
        snapshot["related_thread"] = json!(self.relationship == Relationship::Thread);
        snapshot["related_key"] = json!(format!(
            "{:x}-{:x}-{:?}-{}",
            self.anchor.map_or(0, |id| id.0),
            self.related_before.as_ref().map_or(0, |cursor| cursor.id.0),
            self.related_sort,
            u8::from(self.related_ascending)
        ));
        laps.lap("identities");
        Ok(snapshot)
    }

    fn listing(&self) -> Result<Vec<serde_json::Value>> {
        let mut rows = Vec::new();
        for summary in &self.page.rows {
            let expanded = self.query.threaded && self.expanded.contains_key(&summary.id);
            let mut row = serde_json::to_value(summary)?;
            row["expanded"] = json!(expanded);
            row["depth"] = json!(0);
            rows.push(row);
            if expanded {
                let query = self.expanded_query(summary.id);
                let children = self.archive()?.page(&query, 100)?;
                if children.next.is_some() || query.before.is_some() {
                    rows.push(json!({"id":summary.id,"thread_pager":true,"thread_more":children.next.is_some(),"thread_cursor":query.before.as_ref().map_or(0, |cursor|cursor.id.0),"depth":1}));
                }
                self.outline_rows(summary.id, &children.rows, &mut rows)?;
            }
        }
        if self
            .preferences
            .columns
            .0
            .iter()
            .any(|c| c.visible && c.field == crate::columns::Field::SpamsieveScore)
        {
            let ids = rows
                .iter()
                .filter_map(|r| r["id"].as_u64().map(MessageId))
                .collect::<Vec<_>>();
            let scores = self.archive()?.spamsieve_scores(&ids)?;
            for row in &mut rows {
                if let Some(score) = row["id"].as_u64().and_then(|id| scores.get(&MessageId(id))) {
                    row["spamsieve_score"] = json!(score.to_string());
                }
            }
        }
        let now = chrono::Local::now().fixed_offset();
        for row in &mut rows {
            row["checked"] = json!(
                !self.related_focus
                    && row["id"]
                        .as_u64()
                        .is_some_and(|id| self.checked.contains(&MessageId(id)))
            );
            if let Some(ts) = row["date"].as_i64()
                && let Some(fmt) = crate::date_format::format_local(ts, now)
            {
                row["date_fmt"] = json!(fmt);
            }
        }
        Ok(rows)
    }

    fn attach_virtual_lists(&self, snapshot: &serde_json::Value) -> Data {
        let mut data = crate::list_source::json_to_data(snapshot);
        if let Data::Map(map) = &mut data {
            map.insert(
                "rows".to_owned(),
                Data::VirtualList(self.list_source.shared()),
            );
            map.insert(
                "related_rows".to_owned(),
                Data::VirtualList(self.related_source.shared()),
            );
        }
        data
    }

    fn publish_data(&mut self) -> Result<Data> {
        let mut laps = crate::perf::Laps::new("publish");
        self.refresh_image_policy()?;
        self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
        self.push_sync_slice();
        self.refresh_list_source()?;
        let related = self.related_page()?;
        self.refresh_related_source(related.as_ref());
        let snapshot = self.snapshot_with_related(related, false)?;
        laps.lap("snapshot");
        let data = self.attach_virtual_lists(&snapshot);
        laps.lap("attach_virtual_lists");
        self.cached_snapshot = Some(snapshot);
        Ok(data)
    }

    fn publish(&mut self, host: &Handle) -> Result<()> {
        let data = self.publish_data()?;
        host.publish(data);
        Ok(())
    }

    fn publish_calendar(&mut self, host: &Handle) -> Result<()> {
        if let Some(snapshot) = &mut self.cached_snapshot {
            if !self.calendar_slot.has_provider() {
                self.calendar_slot.with(|cal| {
                    snapshot["calendar"] = json!(cal.view);
                    snapshot["calendar_writing"] = json!(cal.remote.writing());
                    snapshot["calendar_sync_status"] = json!(cal.remote.status(cal.view.as_ref()));
                });
            }
            snapshot["busy"] = json!(self.job.is_some());
            snapshot["status"] = json!(self.status);
            snapshot["error"] = json!(self.error);
            let snapshot = snapshot.clone();
            host.publish(self.attach_virtual_lists(&snapshot));
            return Ok(());
        }
        self.publish(host)
    }

    fn launch(
        &mut self,
        operation: impl FnOnce(PathBuf, mpsc::SyncSender<Event>) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        if self.demo {
            bail!("Demo mode is offline. Launch `just run` to connect an account.");
        }
        if self.job.is_some() {
            bail!("A network operation is already running");
        }
        if self.security.protecting() {
            bail!("Wait for the message being signed or encrypted to finish");
        }
        let (sender, receiver) = mpsc::sync_channel(32);
        let root = self.root.clone();
        std::thread::Builder::new()
            .name("moonmail-network".into())
            .spawn(move || {
                let result = operation(root, sender.clone());
                let _ = sender.send(Event::Done(result.map_err(|error| format!("{error:#}"))));
            })?;
        self.job = Some(receiver);
        self.status = "Working…".into();
        Ok(())
    }

    /// Freeze a draft into the outbox; `send` starts delivery at once.
    fn queue_draft(&mut self, draft: Draft, send: bool, source: QueueSource) -> Result<()> {
        if send && self.demo {
            bail!("Sending is disabled in the synthetic demo");
        }
        if send && (self.job.is_some() || self.security.protecting()) {
            bail!("Wait for the current network operation to finish");
        }
        let account = if self.demo && draft.account == "you@example.com" {
            Account::fastmail("you@example.com")?
        } else {
            Account::load_for(&self.root, &draft.account)?
                .context("Reconnect this draft's sending account or choose another From account")?
        };
        // A redirect resends the original unchanged, so it is never signed
        // or encrypted again.
        if draft.redirect.is_some() {
            let (raw, recipients) = self.prepare_redirect(&account, &draft)?;
            return self.finish_queue(draft, &account.email, &raw, &recipients, send, source);
        }
        self.protect_and_queue(draft, account, send, source)
    }

    /// Store the frozen bytes and queue them; `send` starts delivery at once.
    fn finish_queue(
        &mut self,
        draft: Draft,
        account: &str,
        raw: &[u8],
        recipients: &[String],
        send: bool,
        source: QueueSource,
    ) -> Result<()> {
        let blob = FileBlobs::new(&self.root).put(raw)?;
        // A redirect keeps the original's Message-ID, which already names a
        // message in the archive: its sent copy is not tracked by that ID.
        let message_id = if draft.redirect.is_some() {
            None
        } else {
            moonmail_core::MimeParser::parse(&moonmail_mime::StalwartParser::default(), raw)?
                .message_id
        };
        let draft_for_queue = draft.clone();
        let account_owned = account.to_owned();
        let recipients_owned = recipients.to_vec();
        let id = self.write_high("queue_outbox", move |archive| match source {
            QueueSource::SavedDraft { approval } => archive.queue_saved_draft(
                &draft_for_queue,
                &account_owned,
                &blob,
                &recipients_owned,
                message_id.as_deref(),
                approval,
            ),
            QueueSource::CalendarReply => archive.queue_with_message_id(
                &draft_for_queue,
                &account_owned,
                &blob,
                &recipients_owned,
                message_id.as_deref(),
            ),
        })?;
        if self.draft.as_ref().is_some_and(|open| open.id == draft.id) {
            self.draft = None;
        }
        self.outbox_before = None;
        self.outbox_history.clear();
        if send {
            let writer = self.writer_handle()?;
            self.launch(move |root, _| {
                Ok(moonmail_network::send_queued_with_writer(
                    &root, id, writer,
                )?)
            })?;
        } else {
            self.status = "Queued locally. Open Outbox to send, edit, or cancel.".into();
        }
        Ok(())
    }

    fn handle(&mut self, message: Data) -> Result<()> {
        let text = |key| {
            message
                .get(key)
                .and_then(Data::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let action = text("action");
        if matches!(
            action.as_str(),
            "draft"
                | "draft_close"
                | "draft_detach"
                | "draft_attach"
                | "draft_identity"
                | "draft_account"
                | "draft_signature"
                | "draft_markdown"
                | "draft_protection"
                | "queue"
                | "queue_only"
        ) {
            let id = text("id");
            if self.draft.as_ref().is_none_or(|draft| draft.id != id)
                && self
                    .composers
                    .as_ref()
                    .is_some_and(|windows| windows.contains(&id))
            {
                self.draft = self.archive()?.draft(&id)?;
            }
        }
        let had_checked = !self.checked.is_empty();
        if matches!(
            action.as_str(),
            "folder"
                | "account"
                | "inbox"
                | "filter"
                | "next"
                | "previous"
                | "first"
                | "sort"
                | "threaded"
                | "expand"
        ) {
            self.clear_checked();
            self.related_focus = false;
        }
        match action.as_str() {
            "calendar_open" | "calendar_attach" | "calendar_folder" | "calendar_load"
            | "calendar_connect" | "calendar_invite" | "calendar_accept" => {
                self.handle_calendar(&action, &message)?;
            },
            "calendar_jump" => {
                self.calendar_jump(&message)?;
            },
            "calendar_mail_accept" => self.accept_mail_invite(&message)?,
            "toggle_scramble" => self.scrambled = !self.scrambled,
            "dry_run_clear" => {
                self.write_high("clear_dry_runs", |archive| archive.clear_dry_runs())?;
                self.status = "Dry-run log cleared".into();
            },
            "partition_close" => {
                self.partition_panel = false;
                self.calendar_slot.with(|cal| cal.active = false);
                if std::mem::take(&mut self.deferred_mail_refresh) {
                    self.refresh()?;
                }
            },
            "people" => self.people = self.archive()?.frequent_correspondents(30)?,
            "partition_open" | "partition_field" | "partition_first" | "partition_next"
            | "partition_choose" => self.handle_partition(&action, &message)?,
            "agent_request" => self.handle_agent_request(&message)?,
            "rule_preview" | "rule_save" | "rule_delete" | "rule_apply" | "rule_first"
            | "rule_next" => self.handle_rule(&action, &message)?,
            "gmail_label_set" | "keyword_set" | "keyword_label" | "keyword_account"
            | "keyword_next" | "keyword_first" | "keyword_retry" | "keyword_discard" => {
                self.handle_keyword(&action, &message)?
            },
            "mark_mailbox_read"
            | "confirm_empty_mailbox"
            | "mailing_lists"
            | "mailbox_style"
            | "unread_badges" => self.handle_mailbox(&action, &message)?,
            "spamsieve_evaluate" | "spamsieve_rescore" => {
                anyhow::ensure!(cfg!(target_os = "macos"), "SpamSieve requires macOS");
                let ids = self.move_selection();
                let source = self.query.mailbox;
                let score_only = action == "spamsieve_rescore";
                self.write_high("spamsieve_evaluate", move |a| {
                    a.evaluate_spamsieve(&ids, source, score_only)
                })?;
                self.status = "Queued for SpamSieve".into();
            },
            "spamsieve_settings" => self.configure_spamsieve(&message)?,
            "junk_report_folder" | "junk_messages" | "not_junk_messages" | "mute_thread"
            | "unmute_thread" | "mute_archive" => self.handle_junk(&action, &message)?,
            "history_back" | "history_forward" => return self.go_history(action == "history_back"),
            "toolbar_edit" => self.edit_toolbar(&message)?,
            "confirm_empty_folder" | "confirm_delete_message" => {
                self.confirm_expunge(&action, &message)?
            },
            "retry_draft_upload" => {
                anyhow::ensure!(
                    self.job.is_none(),
                    "Wait for the current Sync before retrying"
                );
                let message_id = text("message_id");
                self.write_high("retry_draft_upload", move |archive| {
                    archive.retry_draft_upload(&message_id)
                })?;
            },
            "expunge_dismiss" => {
                let id = message
                    .get("id")
                    .and_then(Data::as_i64)
                    .context("Missing operation")?;
                self.write_high("expunge_dismiss", move |archive| {
                    archive.finish_expunge(id, "dismissed")
                })?;
            },
            "expunge_retry" => {
                let id = message
                    .get("id")
                    .and_then(Data::as_i64)
                    .context("Missing operation")?;
                self.write_high("expunge_retry", move |archive| {
                    archive.finish_expunge(id, "queued")
                })?;
            },
            "folder_create" | "folder_rename" | "folder_delete" | "folder_cancel"
            | "folder_dismiss" => self.handle_folder_edit(&action, &message)?,
            "seek_unread" | "seek_thread" => {
                self.seek_message(text("value") == "up", action == "seek_unread")?;
            },
            "thread_read" | "thread_unread" => {
                let id = self
                    .selected
                    .as_ref()
                    .context("Select a message first")?
                    .summary
                    .id;
                if let Some(expected) = message.get("id").and_then(Data::as_i64) {
                    anyhow::ensure!(expected == id.0 as i64, "Thread selection changed");
                }
                let seen = action == "thread_read";
                let count = self.write_high("set_thread_seen", move |archive| {
                    archive.set_thread_seen(id, seen)
                })?;
                self.flush_messages(&[id])?;
                let updated = self.archive()?.live_summary(id)?;
                if let (Some(detail), Some(summary)) = (&mut self.selected, updated)
                    && detail.summary.id == id
                {
                    detail.summary = summary;
                }
                self.refresh()?;
                self.status = format!(
                    "{count} thread messages marked {} across all folders",
                    if seen { "read" } else { "unread" }
                );
            },
            "selection_flag" => {
                let ids = self.move_selection();
                self.validate_move_choice(&message, &ids)?;
                let value = message
                    .get("value")
                    .and_then(Data::as_bool)
                    .context("Choose a flag value")?;
                let kind = text("kind");
                let ids_for_write = ids.clone();
                let count = self.write_high("selection_flag", move |archive| {
                    archive.set_flags(&ids_for_write, &kind, value)
                })?;
                self.flush_messages(&ids)?;
                self.refresh()?;
                // Refresh displayed flags without turning an explicit unread
                // command back into a read through reader-selection side effects.
                if let Some(selected_id) = self.selected.as_ref().map(|d| d.summary.id) {
                    let updated = self.archive()?.live_summary(selected_id)?;
                    if let (Some(detail), Some(summary)) = (&mut self.selected, updated) {
                        detail.summary = summary;
                    }
                }
                self.status = format!("Updated {count} selected message(s)");
            },
            "toggle_selection" => {
                let id = MessageId(
                    message
                        .get("id")
                        .and_then(Data::as_i64)
                        .filter(|id| *id > 0)
                        .context("Choose a visible message")? as u64,
                );
                if !self.is_visible_message(id)? {
                    bail!("Choose a visible message");
                }
                if self.related_focus {
                    self.checked.clear();
                    self.related_focus = false;
                }
                if !self.checked.remove(&id) {
                    if self.checked.len() >= 100 {
                        bail!("Select at most 100 messages at a time");
                    }
                    self.checked.insert(id);
                    self.selection_anchor = Some(id);
                }
                self.mark_selection_dirty();
            },
            "clear_selection" => {
                self.clear_checked();
                self.status.clear();
            },
            "archive_messages" | "trash_messages" | "move_messages" | "choose_move"
            | "choose_copy" | "copy_messages" => {
                let ids = self.move_selection();
                anyhow::ensure!(!ids.is_empty(), "Select a message first");
                if action == "choose_move" || action == "choose_copy" {
                    self.validate_move_choice(&message, &ids)?;
                }
                let target = match action.as_str() {
                    "archive_messages" => moonmail_store::MoveTarget::Role(MailboxRole::Archive),
                    "trash_messages" => moonmail_store::MoveTarget::Role(MailboxRole::Trash),
                    _ => moonmail_store::MoveTarget::Folder(
                        message
                            .get("id")
                            .and_then(Data::as_i64)
                            .context("Choose a destination folder")?,
                    ),
                };
                // Correspondence spans folders: each message files from its
                // own single source folder, not the main list's.
                let (source, unified_inbox) = if self.related_focus {
                    (None, false)
                } else {
                    (self.query.mailbox, self.query.unified_inbox)
                };
                let copying = action == "choose_copy" || action == "copy_messages";
                let outcome =
                    self.queue_transfers_in_batches(&ids, source, target, copying, unified_inbox)?;
                self.flush_messages(&ids)?;
                self.clear_checked();
                self.related_dirty = true;
                self.refresh()?;
                self.status = format!(
                    "{} message(s): local {} applied; remote operations queued",
                    outcome.queued,
                    if copying { "copies" } else { "moves" }
                );
                if outcome.skipped > 0 {
                    let reason = outcome
                        .first_error
                        .map(|error| format!(": {error}"))
                        .unwrap_or_default();
                    self.status
                        .push_str(&format!("; {} skipped{reason}", outcome.skipped));
                }
            },
            "select_all" => self.select_all()?,
            "folder_sync" => {
                let id = message
                    .get("id")
                    .and_then(Data::as_i64)
                    .context("Choose a folder")?;
                let enabled = message
                    .get("enabled")
                    .and_then(Data::as_bool)
                    .context("Choose sync preference")?;
                let account = text("account");
                anyhow::ensure!(
                    Account::load_for(&self.root, &account)?
                        .is_some_and(|a| a.transport == moonmail_network::Transport::Imap)
                        && self
                            .archive()?
                            .mailboxes()?
                            .iter()
                            .any(|folder| folder.id == id && folder.account == account),
                    "Choose a folder on a connected IMAP account"
                );
                self.write_high("folder_sync", move |archive| {
                    archive.set_sync_enabled(id, enabled)
                })?;
                self.workers.flush(&account);
                self.refresh()?;
            },
            "folder_role" => {
                let id = message
                    .get("id")
                    .and_then(Data::as_i64)
                    .context("Choose a folder")?;
                let role = match text("role").as_str() {
                    "archive" => Some(MailboxRole::Archive),
                    "trash" => Some(MailboxRole::Trash),
                    "sent" => Some(MailboxRole::Sent),
                    "junk" => Some(MailboxRole::Junk),
                    "drafts" => Some(MailboxRole::Drafts),
                    "default" => None,
                    _ => bail!("Choose Archive, Trash, Sent, Junk, or server default"),
                };
                self.write_high("folder_role", move |archive| {
                    archive.set_mailbox_role(id, role)
                })?;
                self.status = "Folder role saved".into();
            },
            "cancel_move" | "dismiss_move" => {
                let id = message
                    .get("id")
                    .and_then(Data::as_i64)
                    .context("Choose a mail operation")?;
                let cancel = action == "cancel_move";
                self.write_high("move_operation_update", move |archive| {
                    if cancel {
                        archive.cancel_move(id)
                    } else {
                        archive.dismiss_unknown_move(id)
                    }
                })?;
                self.status = "Mail operation updated".into();
            },
            "undo_move" => {
                let id = message
                    .get("id")
                    .and_then(Data::as_i64)
                    .context("Choose a mail operation")?;
                let folder =
                    self.write_high("move_operation_undo", move |archive| archive.undo_move(id))?;
                self.related_dirty = true;
                self.refresh()?;
                self.status = format!("Undone: the message goes back to {folder}");
            },
            "fonts_load" => {
                if self.font_families.is_empty() {
                    self.font_families = crate::fonts::installed();
                }
            },
            "font_preview" => {
                let font = crate::fonts::ReaderFont {
                    family: text("family"),
                    size: text("size").parse().context("Enter a font size")?,
                };
                let html = crate::fonts::preview(&font)?;
                self.font_preview_revision = self.font_preview_revision.wrapping_add(1);
                let path = self
                    .reader_dir
                    .as_ref()
                    .context("Preview directory is missing")?
                    .path()
                    .join(format!("font-{}.html", self.font_preview_revision % 2));
                std::fs::write(&path, html)?;
                self.font_preview_url = format!(
                    "{}?revision={}",
                    url::Url::from_file_path(path)
                        .map_err(|_| anyhow::anyhow!("Invalid preview path"))?,
                    self.font_preview_revision
                );
            },
            "account_discover" => {
                anyhow::ensure!(
                    self.discovery_job.is_none(),
                    "Account discovery is already running"
                );
                let email = text("email").trim().to_owned();
                moonmail_network::validate_address(&email)?;
                self.discovery = None;
                self.discovery_error.clear();
                let (sender, receiver) = mpsc::sync_channel(1);
                let lookup_mx = !self.demo;
                std::thread::Builder::new()
                    .name("moonmail-discovery".into())
                    .spawn(move || {
                        let _ = sender.send(
                            crate::account_setup::discover(&email, lookup_mx)
                                .map_err(|error| format!("{error:#}")),
                        );
                    })?;
                self.discovery_job = Some(receiver);
            },
            "folder" | "account" | "inbox" => {
                let mailbox = (action == "folder")
                    .then(|| message.get("id").and_then(Data::as_i64))
                    .flatten()
                    .filter(|id| *id > 0);
                let account = (action == "account").then(|| text("account"));
                let mut focused_folder = None;
                if let Some(id) = mailbox {
                    let folder = self
                        .archive()?
                        .mailboxes()?
                        .into_iter()
                        .find(|folder| folder.id == id && folder.selectable)
                        .context("This folder is no longer available")?;
                    if folder.sync_enabled {
                        focused_folder = Some((folder.account, folder.name));
                    }
                }
                if let Some(account) = &account {
                    anyhow::ensure!(
                        self.archive()?
                            .mailboxes()?
                            .iter()
                            .any(|folder| &folder.account == account),
                        "This account is no longer available"
                    );
                }
                self.query.unified_inbox = action == "inbox";
                self.query.mailbox = mailbox;
                self.query.account = account;
                self.query.filter = ViewFilter::All;
                if let Some((account, name)) = focused_folder {
                    self.workers.focus(&account, &name);
                } else {
                    self.workers.clear_focus();
                }
                self.set_search(String::new(), None, false)?;
                self.scroll_to_edge();
                if self.selected.as_ref().is_some_and(|detail| {
                    !self.page.rows.iter().any(|row| row.id == detail.summary.id)
                }) {
                    self.clear_reader();
                }
                if self
                    .anchor
                    .is_some_and(|id| !self.page.rows.iter().any(|row| row.id == id))
                {
                    self.anchor = None;
                    self.related_before = None;
                }
            },
            "filter" => {
                self.collapsed_branches.clear();
                self.expanded.clear();
                self.query.before = None;
                self.query.filter = match text("value").as_str() {
                    "unread" => ViewFilter::Unread,
                    "starred" => ViewFilter::Starred,
                    _ => ViewFilter::All,
                };
                self.refresh()?;
                self.scroll_to_edge();
                self.retarget_reader();
            },
            "search" => {
                // A search from a view with no mail list (Outbox, Drafts,
                // People…) searches All Messages; see docs/guide.md.
                self.set_search(text("value"), None, text("scope") == "all")?;
                self.scroll_to_edge();
            },
            "search_save" | "search_open" | "search_delete" => {
                self.handle_search(&action, &message)?;
                self.refresh_smart_counts(true)?;
            },
            "next" => {
                self.next_page()?;
            },
            "previous" => {
                self.previous_page()?;
            },
            "first" => {
                self.collapsed_branches.clear();
                self.expanded.clear();
                self.query.before = None;
                self.refresh()?;
                self.scroll_to_edge();
            },
            "sort" => {
                let sort = match text("field").as_str() {
                    "sender" => SortField::Sender,
                    "subject" => SortField::Subject,
                    _ => SortField::Date,
                };
                let same_field = sort == self.query.sort;
                let full_in_memory = self.page.next.is_none() && self.query.before.is_none();
                self.query.ascending = if same_field {
                    !self.query.ascending
                } else {
                    sort != SortField::Date
                };
                self.query.sort = sort;
                self.query.before = None;
                self.preferences.sort = self.query.sort;
                self.preferences.sort_ascending = self.query.ascending;
                let _ = self.preferences.save(&self.root);
                if full_in_memory && same_field {
                    self.page.rows.reverse();
                    std::mem::swap(&mut self.page.first, &mut self.page.last);
                    self.list_dirty = true;
                    self.list_reverse_only = !self.query.threaded && !had_checked;
                } else if full_in_memory && !self.query.threaded {
                    let ascending = self.query.ascending;
                    self.page.rows.sort_by(|a, b| {
                        let base = match sort {
                            SortField::Date => a.date.cmp(&b.date),
                            SortField::Sender => cmp_nocase(&a.sender, &b.sender),
                            SortField::Subject => cmp_nocase(&a.subject, &b.subject),
                        }
                        .then_with(|| a.id.cmp(&b.id));
                        if ascending { base } else { base.reverse() }
                    });
                    let cursor_for = |row: &moonmail_core::MailSummary| PageCursor {
                        date: row.date,
                        id: row.id,
                        text: match sort {
                            SortField::Date => String::new(),
                            SortField::Sender => row.sender.clone(),
                            SortField::Subject => row.subject.clone(),
                        },
                    };
                    self.page.first = self.page.rows.first().map(cursor_for);
                    self.page.last = self.page.rows.last().map(cursor_for);
                    self.mark_list_dirty();
                } else {
                    self.refresh()?;
                }
                self.scroll_to_edge();
            },
            "threaded" => {
                self.query.threaded = !self.query.threaded;
                self.preferences.threaded = self.query.threaded;
                self.preferences.save(&self.root)?;
                self.query.before = None;
                self.collapsed_branches.clear();
                self.expanded.clear();
                self.refresh()?;
                self.scroll_to_edge();
            },
            "expand" => {
                if let Some(id) = message
                    .get("id")
                    .and_then(Data::as_i64)
                    .filter(|id| *id > 0)
                {
                    let id = MessageId(id as u64);
                    if self
                        .page
                        .rows
                        .iter()
                        .any(|row| row.id == id && row.thread_count > 1)
                        && self.expanded.remove(&id).is_none()
                    {
                        self.ensure_prepared_search()?;
                        self.expanded.insert(id, None);
                    }
                    self.mark_list_dirty();
                }
            },
            "thread_branch" => {
                let group = MessageId(
                    message
                        .get("group")
                        .and_then(Data::as_i64)
                        .context("Missing thread")? as u64,
                );
                let id = MessageId(
                    message
                        .get("id")
                        .and_then(Data::as_i64)
                        .context("Missing branch")? as u64,
                );
                anyhow::ensure!(
                    self.has_visible_branch(group, id)?,
                    "This thread branch is no longer visible"
                );
                if !self.collapsed_branches.remove(&(group, id)) {
                    self.collapsed_branches.insert((group, id));
                }
                self.clear_checked();
                self.mark_list_dirty();
            },
            "thread_first" | "thread_next" => {
                self.handle_thread_page(&action, &message)?;
                self.mark_list_dirty();
            },
            "columns_edit" => {
                anyhow::ensure!(
                    text("base") == serde_json::to_string(&self.preferences.columns)?,
                    "Column layout changed; use the refreshed controls"
                );
                let prev_spam = self
                    .preferences
                    .columns
                    .0
                    .iter()
                    .any(|c| c.visible && c.field == crate::columns::Field::SpamsieveScore);
                let mut settings = self.preferences.clone();
                settings.columns = settings.columns.edit(
                    &text("operation"),
                    &text("field"),
                    message.get("width").and_then(Data::as_i64),
                )?;
                settings.save(&self.root)?;
                let next_spam = settings
                    .columns
                    .0
                    .iter()
                    .any(|c| c.visible && c.field == crate::columns::Field::SpamsieveScore);
                self.preferences = settings;
                if prev_spam != next_spam {
                    self.mark_list_dirty();
                }
                self.status = "Column layout saved".into();
            },
            "folder_spacing" => {
                let step = match message.get("step").and_then(Data::as_i64) {
                    Some(-2) => -2,
                    Some(2) => 2,
                    _ => anyhow::bail!("Invalid folder spacing step"),
                };
                let mut settings = self.preferences.clone();
                settings.folder_row_height = settings
                    .folder_row_height
                    .saturating_add_signed(step)
                    .clamp(20, 32);
                settings.save(&self.root)?;
                self.preferences = settings;
            },
            "list_position" => {
                let mut settings = self.preferences.clone();
                let value = text("value");
                let position = if value == "toggle" {
                    settings.list_position.toggle(settings.layout)
                } else {
                    crate::layout::ListPosition::parse(&value)?
                };
                settings.list_position = position;
                settings.save(&self.root)?;
                self.status = position.status_label(settings.layout);
                self.preferences = settings;
            },
            "layout" => {
                let layout = crate::layout::Layout::parse(&text("value"))?;
                let mut settings = self.preferences.clone();
                settings.layout = layout;
                settings.save(&self.root)?;
                self.preferences = settings;
                self.status = format!("{} layout", layout.label());
            },
            "settings_save" => {
                let settings = crate::fonts::Preferences {
                    security: crate::security_settings::SecuritySettings {
                        verified_rendering: message
                            .get("verified_rendering")
                            .and_then(Data::as_bool)
                            .unwrap_or(self.preferences.security.verified_rendering),
                        lookup_keys: message
                            .get("lookup_keys")
                            .and_then(Data::as_bool)
                            .unwrap_or(self.preferences.security.lookup_keys),
                        collect_certificates: message
                            .get("collect_certificates")
                            .and_then(Data::as_bool)
                            .unwrap_or(self.preferences.security.collect_certificates),
                        ..self.preferences.security.clone()
                    },
                    interface_family: text("interface_family").trim().to_owned(),
                    list_family: text("list_family").trim().to_owned(),
                    folder_row_height: match message.get("folder_row_height") {
                        Some(height) => height
                            .as_i64()
                            .and_then(|n| u16::try_from(n).ok())
                            .context("Invalid folder row height")?,
                        None => self.preferences.folder_row_height,
                    },
                    font_size: text("font_size")
                        .parse()
                        .context("Enter an interface font size between 10 and 16")?,
                    reader: crate::fonts::ReaderFont {
                        family: text("reader_family").trim().to_owned(),
                        size: text("reader_size")
                            .parse()
                            .context("Enter a reader font size between 8 and 32")?,
                    },
                    reader_renderer: match text("reader_renderer").as_str() {
                        "" => self.preferences.reader_renderer,
                        name => serde_json::from_value(json!(name))
                            .context("Unknown reader renderer")?,
                    },
                    trusted_remote_images: message
                        .get("trusted_remote_images")
                        .and_then(Data::as_bool)
                        .unwrap_or(self.preferences.trusted_remote_images),
                    load_remote_images: message
                        .get("load_remote_images")
                        .and_then(Data::as_bool)
                        .unwrap_or(self.preferences.load_remote_images),
                    threaded: message
                        .get("threaded")
                        .and_then(Data::as_bool)
                        .unwrap_or(false),
                    sort: self.preferences.sort,
                    sort_ascending: self.preferences.sort_ascending,
                    related_ascending: self.preferences.related_ascending,
                    mark_read: message
                        .get("mark_read")
                        .and_then(Data::as_bool)
                        .unwrap_or(true),
                    sync_paused: self.preferences.sync_paused,
                    sync_minutes: if text("sync_minutes").is_empty() {
                        self.preferences.sync_minutes
                    } else {
                        text("sync_minutes")
                            .parse()
                            .context("Invalid sync interval")?
                    },
                    // A client that does not know about icons keeps the saved one.
                    app_icon: match text("app_icon").as_str() {
                        "" => self.preferences.app_icon,
                        name => crate::app_icon::AppIcon::parse(name)?,
                    },
                    list_position: match text("list_position").as_str() {
                        "" => self.preferences.list_position,
                        name => crate::layout::ListPosition::parse(name)?,
                    },
                    layout: match text("layout").as_str() {
                        "" => self.preferences.layout,
                        name => crate::layout::Layout::parse(name)?,
                    },
                    columns: self.preferences.columns.clone(),
                    badges: self.preferences.badges,
                    toolbar: self.preferences.toolbar.clone(),
                };
                settings.validate()?;
                settings.apply_fonts(&self.font_config)?;
                settings.save(&self.root)?;

                if (self.preferences.load_remote_images && !settings.load_remote_images)
                    || (self.preferences.trusted_remote_images && !settings.trusted_remote_images)
                {
                    self.image_state.clear_remote();
                }
                self.query.threaded = settings.threaded;
                self.query.before = None;
                self.collapsed_branches.clear();
                self.expanded.clear();
                self.preferences = settings;
                self.configure_workers()?;
                // Re-render without treating a preference change as reading mail.
                if let Some(id) = self.selected.as_ref().map(|detail| detail.summary.id) {
                    let mark_read = self.preferences.mark_read;
                    self.preferences.mark_read = false;
                    let result = self.select(id, false);
                    self.preferences.mark_read = mark_read;
                    result?;
                } else {
                    self.refresh()?;
                }
                if let Some(id) = self.outbox_reader.id {
                    self.select_outbox(id)?;
                }
                self.status = "Settings saved".into();
            },
            "select" | "related" => {
                let related = action == "related";
                let shift = message
                    .get("shift")
                    .and_then(Data::as_bool)
                    .unwrap_or(false);
                let secondary = message
                    .get("secondary")
                    .and_then(Data::as_bool)
                    .unwrap_or(false)
                    || message.get("cmd").and_then(Data::as_bool).unwrap_or(false);
                if let Some(id) = message
                    .get("id")
                    .and_then(Data::as_i64)
                    .filter(|id| *id > 0)
                {
                    self.click_message(MessageId(id as u64), related, shift, secondary)?;
                } else {
                    let had_checked = !self.checked.is_empty();
                    if had_checked {
                        self.clear_checked();
                        self.status.clear();
                    }
                    self.related_focus = related;
                }
            },
            "move" => {
                self.navigate_message(text("value") == "up")?;
            },
            "star" | "unread" => {
                if let Some(detail) = &self.selected {
                    let id = detail.summary.id;
                    let value = if action == "star" {
                        !detail.summary.starred
                    } else {
                        false
                    };
                    let kind = if action == "star" { "flagged" } else { "seen" };
                    self.write_high("toggle_flag", move |archive| {
                        archive.set_flag(id, kind, value)
                    })?;
                    self.flush_messages(&[id])?;
                    let updated = self.archive()?.live_summary(id)?;
                    if let (Some(detail), Some(summary)) = (&mut self.selected, updated)
                        && detail.summary.id == id
                    {
                        detail.summary = summary;
                    }
                    self.refresh()?;
                }
            },
            "compose" | "reply" | "reply_all" | "forward" | "forward_text" | "reply_list"
            | "forward_attachment" | "redirect" | "draft" | "draft_markdown" | "draft_open"
            | "draft_close" | "draft_discard" | "drafts_next" | "drafts_first" => {
                self.handle_draft(&action, &message)?
            },
            "attachments" | "attachment_preview" | "attachment_save" | "message_save"
            | "messages_save" | "draft_attach" | "draft_detach" => {
                self.handle_attachment(&action, &message)?
            },
            "reader_link" | "reader_images" | "reader_remote_images" => {
                self.handle_reader(&action, &message)?
            },
            "reader_zoom" | "reader_source" | "reader_unsubscribe" => {
                self.handle_reader_view(&action, &message)?
            },
            "copy_safety_report" => self.copy_safety_report()?,
            "security_unlock_search"
            | "security_clear_search"
            | "security_index"
            | "reader_decrypt"
            | "security_lookup"
            | "security_remember"
            | "security_details"
            | "draft_protection" => self.handle_security(&action, &message)?,
            "related_first" | "related_next" | "related_sort" | "related_mode" => {
                self.handle_relationship(&action, &message)?
            },
            "identity_save" | "identity_default" | "identity_delete" | "identity_account" => {
                self.handle_identity(&action, &message)?
            },
            "draft_identity" | "draft_signature" | "draft_account" => {
                self.handle_draft(&action, &message)?
            },
            "outbox_open" | "outbox_select" | "outbox_move" | "outbox_first"
            | "outbox_previous" | "outbox_next" | "outbox_cancel" | "outbox_edit"
            | "outbox_retry" | "outbox_verify" | "outbox_sent" | "outbox_history" => {
                self.handle_outbox(&action, &message)?
            },
            "queue" | "queue_only" => {
                if self.demo && action == "queue" {
                    bail!("Sending is disabled in the synthetic demo");
                }
                if self.job.is_some() && action == "queue" {
                    bail!("Wait for the current network operation to finish");
                }
                let draft = self.draft.clone().context("Compose a message first")?;
                anyhow::ensure!(
                    draft.id == text("id"),
                    "This compose view is stale; reopen the intended draft"
                );
                self.queue_draft(
                    draft,
                    action == "queue",
                    QueueSource::SavedDraft { approval: None },
                )?;
            },
            "send" => {
                let id = message
                    .get("id")
                    .and_then(Data::as_i64)
                    .context("Missing outbox id")?;
                let writer = self.writer_handle()?;
                self.launch(move |root, _| {
                    Ok(moonmail_network::send_queued_with_writer(
                        &root, id, writer,
                    )?)
                })?;
            },
            "sync" => {
                self.start_sync()?;
                self.status = "Sync requested".into();
            },
            "cancel_sync" => {
                self.workers.pause();
                self.preferences.sync_paused = true;
                self.preferences.save(&self.root)?;
                self.status = "Automatic sync paused".into();
            },
            "login" | "account_password" | "account_check" | "oauth_client_import" => {
                self.handle_account(&action, &message)?
            },
            "account_update" | "account_offline" | "account_read_only" | "mailbox_schedule"
            | "certificate_probe" | "certificate_trust" | "certificate_cancel"
            | "certificate_forget" => self.handle_account_settings(&action, &message)?,
            "disconnect" => {
                let email = text("account");
                let account =
                    Account::load_for(&self.root, &email)?.context("Choose a connected account")?;
                anyhow::ensure!(
                    !self.demo && self.job.is_none(),
                    "Wait for the current operation before disconnecting"
                );
                let disconnect = self.calendar_slot.begin_disconnect(&account.email)?;
                self.evict_calendar_account(&account.email, true)?;
                self.launch(move |root, _| {
                    let _disconnect = disconnect;
                    Auth::new(Keychain).forget_calendar(account.provider, &account.email)?;
                    Auth::new(Keychain).disconnect(&account.email)?;
                    Account::remove(&root, &account.email)?;
                    Ok(())
                })?;
            },
            "maildir_attach" => {
                let Some(Data::List(paths)) = message.get("paths") else {
                    bail!("Choose a Maildir folder")
                };
                anyhow::ensure!(paths.len() == 1, "Choose one Maildir root");
                let path = PathBuf::from(paths[0].as_str().context("Invalid Maildir path")?);
                let writer = self.writer_handle()?;
                self.launch(move |root, _| {
                    crate::live_maildir::attach_with_writer(&root, &path, &writer)
                })?;
                self.status = "Connecting live Maildir…".into();
            },
            "msgvault_remove" => {
                let account = text("account");
                let writer = self.writer_handle()?;
                self.launch(move |_, _| {
                    writer.write_high_labeled("remove_msgvault", move |archive| {
                        archive.remove_msgvault(&account)
                    })?;
                    Ok(())
                })?;
                self.status = "Removing msgvault account…".into();
            },
            "msgvault_restore" => {
                let writer = self.writer_handle()?;
                self.launch(move |_, _| {
                    writer.write_high_labeled("forget_removed_msgvault", |archive| {
                        archive.forget_removed_msgvault()
                    })?;
                    let database = crate::msgvault::locate()
                        .context("No msgvault archive found in $MSGVAULT_HOME or ~/.msgvault")?;
                    crate::msgvault::detect_with_writer(&database, &writer)?;
                    Ok(())
                })?;
                self.status = "Looking for msgvault accounts…".into();
            },
            "mail_import" => {
                let Some(Data::List(paths)) = message.get("paths") else {
                    bail!("Choose a mail file or directory");
                };
                anyhow::ensure!(paths.len() == 1, "Choose one mail source");
                let path = PathBuf::from(paths[0].as_str().context("Invalid import path")?);
                let writer = self.writer_handle()?;
                self.launch(move |root, _| {
                    crate::mail_import::from_path_with_writer(&path, &root, writer)?;
                    Ok(())
                })?;
                self.status = "Importing local mail…".into();
            },
            "reindex" => {
                self.write_high("reindex", |archive| archive.reset_index())?;
                self.wake_background_workers();
                self.status = "Rebuilding search in bounded batches…".into();
            },
            _ => {},
        }
        self.record_history();
        Ok(())
    }
}

impl Mail {
    fn start_maildir(&mut self) -> Result<()> {
        if self.maildir.is_none() && !self.archive()?.maildir_accounts()?.is_empty() {
            self.maildir = Some(crate::live_maildir::Worker::start(
                self.root.clone(),
                self.writer_handle()?,
            )?);
        }
        if self.msgvault.is_none() && !self.archive()?.msgvault_accounts()?.is_empty() {
            self.msgvault = Some(crate::msgvault::Worker::start(
                self.root.clone(),
                self.writer_handle()?,
            )?);
        }
        Ok(())
    }

    fn initialize(&mut self) -> Result<()> {
        // Start the single in-process prioritized ArchiveWriter thread first
        // (runs schema migrations before returning), then open provider:mail's
        // own Archive connection strictly read-only (with TEMP search tables).
        let writer = ArchiveWriter::start(&self.root)?;
        let handle = writer.handle();
        let archive = Archive::open_read_only_searchable(&self.root)?;
        self.preferences = crate::fonts::Preferences::load(&self.root)?;
        self.spamsieve.enabled = archive.spamsieve_settings()?.enabled;

        self.query.threaded = self.preferences.threaded;
        self.query.sort = self.preferences.sort;
        self.query.ascending = self.preferences.sort_ascending;
        self.related_ascending = self.preferences.related_ascending;
        self.index = Some(crate::local::open_index_with_writer(&self.root, &handle)?);
        self.boxes.styles = crate::mailbox_styles::Styles::load(&self.root)?;
        self.draft = archive.latest_draft()?;
        self.writer_handle = Some(handle);
        self.writer = Some(writer);
        self.archive = Some(archive);
        #[cfg(not(test))]
        self.start_background();
        self.watch_outside()?;
        self.start_maildir()?;
        if self.preferences.sync_paused {
            self.workers.pause();
        }
        self.configure_workers()?;
        self.reader_dir = Some(
            tempfile::Builder::new()
                .prefix("reader-")
                .tempdir_in(&self.root)?,
        );
        self.refresh()?;
        if let Some(id) = self.newest_row().map(|row| row.id) {
            self.select(id, true)?;
        }
        self.scroll_to_edge();
        self.record_history();
        if let Err(error) = self.prewarm_calendar() {
            self.error = format!("Could not restore calendar source: {error:#}");
        }
        Ok(())
    }
}

impl Drop for Mail {
    /// Ensure Cmd-Q / provider teardown finishes immediately:
    /// 1. Signal and detach all network/sync/indexing/background workers first so
    ///    nothing blocks on IMAP IDLE, HTTP sockets, or 256-blob FTS5 batches.
    /// 2. Close `provider:mail`'s own read-only SQLite handles before checkpointing.
    /// 3. Drain any queued interactive `write_high` mutations and run a zero-wait
    ///    WAL checkpoint on `ArchiveWriter`, bounded to 50 ms total.
    fn drop(&mut self) {
        self.workers.stop_and_detach();
        self.maildir = None;
        self.msgvault = None;
        self.job = None;
        self.discovery_job = None;
        if let Some(worker) = self.reader_worker.take() {
            worker.cancel(u64::MAX);
        }
        if let Some(worker) = self.background.take() {
            worker.cancel_search(u64::MAX);
        }
        if let Some(mut indexer) = self.search_indexer.take() {
            indexer.stop_and_detach();
        }
        self.archive = None;
        self.index = None;
        self.writer_handle = None;
        if let Some(mut writer) = self.writer.take() {
            writer.shutdown_fast(std::time::Duration::from_millis(50));
        }
    }
}

impl Native for Mail {
    fn start(&mut self, host: &Handle) -> std::result::Result<(), String> {
        self.initialize()
            .and_then(|()| self.publish(host))
            .map_err(|error| format!("{error:#}"))
    }
    fn receive(&mut self, host: &Handle, from: &str, message: Data) {
        if message.as_str() == Some("agent_instructions") {
            host.send(
                from,
                Data::map([(
                    "instructions",
                    Data::from(crate::agent::workspace::instructions()),
                )]),
            );
            return;
        }
        let action = message
            .get("action")
            .and_then(Data::as_str)
            .unwrap_or_default()
            .to_owned();
        let had_error = !self.error.is_empty();
        if action != "toggle_scramble" {
            self.error.clear();
        }
        // Calendar navigation and view switches do not touch the mail archive, so
        // patch only the calendar slice of the cached snapshot to keep them instant.
        if matches!(
            action.as_str(),
            "calendar_open"
                | "calendar_jump"
                | "calendar_attach"
                | "calendar_folder"
                | "calendar_load"
                | "calendar_connect"
                | "calendar_invite"
                | "calendar_accept"
        ) {
            let result = if action == "calendar_jump" {
                self.calendar_jump(&message)
            } else {
                self.handle_calendar(&action, &message)
            };
            let changed = match result {
                Ok(changed) => changed,
                Err(error) => {
                    self.error = format!("{error:#}");
                    true
                },
            };
            if (changed || had_error)
                && let Err(error) = self.publish_calendar(host)
            {
                host.fail(format!("{error:#}"));
            }
            return;
        }
        let action_name = action.clone();
        let mut laps = crate::perf::Laps::new("action").detail(action);
        let window = self.composer_window_event(&message);
        let window_id = message.get("id").and_then(Data::as_str).map(str::to_owned);
        if let Err(error) = self.handle(message) {
            self.error = format!("{error:#}");
        }
        laps.lap("handle");
        // Give the reader and Correspondence workers a brief shared rendezvous
        // (up to 20 ms total) so fast local clicks land with both the new
        // message body and new Correspondence on the very first publish.
        let rendezvous_deadline = std::time::Instant::now() + std::time::Duration::from_millis(20);
        if let Some(generation) = self.reader_pending_gen
            && let Some(worker) = &self.reader_worker
            && let Some(remaining) =
                rendezvous_deadline.checked_duration_since(std::time::Instant::now())
        {
            worker.wait_generation(generation, remaining);
            let _ = self.poll_reader();
        }
        if self.related_cache.has_pending()
            && let Some(worker) = &self.background
            && let Some(remaining) =
                rendezvous_deadline.checked_duration_since(std::time::Instant::now())
        {
            worker.wait_related(self.related_cache.pending_generation(), remaining);
            let _ = self.poll_background();
        }
        laps.lap("reader+related rendezvous");
        let defer_close = window == Some("close")
            && self.security.protecting()
            && matches!(action_name.as_str(), "queue" | "queue_only");
        if let Err(error) = self.publish(host) {
            host.fail(format!("{error:#}"));
        } else if self.error.is_empty()
            && !defer_close
            && let Some(event) = window
            && let Err(error) = self.composer_event(host, event, window_id.as_deref())
        {
            host.fail(error.to_string());
        }
    }
    fn tick(&mut self, host: &Handle) {
        // Names the step when a tick stalls the UI thread.
        let mut laps = crate::perf::Laps::new("tick").quiet();
        let mut mail_changed = false;
        let mut calendar_changed = false;
        let mut other_changed = match self.poll_images() {
            Ok(changed) => changed,
            Err(error) => {
                self.error = format!("{error:#}");
                true
            },
        };
        laps.lap("images");
        calendar_changed |= self.poll_calendar_folder().unwrap_or_else(|e| {
            self.error = format!("{e:#}");
            true
        });
        calendar_changed |= self.poll_calendar_remote().unwrap_or_else(|e| {
            self.error = format!("{e:#}");
            true
        });
        laps.lap("calendar");
        other_changed |= self.poll_unsubscribe();
        other_changed |= self.poll_security().unwrap_or_else(|error| {
            self.error = format!("{error:#}");
            true
        });
        laps.lap("unsubscribe+security");
        let mut done = false;
        let mut sync_changed = false;
        if let Some(receiver) = &self.discovery_job {
            match receiver.try_recv() {
                Ok(result) => {
                    match result {
                        Ok(discovery) => self.discovery = Some(discovery),
                        Err(error) => self.discovery_error = error,
                    }
                    self.discovery_job = None;
                    other_changed = true;
                },
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.discovery_error =
                        "Provider lookup stopped. Choose from the list or try again.".into();
                    self.discovery_job = None;
                    other_changed = true;
                },
                Err(mpsc::TryRecvError::Empty) => {},
            }
        }
        if let Some(receiver) = &self.job {
            loop {
                let event = match receiver.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        if !done {
                            self.error =
                                "Network worker stopped unexpectedly; use Sync to retry".into();
                            other_changed = true;
                            sync_changed = true;
                            done = true;
                        }
                        break;
                    },
                };
                match event {
                    Event::Progress(status) => {
                        self.status = status;
                        sync_changed = true;
                        if self.sync_slice.is_none() {
                            other_changed = true;
                        }
                    },
                    Event::CertificateRefused => {
                        self.certificates.refused();
                        other_changed = true;
                    },
                    Event::Certificates(email, found) => {
                        self.certificates.found(email, found);
                        other_changed = true;
                    },
                    Event::Done(result) => {
                        sync_changed = true;
                        done = true;
                        match result {
                            Ok(()) => self.status = "Operation completed".into(),
                            Err(error) => {
                                // The UI error chain can contain private server response text.
                                tracing::warn!("operation stopped");
                                self.status = "Operation stopped".into();
                                self.error = error;
                            },
                        }
                        mail_changed = true;
                    },
                }
            }
        }
        if done {
            self.job = None;
            sync_changed = true;
            if let Err(error) = self.configure_workers().and_then(|()| self.start_maildir()) {
                self.error = format!("{error:#}");
                other_changed = true;
            }
        }
        laps.lap("jobs");
        let mut maildir_changed = false;
        if let Some(worker) = &self.maildir {
            for event in worker.events.try_iter() {
                mail_changed = true;
                maildir_changed = true;
                sync_changed = true;
                self.prepared_search = None;
                match event {
                    Ok(()) => {
                        if self.status == "Retrying live Maildir" {
                            self.error.clear();
                        }
                        self.status = "Live Maildir updated".into();
                    },
                    Err(error) => {
                        self.status = "Retrying live Maildir".into();
                        self.error = error;
                    },
                }
            }
        }
        if let Some(worker) = &self.msgvault {
            for event in worker.events.try_iter() {
                match event {
                    crate::msgvault::Event::Progress(status) => {
                        self.status = status;
                        sync_changed = true;
                        if self.sync_slice.is_none() {
                            other_changed = true;
                        }
                    },
                    crate::msgvault::Event::Updated => {
                        mail_changed = true;
                        maildir_changed = true;
                        sync_changed = true;
                        self.prepared_search = None;
                        if self.status == "Retrying msgvault" {
                            self.error.clear();
                        }
                        self.status = "msgvault mirrored".into();
                    },
                    crate::msgvault::Event::Failed(error) => {
                        mail_changed = true;
                        maildir_changed = true;
                        sync_changed = true;
                        self.prepared_search = None;
                        self.status = "Retrying msgvault".into();
                        self.error = error;
                    },
                }
            }
        }
        laps.lap("maildir+msgvault");
        let run_slow = mail_changed
            || self
                .last_slow_tick
                .is_none_or(|at| at.elapsed() >= std::time::Duration::from_millis(250));
        if run_slow {
            self.last_slow_tick = Some(std::time::Instant::now());
            let outside = match self.outside_changes() {
                Ok(outside) => outside,
                Err(error) => {
                    self.error = format!("{error:#}");
                    other_changed = true;
                    false
                },
            };
            mail_changed |= outside;
            maildir_changed |= outside;
            laps.lap("outside");
        }
        if maildir_changed {
            self.wake_background_workers();
        }
        if maildir_changed
            && let Some(selected) = &mut self.selected
            && let Some(archive) = &self.archive
        {
            match archive.live_summary(selected.summary.id) {
                Ok(Some(summary)) => selected.summary = summary,
                Ok(None) => {
                    if self.anchor == Some(selected.summary.id) {
                        self.anchor = None;
                    }
                    if self.selection_anchor == Some(selected.summary.id) {
                        self.selection_anchor = None;
                    }
                    if self.checked.remove(&selected.summary.id) {
                        self.mark_selection_dirty();
                    }
                    self.clear_reader();
                },
                Err(error) => self.error = format!("{error:#}"),
            }
        }
        laps.lap("maildir reader");
        if run_slow {
            other_changed |= self.poll_spamsieve().unwrap_or_else(|e| {
                self.spamsieve.error = Some(format!("{e:#}"));
                true
            });
            laps.lap("spamsieve");
            match self.poll_workers() {
                Ok(true) => {
                    sync_changed = true;
                    if self.sync_slice.is_none() {
                        other_changed = true;
                    }
                },
                Ok(false) => {},
                Err(error) => {
                    self.error = format!("{error:#}");
                    other_changed = true;
                },
            }
            laps.lap("workers");
            if self.search_indexer.is_some() {
                mail_changed |= self.poll_search_indexer();
            } else {
                match self.index_pending() {
                    Ok(indexed) => {
                        // Background FTS5 indexing only affects the UI when a search is active.
                        if indexed
                            && (!self.search.trim().is_empty()
                                || self.active_saved_search.is_some())
                        {
                            mail_changed = true;
                        }
                    },
                    Err(error) => {
                        self.error = format!("{error:#}");
                        other_changed = true;
                    },
                }
            }
            laps.lap("indexer");
            match self.mailbox_tick() {
                Ok(counted) => mail_changed |= counted,
                Err(error) => {
                    self.error = format!("{error:#}");
                    other_changed = true;
                },
            }
        }
        laps.lap("mailbox tick");
        // Completed background reads update published state without scheduling the same reads again.
        other_changed |= self.poll_background().unwrap_or_else(|error| {
            self.error = format!("{error:#}");
            true
        });
        other_changed |= self.poll_reader().unwrap_or_else(|error| {
            self.error = format!("{error:#}");
            true
        });
        other_changed |= self.poll_inspection().unwrap_or_else(|error| {
            self.error = format!("{error:#}");
            true
        });
        laps.lap("replies");
        let throttle_interval = std::time::Duration::from_millis(1500);
        let flush_due = self.deferred_mail_refresh
            && self
                .last_calendar_mail_publish
                .is_none_or(|at| at.elapsed() >= throttle_interval);
        if mail_changed || flush_due {
            // While the user is viewing the Calendar, throttle background mail
            // sync redraws so GPUI stays responsive for calendar interactions.
            let throttled = self.calendar_slot.is_active()
                && !other_changed
                && self
                    .last_calendar_mail_publish
                    .is_some_and(|at| at.elapsed() < throttle_interval);
            if throttled {
                self.deferred_mail_refresh = true;
            } else {
                self.deferred_mail_refresh = false;
                if self.calendar_slot.is_active() {
                    self.last_calendar_mail_publish = Some(std::time::Instant::now());
                }
                let start = std::time::Instant::now();
                self.related_cache.invalidate();
                self.related_dirty = true;
                let refreshed = self.refresh_in_background();
                crate::perf::ui("tick.refresh", start);
                match refreshed {
                    // The page's arrival publishes; nothing else is new yet.
                    Ok(true) if !other_changed => {},
                    refreshed => {
                        if let Err(error) = refreshed.and_then(|_| self.publish(host)) {
                            host.fail(format!("{error:#}"));
                        }
                    },
                }
            }
        } else if other_changed {
            if let Err(error) = self.publish(host) {
                host.fail(format!("{error:#}"));
            }
        } else if calendar_changed && let Err(error) = self.publish_calendar(host) {
            host.fail(format!("{error:#}"));
        }
        laps.lap("refresh+publish");
        if sync_changed {
            self.push_sync_slice();
        }
        if run_slow {
            if let Err(error) = self.publish_badges(host) {
                host.fail(format!("{error:#}"));
            }
            laps.lap("badges");
            if let Some(event) = self.outside.composer.take() {
                let id = self.outside.composer_id.take();
                if let Err(error) = self.composer_event(host, event, id.as_deref()) {
                    host.fail(error.to_string());
                }
            }
            if let Err(error) = self.refresh_composers(host, maildir_changed) {
                host.fail(error.to_string());
            }
            laps.lap("composers");
        }
        // A tick that changed something logs its laps at debug level too.
        if mail_changed || other_changed || calendar_changed {
            laps.loud();
        }
    }
}

#[cfg(test)]
#[path = "provider_account_setup_tests.rs"]
mod account_setup_tests;
#[cfg(test)]
#[path = "provider_perf_tests.rs"]
mod perf_tests;
#[cfg(test)]
#[path = "provider_tests.rs"]
mod tests;
