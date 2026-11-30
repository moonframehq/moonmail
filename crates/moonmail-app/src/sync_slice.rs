//! Lightweight `provider:sync` slice (`app.sync`) decoupling high-frequency
//! sync status and progress ticks from the monolithic `app.mail` snapshot.
//!
//! Background sync progress updates [`SyncSlice`] in memory; [`SyncProvider`]
//! publishes the tiny 5-field snapshot only when its version changes, so sync
//! ticks never force `provider:mail` to re-query SQLite or re-serialize the
//! visible message list when no rows changed.

use {
    moonframe::{Data, Handle, Native},
    std::sync::{Arc, Mutex},
};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SyncStatusSnapshot {
    pub status: String,
    pub syncing: bool,
    pub sync_active: bool,
    pub sync_schedule: String,
    pub account_sync_status: Vec<String>,
    pub busy: bool,
}

#[derive(Default)]
struct Inner {
    state: SyncStatusSnapshot,
    version: u64,
}

/// Cloneable handle shared between `provider:mail` (updater) and
/// `provider:sync` (publisher).
#[derive(Clone, Default)]
pub struct SyncSlice {
    inner: Arc<Mutex<Inner>>,
}

impl SyncSlice {
    /// Update the shared sync slice. Returns `true` if any field changed.
    pub fn update(&self, next: SyncStatusSnapshot) -> bool {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if inner.state == next {
            return false;
        }
        inner.state = next;
        inner.version = inner.version.wrapping_add(1);
        true
    }

    /// Snapshot the current state together with its monotonic version.
    pub fn snapshot(&self) -> (u64, SyncStatusSnapshot) {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (inner.version, inner.state.clone())
    }
}

/// Lightweight Moonframe native provider publishing `app.sync`.
pub struct SyncProvider {
    slice: SyncSlice,
    published_version: Option<u64>,
}

impl SyncProvider {
    pub fn new(slice: SyncSlice) -> Self {
        Self {
            slice,
            published_version: None,
        }
    }

    fn publish_if_changed(&mut self, host: &Handle) {
        let (version, state) = self.slice.snapshot();
        if self.published_version == Some(version) {
            return;
        }
        let accounts = Data::List(
            state
                .account_sync_status
                .into_iter()
                .map(Data::String)
                .collect(),
        );
        let data = Data::map([
            ("status", Data::String(state.status)),
            ("syncing", Data::Bool(state.syncing)),
            ("sync_active", Data::Bool(state.sync_active)),
            ("sync_schedule", Data::String(state.sync_schedule)),
            ("account_sync_status", accounts),
            ("busy", Data::Bool(state.busy)),
        ]);
        host.publish(data);
        self.published_version = Some(version);
    }
}

impl Native for SyncProvider {
    fn start(&mut self, host: &Handle) -> Result<(), String> {
        self.publish_if_changed(host);
        Ok(())
    }

    fn receive(&mut self, _host: &Handle, _from: &str, _message: Data) {}

    fn tick(&mut self, host: &Handle) {
        self.publish_if_changed(host);
    }
}
