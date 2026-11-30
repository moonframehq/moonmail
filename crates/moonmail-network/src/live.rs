//! A worker owns one account, its authenticated session and its SQLite connection.
//! Commands are level-triggered: many edits require only one pass over the journal.
use {
    crate::{Account, Auth, Error, Keychain, Result, RustImap, store::SyncStore},
    imap::types::UnsolicitedResponse,
    moonmail_store::ArchiveWriterHandle,
    std::{
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU8, AtomicU16, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    },
};

const NONE: u8 = 0;
const FLUSH: u8 = 1;
const SYNC: u8 = 2;
const PAUSE: u8 = 3;
const STOP: u8 = 4;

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

    fn start_with_optional_writer(
        root: PathBuf,
        account: Account,
        minutes: u16,
        writer: Option<ArchiveWriterHandle>,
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
            events,
        });
        let owner = control.clone();
        let worker = thread::Builder::new()
            .name("moonmail-account".into())
            .spawn(move || owner.run(&root, &account, writer, connect))?;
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
            .compare_exchange(NONE, FLUSH, Ordering::AcqRel, Ordering::Acquire)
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
        self.control.command.store(command, Ordering::Release);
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
    fn emit(&self, status: LiveStatus) {
        let _ = self.events.send(status);
    }
    fn run(
        &self,
        root: &Path,
        account: &Account,
        writer: Option<ArchiveWriterHandle>,
        connect: impl Fn(&Account) -> Result<RustImap>,
    ) {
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
            if let Err(error) = self.connected(
                root,
                account,
                writer.clone(),
                &connect,
                &mut failures,
                &mut refreshes,
            ) {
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

    fn connected_jmap(
        &self,
        root: &Path,
        account: &Account,
        writer: Option<ArchiveWriterHandle>,
        failures: &mut u32,
    ) -> Result<()> {
        let secret = Auth::new(Keychain).credentials_for(account)?;
        let mut client = Arc::new(crate::jmap::Client::connect(account, &secret)?);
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
                &account.email,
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
        writer: Option<ArchiveWriterHandle>,
        connect: &impl Fn(&Account) -> Result<RustImap>,
        failures: &mut u32,
        refreshes: &mut crate::mailbox_schedule::Refreshes,
    ) -> Result<()> {
        self.command
            .try_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                (c < PAUSE).then_some(NONE)
            })
            .ok();
        if self.command() >= PAUSE {
            return Ok(());
        }
        self.emit(LiveStatus::Syncing);
        let mut first = true;
        if account.transport == crate::Transport::Jmap {
            return self.connected_jmap(root, account, writer, failures);
        }
        let mut imap = connect(account)?;
        let idle = imap.session.capabilities()?.has_str("IDLE");
        let mut store = SyncStore::open(root, writer)?;
        {
            let email = account.email.clone();
            store.write_low("invalidate_jmap", move |archive| {
                archive.invalidate_jmap(&email)
            })?;
        }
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
                &mut crate::mailbox_schedule::Pass::scheduled(refreshes, trigger, minutes),
            );
            if matches!(result, Err(Error::Cancelled)) {
                // The interrupted Sync still owes the user a complete pass.
                if requested {
                    self.requested.store(true, Ordering::Release);
                }
                continue;
            }
            let inbox_to_watch = result?;
            // Folder scans and Sent-copy work may have selected another mailbox.
            // Reconcile INBOX once when entering IDLE to cover arrivals during that work.
            imap.session.take_all_unsolicited().for_each(drop);
            let mut changed = true;
            if store.reader().has_queued_keywords(&account.email)?
                || store.reader().has_queued_moves(&account.email)?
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
            if idle && let Some(inbox) = inbox_to_watch {
                let end = Instant::now() + interval;
                while self.command() == NONE && Instant::now() < end {
                    if changed {
                        self.emit(LiveStatus::Syncing);
                        match crate::sync::sync_folder(
                            &mut imap,
                            account,
                            &mut store,
                            &moonmail_store::FileBlobs::new(root),
                            (&inbox, false),
                            |_| {},
                            || self.command() != NONE,
                        ) {
                            Ok((0, _)) => {},
                            Ok((n, _)) => return Err(Error::IncompleteSync(n)),
                            Err(crate::SyncError::Cancelled) => break,
                            Err(e) => return Err(e.into()),
                        }
                        changed = imap.session.take_all_unsolicited().any(mailbox_changed);
                        if store.reader().has_queued_keywords(&account.email)?
                            || store.reader().has_queued_moves(&account.email)?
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
}
