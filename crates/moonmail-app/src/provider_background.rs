//! Display-only queries, smart mailbox counts, and List-Id backfills on
//! dedicated connection-owning workers.
//!
//! - `moonmail-queries` owns a pure read-only [`Archive`] for folder and scope counts.
//! - `moonmail-related` owns a pure read-only [`Archive`] for Correspondence and Reply Thread pages.
//! - `moonmail-smart-counts` owns a searchable read-only [`Archive`] + read-only [`SqliteIndex`]
//!   for saved search counts, publishing updates only on change.
//! - `moonmail-backfill` (`BackfillWorker`) owns its own thread for List-Id backfill so counts
//!   and navigation never queue behind blob scans or backfill commits.
use {
    moonmail_core::{
        BlobStore, MailQuery, MailRepository, Mailbox, RelatedPage, RelatedQuery, ViewFilter,
    },
    moonmail_search::SqliteIndex,
    moonmail_store::{Archive, FileBlobs, ScopeCount},
    std::{
        path::{Path, PathBuf},
        sync::mpsc::{self, RecvTimeoutError},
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
    pub query: MailQuery,
    pub flagged: bool,
}

#[derive(Default)]
pub(super) struct Counts {
    pub scope: ScopeCount,
    pub all: ScopeCount,
    pub flagged: ScopeCount,
}

pub(super) enum Request {
    Counts(CountRequest),
    Related {
        generation: u64,
        query: RelatedQuery,
    },
}

pub(super) enum Reply {
    Counts {
        generation: u64,
        result: Result<Counts, String>,
    },
    Related {
        generation: u64,
        result: Result<RelatedPage, String>,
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
    related: mpsc::Sender<(u64, RelatedQuery)>,
    smart: mpsc::Sender<()>,
    backfill: mpsc::Sender<()>,
    pub replies: mpsc::Receiver<Reply>,
}

impl Worker {
    pub fn start(root: PathBuf) -> std::io::Result<Self> {
        let (queries, query_inbox) = mpsc::channel();
        let (related, related_inbox) = mpsc::channel();
        let (smart, smart_inbox) = mpsc::channel();
        let (backfill, backfill_inbox) = mpsc::channel();
        let (outbox, replies) = mpsc::channel();

        let related_outbox = outbox.clone();
        let related_root = root.clone();
        std::thread::Builder::new()
            .name("moonmail-related".into())
            .spawn(move || run_related(&related_root, &related_inbox, &related_outbox))?;

        let query_outbox = outbox.clone();
        let query_root = root.clone();
        std::thread::Builder::new()
            .name("moonmail-queries".into())
            .spawn(move || run_queries(&query_root, &query_inbox, &query_outbox))?;

        let smart_outbox = outbox.clone();
        let smart_root = root.clone();
        std::thread::Builder::new()
            .name("moonmail-smart-counts".into())
            .spawn(move || run_smart_counts(&smart_root, &smart_inbox, &smart_outbox))?;

        std::thread::Builder::new()
            .name("moonmail-backfill".into())
            .spawn(move || run_backfill(&root, &backfill_inbox, &outbox))?;

        Ok(Self {
            queries,
            related,
            smart,
            backfill,
            replies,
        })
    }

    /// False once the worker has stopped; the caller then works inline.
    pub fn send(&self, request: Request) -> bool {
        match request {
            Request::Related { generation, query } => {
                self.related.send((generation, query)).is_ok()
            },
            request => self.queries.send(request).is_ok(),
        }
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

/// Correspondence and Reply Thread pages, latest request only.
fn run_related(
    root: &Path,
    inbox: &mpsc::Receiver<(u64, RelatedQuery)>,
    outbox: &mpsc::Sender<Reply>,
) {
    let Some(archive) = open_read_only(root, "related") else {
        return;
    };
    while let Ok(first) = inbox.recv() {
        let Some((generation, query)) = std::iter::once(first).chain(inbox.try_iter()).last()
        else {
            continue;
        };
        let start = Instant::now();
        let result = archive.related_page(&query, 50).map_err(|e| e.to_string());
        crate::perf::record("worker.related", start);
        if outbox.send(Reply::Related { generation, result }).is_err() {
            return;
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
            crate::perf::record("worker.folders", start);
            let generation = request.generation;
            if outbox.send(Reply::Folders { generation, result }).is_err() {
                return;
            }
            let start = Instant::now();
            let result =
                count(&archive, &request.query, request.flagged).map_err(|e| e.to_string());
            crate::perf::record("worker.counts", start);
            let generation = request.generation;
            if outbox.send(Reply::Counts { generation, result }).is_err() {
                return;
            }
        }
    }
}

/// Saved search counts on a dedicated read-only searchable Archive + read-only SqliteIndex.
fn run_smart_counts(root: &Path, inbox: &mpsc::Receiver<()>, outbox: &mpsc::Sender<Reply>) {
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
            match compute_smart_counts(&mut archive, index) {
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
) -> moonmail_store::Result<Vec<(i64, ScopeCount)>> {
    let mut counts = Vec::new();
    for saved in archive.saved_searches()? {
        let counted = archive
            .resolve_search(saved.id)
            .map_err(anyhow::Error::from)
            .and_then(|(_, predicate)| {
                Ok(archive.count_predicate(index, &predicate, super::mailboxes::COUNT_CAP)?)
            });
        match counted {
            Ok(count) => counts.push((saved.id, count)),
            Err(error) => tracing::warn!(search = saved.id, %error, "smart mailbox count"),
        }
    }
    Ok(counts)
}

/// Dedicated `BackfillWorker` thread for List-Id backfill.
fn run_backfill(root: &Path, inbox: &mpsc::Receiver<()>, outbox: &mpsc::Sender<Reply>) {
    let Some(reader) = open_read_only(root, "backfill") else {
        return;
    };
    let mut writer = match Archive::open(root) {
        Ok(archive) => archive,
        Err(error) => {
            tracing::warn!(%error, "backfill worker could not open archive");
            return;
        },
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
        match backfill_lists_split(&reader, &mut writer, &blobs) {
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

fn count(archive: &Archive, query: &MailQuery, flagged: bool) -> moonmail_store::Result<Counts> {
    let cap = super::mailboxes::COUNT_CAP;
    Ok(Counts {
        scope: archive.count(query, cap)?,
        all: archive.count(&MailQuery::default(), cap)?,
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
    })
}

/// Read pending List-Id work via `reader`, inspect blobs off-DB, and commit via `writer`.
fn backfill_lists_split(
    reader: &Archive,
    writer: &mut Archive,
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
    writer.record_list_backfill(&batch)?;
    crate::perf::record("worker.list_backfill", start);
    Ok(true)
}

/// Index List-Id for messages stored before it existed, one bounded batch.
/// Returns false when nothing is left. Used by synchronous tests.
pub(super) fn backfill_lists(
    archive: &mut Archive,
    blobs: &FileBlobs,
) -> moonmail_store::Result<bool> {
    let start = Instant::now();
    let work = archive.list_backfill_work(BACKFILL_BATCH)?;
    if work.is_empty() {
        return Ok(false);
    }
    let mut batch = Vec::with_capacity(work.len());
    for (id, blob) in work {
        if !batch.is_empty() && start.elapsed() >= BACKFILL_BUDGET {
            break;
        }
        let list = match BlobStore::get(blobs, &blob) {
            Ok(raw) => moonmail_store::extract_list_id(&raw),
            Err(error) => {
                tracing::warn!(message_id = id.0, %error, "List-Id backfill skipped");
                None
            },
        };
        batch.push((id, list));
    }
    archive.record_list_backfill(&batch)?;
    crate::perf::record("worker.list_backfill", start);
    Ok(true)
}
