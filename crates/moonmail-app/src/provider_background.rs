//! Display-only queries, interactive search reads, smart mailbox counts, and
//! List-Id backfills on dedicated connection-owning workers.
//!
//! - `moonmail-queries` owns a pure read-only [`Archive`] for folder and scope counts.
//! - `moonmail-related` owns a pure read-only [`Archive`] for Correspondence and Reply Thread pages.
//! - `moonmail-search-reader` owns a searchable read-only [`Archive`] + read-only [`SqliteIndex`]
//!   for interactive search queries with latest-query-wins cancellation.
//! - `moonmail-smart-counts` owns a searchable read-only [`Archive`] + read-only [`SqliteIndex`]
//!   for saved search counts, publishing updates only on change.
//! - `moonmail-backfill` (`BackfillWorker`) owns its own thread for List-Id backfill so counts
//!   and navigation never queue behind blob scans or backfill commits.
use {
    moonmail_core::{
        BlobStore, MailPage, MailPredicate, MailQuery, MailRepository, Mailbox, RelatedPage,
        RelatedQuery, ViewFilter,
    },
    moonmail_search::SqliteIndex,
    moonmail_store::{Archive, ArchiveWriterHandle, FileBlobs, ScopeCount},
    std::{
        path::{Path, PathBuf},
        sync::{
            Arc, Condvar, Mutex,
            atomic::{AtomicU64, Ordering},
            mpsc::{self, RecvTimeoutError},
        },
        time::{Duration, Instant},
    },
};

/// Pause between List-Id backfill batches.
const BACKFILL_PAUSE: Duration = Duration::from_secs(1);
/// Idle poll when backfill has caught up; a wake signal interrupts immediately.
const BACKFILL_IDLE_POLL: Duration = Duration::from_secs(15);
/// Time spent reading blobs per batch, so a waiting stop is not delayed long.
const BACKFILL_BUDGET: Duration = Duration::from_millis(250);
/// Most messages considered per batch.
const BACKFILL_BATCH: usize = 500;
/// Smart mailbox counts re-run their searches at most this often unless woken.
const SMART_INTERVAL: Duration = Duration::from_secs(5);

pub(super) struct CountRequest {
    pub generation: u64,
    pub scope: u64,
    pub query: MailQuery,
    pub flagged: bool,
}

pub(super) struct SearchRequest {
    pub generation: u64,
    pub predicate: MailPredicate,
    pub query: MailQuery,
    pub limit: usize,
    pub retarget_reader: bool,
}

#[derive(Default)]
pub(super) struct Counts {
    pub scope: Option<ScopeCount>,
    pub all: ScopeCount,
    pub flagged: ScopeCount,
    /// Unread across Inboxes, for the snapshot and the Dock badge.
    pub inbox_unread: u64,
}

pub(super) enum Request {
    Counts(CountRequest),
    Related {
        generation: u64,
        query: RelatedQuery,
        limit: usize,
    },
}

pub(super) enum Reply {
    Counts {
        generation: u64,
        scope: u64,
        result: Result<Counts, String>,
    },
    Related {
        generation: u64,
        result: Result<RelatedPage, String>,
    },
    /// Interactive search page and matching scope count from `moonmail-search-reader`.
    Search {
        generation: u64,
        retarget_reader: bool,
        result: Result<(MailPage, ScopeCount), String>,
    },
    /// The main list's page, read again after a background write so the UI
    /// thread never scans a whole folder while mail syncs.
    Page {
        generation: u64,
        result: Result<MailPage, String>,
    },
    /// The sidebar's folders with their counts, sent before the slower
    /// list counts of the same request.
    Folders {
        generation: u64,
        result: Result<Vec<Mailbox>, String>,
    },
    /// Saved search counts, sent only when the values changed.
    SmartCounts(Vec<(i64, ScopeCount)>),
    /// Another List-Id backfill batch was recorded.
    ListsBackfilled,
}

pub(super) struct Worker {
    queries: mpsc::Sender<Request>,
    related: mpsc::Sender<(u64, RelatedQuery, usize)>,
    related_done: Arc<(Mutex<u64>, Condvar)>,
    pages: mpsc::Sender<(u64, MailQuery, usize)>,
    search: mpsc::Sender<SearchRequest>,
    search_latest: Arc<AtomicU64>,
    smart: mpsc::Sender<()>,
    backfill: mpsc::Sender<()>,
    pub replies: mpsc::Receiver<Reply>,
}

impl Worker {
    pub fn start(
        root: PathBuf,
        writer: ArchiveWriterHandle,
        session: super::session_search::SessionSearch,
    ) -> std::io::Result<Self> {
        let (queries, query_inbox) = mpsc::channel();
        let (related, related_inbox) = mpsc::channel();
        let (pages, pages_inbox) = mpsc::channel();
        let (search, search_inbox) = mpsc::channel();
        let (smart, smart_inbox) = mpsc::channel();
        let (backfill, backfill_inbox) = mpsc::channel();
        let (outbox, replies) = mpsc::channel();
        let search_latest = Arc::new(AtomicU64::new(0));
        let related_done = Arc::new((Mutex::new(0u64), Condvar::new()));

        let related_outbox = outbox.clone();
        let related_root = root.clone();
        let related_done_worker = Arc::clone(&related_done);
        std::thread::Builder::new()
            .name("moonmail-related".into())
            .spawn(move || {
                run_related(
                    &related_root,
                    &related_inbox,
                    &related_outbox,
                    &related_done_worker,
                );
            })?;

        let pages_outbox = outbox.clone();
        let pages_root = root.clone();
        std::thread::Builder::new()
            .name("moonmail-pages".into())
            .spawn(move || run_pages(&pages_root, &pages_inbox, &pages_outbox))?;

        let query_outbox = outbox.clone();
        let query_root = root.clone();
        std::thread::Builder::new()
            .name("moonmail-queries".into())
            .spawn(move || run_queries(&query_root, &query_inbox, &query_outbox))?;

        let search_session = session.clone();
        let search_outbox = outbox.clone();
        let search_root = root.clone();
        let search_latest_worker = Arc::clone(&search_latest);
        std::thread::Builder::new()
            .name("moonmail-search-reader".into())
            .spawn(move || {
                run_search_reader(
                    &search_root,
                    &search_inbox,
                    &search_outbox,
                    &search_latest_worker,
                    &search_session,
                );
            })?;

        let smart_outbox = outbox.clone();
        let smart_root = root.clone();
        std::thread::Builder::new()
            .name("moonmail-smart-counts".into())
            .spawn(move || run_smart_counts(&smart_root, &smart_inbox, &smart_outbox, &session))?;

        std::thread::Builder::new()
            .name("moonmail-backfill".into())
            .spawn(move || run_backfill(&root, writer, &backfill_inbox, &outbox))?;

        Ok(Self {
            queries,
            related,
            related_done,
            pages,
            search,
            search_latest,
            smart,
            backfill,
            replies,
        })
    }

    /// Briefly wait for `moonmail-related` to complete `generation` so fast
    /// indexed Correspondence queries land on the very first rendered frame.
    pub fn wait_related(&self, generation: u64, timeout: Duration) {
        let (lock, cvar) = &*self.related_done;
        let deadline = Instant::now() + timeout;
        let mut done = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *done < generation {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (next, wait) = cvar
                .wait_timeout(done, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            done = next;
            if wait.timed_out() {
                break;
            }
        }
    }

    /// False once the worker has stopped; the caller then works inline.
    pub fn send(&self, request: Request) -> bool {
        match request {
            Request::Related {
                generation,
                query,
                limit,
            } => self.related.send((generation, query, limit)).is_ok(),
            request => self.queries.send(request).is_ok(),
        }
    }

    /// Read the main list's page on `moonmail-pages`, latest request only.
    pub fn page(&self, generation: u64, query: MailQuery, limit: usize) -> bool {
        self.pages.send((generation, query, limit)).is_ok()
    }

    /// Dispatch an interactive search query to `moonmail-search-reader` with
    /// latest-query-wins cancellation.
    pub fn search(&self, request: SearchRequest) -> bool {
        self.search_latest
            .store(request.generation, Ordering::Release);
        self.search.send(request).is_ok()
    }

    /// Cancel any in-flight search request older than `generation`.
    pub fn cancel_search(&self, generation: u64) {
        self.search_latest.store(generation, Ordering::Release);
    }

    /// Ask the smart counts thread to recompute saved search counts soon.
    pub fn wake_smart_counts(&self) {
        let _ = self.smart.send(());
    }

    /// Ask the List-Id backfill thread to check for newly ingested messages.
    pub fn wake_backfill(&self) {
        let _ = self.backfill.send(());
    }
}

fn open_read_only(root: &Path, what: &str) -> Option<Archive> {
    match Archive::open_read_only(root) {
        Ok(archive) => Some(archive),
        Err(error) => {
            tracing::warn!(%error, worker = what, "query worker could not open read-only archive");
            None
        },
    }
}

/// Main-list pages for background refreshes, latest request only.
fn run_pages(
    root: &Path,
    inbox: &mpsc::Receiver<(u64, MailQuery, usize)>,
    outbox: &mpsc::Sender<Reply>,
) {
    let Some(archive) = open_read_only(root, "pages") else {
        return;
    };
    while let Ok(first) = inbox.recv() {
        let Some((generation, query, limit)) =
            std::iter::once(first).chain(inbox.try_iter()).last()
        else {
            continue;
        };
        let start = Instant::now();
        let result = super::fetch_page(&archive, &query, limit).map_err(|e| e.to_string());
        crate::perf::reader("worker.page", start);
        if outbox.send(Reply::Page { generation, result }).is_err() {
            return;
        }
    }
}

/// Correspondence and Reply Thread pages, latest request only.
fn run_related(
    root: &Path,
    inbox: &mpsc::Receiver<(u64, RelatedQuery, usize)>,
    outbox: &mpsc::Sender<Reply>,
    related_done: &(Mutex<u64>, Condvar),
) {
    let Some(archive) = open_read_only(root, "related") else {
        return;
    };
    while let Ok(first) = inbox.recv() {
        let Some((generation, query, limit)) =
            std::iter::once(first).chain(inbox.try_iter()).last()
        else {
            continue;
        };
        let start = Instant::now();
        let result = archive
            .related_page(&query, limit)
            .map_err(|e| e.to_string());
        crate::perf::reader("worker.related", start);
        if outbox.send(Reply::Related { generation, result }).is_err() {
            return;
        }
        let (lock, cvar) = related_done;
        let mut done = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if generation > *done {
            *done = generation;
        }
        cvar.notify_all();
    }
}

/// Interactive search reader (`moonmail-search-reader`) owning a searchable
/// read-only Archive (`temp.search_matches`) and a read-only `SqliteIndex`.
/// Coalesces rapid typing via latest-query-wins and cancels stale work early.
fn run_search_reader(
    root: &Path,
    inbox: &mpsc::Receiver<SearchRequest>,
    outbox: &mpsc::Sender<Reply>,
    latest: &AtomicU64,
    session: &super::session_search::SessionSearch,
) {
    let mut archive = match Archive::open_read_only_searchable(root) {
        Ok(archive) => archive,
        Err(error) => {
            tracing::warn!(%error, "search reader could not open searchable archive");
            return;
        },
    };
    let search_path = root.join("search.sqlite3");
    let mut index: Option<SqliteIndex> = SqliteIndex::open_read_only(&search_path).ok();

    while let Ok(first) = inbox.recv() {
        let Some(request) = std::iter::once(first).chain(inbox.try_iter()).last() else {
            continue;
        };
        let generation = request.generation;
        if latest.load(Ordering::Acquire) != generation {
            continue;
        }
        if index.is_none() {
            index = SqliteIndex::open_read_only(&search_path).ok();
        }
        let start = Instant::now();
        let result = match &index {
            Some(idx) => archive
                .prepare_predicate_with_session(
                    idx,
                    session.lock().index.as_ref(),
                    &request.predicate,
                )
                .and_then(|()| {
                    if latest.load(Ordering::Acquire) != generation {
                        return Ok(None);
                    }
                    let page = super::fetch_page(&archive, &request.query, request.limit)?;
                    if latest.load(Ordering::Acquire) != generation {
                        return Ok(None);
                    }
                    let scope = archive.count(&request.query, super::mailboxes::COUNT_CAP)?;
                    Ok(Some((page, scope)))
                })
                .map_err(|error| format!("{error:#}")),
            None => Err("Index is starting".into()),
        };
        crate::perf::reader("worker.search", start);
        match result {
            Ok(Some(found)) => {
                if outbox
                    .send(Reply::Search {
                        generation,
                        retarget_reader: request.retarget_reader,
                        result: Ok(found),
                    })
                    .is_err()
                {
                    return;
                }
            },
            Ok(None) => {},
            Err(error) => {
                if outbox
                    .send(Reply::Search {
                        generation,
                        retarget_reader: request.retarget_reader,
                        result: Err(error),
                    })
                    .is_err()
                {
                    return;
                }
            },
        }
    }
}

/// Sidebar folder counts and list scope counts, strictly read-only.
fn run_queries(root: &Path, inbox: &mpsc::Receiver<Request>, outbox: &mpsc::Sender<Reply>) {
    let Some(archive) = open_read_only(root, "queries") else {
        return;
    };
    while let Ok(first) = inbox.recv() {
        // Only the latest request matters: rapid clicks coalesce.
        let counts = std::iter::once(first)
            .chain(inbox.try_iter())
            .filter_map(|request| match request {
                Request::Counts(request) => Some(request),
                // `Worker::send` routes these to the related thread.
                Request::Related { .. } => None,
            })
            .last();
        if let Some(request) = counts {
            let start = Instant::now();
            let result = archive.mailboxes().map_err(|e| e.to_string());
            crate::perf::reader("worker.folders", start);
            let generation = request.generation;
            if outbox.send(Reply::Folders { generation, result }).is_err() {
                return;
            }
            let start = Instant::now();
            let result =
                count(&archive, &request.query, request.flagged).map_err(|e| e.to_string());
            crate::perf::reader("worker.counts", start);
            let generation = request.generation;
            let scope = request.scope;
            if outbox
                .send(Reply::Counts {
                    generation,
                    scope,
                    result,
                })
                .is_err()
            {
                return;
            }
        }
    }
}

/// Saved search counts on a dedicated read-only searchable Archive + read-only SqliteIndex.
fn run_smart_counts(
    root: &Path,
    inbox: &mpsc::Receiver<()>,
    outbox: &mpsc::Sender<Reply>,
    session: &super::session_search::SessionSearch,
) {
    let mut archive = match Archive::open_read_only_searchable(root) {
        Ok(archive) => archive,
        Err(error) => {
            tracing::warn!(%error, "smart counts worker could not open searchable archive");
            return;
        },
    };
    let search_path = root.join("search.sqlite3");
    let mut index: Option<SqliteIndex> = SqliteIndex::open_read_only(&search_path).ok();
    let mut last_sent: Option<Vec<(i64, ScopeCount)>> = None;

    loop {
        if index.is_none() {
            index = SqliteIndex::open_read_only(&search_path).ok();
        }
        if let Some(index) = &index {
            let start = Instant::now();
            match compute_smart_counts(&mut archive, index, session.lock().index.as_ref()) {
                Ok(counts) => {
                    crate::perf::record("worker.smart_counts", start);
                    if last_sent.as_ref() != Some(&counts) {
                        last_sent = Some(counts.clone());
                        if outbox.send(Reply::SmartCounts(counts)).is_err() {
                            return;
                        }
                    }
                },
                Err(error) => {
                    tracing::warn!(%error, "smart mailbox counts failed");
                },
            }
        }
        match inbox.recv_timeout(SMART_INTERVAL) {
            Ok(()) => {
                // Drain coalesced wake signals.
                for _ in inbox.try_iter() {}
            },
            Err(RecvTimeoutError::Timeout) => {},
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

pub(super) fn compute_smart_counts(
    archive: &mut Archive,
    index: &SqliteIndex,
    session: Option<&SqliteIndex>,
) -> moonmail_store::Result<Vec<(i64, ScopeCount)>> {
    let mut counts = Vec::new();
    for saved in archive.saved_searches()? {
        let counted = archive
            .resolve_search(saved.id)
            .map_err(anyhow::Error::from)
            .and_then(|(_, predicate)| {
                Ok(archive.count_predicate_with_session(
                    index,
                    session,
                    &predicate,
                    super::mailboxes::COUNT_CAP,
                )?)
            });
        match counted {
            Ok(count) => counts.push((saved.id, count)),
            Err(error) => tracing::warn!(search = saved.id, %error, "smart mailbox count"),
        }
    }
    Ok(counts)
}

/// Dedicated `BackfillWorker` thread for List-Id backfill.
fn run_backfill(
    root: &Path,
    writer: ArchiveWriterHandle,
    inbox: &mpsc::Receiver<()>,
    outbox: &mpsc::Sender<Reply>,
) {
    let Some(reader) = open_read_only(root, "backfill") else {
        return;
    };
    let blobs = FileBlobs::new(root);
    let mut active = true;

    loop {
        let timeout = if active {
            BACKFILL_PAUSE
        } else {
            BACKFILL_IDLE_POLL
        };
        match inbox.recv_timeout(timeout) {
            Ok(()) => {
                for _ in inbox.try_iter() {}
                active = true;
            },
            Err(RecvTimeoutError::Timeout) => {},
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if !active {
            continue;
        }
        match backfill_lists_via_writer(&reader, &writer, &blobs) {
            Ok(true) => {
                if outbox.send(Reply::ListsBackfilled).is_err() {
                    return;
                }
            },
            Ok(false) => active = false,
            Err(error) => {
                tracing::warn!(%error, "List-Id backfill paused after error");
                active = false;
            },
        }
    }
}

pub(super) fn count(
    archive: &Archive,
    query: &MailQuery,
    flagged: bool,
) -> moonmail_store::Result<Counts> {
    let cap = super::mailboxes::COUNT_CAP;
    let all_query = MailQuery::default();
    let all = archive.count(&all_query, cap)?;
    // Search scope counts require `temp.search_matches` and come from `moonmail-search-reader`.
    let scope = if query.search_matches {
        None
    } else if query == &all_query {
        Some(all)
    } else {
        Some(archive.count(query, cap)?)
    };
    Ok(Counts {
        scope,
        all,
        flagged: if flagged {
            archive.count(
                &MailQuery {
                    filter: ViewFilter::Starred,
                    ..MailQuery::default()
                },
                cap,
            )?
        } else {
            ScopeCount::default()
        },
        inbox_unread: archive.unified_inbox_unread()?,
    })
}

/// Read pending List-Id work via `reader`, inspect blobs off-DB, and commit via `writer` (`write_low`).
pub(super) fn backfill_lists_via_writer(
    reader: &Archive,
    writer: &ArchiveWriterHandle,
    blobs: &FileBlobs,
) -> moonmail_store::Result<bool> {
    let start = Instant::now();
    let work = reader.list_backfill_work(BACKFILL_BATCH)?;
    if work.is_empty() {
        return Ok(false);
    }
    let mut batch = Vec::with_capacity(work.len());
    // Ids come in order, so recording a prefix never skips a message.
    for (id, blob) in work {
        if !batch.is_empty() && start.elapsed() >= BACKFILL_BUDGET {
            break;
        }
        // A missing or unreadable blob has no List-Id to offer; record that
        // rather than stall the pass on it forever.
        let list = match BlobStore::get(blobs, &blob) {
            Ok(raw) => moonmail_store::extract_list_id(&raw),
            Err(error) => {
                tracing::warn!(message_id = id.0, %error, "List-Id backfill skipped");
                None
            },
        };
        batch.push((id, list));
    }
    writer.write_low_labeled("list_backfill", move |archive| {
        archive.record_list_backfill(&batch)
    })?;
    crate::perf::record("worker.list_backfill", start);
    Ok(true)
}
