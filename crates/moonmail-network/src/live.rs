//! A worker owns one account, its authenticated session and its SQLite connection.
//! Commands are level-triggered: many edits require only one pass over the journal.
use {
    crate::{Account, Auth, Error, Keychain, Result, RustImap},
    imap::types::UnsolicitedResponse,
    moonmail_store::Archive,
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
    /// The mailbox the user is currently viewing, prioritized over background backfill.
    focused: Mutex<Option<String>>,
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
        Self::start_with(root, account, minutes, |account| {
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
        let (events, receiver) = mpsc::channel();
        let control = Arc::new(Control {
            command: Arc::new(AtomicU8::new(
                if crate::mailbox_schedule::wait(&account, minutes).is_none() {
                    NONE
                } else {
                    SYNC
                },
            )),
            minutes: AtomicU16::new(minutes),
            requested: AtomicBool::new(false),
            focused: Mutex::new(None),
            focus_generation: AtomicU64::new(0),
            events,
        });
        let owner = control.clone();
        let worker = thread::Builder::new()
            .name("moonmail-account".into())
            .spawn(move || owner.run(&root, &account, connect))?;
        Ok(Self {
            control,
            events: receiver,
            worker: Some(worker),
        })
    }

    pub fn stop(&self) {
        self.signal(STOP);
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
        if let Ok(mut guard) = self.control.focused.lock() {
            *guard = Some(folder.into());
        }
        self.control.focus_generation.fetch_add(1, Ordering::AcqRel);
        if self
            .control
            .command
            .compare_exchange(NONE, FOCUS, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.wake();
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
    fn focused_folder(&self) -> Option<String> {
        self.focused.lock().ok().and_then(|guard| guard.clone())
    }
    fn emit(&self, status: LiveStatus) {
        let _ = self.events.send(status);
    }
    fn run(&self, root: &Path, account: &Account, connect: impl Fn(&Account) -> Result<RustImap>) {
        if crate::mailbox_schedule::wait(account, self.minutes.load(Ordering::Acquire)).is_none() {
            self.emit(LiveStatus::Manual);
            while self.command() == NONE {
                thread::park();
            }
        }
        let mut failures = 0u32;
        let mut refreshes = crate::mailbox_schedule::Refreshes::default();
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
            if let Err(error) =
                self.connected(root, account, &connect, &mut failures, &mut refreshes)
            {
                if self.command() >= PAUSE {
                    continue;
                }
                let retry = error.retryable_sync().then(|| reconnect_delay(failures));
                failures = failures.saturating_add(1);
                self.emit(LiveStatus::Error { error, retry });
                let deadline = retry.map(|d| Instant::now() + d);
                while self.command() < SYNC {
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

    fn connected_jmap(&self, root: &Path, account: &Account, failures: &mut u32) -> Result<()> {
        let secret = Auth::new(Keychain).credentials_for(account)?;
        let mut client = Arc::new(crate::jmap::Client::connect(account, &secret)?);
        let mut refreshed = false;
        let mut archive = Archive::open(root)?;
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
            let result = client.sync(
                &account.email,
                &mut archive,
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
                let secret = Auth::new(Keychain).credentials_for(account)?;
                client = Arc::new(crate::jmap::Client::connect(account, &secret)?);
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
        connect: &impl Fn(&Account) -> Result<RustImap>,
        failures: &mut u32,
        refreshes: &mut crate::mailbox_schedule::Refreshes,
    ) -> Result<()> {
        if self.command() >= PAUSE {
            return Ok(());
        }
        self.emit(LiveStatus::Syncing);
        let mut first = true;
        if account.transport == crate::Transport::Jmap {
            return self.connected_jmap(root, account, failures);
        }
        let mut imap = connect(account)?;
        let idle = imap.session.capabilities()?.has_str("IDLE");
        let mut archive = Archive::open(root)?;
        archive.invalidate_jmap(&account.email)?;
        let mut inbox_to_watch = None;
        loop {
            if self.command() == FLUSH {
                thread::sleep(Duration::from_millis(200));
            }
            let command = self
                .command
                .try_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                    (c < PAUSE).then_some(NONE)
                });
            let Ok(previous) = command else {
                return Ok(());
            };
            self.emit(LiveStatus::Syncing);
            let requested = self.requested.swap(false, Ordering::AcqRel);
            if previous == FOCUS && !requested {
                first = false;
                let generation = self.focus_generation.load(Ordering::Acquire);
                if let Some(folder) = self.focused_folder()
                    && archive
                        .mailbox_sync_target(&account.email, &folder)?
                        .is_some()
                {
                    let result = crate::sync::sync_folder(
                        &mut imap,
                        account,
                        &mut archive,
                        &moonmail_store::FileBlobs::new(root),
                        &folder,
                        |_| {},
                        || {
                            self.command() >= FLUSH
                                || self.focus_generation.load(Ordering::Acquire) != generation
                        },
                    );
                    match result {
                        Ok((0, _)) => refreshes.mark(&folder),
                        Ok((n, _)) => return Err(Error::IncompleteSync(n)),
                        Err(crate::SyncError::Cancelled) => {
                            if self.focus_generation.load(Ordering::Acquire) != generation {
                                let _ = self.command.compare_exchange(
                                    NONE,
                                    FOCUS,
                                    Ordering::AcqRel,
                                    Ordering::Acquire,
                                );
                            }
                            continue;
                        },
                        Err(e) => return Err(e.into()),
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
                    &mut archive,
                    |_| {},
                    || self.command() >= PAUSE,
                    || self.command() == FLUSH,
                    || self.focused_folder(),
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
            imap.session.take_all_unsolicited().for_each(drop);
            let mut changed = true;
            if archive.has_queued_keywords(&account.email)?
                || archive.has_queued_moves(&account.email)?
            {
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
                            &mut archive,
                            &moonmail_store::FileBlobs::new(root),
                            inbox,
                            |_| {},
                            || self.command() != NONE,
                        ) {
                            Ok((0, _)) => {},
                            Ok((n, _)) => return Err(Error::IncompleteSync(n)),
                            Err(crate::SyncError::Cancelled) => break,
                            Err(e) => return Err(e.into()),
                        }
                        changed = imap.session.take_all_unsolicited().any(mailbox_changed);
                        if archive.has_queued_keywords(&account.email)?
                            || archive.has_queued_moves(&account.email)?
                        {
                            break;
                        }
                        continue;
                    }
                    self.emit(LiveStatus::Idle);
                    let renew = end.min(Instant::now() + Duration::from_secs(20 * 60));
                    changed = imap.wire.idle(renew, || self.command() != NONE)?;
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
        assert_eq!(live.control.command(), STOP);
    }
}
