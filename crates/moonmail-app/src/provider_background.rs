//! Display-only queries on connection-owning workers. List counts, sidebar
//! folder counts, the Correspondence page and the List-Id backfill can each
//! take hundreds of milliseconds on a large archive; they run here so
//! selecting a message never waits for them. Correspondence has a thread of
//! its own so it never queues behind a count. Results reach the provider on
//! its next tick.
use {
    moonmail_core::{
        BlobStore, MailQuery, MailRepository, Mailbox, RelatedPage, RelatedQuery, ViewFilter,
    },
    moonmail_store::{Archive, FileBlobs, ScopeCount},
    std::{
        path::PathBuf,
        sync::mpsc::{self, RecvTimeoutError},
        time::{Duration, Instant},
    },
};

/// Pause between List-Id backfill batches. Each batch's commit looks like an
/// outside change to the provider, which refreshes the window, so batches
/// stay rare; a request still wakes the worker at once.
const BACKFILL_PAUSE: Duration = Duration::from_secs(1);
/// Time spent reading blobs per batch, so a waiting request is not delayed long.
const BACKFILL_BUDGET: Duration = Duration::from_millis(250);
/// Most messages considered per batch.
const BACKFILL_BATCH: usize = 500;

pub(super) struct CountRequest {
    pub generation: u64,
    pub scope: u64,
    pub query: MailQuery,
    pub predicate: Option<moonmail_core::MailPredicate>,
    pub flagged: bool,
}

#[derive(Default)]
pub(super) struct Counts {
    pub inbox: u64,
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
        scope: u64,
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
    /// Another List-Id backfill batch was recorded.
    ListsBackfilled,
}

pub(super) struct Worker {
    queries: mpsc::Sender<Request>,
    related: mpsc::Sender<(u64, RelatedQuery)>,
    pub replies: mpsc::Receiver<Reply>,
}

impl Worker {
    pub fn start(root: PathBuf) -> std::io::Result<Self> {
        let (queries, query_inbox) = mpsc::channel();
        let (related, related_inbox) = mpsc::channel();
        let (outbox, replies) = mpsc::channel();
        let related_outbox = outbox.clone();
        let related_root = root.clone();
        std::thread::Builder::new()
            .name("moonmail-related".into())
            .spawn(move || run_related(&related_root, &related_inbox, &related_outbox))?;
        std::thread::Builder::new()
            .name("moonmail-queries".into())
            .spawn(move || run(&root, &query_inbox, &outbox))?;
        Ok(Self {
            queries,
            related,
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
}

fn open(root: &PathBuf, what: &str) -> Option<Archive> {
    match Archive::open(root) {
        Ok(archive) => Some(archive),
        Err(error) => {
            tracing::warn!(%error, worker = what, "query worker could not open the archive");
            None
        },
    }
}

/// Correspondence and Reply Thread pages, latest request only.
fn run_related(
    root: &PathBuf,
    inbox: &mpsc::Receiver<(u64, RelatedQuery)>,
    outbox: &mpsc::Sender<Reply>,
) {
    let Some(archive) = open(root, "related") else {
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

fn run(root: &PathBuf, inbox: &mpsc::Receiver<Request>, outbox: &mpsc::Sender<Reply>) {
    let Some(mut archive) = open(root, "queries") else {
        return;
    };
    let blobs = FileBlobs::new(root);
    let mut backfill = true;
    loop {
        let first = if backfill {
            match inbox.recv_timeout(BACKFILL_PAUSE) {
                Ok(request) => Some(request),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match inbox.recv() {
                Ok(request) => Some(request),
                Err(_) => return,
            }
        };
        // Only the latest request matters: rapid clicks coalesce.
        let counts = first
            .into_iter()
            .chain(inbox.try_iter())
            .filter_map(|request| match request {
                Request::Counts(request) => Some(request),
                // `Worker::send` routes these to the related thread.
                Request::Related { .. } => None,
            })
            .last();
        let idle = counts.is_none();
        if let Some(request) = counts {
            let start = Instant::now();
            let result = archive.mailboxes().map_err(|e| e.to_string());
            crate::perf::record("worker.folders", start);
            let generation = request.generation;
            if outbox.send(Reply::Folders { generation, result }).is_err() {
                return;
            }
            let start = Instant::now();
            let result = (|| -> anyhow::Result<Counts> {
                // Search matches live in connection-local temporary tables.
                if let Some(predicate) = &request.predicate {
                    let index = moonmail_search::SqliteIndex::open(root.join("search.sqlite3"))?;
                    archive.prepare_predicate(&index, predicate)?;
                }
                Ok(count(&archive, &request.query, request.flagged)?)
            })()
            .map_err(|error| error.to_string());
            crate::perf::record("worker.counts", start);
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
        if backfill && idle {
            match backfill_lists(&mut archive, &blobs) {
                Ok(true) => {
                    if outbox.send(Reply::ListsBackfilled).is_err() {
                        return;
                    }
                },
                Ok(false) => backfill = false,
                Err(error) => {
                    tracing::warn!(%error, "List-Id backfill stopped");
                    backfill = false;
                },
            }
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
    let scope = if query == &all_query {
        all
    } else {
        archive.count(query, cap)?
    };
    Ok(Counts {
        inbox: archive.unified_inbox_unread()?,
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
    })
}

/// Index List-Id for messages stored before it existed, one bounded batch.
/// Returns false when nothing is left.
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
    archive.record_list_backfill(&batch)?;
    crate::perf::record("worker.list_backfill", start);
    Ok(true)
}
