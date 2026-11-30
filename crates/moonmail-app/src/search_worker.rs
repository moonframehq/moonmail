//! Dedicated background FTS5 indexer thread.
//!
//! Owns the single read-write [`SqliteIndex`] connection for `search.sqlite3`,
//! reads pending journal rows from `archive.sqlite3` via a read-only handle,
//! extracts attachment filenames from `FileBlobs`, commits bounded batches to
//! `search.sqlite3`, and acknowledges the cursor.
use {
    moonmail_core::{BlobStore, IndexChange, SearchIndex},
    moonmail_search::SqliteIndex,
    moonmail_store::{Archive, ArchiveWriterHandle, FileBlobs},
    std::{
        path::{Path, PathBuf},
        sync::mpsc::{self, RecvTimeoutError},
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    },
};

const IDLE_POLL: Duration = Duration::from_millis(500);
const ERROR_PAUSE: Duration = Duration::from_secs(2);
const BATCH_LIMIT: usize = 100;

enum Command {
    Wake,
    Stop,
}

pub enum IndexerEvent {
    /// One or more batches were committed to `search.sqlite3` and acknowledged.
    Indexed,
    Error(String),
}

pub struct SearchIndexer {
    commands: mpsc::Sender<Command>,
    pub events: mpsc::Receiver<IndexerEvent>,
    worker: Option<JoinHandle<()>>,
}

impl SearchIndexer {
    pub fn start(root: PathBuf, writer: ArchiveWriterHandle) -> std::io::Result<Self> {
        let (commands, inbox) = mpsc::channel();
        let (outbox, events) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("moonmail-search-index".into())
            .spawn(move || run(&root, writer, &inbox, &outbox))?;
        Ok(Self {
            commands,
            events,
            worker: Some(worker),
        })
    }

    pub fn wake(&self) {
        let _ = self.commands.send(Command::Wake);
    }

    /// Signal stop and detach the indexer thread so interactive app quit
    /// (Cmd-Q) never waits for an in-flight 256-blob FTS5 batch.
    pub fn stop_and_detach(&mut self) {
        let _ = self.commands.send(Command::Stop);
        let _ = self.worker.take();
    }
}

impl Drop for SearchIndexer {
    fn drop(&mut self) {
        self.stop_and_detach();
    }
}

fn should_stop(inbox: &mpsc::Receiver<Command>) -> bool {
    let mut stop = false;
    for cmd in inbox.try_iter() {
        if matches!(cmd, Command::Stop) {
            stop = true;
        }
    }
    stop
}

fn wait_for_work(inbox: &mpsc::Receiver<Command>, timeout: Duration) -> bool {
    match inbox.recv_timeout(timeout) {
        Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => false,
        Ok(Command::Wake) => !should_stop(inbox),
        Err(RecvTimeoutError::Timeout) => true,
    }
}

fn index_one_batch(
    reader: &Archive,
    writer: &ArchiveWriterHandle,
    blobs: &FileBlobs,
    index: &mut SqliteIndex,
    inbox: &mpsc::Receiver<Command>,
) -> anyhow::Result<bool> {
    let start = Instant::now();
    let mut work = reader.index_work(BATCH_LIMIT)?;
    for entry in &mut work {
        if should_stop(inbox) {
            return Ok(false);
        }
        let raw = blobs.get(&entry.blob)?;
        match moonmail_mime::attachment_filenames(&raw) {
            Ok(names) => entry.document.filenames = names.join("\n"),
            Err(error) => {
                tracing::warn!(message_id = entry.id.0, %error, "Attachment names unavailable");
            },
        }
    }
    if should_stop(inbox) {
        return Ok(false);
    }
    let Some(last) = work.last() else {
        return Ok(false);
    };
    index.apply(
        &work
            .iter()
            .map(|entry| IndexChange::Upsert(entry.id, &entry.document))
            .collect::<Vec<_>>(),
    )?;
    let sequence = last.sequence;
    writer.write_low_labeled("search_index_ack", move |archive| {
        archive.acknowledge_index(sequence)
    })?;
    crate::perf::record("worker.search_index", start);
    Ok(true)
}

fn run(
    root: &Path,
    writer: ArchiveWriterHandle,
    inbox: &mpsc::Receiver<Command>,
    outbox: &mpsc::Sender<IndexerEvent>,
) {
    let reader = match Archive::open_read_only(root) {
        Ok(archive) => archive,
        Err(error) => {
            tracing::warn!(%error, "search indexer could not open read-only archive");
            let _ = outbox.send(IndexerEvent::Error(format!("{error:#}")));
            return;
        },
    };
    let search_path = root.join("search.sqlite3");
    if !search_path.exists()
        && let Err(error) = writer.write_low_labeled("reset_index", |archive| archive.reset_index())
    {
        tracing::warn!(%error, "search indexer could not reset search cursor");
        let _ = outbox.send(IndexerEvent::Error(format!("{error:#}")));
        return;
    }
    let mut index = match SqliteIndex::open(&search_path) {
        Ok(index) => index,
        Err(error) => {
            tracing::warn!(%error, "search indexer could not open search.sqlite3");
            let _ = outbox.send(IndexerEvent::Error(format!("{error:#}")));
            return;
        },
    };
    let blobs = FileBlobs::new(root);
    let mut dirty = false;

    loop {
        if should_stop(inbox) {
            break;
        }
        match index_one_batch(&reader, &writer, &blobs, &mut index, inbox) {
            Ok(true) => {
                dirty = true;
                // Keep draining bounded batches while work remains.
                continue;
            },
            Ok(false) => {
                if dirty {
                    dirty = false;
                    if let Err(error) = index.wal_checkpoint_passive() {
                        tracing::warn!(%error, "search index passive WAL checkpoint failed");
                    }
                    if outbox.send(IndexerEvent::Indexed).is_err() {
                        break;
                    }
                }
                if !wait_for_work(inbox, IDLE_POLL) {
                    break;
                }
            },
            Err(error) => {
                tracing::warn!(%error, "search index batch failed");
                if outbox
                    .send(IndexerEvent::Error(format!("{error:#}")))
                    .is_err()
                {
                    break;
                }
                if !wait_for_work(inbox, ERROR_PAUSE) {
                    break;
                }
            },
        }
    }

    if let Err(error) = index.wal_checkpoint_truncate_nowait() {
        tracing::warn!(%error, "search index shutdown WAL checkpoint failed");
    }
}
