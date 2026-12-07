//! A worker owns one account, its authenticated session and its SQLite connection.
//! Commands are level-triggered: many edits require only one pass over the journal.
use {
    crate::{Account, Auth, Error, Keychain, Result, RustImap, store::SyncStore},
    imap::types::UnsolicitedResponse,
    moonmail_store::ArchiveWriterHandle,
    std::{
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU64, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    },
};

const NONE: u8 = 0;
const FOCUS: u8 = 1;
const FLUSH: u8 = 2;
const SYNC: u8 = 3;
const PAUSE: u8 = 4;
const STOP: u8 = 5;

#[derive(Debug)]
pub enum LiveStatus {
    Syncing,
    Idle,
    Waiting,
    Manual,
    Paused,
    Error {
        error: Error,
        retry: Option<Duration>,
    },
}

struct Control {
    command: Arc<AtomicU8>,
    minutes: AtomicU16,
    /// The user asked for the next pass with Sync: it ignores mailbox schedules.
    requested: AtomicBool,
    /// One-time focus request `(generation, folder)` from clicking a folder.
    /// Cleared once satisfied (or when navigating away) so later scheduled
    /// passes keep honoring per-mailbox schedules.
    focused: Mutex<Option<(u64, String)>>,
    focus_generation: AtomicU64,
    events: mpsc::Sender<LiveStatus>,
}

pub struct LiveAccount {
    control: Arc<Control>,
    events: mpsc::Receiver<LiveStatus>,
    worker: Option<JoinHandle<()>>,
}

impl LiveAccount {
    pub fn start(root: PathBuf, account: Account, minutes: u16) -> Result<Self> {
        Self::start_with_optional_writer(root, account, minutes, None, |account| {
            RustImap::connect(account, &Auth::new(Keychain).credentials_for(account)?)
        })
    }

    /// Start a live account worker that routes all `archive.sqlite3` writes
    /// through the shared in-process `writer` (`write_low`), keeping its own
    /// archive handle strictly read-only.
    pub fn start_with_writer(
        root: PathBuf,
        account: Account,
        minutes: u16,
        writer: ArchiveWriterHandle,
    ) -> Result<Self> {
        Self::start_with_optional_writer(root, account, minutes, Some(writer), |account| {
            RustImap::connect(account, &Auth::new(Keychain).credentials_for(account)?)
        })
    }

    /// The connector runs on the worker, including credential lookup and TLS.
    pub fn start_with(
        root: PathBuf,
        account: Account,
        minutes: u16,
        connect: impl Fn(&Account) -> Result<RustImap> + Send + 'static,
    ) -> Result<Self> {
        Self::start_with_optional_writer(root, account, minutes, None, connect)
    }

    /// Testable variant with both a custom connector and an explicit `ArchiveWriterHandle`.
    pub fn start_with_writer_and_connect(
        root: PathBuf,
        account: Account,
        minutes: u16,
        writer: ArchiveWriterHandle,
        connect: impl Fn(&Account) -> Result<RustImap> + Send + 'static,
    ) -> Result<Self> {
        Self::start_with_optional_writer(root, account, minutes, Some(writer), connect)
    }

    /// The account worker owns discovery, push subscription and durable synchronization.
    pub fn start_jmap_with(
        root: PathBuf,
        email: String,
        minutes: u16,
        connect: impl Fn() -> Result<crate::jmap::Client> + Send + 'static,
    ) -> Result<Self> {
        let manual = minutes == 0;
        Self::spawn(minutes, manual, move |owner| {
            owner.run_loop(manual, |failures| {
                owner.connected_jmap_with(&root, &email, None, &connect, failures)
            });
        })
    }

    fn start_with_optional_writer(
        root: PathBuf,
        account: Account,
        minutes: u16,
        writer: Option<ArchiveWriterHandle>,
        connect: impl Fn(&Account) -> Result<RustImap> + Send + 'static,
    ) -> Result<Self> {
        let manual = crate::mailbox_schedule::wait(&account, minutes).is_none();
        Self::spawn(minutes, manual, move |owner| {
            let mut refreshes = crate::mailbox_schedule::Refreshes::default();
            owner.run_loop(manual, |failures| {
                owner.connected(
                    &root,
                    &account,
                    writer.clone(),
                    &connect,
                    failures,
                    &mut refreshes,
                )
            });
        })
    }

    fn spawn(
        minutes: u16,
        manual: bool,
        run: impl FnOnce(Arc<Control>) + Send + 'static,
    ) -> Result<Self> {
        let (events, receiver) = mpsc::channel();
        let control = Arc::new(Control {
            command: Arc::new(AtomicU8::new(if manual { NONE } else { SYNC })),
            minutes: AtomicU16::new(minutes),
            requested: AtomicBool::new(false),
            focused: Mutex::new(None),
            focus_generation: AtomicU64::new(0),
            events,
        });
        let owner = control.clone();
        let worker = thread::Builder::new()
            .name("moonmail-account".into())
            .spawn(move || run(owner))?;
        Ok(Self {
            control,
            events: receiver,
            worker: Some(worker),
        })
    }

    pub fn stop(&self) {
        self.signal(STOP);
    }

    /// Signal the worker to stop and detach its thread so interactive app quit
    /// (Cmd-Q) never blocks waiting on an in-flight IMAP IDLE or HTTP socket.
    pub fn stop_and_detach(&mut self) {
        self.signal(STOP);
        let _ = self.worker.take();
    }
    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    pub fn events(&self) -> impl Iterator<Item = LiveStatus> + '_ {
        self.events.try_iter()
    }
    pub fn sync(&self) {
        self.control.requested.store(true, Ordering::Release);
        self.signal(SYNC);
    }
    pub fn pause(&self) {
        self.signal(PAUSE);
    }
    pub fn flush(&self) {
        if self
            .control
            .command
            .try_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                (c < FLUSH).then_some(FLUSH)
            })
            .is_ok()
        {
            self.wake();
        }
    }
    /// Prioritize syncing `folder`: preempts background backfill during a pass
    /// and refreshes the folder right away when the worker is Idle, Waiting, or Manual.
    pub fn focus(&self, folder: impl Into<String>) {
        let generation = self.control.focus_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut guard) = self.control.focused.lock() {
            *guard = Some((generation, folder.into()));
        }
        if self
            .control
            .command
            .compare_exchange(NONE, FOCUS, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.wake();
        }
    }
    /// Clear any pending folder focus (for example when navigating away).
    pub fn clear_focus(&self) {
        self.control.focus_generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut guard) = self.control.focused.lock() {
            *guard = None;
        }
    }
    pub fn interval(&self, minutes: u16) {
        if self.control.minutes.swap(minutes, Ordering::AcqRel) != minutes {
            self.flush();
        }
    }
    fn wake(&self) {
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }
    fn signal(&self, command: u8) {
        // STOP is terminal: never let a concurrent sync/pause overwrite it.
        let _ = self
            .control
            .command
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current != STOP).then_some(command)
            });
        self.wake();
    }
}

impl Drop for LiveAccount {
    fn drop(&mut self) {
        self.signal(STOP);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Control {
    fn command(&self) -> u8 {
        self.command.load(Ordering::Acquire)
    }
    fn pending_focus(&self) -> Option<(u64, String)> {
        self.focused.lock().ok().and_then(|guard| guard.clone())
    }
    fn complete_focus(&self, generation: u64) {
        if let Ok(mut guard) = self.focused.lock()
            && guard
                .as_ref()
                .is_some_and(|(current, _)| *current == generation)
        {
            *guard = None;
        }
    }
    fn emit(&self, status: LiveStatus) {
        let _ = self.events.send(status);
    }
    fn run_loop(&self, manual: bool, mut connected: impl FnMut(&mut u32) -> Result<()>) {
        if manual {
            self.emit(LiveStatus::Manual);
            while self.command() == NONE {
                thread::park();
            }
        }
        let mut failures = 0u32;
        loop {
            match self.command() {
                STOP => return,
                PAUSE => {
                    self.emit(LiveStatus::Paused);
                    while self.command() == PAUSE {
                        thread::park();
                    }
                    continue;
                },
                SYNC => failures = 0,
                _ => {},
            }
            if let Err(error) = connected(&mut failures) {
                if self.command() >= PAUSE {
                    continue;
                }
                let retry = error.retryable_sync().then(|| reconnect_delay(failures));
                failures = failures.saturating_add(1);
                self.emit(LiveStatus::Error { error, retry });
                let deadline = retry.map(|d| Instant::now() + d);
                // A change the user just queued (FLUSH) retries a temporary
                // failure now rather than after the backoff. A permanent one,
                // such as a refused password, waits for an explicit Sync so
                // filing mail never repeats a failing sign-in.
                let wake = if deadline.is_some() { FLUSH } else { SYNC };
                while self.command() < wake {
                    if let Some(end) = deadline {
                        if Instant::now() >= end {
                            break;
                        }
                        thread::park_timeout(end.saturating_duration_since(Instant::now()));
                    } else {
                        thread::park();
                    }
                }
            }
        }
    }

    fn connected_jmap_with(
        &self,
        root: &Path,
        email: &str,
        writer: Option<ArchiveWriterHandle>,
        connect: &impl Fn() -> Result<crate::jmap::Client>,
        failures: &mut u32,
    ) -> Result<()> {
        if self
            .command
            .try_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                (c < PAUSE).then_some(NONE)
            })
            .is_err()
        {
            return Ok(());
        }
        let mut client = Arc::new(connect()?);
        let mut refreshed = false;
        let mut store = SyncStore::open(root, writer)?;
        let blobs = moonmail_store::FileBlobs::new(root);
        let mut watcher = None;
        loop {
            if self
                .command
                .try_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                    (c < PAUSE).then_some(NONE)
                })
                .is_err()
            {
                return Ok(());
            }
            self.emit(LiveStatus::Syncing);
            let result = client.sync_store(
                email,
                &mut store,
                &blobs,
                |_| {},
                || self.command() >= PAUSE,
            );
            if !refreshed
                && matches!(
                    result,
                    Err(Error::Jmap(crate::jmap::JmapError::Unauthorized))
                )
            {
                watcher = None;
                client = Arc::new(connect()?);
                refreshed = true;
                continue;
            }
            result?;
            refreshed = false;
            *failures = 0;
            let minutes = self.minutes.load(Ordering::Acquire);
            if minutes == 0 {
                watcher = None;
                self.emit(LiveStatus::Manual);
                while self.command() == NONE {
                    thread::park();
                }
            } else {
                if watcher.is_none() {
                    watcher = Some(crate::jmap_push::listen(&client, {
                        let command = self.command.clone();
                        let worker = thread::current();
                        move || {
                            if command
                                .compare_exchange(NONE, SYNC, Ordering::AcqRel, Ordering::Acquire)
                                .is_ok()
                            {
                                worker.unpark();
                            }
                        }
                    })?);
                }
                self.emit(LiveStatus::Waiting);
                let end = Instant::now() + Duration::from_secs(u64::from(minutes) * 60);
                while self.command() == NONE && Instant::now() < end {
                    thread::park_timeout(end.saturating_duration_since(Instant::now()));
                }
            }
        }
    }

    fn connected(
        &self,
        root: &Path,
        account: &Account,
        writer: Option<ArchiveWriterHandle>,
        connect: &impl Fn(&Account) -> Result<RustImap>,
        failures: &mut u32,
        refreshes: &mut crate::mailbox_schedule::Refreshes,
    ) -> Result<()> {
        // Consume the triggering command before connecting so a failed startup
        // or user-requested connect leaves command < SYNC for retry backoff and
        // permanent-error pauses.
        let Ok(mut pending) = self
            .command
            .try_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                (c < PAUSE).then_some(NONE)
            })
        else {
            return Ok(());
        };
        self.emit(LiveStatus::Syncing);
        let mut first = true;
        if account.transport == crate::Transport::Jmap {
            return self.connected_jmap_with(
                root,
                &account.email,
                writer,
                &|| {
                    let secret = Auth::new(Keychain).credentials_for(account)?;
                    crate::jmap::Client::connect(account, &secret)
                },
                failures,
            );
        }
        let mut imap = connect(account)?;
        let idle = imap.has_capability("IDLE")?;
        let mut store = SyncStore::open(root, writer)?;
        {
            let email = account.email.clone();
            store.write_low("invalidate_jmap", move |archive| {
                archive.invalidate_jmap(&email)
            })?;
        }
        let mut inbox_to_watch = None;
        loop {
            if pending == FLUSH || self.command() == FLUSH {
                thread::sleep(Duration::from_millis(200));
            }
            let command = self
                .command
                .try_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                    (c < PAUSE).then_some(NONE)
                });
            let Ok(next) = command else {
                return Ok(());
            };
            let previous = next.max(std::mem::replace(&mut pending, NONE));
            self.emit(LiveStatus::Syncing);
            let requested = self.requested.swap(false, Ordering::AcqRel);
            if previous == FOCUS && !requested {
                first = false;
                if let Some((generation, folder)) = self.pending_focus() {
                    if store
                        .reader()
                        .mailbox_sync_target(&account.email, &folder)?
                        .is_some()
                    {
                        let result = crate::sync::sync_focused_folder(
                            &mut imap,
                            account,
                            &mut store,
                            &moonmail_store::FileBlobs::new(root),
                            &folder,
                            |_| {},
                            || {
                                self.command() >= FLUSH
                                    || self.focus_generation.load(Ordering::Acquire) != generation
                            },
                        );
                        match result {
                            Ok(0) => {
                                self.complete_focus(generation);
                                refreshes.mark(&folder);
                            },
                            Ok(n) => {
                                self.complete_focus(generation);
                                return Err(Error::IncompleteSync(n));
                            },
                            Err(crate::SyncError::Cancelled) => {
                                if self
                                    .pending_focus()
                                    .is_some_and(|(current, _)| current != generation)
                                {
                                    let _ = self.command.compare_exchange(
                                        NONE,
                                        FOCUS,
                                        Ordering::AcqRel,
                                        Ordering::Acquire,
                                    );
                                }
                                continue;
                            },
                            Err(e) => {
                                self.complete_focus(generation);
                                return Err(e.into());
                            },
                        }
                    } else {
                        self.complete_focus(generation);
                    }
                }
            } else {
                // Nothing woke the worker but its wait ending: a timer pass.
                let trigger = if requested {
                    crate::mailbox_schedule::Trigger::Requested
                } else if previous == NONE && !first {
                    crate::mailbox_schedule::Trigger::Timer
                } else {
                    crate::mailbox_schedule::Trigger::Other
                };
                first = false;
                let minutes = self.minutes.load(Ordering::Acquire);
                let result = crate::sync::sync_session(
                    root,
                    account,
                    &mut imap,
                    &mut store,
                    |_| {},
                    || self.command() >= PAUSE,
                    || self.command() == FLUSH,
                    || self.pending_focus(),
                    |generation| self.complete_focus(generation),
                    &mut crate::mailbox_schedule::Pass::scheduled(refreshes, trigger, minutes),
                );
                if matches!(result, Err(Error::Cancelled)) {
                    // The interrupted Sync still owes the user a complete pass.
                    if requested {
                        self.requested.store(true, Ordering::Release);
                    }
                    continue;
                }
                inbox_to_watch = result?;
            }
            // Folder scans and Sent-copy work may have selected another mailbox.
            // Reconcile INBOX once when entering IDLE to cover arrivals during that work.
            imap.unsolicited();
            let mut changed = true;
            if queued_writes(account, &store)? {
                continue;
            }
            *failures = 0;
            let minutes = self.minutes.load(Ordering::Acquire);
            let Some(interval) = crate::mailbox_schedule::wait(account, minutes) else {
                self.emit(LiveStatus::Manual);
                while self.command() == NONE {
                    thread::park();
                }
                continue;
            };
            if idle && let Some(inbox) = inbox_to_watch.as_deref() {
                let end = Instant::now() + interval;
                while self.command() == NONE && Instant::now() < end {
                    if changed {
                        self.emit(LiveStatus::Syncing);
                        match crate::sync::sync_folder(
                            &mut imap,
                            account,
                            &mut store,
                            &moonmail_store::FileBlobs::new(root),
                            (inbox, false),
                            |_| {},
                            || self.command() != NONE,
                        ) {
                            Ok((0, _)) => {},
                            Ok((n, _)) => return Err(Error::IncompleteSync(n)),
                            Err(crate::SyncError::Cancelled) => break,
                            Err(e) => return Err(e.into()),
                        }
                        changed = imap.unsolicited().into_iter().any(mailbox_changed);
                        if queued_writes(account, &store)? {
                            break;
                        }
                        continue;
                    }
                    self.emit(LiveStatus::Idle);
                    let renew = end.min(Instant::now() + Duration::from_secs(20 * 60));
                    changed = imap.idle(renew, || self.command() != NONE)?;
                }
            } else {
                self.emit(LiveStatus::Waiting);
                let end = Instant::now() + interval;
                while self.command() == NONE && Instant::now() < end {
                    thread::park_timeout(end.saturating_duration_since(Instant::now()));
                }
            }
        }
    }
}

/// Changes still waiting for the server start another pass at once. A
/// read-only account keeps them queued, so they must not keep it busy.
fn queued_writes(account: &Account, store: &SyncStore<'_>) -> Result<bool> {
    Ok(account.can_write()
        && (store.reader().has_queued_keywords(&account.email)?
            || store.reader().has_queued_moves(&account.email)?))
}

fn mailbox_changed(response: UnsolicitedResponse) -> bool {
    matches!(
        response,
        UnsolicitedResponse::Exists(_)
            | UnsolicitedResponse::Expunge(_)
            | UnsolicitedResponse::Vanished { .. }
            | UnsolicitedResponse::Fetch { .. }
            | UnsolicitedResponse::Bye { .. }
    )
}

fn reconnect_delay(failures: u32) -> Duration {
    Duration::from_secs((30 << failures.min(5)).min(900))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reconnect_delay_is_exponential_and_capped() {
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6, u32::MAX].map(|n| reconnect_delay(n).as_secs()),
            [30, 60, 120, 240, 480, 900, 900, 900]
        );
    }

    #[test]
    fn stop_command_is_monotonic() {
        let (tx, _rx) = mpsc::channel();
        let live = LiveAccount {
            control: Arc::new(Control {
                command: Arc::new(AtomicU8::new(NONE)),
                requested: AtomicBool::new(false),
                minutes: AtomicU16::new(5),
                focused: Mutex::new(None),
                focus_generation: AtomicU64::new(0),
                events: tx,
            }),
            events: mpsc::channel().1,
            worker: None,
        };
        live.stop();
        live.sync();
        live.pause();
        live.flush();
        live.focus("INBOX");
        assert_eq!(live.control.command(), STOP);
    }

    #[test]
    fn failed_connect_pauses_permanent_error_instead_of_retrying_nonstop()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let account = Account::fastmail("me@example.com")?;
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = attempts.clone();
        let live = LiveAccount::start_with(dir.path().to_owned(), account, 5, move |_| {
            counter.fetch_add(1, Ordering::AcqRel);
            Err(Error::Invalid("Rejected login"))
        })?;
        let end = Instant::now() + Duration::from_secs(5);
        while !live
            .events()
            .any(|event| matches!(event, LiveStatus::Error { retry: None, .. }))
        {
            assert!(
                Instant::now() < end,
                "timed out waiting for permanent error"
            );
            thread::sleep(Duration::from_millis(15));
        }
        thread::sleep(Duration::from_millis(250));
        assert_eq!(
            attempts.load(Ordering::Acquire),
            1,
            "permanent connection failure must pause until explicit Sync"
        );
        // Filing mail does not retry a refused sign-in either.
        live.flush();
        thread::sleep(Duration::from_millis(250));
        assert_eq!(attempts.load(Ordering::Acquire), 1);
        Ok(())
    }

    #[test]
    fn queued_change_retries_a_temporary_failure_without_waiting_for_backoff()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let account = Account::fastmail("me@example.com")?;
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = attempts.clone();
        let live = LiveAccount::start_with(dir.path().to_owned(), account, 5, move |_| {
            counter.fetch_add(1, Ordering::AcqRel);
            Err(Error::Io(std::io::ErrorKind::ConnectionRefused.into()))
        })?;
        let end = Instant::now() + Duration::from_secs(5);
        while !live
            .events()
            .any(|event| matches!(event, LiveStatus::Error { retry: Some(_), .. }))
        {
            assert!(Instant::now() < end, "timed out waiting for the backoff");
            thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(attempts.load(Ordering::Acquire), 1);
        // The backoff is 30 s; a queued move tries again at once.
        live.flush();
        while attempts.load(Ordering::Acquire) < 2 {
            assert!(
                Instant::now() < end,
                "a queued change waited for the backoff"
            );
            thread::sleep(Duration::from_millis(15));
        }
        Ok(())
    }
}
