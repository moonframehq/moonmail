//! Dedicated read-only message reader worker (`moonmail-reader`).
//!
//! Owns its own pure read-only [`Archive`] (`SQLITE_OPEN_READ_ONLY`,
//! `PRAGMA query_only = ON`) and [`FileBlobs`] handle so selecting a message
//! never blocks `provider:mail` on body queries, blob reads/SHA-256 checks,
//! MIME inspection, CID image decoding, link extraction, or HTML/native
//! rendering.
//!
//! Rapid selection changes coalesce via latest-selection-wins: queued requests
//! are drained to the newest entry and in-flight work checks a shared
//! [`AtomicU64`] generation between expensive stages to abort stale loads early.

use {
    crate::{
        fonts::ReaderFont,
        page,
        reader_backend::{Native, NativePages, ReaderBackend, Renderer, WebKit},
        reader_calendar, reader_highlight,
        reader_message::{self, ReaderMessage},
        reader_resources::{self, ReaderLinks},
    },
    moonmail_core::{BlobStore, MailDetail, MailRepository, MessageId},
    moonmail_store::{Archive, FileBlobs},
    std::{
        collections::HashMap,
        path::{Path, PathBuf},
        sync::{
            Arc, Condvar, Mutex,
            atomic::{AtomicU64, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    },
};

pub(crate) struct ReaderRequest {
    pub generation: u64,
    pub id: MessageId,
    pub renderer: Renderer,
    pub font: ReaderFont,
    pub reader_dir: Option<PathBuf>,
    pub revision: u64,
    pub search_terms: Vec<String>,
}

pub(crate) enum PreparedDocument {
    Native(NativePages),
    Webkit { plain_url: String, html_url: String },
}

pub(crate) struct LoadedMessage {
    pub detail: MailDetail,
    pub links: ReaderLinks,
    pub original: Option<Arc<[u8]>>,
    pub inspection: Result<ReaderMessage, String>,
    pub document: PreparedDocument,
    pub revision: u64,
}

pub(crate) struct ReaderReply {
    pub generation: u64,
    pub result: Result<LoadedMessage, String>,
}

pub(crate) struct ReaderWorker {
    requests: mpsc::Sender<ReaderRequest>,
    latest: Arc<AtomicU64>,
    done: Arc<(Mutex<u64>, Condvar)>,
    pub replies: mpsc::Receiver<ReaderReply>,
}

impl ReaderWorker {
    pub fn start(root: PathBuf) -> std::io::Result<Self> {
        let (requests, inbox) = mpsc::channel();
        let (outbox, replies) = mpsc::channel();
        let latest = Arc::new(AtomicU64::new(0));
        let done = Arc::new((Mutex::new(0u64), Condvar::new()));
        let worker_latest = Arc::clone(&latest);
        let worker_done = Arc::clone(&done);
        std::thread::Builder::new()
            .name("moonmail-reader".into())
            .spawn(move || run(&root, &inbox, &outbox, &worker_latest, &worker_done))?;
        Ok(Self {
            requests,
            latest,
            done,
            replies,
        })
    }

    pub fn request(&self, request: ReaderRequest) -> bool {
        self.latest.store(request.generation, Ordering::Release);
        self.requests.send(request).is_ok()
    }

    pub fn wait_generation(&self, generation: u64, timeout: Duration) {
        let (lock, cvar) = &*self.done;
        let deadline = Instant::now() + timeout;
        let mut completed = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *completed < generation {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (next, wait) = cvar
                .wait_timeout(completed, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            completed = next;
            if wait.timed_out() {
                break;
            }
        }
    }

    pub fn cancel(&self, generation: u64) {
        self.latest.store(generation, Ordering::Release);
    }
}

fn run(
    root: &Path,
    inbox: &mpsc::Receiver<ReaderRequest>,
    outbox: &mpsc::Sender<ReaderReply>,
    latest: &AtomicU64,
    done: &(Mutex<u64>, Condvar),
) {
    let archive = match Archive::open_read_only(root) {
        Ok(archive) => archive,
        Err(error) => {
            tracing::warn!(%error, "reader worker could not open read-only archive");
            return;
        },
    };
    let blobs = FileBlobs::new(root);

    while let Ok(first) = inbox.recv() {
        let Some(request) = std::iter::once(first).chain(inbox.try_iter()).last() else {
            continue;
        };
        let generation = request.generation;
        if latest.load(Ordering::Acquire) != generation {
            continue;
        }
        let start = Instant::now();
        let outcome = load_message(root, &archive, &blobs, &request, latest);
        crate::perf::record("worker.reader", start);
        if let Some(result) = outcome {
            if outbox.send(ReaderReply { generation, result }).is_err() {
                return;
            }
            let (lock, cvar) = done;
            let mut completed = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if generation > *completed {
                *completed = generation;
            }
            cvar.notify_all();
        }
    }
}

/// Load, inspect, and render one message off `provider:mail`. Returns `None`
/// when a newer click superseded `request.generation` mid-flight.
fn load_message(
    root: &Path,
    archive: &Archive,
    blobs: &FileBlobs,
    request: &ReaderRequest,
    latest: &AtomicU64,
) -> Option<Result<LoadedMessage, String>> {
    let stale = || latest.load(Ordering::Acquire) != request.generation;

    let detail_start = Instant::now();
    let detail = match archive.detail(request.id) {
        Ok(detail) => detail,
        Err(error) => return Some(Err(format!("{error:#}"))),
    };
    crate::perf::reader("reader.detail", detail_start);
    if stale() {
        return None;
    }

    let links = match reader_resources::links(&detail.text, detail.html.as_deref()) {
        Ok(links) => links,
        Err(error) => return Some(Err(format!("{error:#}"))),
    };
    if stale() {
        return None;
    }

    let outgoing = archive.in_outgoing_mailbox(request.id);
    let raw: Result<Arc<[u8]>, String> = blobs
        .get(&detail.blob)
        .map(Arc::from)
        .map_err(|error| format!("{error:#}"));
    if stale() {
        return None;
    }

    let original = raw.as_ref().ok().cloned();
    let cid = detail
        .html
        .as_deref()
        .is_some_and(|html| html.to_ascii_lowercase().contains("cid:"));
    let trusted_auth = archive
        .message_account(request.id)
        .ok()
        .map(|account| reader_message::trusted_auth_domains(root, &account))
        .unwrap_or_default();
    let inspection = match (&raw, outgoing) {
        (Ok(bytes), Ok(outgoing)) => reader_message::read(bytes, outgoing, cid, &trusted_auth)
            .map_err(|error| format!("{error:#}")),
        (Err(error), _) => Err(error.clone()),
        (_, Err(error)) => Err(format!("{error:#}")),
    };
    if stale() {
        return None;
    }

    let embedded: Arc<HashMap<String, String>> = inspection
        .as_ref()
        .map(|message| Arc::new(message.images.resources.clone()))
        .unwrap_or_default();
    let remote: Arc<HashMap<String, String>> = Arc::default();

    let rich = detail
        .html
        .as_deref()
        .map(|html| page::sanitize_images(html, embedded, remote));

    let empty_message = ReaderMessage::default();
    let message = inspection.as_ref().unwrap_or(&empty_message);
    let card = message
        .event
        .as_ref()
        .map(reader_calendar::card)
        .unwrap_or_default();
    let compose = |body: String, is_rich: bool| {
        let body = reader_highlight::highlight(&body, &request.search_terms);
        format!(
            "{card}{body}{}",
            reader_message::attached_fragment(&message.attached, is_rich)
        )
    };
    let plain_is_text =
        request.search_terms.is_empty() && card.is_empty() && message.attached.is_empty();
    let plain_fragment = compose(page::plain_fragment(&detail.text), false);
    let rich_fragment = rich.map(|html| compose(html, true));
    if stale() {
        return None;
    }

    let document = match build_document(
        request,
        &detail.text,
        &plain_fragment,
        rich_fragment.as_deref(),
        plain_is_text,
    ) {
        Ok(document) => document,
        Err(error) => return Some(Err(error)),
    };
    if stale() {
        return None;
    }

    Some(Ok(LoadedMessage {
        detail,
        links,
        original,
        inspection,
        document,
        revision: request.revision,
    }))
}

fn build_document(
    request: &ReaderRequest,
    raw_plain: &str,
    plain_fragment: &str,
    rich_fragment: Option<&str>,
    plain_is_text: bool,
) -> Result<PreparedDocument, String> {
    let font = &request.font;
    match request.renderer {
        Renderer::Native => {
            let plain = if plain_is_text {
                Native.plain(raw_plain, font)
            } else {
                Native.prepare(plain_fragment, font)
            }
            .map_err(|error| error.to_string())?;
            let rich = rich_fragment
                .map(|fragment| Native.prepare(fragment, font))
                .transpose()
                .map_err(|error| error.to_string())?
                .map(Into::into);
            Ok(PreparedDocument::Native(NativePages {
                revision: request.revision,
                plain: Some(plain.into()),
                rich,
            }))
        },
        Renderer::Webkit => {
            let Some(directory) = request.reader_dir.as_deref() else {
                return Err("Reader directory is missing".into());
            };
            let web = |alternative| WebKit {
                directory,
                alternative,
                revision: request.revision,
            };
            let plain_url = web("plain")
                .prepare(plain_fragment, font)
                .map_err(|error| error.to_string())?;
            let html_url = rich_fragment
                .map(|fragment| web("message").prepare(fragment, font))
                .transpose()
                .map_err(|error| error.to_string())?
                .unwrap_or_default();
            Ok(PreparedDocument::Webkit {
                plain_url,
                html_url,
            })
        },
    }
}
