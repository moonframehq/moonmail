//! Single prioritized writer thread for `archive.sqlite3`.
//!
//! Inside a running application process, [`ArchiveWriter`] owns the sole
//! read-write [`Archive`] connection so in-process threads never contend on
//! SQLite's write lock. Interactive mutations run on the `write_high` lane,
//! which always drains ahead of background `write_low` batches.
//!
//! Every committed write increments a monotonic [`AtomicU64`] generation and
//! notifies registered commit subscribers. Between idle/low-batch boundaries
//! the writer runs non-blocking `PRAGMA wal_checkpoint(PASSIVE)`, and on clean
//! shutdown it runs `PRAGMA wal_checkpoint(TRUNCATE)`.
use {
    crate::{Archive, Error, Result, WalCheckpoint},
    std::{
        collections::VecDeque,
        path::{Path, PathBuf},
        sync::{
            Arc, Condvar, Mutex,
            atomic::{AtomicU64, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    },
};

/// Warn if a high-priority interactive write (queue + execution) exceeds this.
const HIGH_WARN_THRESHOLD: Duration = Duration::from_millis(25);
/// Warn if a low-priority background batch execution exceeds this.
const LOW_WARN_THRESHOLD: Duration = Duration::from_millis(50);
/// Wait this long after going idle before running a passive WAL checkpoint.
const IDLE_CHECKPOINT_DELAY: Duration = Duration::from_millis(100);
/// Inspect the WAL file size on every low-lane commit (`stat` ~1 µs) so even
/// multi-message low batches cannot grow the WAL unchecked before checkpointing.
const WAL_STAT_INTERVAL_COMMITS: u64 = 1;
/// Trigger a passive WAL checkpoint once the WAL file reaches this size (3 MiB),
/// keeping WAL growth bounded well below 8 MiB without checkpointing on tiny
/// flag-toggle commits.
const WAL_CHECKPOINT_BYTES: u64 = 3 * 1024 * 1024;
/// Fallback commit threshold when the database has no file path (e.g. in-memory).
const CHECKPOINT_EVERY_COMMITS: u64 = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Priority {
    High,
    Low,
}

type TaskFn = Box<dyn FnOnce(&mut Archive, &State) -> bool + Send>;

struct Task {
    label: &'static str,
    enqueued: Instant,
    /// Returns true if the operation committed (`Ok`), advancing the generation
    /// and notifying subscribers before replying to the caller.
    run: TaskFn,
}

struct Queues {
    high: VecDeque<Task>,
    low: VecDeque<Task>,
    stopped: bool,
    finished: bool,
}

type Subscriber = Arc<dyn Fn(u64) + Send + Sync>;

struct State {
    queues: Mutex<Queues>,
    wake: Condvar,
    done: Condvar,
    generation: AtomicU64,
    subscribers: Mutex<Vec<(u64, Subscriber)>>,
    next_subscriber: AtomicU64,
}

/// Owns the single in-process read-write [`Archive`] worker thread.
///
/// Dropping [`ArchiveWriter`] drains already-queued writes, executes a clean
/// `PRAGMA wal_checkpoint(TRUNCATE)`, and joins the worker thread.
pub struct ArchiveWriter {
    state: Arc<State>,
    worker: Option<JoinHandle<()>>,
}

/// Cloneable handle for submitting prioritized writes to [`ArchiveWriter`].
#[derive(Clone)]
pub struct ArchiveWriterHandle {
    state: Arc<State>,
}

impl ArchiveWriter {
    /// Open `archive.sqlite3` (running any pending schema migrations
    /// synchronously) and move the connection onto the dedicated writer thread.
    pub fn start(root: impl AsRef<Path>) -> Result<Self> {
        let archive = Archive::open(root)?;
        Self::from_archive(archive)
    }

    /// Move an already-opened read-write [`Archive`] onto a dedicated writer
    /// thread.
    pub fn from_archive(archive: Archive) -> Result<Self> {
        let state = Arc::new(State {
            queues: Mutex::new(Queues {
                high: VecDeque::new(),
                low: VecDeque::new(),
                stopped: false,
                finished: false,
            }),
            wake: Condvar::new(),
            done: Condvar::new(),
            generation: AtomicU64::new(0),
            subscribers: Mutex::new(Vec::new()),
            next_subscriber: AtomicU64::new(1),
        });
        let worker_state = state.clone();
        let worker = thread::Builder::new()
            .name("moonmail-archive-writer".into())
            .spawn(move || run_writer(archive, &worker_state))?;
        Ok(Self {
            state,
            worker: Some(worker),
        })
    }

    /// Clone a handle that can submit high- or low-priority writes from any
    /// thread.
    pub fn handle(&self) -> ArchiveWriterHandle {
        ArchiveWriterHandle {
            state: self.state.clone(),
        }
    }

    /// Monotonic commit generation incremented after every successful write.
    pub fn generation(&self) -> u64 {
        self.state.generation.load(Ordering::Acquire)
    }

    /// Explicitly drain high-priority writes, checkpoint the WAL, and stop the worker.
    pub fn shutdown(mut self) {
        self.stop_and_join();
    }

    /// Bounded non-blocking-friendly shutdown for interactive app quit (Cmd-Q).
    ///
    /// Drops any queued `write_low` background work immediately, lets queued
    /// `write_high` user mutations and a zero-wait WAL checkpoint finish up to
    /// `timeout`, and then detaches so quitting never hangs on slow I/O.
    pub fn shutdown_fast(&mut self, timeout: Duration) {
        let mut queues = self
            .state
            .queues
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queues.stopped = true;
        queues.low.clear();
        self.state.wake.notify_all();
        let deadline = Instant::now() + timeout;
        while !queues.finished {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (guard, wait) = self
                .state
                .done
                .wait_timeout(queues, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            queues = guard;
            if wait.timed_out() {
                break;
            }
        }
        let finished = queues.finished;
        drop(queues);
        if let Some(worker) = self.worker.take()
            && finished
        {
            let _ = worker.join();
        }
    }

    fn stop_and_join(&mut self) {
        {
            let mut queues = self
                .state
                .queues
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            queues.stopped = true;
            queues.low.clear();
        }
        self.state.wake.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for ArchiveWriter {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

impl ArchiveWriterHandle {
    /// Submit an interactive user mutation on the strict high-priority lane.
    ///
    /// Always drained ahead of queued `write_low` tasks.
    pub fn write_high<T, F>(&self, op: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Archive) -> Result<T> + Send + 'static,
    {
        self.write_high_labeled("write_high", op)
    }

    /// Submit a labeled interactive mutation on the strict high-priority lane.
    pub fn write_high_labeled<T, F>(&self, label: &'static str, op: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Archive) -> Result<T> + Send + 'static,
    {
        self.submit(Priority::High, label, op)
    }

    /// Submit a bounded background write batch on the low-priority lane.
    pub fn write_low<T, F>(&self, op: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Archive) -> Result<T> + Send + 'static,
    {
        self.write_low_labeled("write_low", op)
    }

    /// Submit a labeled bounded background write batch on the low-priority lane.
    pub fn write_low_labeled<T, F>(&self, label: &'static str, op: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Archive) -> Result<T> + Send + 'static,
    {
        self.submit(Priority::Low, label, op)
    }

    /// Request a non-blocking passive WAL checkpoint on the low-priority lane.
    pub fn wal_checkpoint_passive(&self) -> Result<WalCheckpoint> {
        self.write_low_labeled("wal_checkpoint_passive", |archive| {
            archive.wal_checkpoint_passive()
        })
    }

    /// Current monotonic commit generation.
    pub fn generation(&self) -> u64 {
        self.state.generation.load(Ordering::Acquire)
    }

    /// Register a wake callback invoked with the new generation after each
    /// successful commit. Returns a subscription token for [`Self::unsubscribe`].
    pub fn subscribe(&self, callback: impl Fn(u64) + Send + Sync + 'static) -> u64 {
        let id = self.state.next_subscriber.fetch_add(1, Ordering::Relaxed);
        let mut subscribers = self
            .state
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        subscribers.push((id, Arc::new(callback)));
        id
    }

    /// Remove a previously registered commit subscriber.
    pub fn unsubscribe(&self, id: u64) {
        let mut subscribers = self
            .state
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        subscribers.retain(|(entry_id, _)| *entry_id != id);
    }

    fn submit<T, F>(&self, priority: Priority, label: &'static str, op: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Archive) -> Result<T> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let task = Task {
            label,
            enqueued: Instant::now(),
            run: Box::new(move |archive: &mut Archive, state: &State| {
                let result = op(archive);
                let ok = result.is_ok();
                if ok {
                    let generation = state.generation.fetch_add(1, Ordering::AcqRel) + 1;
                    notify_subscribers(state, generation);
                }
                let _ = reply_tx.send(result);
                ok
            }),
        };
        {
            let mut queues = self
                .state
                .queues
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if queues.stopped {
                return Err(Error::Invalid("Archive writer has stopped"));
            }
            match priority {
                Priority::High => queues.high.push_back(task),
                Priority::Low => queues.low.push_back(task),
            }
        }
        self.state.wake.notify_one();
        reply_rx
            .recv()
            .map_err(|_| Error::Invalid("Archive writer stopped before completing write"))?
    }
}

fn run_writer(mut archive: Archive, state: &State) {
    // ArchiveWriter owns WAL checkpointing so an interactive `write_high`
    // commit never unexpectedly triggers SQLite's automatic checkpoint fsync.
    if let Err(error) = archive
        .connection
        .pragma_update(None, "wal_autocheckpoint", 0i64)
    {
        tracing::warn!(%error, "could not disable wal_autocheckpoint on archive writer");
    }
    let wal_path = archive
        .connection
        .path()
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(format!("{path}-wal")));
    let mut dirty_commits = 0u64;
    let mut commits_since_stat = 0u64;
    let mut pending_wrap = false;

    loop {
        let next = {
            let mut queues = state
                .queues
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                if let Some(task) = queues.high.pop_front() {
                    break Some((Priority::High, task));
                }
                if queues.stopped {
                    queues.low.clear();
                    break None;
                }
                if let Some(task) = queues.low.pop_front() {
                    break Some((Priority::Low, task));
                }
                if dirty_commits > 0 {
                    let (guard, timeout) = state
                        .wake
                        .wait_timeout(queues, IDLE_CHECKPOINT_DELAY)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    queues = guard;
                    if timeout.timed_out() && queues.high.is_empty() && queues.low.is_empty() {
                        drop(queues);
                        run_passive_checkpoint(&archive);
                        dirty_commits = 0;
                        queues = state
                            .queues
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                    }
                } else {
                    queues = state
                        .wake
                        .wait(queues)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            }
        };

        let Some((priority, task)) = next else {
            break;
        };

        let queue_wait = task.enqueued.elapsed();
        let exec_start = Instant::now();
        let committed = (task.run)(&mut archive, state);
        let exec_elapsed = exec_start.elapsed();
        let total_elapsed = task.enqueued.elapsed();

        match priority {
            Priority::High if total_elapsed > HIGH_WARN_THRESHOLD => {
                tracing::warn!(
                    target: "moonmail::store::writer",
                    label = task.label,
                    total_ms = total_elapsed.as_secs_f64() * 1000.0,
                    queue_ms = queue_wait.as_secs_f64() * 1000.0,
                    exec_ms = exec_elapsed.as_secs_f64() * 1000.0,
                    "slow high-priority archive write"
                );
            },
            Priority::Low if exec_elapsed > LOW_WARN_THRESHOLD => {
                tracing::warn!(
                    target: "moonmail::store::writer",
                    label = task.label,
                    exec_ms = exec_elapsed.as_secs_f64() * 1000.0,
                    "slow low-priority archive write batch"
                );
            },
            _ => {},
        }

        if committed {
            dirty_commits += 1;
            commits_since_stat += 1;
        }

        let should_checkpoint = if let Some(path) = &wal_path {
            if pending_wrap && commits_since_stat >= 4 {
                commits_since_stat = 0;
                true
            } else if commits_since_stat >= WAL_STAT_INTERVAL_COMMITS {
                commits_since_stat = 0;
                std::fs::metadata(path).is_ok_and(|meta| meta.len() >= WAL_CHECKPOINT_BYTES)
            } else {
                false
            }
        } else {
            dirty_commits >= CHECKPOINT_EVERY_COMMITS
        };

        if should_checkpoint && priority == Priority::Low {
            let high_waiting = {
                let queues = state
                    .queues
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                !queues.high.is_empty()
            };
            if !high_waiting && let Some(cp) = run_passive_checkpoint(&archive) {
                if cp.checkpointed_frames >= cp.log_frames {
                    dirty_commits = 0;
                    pending_wrap = false;
                } else {
                    // A short-lived reader held an earlier snapshot; retry soon so
                    // the WAL wraps back to frame 0 instead of growing unboundedly.
                    pending_wrap = true;
                }
            }
        }
    }

    if let Err(error) = archive.wal_checkpoint_truncate_nowait() {
        tracing::warn!(%error, "archive writer shutdown WAL truncate checkpoint failed");
    }
    {
        let mut queues = state
            .queues
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queues.finished = true;
    }
    state.done.notify_all();
}

fn run_passive_checkpoint(archive: &Archive) -> Option<WalCheckpoint> {
    match archive.wal_checkpoint_passive() {
        Ok(checkpoint) => Some(checkpoint),
        Err(error) => {
            tracing::warn!(%error, "archive writer passive WAL checkpoint failed");
            None
        },
    }
}

fn notify_subscribers(state: &State, generation: u64) {
    let callbacks: Vec<Subscriber> = {
        let subscribers = state
            .subscribers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        subscribers.iter().map(|(_, cb)| cb.clone()).collect()
    };
    for callback in callbacks {
        callback(generation);
    }
}
