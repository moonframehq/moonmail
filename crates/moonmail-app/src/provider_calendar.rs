#[path = "calendar_layout.rs"]
mod layout;
use {
    super::{Data, Mail},
    anyhow::{Context, Result, bail, ensure},
    chrono::{Datelike, Days, Local, Months, NaiveDate, NaiveDateTime, NaiveTime, Utc},
    layout::{Layout, Mode, TimedSpan},
    moonframe::{Handle, Native},
    moonmail_calendar::{
        CalDav, Calendar, CalendarApi, Event, Folder, FolderFingerprint, Google, Invitation, Window,
    },
    moonmail_network::{
        Account, Auth, CredentialStore, ExposeSecret, Keychain, Provider, SecretString,
        WriteAccess, calendar_key,
    },
    serde::{Deserialize, Serialize},
    std::{
        collections::{BTreeMap, HashMap, HashSet},
        path::{Path, PathBuf},
        sync::{Arc, Mutex, mpsc},
        time::{Duration, Instant},
    },
};

#[derive(Serialize)]
pub(super) struct View {
    account: String,
    calendars: Vec<Calendar>,
    selected: Option<Calendar>,
    invitation_id: String,
    revision: String,
    #[serde(flatten)]
    layout: Layout,
    folder: Option<PathBuf>,
    events: Vec<Event>,
}

#[derive(Clone)]
struct CachedEvent {
    event: Event,
    utc_start: NaiveDateTime,
    utc_end: NaiveDateTime,
    local_start: NaiveDateTime,
    local_end: NaiveDateTime,
    all_day: bool,
}

impl CachedEvent {
    fn from_event(event: Event) -> Option<Self> {
        let (utc_start, utc_end) = event.span_in(&Utc)?;
        let (local_start, local_end) = event.span_in(&Local)?;
        let all_day = event.start.len() == 10;
        Some(Self {
            event,
            utc_start,
            utc_end,
            local_start,
            local_end,
            all_day,
        })
    }

    fn intersects(&self, range: &Window) -> bool {
        self.utc_start.date() < range.end
            && (self.utc_end.date() > range.start
                || (self.utc_end.date() == range.start
                    && (self.utc_end.time() != NaiveTime::MIN || self.utc_start == self.utc_end)))
    }
}

fn cache_events(events: Vec<Event>) -> Vec<CachedEvent> {
    let mut cached: Vec<_> = events
        .into_iter()
        .filter_map(CachedEvent::from_event)
        .collect();
    cached.sort_by(|a, b| {
        a.event
            .start
            .cmp(&b.event.start)
            .then(a.event.title.cmp(&b.event.title))
    });
    cached
}

fn display_range(anchor: NaiveDate, mode: Mode) -> Result<Window> {
    let window = layout::window(anchor, mode)?;
    // Calendar backends take UTC dates, while the display window is local.
    Ok(Window {
        start: window.start - Days::new(1),
        end: window.end + Days::new(1),
    })
}

/// Remote fetch window: cover adjacent months for Day/Week/Month so navigation
/// and mode changes stay in memory, and the full year for Year view.
fn remote_fetch_range(anchor: NaiveDate, mode: Mode) -> Result<Window> {
    let required = display_range(anchor, mode)?;
    if mode == Mode::Year {
        return Ok(required);
    }
    let first = anchor.with_day(1).context("Invalid calendar month")?;
    let start = (first - Months::new(1)) - Days::new(7);
    let end = (first + Months::new(2)) + Days::new(7);
    Ok(Window {
        start: start.min(required.start),
        end: end.max(required.end),
    })
}

fn build_view(
    account: &str,
    calendars: Vec<Calendar>,
    selected: Option<Calendar>,
    folder: Option<PathBuf>,
    anchor: NaiveDate,
    mode: Mode,
    cached: &[CachedEvent],
) -> Result<View> {
    let range = display_range(anchor, mode)?;
    let matching: Vec<&CachedEvent> = cached.iter().filter(|e| e.intersects(&range)).collect();
    ensure!(
        matching.len() <= 10000,
        "Period exceeds the 10,000-event display limit"
    );
    let layout = Layout::from_spans(
        anchor,
        mode,
        matching.iter().map(|e| TimedSpan {
            start: e.local_start,
            end: e.local_end,
            all_day: e.all_day,
            title: &e.event.title,
        }),
    )?;
    let events = if mode == Mode::Year {
        Vec::new()
    } else {
        matching.into_iter().map(|e| e.event.clone()).collect()
    };
    Ok(View {
        account: account.into(),
        calendars,
        selected,
        invitation_id: uuid::Uuid::new_v4().to_string(),
        revision: uuid::Uuid::new_v4().to_string(),
        layout,
        folder,
        events,
    })
}

enum Operation {
    Load,
    Connect(String),
    /// Changes carry the account's permission to change its server.
    Invite(WriteAccess, Invitation),
    Accept(WriteAccess, Event),
}

struct RemoteCacheUpdate {
    account: String,
    calendars: Vec<Calendar>,
    calendar_id: Option<String>,
    range: Window,
    events: Vec<CachedEvent>,
}

fn load_remote(
    api: &impl CalendarApi,
    account: &str,
    id: &str,
    anchor: NaiveDate,
    mode: Mode,
    op: Operation,
    known: Option<(Vec<Calendar>, Calendar)>,
) -> Result<(View, RemoteCacheUpdate)> {
    let fetch_range = match op {
        Operation::Load | Operation::Connect(_) => remote_fetch_range(anchor, mode)?,
        Operation::Invite(..) | Operation::Accept(..) => display_range(anchor, mode)?,
    };
    let (calendars, selected) = if let Some((calendars, selected)) = known {
        (calendars, Some(selected))
    } else {
        let calendars = api.calendars()?;
        ensure!(calendars.len() <= 256, "More than 256 calendars");
        let selected = if id.is_empty() {
            calendars.first()
        } else {
            Some(
                calendars
                    .iter()
                    .find(|c| c.id == id)
                    .context("Calendar is no longer available")?,
            )
        }
        .cloned();
        (calendars, selected)
    };
    let mut cached = Vec::new();
    if let Some(c) = &selected {
        let changed = matches!(op, Operation::Invite(..) | Operation::Accept(..));
        match op {
            Operation::Load | Operation::Connect(_) => {},
            Operation::Invite(access, i) => api.invite(&access, c, &i)?,
            Operation::Accept(access, e) => api.accept(&access, c, &e)?,
        }
        let fetched = api.events(c, &fetch_range).with_context(|| {
            if changed {
                "Calendar updated. Refresh to reload events."
            } else {
                "Could not load calendar events"
            }
        })?;
        ensure!(
            fetched.len() <= 10000,
            "Period exceeds the 10,000-event display limit"
        );
        cached = cache_events(fetched);
    }
    let view = build_view(
        account,
        calendars.clone(),
        selected.clone(),
        None,
        anchor,
        mode,
        &cached,
    )?;
    let update = RemoteCacheUpdate {
        account: account.into(),
        calendars,
        calendar_id: selected.map(|c| c.id),
        range: fetch_range,
        events: cached,
    };
    Ok((view, update))
}

#[derive(Default)]
struct CachedRange {
    updated: Option<chrono::DateTime<Local>>,
    covered: Vec<Window>,
    events: Vec<CachedEvent>,
}

impl CachedRange {
    fn covers(&self, range: &Window) -> bool {
        self.covered
            .iter()
            .any(|w| w.start <= range.start && w.end >= range.end)
    }

    fn merge(&mut self, fetched_range: Window, fetched: Vec<CachedEvent>) {
        self.updated = Some(Local::now());
        let replaced: HashSet<_> = fetched
            .iter()
            .map(|e| (&e.event.id, &e.event.recurrence_id))
            .collect();
        self.events.retain(|e| {
            !e.intersects(&fetched_range)
                && !replaced.contains(&(&e.event.id, &e.event.recurrence_id))
        });
        self.events.extend(fetched);
        self.events.sort_by(|a, b| {
            a.event
                .start
                .cmp(&b.event.start)
                .then(a.event.title.cmp(&b.event.title))
                .then(a.event.id.cmp(&b.event.id))
        });
        self.events.dedup_by(|a, b| {
            a.event.id == b.event.id
                && a.event.recurrence_id == b.event.recurrence_id
                && a.event.start == b.event.start
                && a.event.end == b.event.end
        });
        self.covered.push(fetched_range);
        self.covered.sort_by_key(|w| (w.start, w.end));
        let mut merged: Vec<Window> = Vec::with_capacity(self.covered.len());
        for w in self.covered.drain(..) {
            if let Some(last) = merged.last_mut()
                && w.start <= last.end
            {
                if w.end > last.end {
                    last.end = w.end;
                }
            } else {
                merged.push(w);
            }
        }
        self.covered = merged;
    }
}

#[derive(Default)]
struct AccountCache {
    calendars: Vec<Calendar>,
    events: HashMap<String, CachedRange>,
}

struct RemoteJob {
    account: String,
    writing: bool,
    receiver: mpsc::Receiver<RemoteJobResult>,
}

struct RemoteJobResult {
    generation: u64,
    result: Result<(View, RemoteCacheUpdate)>,
}

const REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const CALENDAR_LIST: &str = "calendar-list.json";
const REMOTE_PREF: &str = "calendar-source.json";

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct RemoteSelection {
    account: String,
    calendar: String,
}

#[derive(Default)]
pub(super) struct RemoteSource {
    accounts: HashMap<String, AccountCache>,
    catalog: BTreeMap<String, Vec<Calendar>>,
    saved: Option<RemoteSelection>,
    checked: Option<Instant>,
    last_error: Option<String>,
    #[cfg(test)]
    fixture: Option<url::Url>,
    job: Option<RemoteJob>,
    generation: u64,
}

impl RemoteSource {
    pub(super) fn writing(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.writing)
    }

    pub(super) fn status(&self, view: Option<&View>) -> Option<String> {
        if self.job.is_some() {
            return Some("Syncing calendar…".into());
        }
        let view = view?;
        let calendar = view.selected.as_ref()?;
        let updated = self.cached_events(&view.account, &calendar.id)?.updated?;
        Some(format!("Last synced {}", updated.format("%H:%M")))
    }

    pub(super) fn evict(&mut self, account: &str) {
        self.accounts.remove(account);
        if self.job.as_ref().is_some_and(|job| job.account == account) {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    // Store collection names and IDs so the source picker can switch accounts
    // after a restart. Events and credentials are never written to this file.
    fn update_catalog(
        &mut self,
        root: &Path,
        account: &str,
        calendars: Option<&[Calendar]>,
    ) -> Result<()> {
        if self.catalog.get(account).map(Vec::as_slice) == calendars {
            return Ok(());
        }
        let mut next = self.catalog.clone();
        if let Some(calendars) = calendars {
            next.insert(account.to_owned(), calendars.to_vec());
        } else {
            next.remove(account);
        }
        let mut tmp = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(&mut tmp, &next)?;
        tmp.persist(root.join(CALENDAR_LIST))?;
        self.catalog = next;
        Ok(())
    }

    fn remember(&mut self, root: &Path, selection: Option<RemoteSelection>) -> Result<()> {
        if self.saved == selection {
            return Ok(());
        }
        let pref = root.join(REMOTE_PREF);
        if let Some(source) = &selection {
            let mut tmp = tempfile::NamedTempFile::new_in(root)?;
            serde_json::to_writer(&mut tmp, source)?;
            tmp.persist(pref)?;
        } else if let Err(error) = std::fs::remove_file(pref)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(error.into());
        }
        self.saved = selection;
        Ok(())
    }

    fn record(&mut self, update: RemoteCacheUpdate) {
        let entry = self.accounts.entry(update.account).or_default();
        entry.calendars = update.calendars;
        if let Some(id) = update.calendar_id {
            entry
                .events
                .entry(id)
                .or_default()
                .merge(update.range, update.events);
        }
    }

    fn resolve(&self, account: &str, id: &str) -> Option<(Vec<Calendar>, Calendar)> {
        let cache = self.accounts.get(account)?;
        let selected = if id.is_empty() {
            cache.calendars.first()
        } else {
            cache.calendars.iter().find(|c| c.id == id)
        }?;
        Some((cache.calendars.clone(), selected.clone()))
    }

    fn cached_events(&self, account: &str, calendar_id: &str) -> Option<&CachedRange> {
        self.accounts.get(account)?.events.get(calendar_id)
    }
}

/// Standalone calendar state shared between the dedicated `provider:calendar`
/// thread (which serves every UI interaction without mail sync/SQLite blocking)
/// and `provider:mail` (for MCP `app_state`/`app_action`, disconnect eviction,
/// and unit tests).
pub(super) struct CalendarState {
    root: PathBuf,
    demo: bool,
    pub(super) view: Option<View>,
    pub(super) local: LocalSource,
    pub(super) remote: RemoteSource,
    pub(super) active: bool,
    pub(super) error: String,
    host: Option<Handle>,
    disconnecting: HashSet<String>,
}

/// Thread-safe handle to the shared calendar state. Locks are held only for
/// sub-millisecond in-memory operations; disk/network I/O runs on background threads.
#[derive(Clone)]
pub struct CalendarSlot(Arc<Mutex<CalendarState>>);

pub(super) struct CalendarDisconnect {
    slot: CalendarSlot,
    email: String,
}

impl Drop for CalendarDisconnect {
    fn drop(&mut self) {
        self.slot.with(|cal| cal.disconnecting.remove(&self.email));
    }
}

impl CalendarSlot {
    pub fn new(root: PathBuf, demo: bool) -> Self {
        Self(Arc::new(Mutex::new(CalendarState {
            root,
            demo,
            view: None,
            local: LocalSource::default(),
            remote: RemoteSource::default(),
            active: false,
            error: String::new(),
            host: None,
            disconnecting: HashSet::new(),
        })))
    }

    pub(super) fn with<R>(&self, f: impl FnOnce(&mut CalendarState) -> R) -> R {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }

    pub(super) fn begin_disconnect(&self, email: &str) -> Result<CalendarDisconnect> {
        self.with(|cal| -> Result<()> {
            ensure!(
                !cal.remote
                    .job
                    .as_ref()
                    .is_some_and(|job| job.writing && job.account == email),
                "Wait for this account's calendar operation to finish before disconnecting"
            );
            ensure!(
                cal.disconnecting.insert(email.to_owned()),
                "Account is disconnecting"
            );
            Ok(())
        })?;
        Ok(CalendarDisconnect {
            slot: self.clone(),
            email: email.to_owned(),
        })
    }

    pub(super) fn has_provider(&self) -> bool {
        self.with(|cal| cal.host.is_some())
    }

    pub(super) fn is_active(&self) -> bool {
        self.with(|cal| cal.active)
    }
}

/// Dedicated native provider (`provider:calendar`, published as `app.calendar`)
/// so calendar view switches never wait behind mail syncing, indexing, or SQLite.
pub struct CalendarProvider {
    slot: CalendarSlot,
}

impl CalendarProvider {
    pub fn new(slot: CalendarSlot) -> Self {
        Self { slot }
    }
}

impl Native for CalendarProvider {
    fn start(&mut self, host: &Handle) -> std::result::Result<(), String> {
        let snapshot = self.slot.with(|cal| {
            cal.host = Some(host.clone());
            if let Err(error) = cal.prewarm() {
                cal.error = format!("Could not restore calendar source: {error:#}");
            }
            cal.snapshot()
        });
        host.publish_json(&snapshot);
        Ok(())
    }

    fn receive(&mut self, host: &Handle, _from: &str, message: Data) {
        let action = message
            .get("action")
            .and_then(Data::as_str)
            .unwrap_or_default();
        let publish = self.slot.with(|cal| {
            let had_error = !cal.error.is_empty();
            cal.error.clear();
            let changed = if action == "calendar_leave" {
                cal.active = false;
                false
            } else {
                let result = if action == "calendar_jump" {
                    cal.jump(&message)
                } else {
                    cal.handle(action, &message)
                };
                match result {
                    Ok(changed) => changed,
                    Err(error) => {
                        cal.error = format!("{error:#}");
                        true
                    },
                }
            };
            (changed || had_error).then(|| cal.snapshot())
        });
        if let Some(snapshot) = publish {
            host.publish_json(&snapshot);
        }
    }

    fn tick(&mut self, host: &Handle) {
        let publish = self.slot.with(|cal| {
            let mut changed = cal.poll_folder().unwrap_or_else(|e| {
                cal.error = format!("{e:#}");
                true
            });
            changed |= cal.poll_remote().unwrap_or_else(|e| {
                cal.error = format!("{e:#}");
                true
            });
            changed.then(|| cal.snapshot())
        });
        if let Some(snapshot) = publish {
            host.publish_json(&snapshot);
        }
    }
}

impl CalendarState {
    pub(super) fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "view": self.view,
            "sync_status": self.remote.status(self.view.as_ref()),
            "writing": self.remote.writing(),
            "catalog": self.remote.catalog,
            "error": self.error,
        })
    }

    pub(super) fn publish_if_connected(&self) {
        if let Some(host) = &self.host {
            host.publish_json(&self.snapshot());
        }
    }

    pub(super) fn prewarm(&mut self) -> Result<()> {
        match std::fs::read(self.root.join(CALENDAR_LIST)) {
            Ok(bytes) => self.remote.catalog = serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(error) => return Err(error.into()),
        }
        match std::fs::read(self.root.join(REMOTE_PREF)) {
            Ok(bytes) => {
                self.remote.saved = Some(serde_json::from_slice(&bytes)?);
                return Ok(());
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(error) => return Err(error.into()),
        }
        let pref = self.root.join(FOLDER_PREF);
        let default_dir = self.root.join("Calendars");
        let should_warm = pref.exists()
            || Folder(default_dir)
                .fingerprint()
                .is_ok_and(|fp| !fp.is_empty());
        if should_warm {
            let today = Local::now().date_naive();
            let _ = self
                .local
                .start(self.root.clone(), None, today, Mode::Month);
        }
        Ok(())
    }

    pub(super) fn agent_state(&self) -> serde_json::Value {
        let Some(view) = &self.view else {
            return serde_json::Value::Null;
        };
        let events: Vec<&Event> = if view.layout.mode == Mode::Year {
            let cached: &[CachedEvent] = if view.folder.is_some() {
                self.local
                    .cache
                    .as_ref()
                    .map_or(&[], |c| c.events.as_slice())
            } else if let Some(sel) = &view.selected {
                self.remote
                    .cached_events(&view.account, &sel.id)
                    .map_or(&[], |c| c.events.as_slice())
            } else {
                &[]
            };
            let range = display_range(view.layout.anchor, Mode::Year).ok();
            cached
                .iter()
                .filter(|e| range.is_none_or(|r| e.intersects(&r)))
                .take(100)
                .map(|e| &e.event)
                .collect()
        } else {
            view.events.iter().take(100).collect()
        };
        serde_json::json!({
            "mode": view.layout.mode,
            "anchor": view.layout.anchor,
            "title": view.layout.title(),
            "today": view.layout.today(),
            "account": view.account,
            "read_only_folder": view.folder.is_some(),
            "selected": view.selected,
            "calendars": view.calendars,
            "events": events,
        })
    }

    pub(super) fn evict_account(&mut self, email: &str, clear_view: bool) -> Result<()> {
        if clear_view
            && self
                .remote
                .saved
                .as_ref()
                .is_some_and(|s| s.account == email)
        {
            self.remote.remember(&self.root, None)?;
        }
        if clear_view {
            self.remote.update_catalog(&self.root, email, None)?;
        }
        self.remote.evict(email);
        if clear_view
            && self
                .view
                .as_ref()
                .is_some_and(|view| view.folder.is_none() && view.account == email)
        {
            self.view = None;
        }
        Ok(())
    }

    pub(super) fn jump(&mut self, msg: &Data) -> Result<bool> {
        let view = self.view.as_ref().context("Open a calendar first")?;
        let action = if view.folder.is_some() {
            "calendar_folder"
        } else {
            "calendar_load"
        };
        let anchor = msg
            .get("anchor")
            .and_then(Data::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| view.layout.anchor.to_string());
        let refresh = msg.get("refresh").and_then(Data::as_bool).unwrap_or(false);
        let data = Data::map([
            ("anchor", Data::from(anchor)),
            (
                "mode",
                Data::from(msg.get("mode").and_then(Data::as_str).unwrap_or("month")),
            ),
            ("account", Data::from(view.account.clone())),
            (
                "calendar",
                Data::from(view.selected.as_ref().map_or("", |c| c.id.as_str())),
            ),
            ("refresh", Data::Bool(refresh)),
        ]);
        self.handle(action, &data)
    }

    /// Returns whether the published snapshot changed and should be pushed to the UI.
    pub(super) fn handle(&mut self, action: &str, msg: &Data) -> Result<bool> {
        let text = |key| msg.get(key).and_then(Data::as_str).unwrap_or("");
        let refresh = msg.get("refresh").and_then(Data::as_bool).unwrap_or(false);
        // Drain any completed startup pre-warm before deciding whether we need a new load.
        let mut drained = false;
        if self.local.job.is_some() {
            drained = self.poll_folder()?;
        }
        if action != "calendar_connect" {
            self.active = true;
        }
        if action == "calendar_open" {
            if self.view.is_some() || self.remote.job.is_some() || self.local.job.is_some() {
                return Ok(drained);
            }
            if let Some(source) = &self.remote.saved {
                let data = Data::map([
                    ("account", Data::from(source.account.clone())),
                    ("calendar", Data::from(source.calendar.clone())),
                ]);
                return self.handle("calendar_load", &data);
            }
        }
        ensure!(!self.remote.writing(), "Calendar operation in progress");
        let anchor = if text("anchor").is_empty() {
            Local::now().date_naive()
        } else {
            text("anchor").parse::<NaiveDate>()?
        };
        let mode = Mode::parse(text("mode"))?;
        layout::window(anchor, mode)?;
        if matches!(
            action,
            "calendar_folder" | "calendar_open" | "calendar_attach"
        ) {
            let path = if action == "calendar_attach" {
                let Some(Data::List(paths)) = msg.get("paths") else {
                    bail!("Choose a calendar folder")
                };
                ensure!(paths.len() == 1, "Choose one calendar folder");
                Some(PathBuf::from(
                    paths[0].as_str().context("Invalid calendar path")?,
                ))
            } else {
                None
            };

            // Cancel any pending remote calendar fetch when switching to a local folder.
            self.remote.generation = self.remote.generation.wrapping_add(1);
            self.remote.job = None;
            if path.is_none() && !refresh {
                let target = self
                    .view
                    .as_ref()
                    .and_then(|v| v.folder.clone())
                    .or_else(|| resolve_saved_folder(&self.root).ok());
                if let Some(target) = target
                    && let Ok(fp) = Folder(target.clone()).fingerprint()
                {
                    if let Some(cache) = &self.local.cache
                        && cache.path == target
                        && cache.fingerprint == fp
                    {
                        let view = build_view(
                            "",
                            vec![cache.calendar.clone()],
                            Some(cache.calendar.clone()),
                            Some(cache.path.clone()),
                            anchor,
                            mode,
                            &cache.events,
                        )?;
                        self.view = Some(view);
                        self.remote.remember(&self.root, None)?;
                        self.local.checked = Some(Instant::now());
                        self.local.generation = self.local.generation.wrapping_add(1);
                        self.local.job = None;
                        return Ok(true);
                    }
                    if fp.is_empty() {
                        let calendar = folder_calendar(&target);
                        let cached = CachedFolder {
                            path: target.clone(),
                            fingerprint: fp,
                            calendar: calendar.clone(),
                            events: Vec::new(),
                        };
                        let view = build_view(
                            "",
                            vec![calendar.clone()],
                            Some(calendar),
                            Some(target),
                            anchor,
                            mode,
                            &cached.events,
                        )?;
                        self.local.cache = Some(cached);
                        self.view = Some(view);
                        self.remote.remember(&self.root, None)?;
                        self.local.checked = Some(Instant::now());
                        self.local.generation = self.local.generation.wrapping_add(1);
                        self.local.job = None;
                        return Ok(true);
                    }
                }
            }
            self.local.start(self.root.clone(), path, anchor, mode)?;
            return Ok(drained);
        }
        ensure!(
            !self.disconnecting.contains(text("account")),
            "Account is disconnecting"
        );
        let account = Account::load_for(&self.root, text("account"))?
            .context("Choose a connected calendar account")?;
        ensure!(!account.offline, "This account is offline");
        let id = text("calendar").to_owned();
        // A late folder read must never replace a newly selected remote calendar.
        self.local.job = None;
        let is_read_only = action == "calendar_load";
        if is_read_only && !refresh {
            let range = display_range(anchor, mode)?;
            if let Some((calendars, selected)) = self.remote.resolve(&account.email, &id) {
                let cached_range = self.remote.cached_events(&account.email, &selected.id);
                let covered = cached_range.is_some_and(|entry| entry.covers(&range));
                let cached_events: &[CachedEvent] =
                    cached_range.map_or(&[], |entry| entry.events.as_slice());
                let view = build_view(
                    &account.email,
                    calendars.clone(),
                    Some(selected.clone()),
                    None,
                    anchor,
                    mode,
                    cached_events,
                )?;
                self.remote.remember(
                    &self.root,
                    Some(RemoteSelection {
                        account: account.email.clone(),
                        calendar: selected.id.clone(),
                    }),
                )?;
                self.view = Some(view);
                self.remote.job = None;
                if covered {
                    // Full cache hit: render immediately without network or Keychain I/O.
                    return Ok(true);
                }
                // Optimistically switched view immediately; fetch missing range in background
                // without repeating account verification or calendar discovery.
                self.start_remote_fetch(
                    account,
                    selected.id.clone(),
                    anchor,
                    mode,
                    Operation::Load,
                    Some((calendars, selected)),
                )?;
                return Ok(true);
            }
        }
        if is_read_only {
            self.start_remote_fetch(account, id, anchor, mode, Operation::Load, None)?;
            return Ok(true);
        }
        let op = match action {
            "calendar_invite" | "calendar_accept" => {
                let view = self
                    .view
                    .as_ref()
                    .filter(|v| {
                        v.account == account.email
                            && v.selected.as_ref().is_some_and(|c| c.id == id)
                            && v.layout.anchor == anchor
                            && v.layout.mode == mode
                    })
                    .context("Refresh the calendar first")?;
                let access = account
                    .write_access()
                    .context("This account is read-only; calendars are not changed")?;
                if action == "calendar_accept" {
                    Operation::Accept(
                        access,
                        view.events
                            .iter()
                            .find(|e| e.id == text("event") && e.etag == text("etag") && e.pending)
                            .context("Refresh this invitation")?
                            .clone(),
                    )
                } else {
                    let parse = |s: &str| {
                        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M")
                            .map(|d| d.and_utc())
                            .context("Use YYYY-MM-DD HH:MM in UTC")
                    };
                    ensure!(
                        view.invitation_id == text("invitation_id"),
                        "Reopen the invitation form"
                    );
                    Operation::Invite(
                        access,
                        Invitation::new(
                            uuid::Uuid::parse_str(&view.invitation_id)?,
                            text("title"),
                            text("guest"),
                            parse(text("start"))?,
                            parse(text("end"))?,
                        )?,
                    )
                }
            },
            "calendar_connect" => Operation::Connect(text("endpoint").to_owned()),
            _ => bail!("Unknown calendar operation"),
        };
        self.start_remote_fetch(account, id, anchor, mode, op, None)?;
        Ok(true)
    }

    fn start_remote_fetch(
        &mut self,
        account: Account,
        id: String,
        anchor: NaiveDate,
        mode: Mode,
        op: Operation,
        known: Option<(Vec<Calendar>, Calendar)>,
    ) -> Result<()> {
        if self.demo {
            bail!("Demo mode is offline. Launch `just run` to connect an account.");
        }
        let generation = self.remote.generation.wrapping_add(1);
        let (tx, rx) = mpsc::channel();
        let writing = !matches!(op, Operation::Load);
        ensure!(
            !self.disconnecting.contains(&account.email),
            "Account is disconnecting"
        );
        let job_account = account.email.clone();
        #[cfg(test)]
        let fixture = self.remote.fixture.clone();
        std::thread::Builder::new()
            .name("calendar-remote".into())
            .spawn(move || {
                let result = fetch_remote(
                    &account,
                    &id,
                    anchor,
                    mode,
                    op,
                    known,
                    #[cfg(test)]
                    fixture,
                );
                let _ = tx.send(RemoteJobResult { generation, result });
            })?;
        self.remote.generation = generation;
        self.remote.checked = Some(Instant::now());
        self.remote.job = Some(RemoteJob {
            account: job_account,
            writing,
            receiver: rx,
        });
        Ok(())
    }

    pub(super) fn poll_remote(&mut self) -> Result<bool> {
        let Some(job) = &self.remote.job else {
            if self.active
                && self
                    .remote
                    .checked
                    .is_some_and(|t| t.elapsed() >= REFRESH_INTERVAL)
                && self.local.job.is_none()
                && self.view.as_ref().is_none_or(|v| v.folder.is_none())
                && let Some(source) = &self.remote.saved
            {
                self.remote.checked = Some(Instant::now());
                if let Some(account) = Account::load_for(&self.root, &source.account)?
                    && !account.offline
                {
                    let (anchor, mode) = self.view.as_ref().map_or_else(
                        || (Local::now().date_naive(), Mode::Month),
                        |v| (v.layout.anchor, v.layout.mode),
                    );
                    self.start_remote_fetch(
                        account,
                        source.calendar.clone(),
                        anchor,
                        mode,
                        Operation::Load,
                        None,
                    )?;
                    return Ok(true);
                }
            }
            return Ok(false);
        };
        let received = match job.receiver.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return Ok(false),
            Err(e) => {
                self.remote.job = None;
                return Err(e.into());
            },
        };
        let writing = job.writing;
        self.remote.job = None;
        self.remote.checked = Some(Instant::now());
        if received.generation != self.remote.generation {
            return Ok(true);
        }
        let (mut view, update) = received.result.inspect_err(|e| {
            self.remote.last_error = Some(format!("{e:#}"));
        })?;
        let recovered = self
            .remote
            .last_error
            .take()
            .is_some_and(|e| self.error == e);
        if recovered {
            self.error.clear();
        }
        self.remote.remember(
            &self.root,
            Some(RemoteSelection {
                account: view.account.clone(),
                calendar: update.calendar_id.clone().unwrap_or_default(),
            }),
        )?;
        self.remote
            .update_catalog(&self.root, &update.account, Some(&update.calendars))?;
        self.remote.record(update);
        if !writing
            && let Some(current) = &self.view
            && current.account == view.account
            && current.selected == view.selected
            && current.layout.anchor == view.layout.anchor
            && current.layout.mode == view.layout.mode
        {
            if current.calendars == view.calendars
                && current.events == view.events
                && current.layout == view.layout
            {
                return Ok(true);
            }
            view.invitation_id.clone_from(&current.invitation_id);
        }
        self.view = Some(view);
        Ok(true)
    }

    pub(super) fn poll_folder(&mut self) -> Result<bool> {
        if let Some(job) = &self.local.job {
            let received = match job.try_recv() {
                Ok(v) => v,
                Err(mpsc::TryRecvError::Empty) => return Ok(false),
                Err(e) => {
                    self.local.job = None;
                    return Err(e.into());
                },
            };
            self.local.job = None;
            if received.generation != self.local.generation {
                return Ok(false);
            }
            let cached = received.result.inspect_err(|error| {
                self.local.last_error = Some(format!("{error:#}"));
            })?;
            let view = build_view(
                "",
                vec![cached.calendar.clone()],
                Some(cached.calendar.clone()),
                Some(cached.path.clone()),
                received.anchor,
                received.mode,
                &cached.events,
            )?;
            if received.picked {
                let mut tmp = tempfile::NamedTempFile::new_in(&self.root)?;
                serde_json::to_writer(&mut tmp, &cached.path)?;
                tmp.persist(self.root.join(FOLDER_PREF))?;
            }
            self.remote.remember(&self.root, None)?;
            self.local.cache = Some(cached);
            let recovered = self
                .local
                .last_error
                .take()
                .is_some_and(|error| self.error == error);
            if recovered {
                self.error.clear();
            }
            if self.view.as_ref().is_some_and(|old| {
                old.folder == view.folder && old.layout == view.layout && old.events == view.events
            }) {
                return Ok(recovered);
            }
            self.view = Some(view);
            return Ok(true);
        }
        if self.active
            && self.remote.job.is_none()
            && self
                .local
                .checked
                .is_some_and(|t| t.elapsed() >= REFRESH_INTERVAL)
            && let Some(view) = self.view.as_ref().filter(|v| v.folder.is_some())
        {
            // Cheap stat check first: skip background parsing if no .ics file changed.
            let unchanged = view.folder.as_ref().is_some_and(|path| {
                self.local.cache.as_ref().is_some_and(|cache| {
                    cache.path == *path
                        && Folder(path.clone())
                            .fingerprint()
                            .is_ok_and(|fp| fp == cache.fingerprint)
                })
            });
            if unchanged {
                self.local.checked = Some(Instant::now());
            } else {
                self.local.start(
                    self.root.clone(),
                    None,
                    view.layout.anchor,
                    view.layout.mode,
                )?;
            }
        }
        Ok(false)
    }
}

impl Mail {
    pub(super) fn prewarm_calendar(&mut self) -> Result<()> {
        if self.calendar_slot.has_provider() {
            return Ok(());
        }
        self.calendar_slot.with(CalendarState::prewarm)
    }

    pub(super) fn calendar_agent_state(&self) -> serde_json::Value {
        self.calendar_slot.with(|cal| cal.agent_state())
    }

    pub(super) fn evict_calendar_account(&mut self, email: &str, clear_view: bool) -> Result<()> {
        self.calendar_slot.with(|cal| {
            cal.evict_account(email, clear_view)?;
            cal.publish_if_connected();
            Ok(())
        })
    }

    pub(super) fn calendar_jump(&mut self, msg: &Data) -> Result<bool> {
        self.calendar_slot.with(|cal| {
            let changed = cal.jump(msg)?;
            if changed {
                cal.publish_if_connected();
            }
            Ok(changed)
        })
    }

    pub(super) fn handle_calendar(&mut self, action: &str, msg: &Data) -> Result<bool> {
        self.calendar_slot.with(|cal| {
            let changed = cal.handle(action, msg)?;
            if changed {
                cal.publish_if_connected();
            }
            Ok(changed)
        })
    }

    pub(super) fn poll_calendar_remote(&mut self) -> Result<bool> {
        if self.calendar_slot.has_provider() {
            return Ok(false);
        }
        self.calendar_slot.with(|cal| {
            cal.error.clone_from(&self.error);
            let res = cal.poll_remote();
            if cal.error.is_empty() && !self.error.is_empty() {
                self.error.clear();
            }
            res
        })
    }

    pub(super) fn poll_calendar_folder(&mut self) -> Result<bool> {
        if self.calendar_slot.has_provider() {
            return Ok(false);
        }
        self.calendar_slot.with(|cal| {
            cal.error.clone_from(&self.error);
            let res = cal.poll_folder();
            if cal.error.is_empty() && !self.error.is_empty() {
                self.error.clear();
            }
            res
        })
    }
}

fn fetch_remote(
    account: &Account,
    id: &str,
    anchor: NaiveDate,
    mode: Mode,
    op: Operation,
    known: Option<(Vec<Calendar>, Calendar)>,
    #[cfg(test)] fixture: Option<url::Url>,
) -> Result<(View, RemoteCacheUpdate)> {
    #[cfg(test)]
    if let Some(url) = fixture {
        let api = CalDav::new(url, &account.email, "fixture".into())?;
        return load_remote(&api, &account.email, id, anchor, mode, op, known);
    }
    let key = calendar_key(account.provider, &account.email);
    match account.provider {
        Provider::Google => {
            let auth = Auth::new(Keychain);
            if matches!(op, Operation::Connect(_)) {
                auth.authorize_google_calendar(&account.email)?
            }
            let token = auth
                .google_calendar_token(&account.email)
                .context("Connect Google Calendar in Settings → Internet Accounts")?;
            let google = Google::new(token)?;
            if known.is_none() {
                google.verify_account(&account.email)?;
            }
            load_remote(&google, &account.email, id, anchor, mode, op, known)
        },
        Provider::Fastmail | Provider::Icloud | Provider::Other => {
            // Bind the password to the exact endpoint in the same Keychain
            // item. Editing the custom URL requires a new secure prompt.
            let connect = matches!(op, Operation::Connect(_));
            let (root, password) = if let Operation::Connect(endpoint) = &op {
                let root = url::Url::parse(match account.provider {
                    Provider::Fastmail => "https://caldav.fastmail.com/",
                    Provider::Icloud => "https://caldav.icloud.com/",
                    _ => endpoint,
                })
                .context("Enter the CalDAV discovery URL")?;
                let label = format!(
                    "{} on {}",
                    account.email,
                    root.host_str().context("Missing calendar host")?
                );
                (root, crate::account_setup::prompt_password(&label)?)
            } else {
                let _lock = Keychain.lock(&key)?;
                let record = Keychain
                    .load(&key)?
                    .context("Connect this calendar in Settings → Internet Accounts with a calendar-enabled app password")?;
                let (root, password) = record
                    .expose_secret()
                    .split_once('\n')
                    .context("Reconnect this calendar")?;
                (root.parse()?, SecretString::from(password))
            };
            let api = CalDav::new(root.clone(), &account.email, password.clone())?;
            let loaded = load_remote(&api, &account.email, id, anchor, mode, op, known)?;
            if connect {
                let _lock = Keychain.lock(&key)?;
                let record =
                    SecretString::from(format!("{}\n{}", root.as_str(), password.expose_secret()));
                Keychain.save(&key, &record)?;
            }
            Ok(loaded)
        },
        _ => bail!("This account has no calendar provider"),
    }
}

const FOLDER_PREF: &str = "calendar-folder.json";

fn folder_calendar(path: &Path) -> Calendar {
    Calendar {
        id: "ics".into(),
        name: path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Calendar folder")
            .into(),
    }
}

fn resolve_saved_folder(root: &Path) -> Result<PathBuf> {
    let pref = root.join(FOLDER_PREF);
    match std::fs::read(&pref) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let path = root.join("Calendars");
            std::fs::create_dir_all(&path)?;
            Ok(path)
        },
        Err(e) => Err(e.into()),
    }
}

struct CachedFolder {
    path: PathBuf,
    fingerprint: FolderFingerprint,
    calendar: Calendar,
    events: Vec<CachedEvent>,
}

struct FolderJobResult {
    picked: bool,
    generation: u64,
    anchor: NaiveDate,
    mode: Mode,
    result: Result<CachedFolder>,
}

#[derive(Default)]
pub(super) struct LocalSource {
    job: Option<mpsc::Receiver<FolderJobResult>>,
    generation: u64,
    cache: Option<CachedFolder>,
    checked: Option<Instant>,
    last_error: Option<String>,
}

impl LocalSource {
    fn start(
        &mut self,
        root: PathBuf,
        pick: Option<PathBuf>,
        anchor: NaiveDate,
        mode: Mode,
    ) -> Result<()> {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("calendar-folder".into())
            .spawn(move || {
                let result = (|| {
                    let path = if let Some(path) = &pick {
                        path.clone()
                    } else {
                        resolve_saved_folder(&root)?
                    };
                    let (fingerprint, calendar, events) = Folder(path.clone()).load_all()?;
                    Ok(CachedFolder {
                        path,
                        fingerprint,
                        calendar,
                        events: cache_events(events),
                    })
                })();
                let _ = tx.send(FolderJobResult {
                    picked: pick.is_some(),
                    generation,
                    anchor,
                    mode,
                    result,
                });
            })?;
        self.job = Some(rx);
        self.checked = Some(Instant::now());
        Ok(())
    }
}

#[cfg(feature = "capture")]
pub(super) fn capture(root: &Path, mode: &str) -> Result<View> {
    let path = root.join("Calendars");
    let (_, calendar, events) = Folder(path.clone()).load_all()?;
    let cached = cache_events(events);
    build_view(
        "",
        vec![calendar.clone()],
        Some(calendar),
        Some(path),
        "2026-11-25".parse()?,
        Mode::parse(mode)?,
        &cached,
    )
}

#[cfg(test)]
mod tests {
    use {
        super::{
            super::tests::{data, ui_workspace},
            *,
        },
        serde_json::json,
    };

    fn finish(mail: &mut Mail) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(10);
        while mail.calendar_slot.with(|cal| cal.local.job.is_some()) {
            mail.poll_calendar_folder()?;
            ensure!(Instant::now() < until, "Calendar folder timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    #[test]
    fn attached_folder_opens_offline_and_renders_each_native_view() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("studio.ics");
        std::fs::write(&file, include_bytes!("../../../fixtures/caldav/studio.ics"))?;
        let mut mail = Mail::new(root.path().to_owned(), true);
        mail.initialize()?;
        mail.handle(data(
            json!({"action":"calendar_attach","paths":[folder.path()],"anchor":"2026-11-25"}),
        ))?;
        finish(&mut mail)?;
        let mut shell = ui_workspace()?;
        shell.send("shell", "shell", "calendars".into());
        for mode in ["month", "day", "week", "year"] {
            mail.handle(data(json!({"action":"calendar_jump","mode":mode})))?;
            // Unchanged folder jumps resolve synchronously from cache without spawning a job.
            assert!(
                mail.calendar_slot.with(|cal| cal.local.job.is_none()),
                "{mode} should use cache"
            );
            let snapshot = mail.snapshot()?;
            assert_eq!(snapshot["calendar"]["mode"], mode);
            shell.set_host("mail", data(snapshot));
            let view = shell.shell();
            let diag = view.view_diagnostics("shell");
            ensure!(diag.is_empty(), "{mode}: {diag:?}");
            // The year grid exceeds the inspection snapshot's byte limit.
            let tree = format!("{:?}", view.view().context("Missing calendar view")?);
            ensure!(
                tree.contains(if mode == "year" {
                    "December"
                } else {
                    "Drawings review"
                }),
                "{mode} missing content"
            );
            ensure!(!tree.contains("Send invitation"), "Folder is read-only");
        }
        // A partial external write leaves the previous view available.
        std::fs::write(&file, "BEGIN:VCALENDAR")?;
        mail.handle(data(json!({"action":"calendar_jump","mode":"month"})))?;
        assert!(finish(&mut mail).is_err());
        assert_eq!(mail.snapshot()?["calendar"]["mode"], "year");
        std::fs::remove_file(file)?;
        mail.calendar_slot.with(|cal| {
            cal.local.checked = Instant::now().checked_sub(Duration::from_secs(61));
        });
        mail.poll_calendar_folder()?;
        finish(&mut mail)?;
        assert_eq!(
            mail.snapshot()?["calendar"]["months"][10]["weeks"][4][2]["count"],
            0
        );
        let mut reopened = Mail::new(root.path().to_owned(), true);
        reopened.initialize()?;
        reopened.handle(data(json!({"action":"calendar_open"})))?;
        finish(&mut reopened)?;
        assert_eq!(
            reopened.snapshot()?["calendar"]["folder"],
            json!(folder.path())
        );
        assert_eq!(reopened.snapshot()?["calendar"]["events"], json!([]));
        Ok(())
    }

    #[test]
    fn disconnect_and_calendar_writes_are_mutually_exclusive() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let slot = CalendarSlot::new(dir.path().to_owned(), false);
        let account = Account::fastmail("alice@example.test")?;
        account.save(dir.path())?;
        let guard = slot.begin_disconnect(&account.email)?;
        slot.with(|cal| {
            assert!(
                cal.handle("calendar_connect", &data(json!({"account": account.email})))
                    .is_err()
            );
            assert!(cal.remote.job.is_none());
        });
        drop(guard);
        slot.with(|cal| {
            cal.remote.job = Some(RemoteJob {
                account: account.email.clone(),
                writing: true,
                receiver: mpsc::channel().1,
            });
            let generation = cal.remote.generation;
            cal.remote.evict("bob@example.test");
            assert_eq!(cal.remote.generation, generation);
            cal.remote.evict(&account.email);
            assert_ne!(cal.remote.generation, generation);
        });
        assert!(slot.begin_disconnect(&account.email).is_err());
        Ok(())
    }

    #[test]
    fn moved_occurrence_replaces_its_old_date_and_preserves_siblings() -> Result<()> {
        let event = |start: &str, occurrence: &str| Event {
            id: "work/meeting.ics".into(),
            recurrence_id: occurrence.into(),
            start: start.into(),
            end: String::new(),
            etag: String::new(),
            title: "Meeting".into(),
            pending: false,
            own_attendee: String::new(),
            accepted_guests: Vec::new(),
        };
        let mut cache = CachedRange::default();
        cache.merge(
            Window {
                start: "2026-01-01".parse()?,
                end: "2027-01-01".parse()?,
            },
            cache_events(vec![
                event("2026-03-01", "first"),
                event("2026-03-02", "second"),
            ]),
        );
        cache.merge(
            Window {
                start: "2026-11-01".parse()?,
                end: "2026-12-01".parse()?,
            },
            cache_events(vec![event("2026-11-01", "first")]),
        );
        assert_eq!(
            cache
                .events
                .iter()
                .map(|e| e.event.start.as_str())
                .collect::<Vec<_>>(),
            ["2026-03-02", "2026-11-01"]
        );
        Ok(())
    }

    #[test]
    fn remote_calendar_polls_during_mail_sync_and_restores_the_selected_source() -> Result<()> {
        use std::{
            io::{BufRead, BufReader},
            process::{Child, Command, Stdio},
        };
        struct Server(Child);
        impl Drop for Server {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        fn finish_remote(mail: &mut Mail) -> Result<()> {
            let until = Instant::now() + Duration::from_secs(10);
            while mail.calendar_slot.with(|cal| cal.remote.job.is_some()) {
                mail.poll_calendar_remote()?;
                ensure!(Instant::now() < until, "Calendar fetch timed out");
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(())
        }
        fn due(mail: &mut Mail) -> Result<()> {
            mail.calendar_slot.with(|cal| {
                cal.remote.checked = Instant::now().checked_sub(REFRESH_INTERVAL);
            });
            mail.poll_calendar_remote()?;
            Ok(())
        }

        let root = tempfile::tempdir()?;
        let account = Account::fastmail("bob@example.test")?;
        account.save(root.path())?;
        let mut server = Server(
            Command::new("python3")
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../fixtures/caldav/server.py"
                ))
                .stdout(Stdio::piped())
                .spawn()?,
        );
        let mut endpoint = String::new();
        BufReader::new(server.0.stdout.take().context("fixture stdout")?)
            .read_line(&mut endpoint)?;
        let endpoint: url::Url = endpoint.trim().parse()?;
        let mut mail = Mail::new(root.path().to_owned(), false);
        // Keep a mail operation pending throughout source connection, polling and RSVP.
        let (_mail_worker, mail_channel) = mpsc::sync_channel(1);
        mail.job = Some(mail_channel);
        mail.calendar_slot
            .with(|cal| cal.remote.fixture = Some(endpoint.clone()));
        mail.handle_calendar("calendar_open", &Data::Nil)?;
        mail.handle_calendar(
            "calendar_connect",
            &data(json!({"account":account.email, "anchor":"2026-12-02"})),
        )?;
        // Taking Alice offline must preserve Bob's pending discovery result.
        mail.evict_calendar_account("alice@example.test", false)?;
        finish_remote(&mut mail)?;
        let (calendar, initial_draft) = mail.calendar_slot.with(|cal| -> Result<_> {
            let view = cal.view.as_ref().context("connected calendar")?;
            let calendar = view
                .selected
                .as_ref()
                .context("calendar selection")?
                .id
                .clone();
            assert!(view.events.is_empty());
            Ok((calendar, view.invitation_id.clone()))
        })?;

        let alice = CalDav::new(endpoint.clone(), "alice@example.test", "fixture".into())?;
        let work = alice.calendars()?.pop().context("Alice calendar")?;
        let invitation = Invitation::new(
            uuid::Uuid::new_v4(),
            "Updated schedule",
            &account.email,
            "2026-12-02T10:00:00Z".parse()?,
            "2026-12-02T11:00:00Z".parse()?,
        )?;
        alice.invite(
            &Account::fastmail("writer@example.org")?.write_access()?,
            &work,
            &invitation,
        )?;
        mail.handle(data(json!({"action":"partition_close"})))?;
        due(&mut mail)?;
        assert!(mail.calendar_slot.with(|cal| cal.remote.job.is_none()));
        mail.handle_calendar("calendar_open", &Data::Nil)?;
        // Polling after reentry performs an actual REPORT without a manual refresh.
        mail.poll_calendar_remote()?;
        assert!(mail.calendar_slot.with(|cal| cal.remote.job.is_some()));
        finish_remote(&mut mail)?;
        let (event_id, event_etag) = mail.calendar_slot.with(|cal| -> Result<_> {
            let view = cal.view.as_ref().context("refreshed calendar")?;
            let event = view.events.first().context("new invitation after poll")?;
            assert_eq!(event.title, "Updated schedule");
            assert!(event.pending);
            assert_eq!(view.invitation_id, initial_draft);
            Ok((event.id.clone(), event.etag.clone()))
        })?;
        mail.handle_calendar(
            "calendar_accept",
            &data(json!({
                "account":account.email,"calendar":calendar,"anchor":"2026-12-02",
                "event":event_id, "etag":event_etag
            })),
        )?;
        finish_remote(&mut mail)?;
        mail.calendar_slot.with(|cal| -> Result<()> {
            assert!(!cal.view.as_ref().context("accepted calendar")?.events[0].pending);
            Ok(())
        })?;
        assert!(mail.job.is_some());

        // A failed automatic refresh retains the last good data and retries on the next interval.
        mail.calendar_slot.with(|cal| -> Result<()> {
            cal.remote.fixture = Some(endpoint.join("/unavailable")?);
            Ok(())
        })?;
        due(&mut mail)?;
        assert!(finish_remote(&mut mail).is_err());
        mail.calendar_slot.with(|cal| -> Result<()> {
            assert_eq!(
                cal.view.as_ref().context("retained calendar")?.events.len(),
                1
            );
            cal.remote.fixture = Some(endpoint.clone());
            Ok(())
        })?;
        due(&mut mail)?;
        finish_remote(&mut mail)?;

        let mut reopened = Mail::new(root.path().to_owned(), false);
        reopened
            .calendar_slot
            .with(|cal| cal.remote.fixture = Some(endpoint));
        reopened.prewarm_calendar()?;
        reopened.calendar_slot.with(|cal| {
            assert_eq!(cal.snapshot()["catalog"][&account.email][0]["id"], calendar);
        });
        reopened.handle_calendar("calendar_open", &Data::Nil)?;
        finish_remote(&mut reopened)?;
        reopened.calendar_slot.with(|cal| -> Result<()> {
            let view = cal.view.as_ref().context("restored calendar")?;
            assert_eq!(view.account, account.email);
            assert_eq!(view.selected.as_ref().map(|c| &c.id), Some(&calendar));
            Ok(())
        })?;
        reopened.handle_calendar("calendar_folder", &Data::Nil)?;
        assert!(!root.path().join(REMOTE_PREF).exists());
        Ok(())
    }

    #[test]
    fn large_calendar_mode_switches_and_remote_cache_hits_stay_fast() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = tempfile::tempdir()?;
        // Build a synthetic 2,000-event .ics file spanning a full year.
        let mut ics = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Test//EN\r\n");
        let base = NaiveDate::from_ymd_opt(2026, 1, 1).context("base date")?;
        for i in 0..2000u32 {
            let day = base + Days::new(u64::from(i % 365));
            let hour = 8 + (i % 10);
            ics.push_str(&format!(
                "BEGIN:VEVENT\r\nUID:e-{i}@test\r\nSUMMARY:Event {i}\r\nDTSTART:{:04}{:02}{:02}T{:02}0000Z\r\nDTEND:{:04}{:02}{:02}T{:02}3000Z\r\nEND:VEVENT\r\n",
                day.year(),
                day.month(),
                day.day(),
                hour,
                day.year(),
                day.month(),
                day.day(),
                hour,
            ));
        }
        ics.push_str("END:VCALENDAR\r\n");
        std::fs::write(folder.path().join("year.ics"), ics)?;

        let slot = CalendarSlot::new(root.path().to_owned(), true);
        let mut provider = CalendarProvider::new(slot.clone());
        let publishes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&publishes);
        let host = Handle::new(
            "calendar",
            root.path(),
            Data::Nil,
            Arc::new(move |_| {
                seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }),
        );
        provider.start(&host).map_err(|e| anyhow::anyhow!("{e}"))?;
        provider.receive(
            &host,
            "shell",
            data(json!({"action":"calendar_attach","paths":[folder.path()],"anchor":"2026-06-15"})),
        );
        let until = Instant::now() + Duration::from_secs(10);
        while slot.with(|cal| cal.local.job.is_some()) {
            provider.tick(&host);
            ensure!(Instant::now() < until, "Calendar folder timed out");
            std::thread::sleep(Duration::from_millis(2));
        }

        // Dedicated provider:calendar switches across every mode synchronously and well under 50ms,
        // publishing ONLY the compact app.calendar slice with zero Mail dependency.
        for mode in ["year", "day", "week", "month", "year", "day"] {
            let before = publishes.load(std::sync::atomic::Ordering::Relaxed);
            let started = Instant::now();
            provider.receive(
                &host,
                "shell",
                data(json!({"action":"calendar_jump","mode":mode})),
            );
            let elapsed = started.elapsed();
            assert!(publishes.load(std::sync::atomic::Ordering::Relaxed) > before);
            assert!(slot.with(|cal| cal.local.job.is_none()));
            assert_eq!(
                slot.with(|cal| {
                    cal.view
                        .as_ref()
                        .map(|v| v.layout.mode == Mode::parse(mode).unwrap_or(Mode::Month))
                }),
                Some(true)
            );
            ensure!(
                elapsed < Duration::from_millis(50),
                "provider:calendar {mode} switch took {elapsed:?}"
            );
        }

        // Verify remote cache covers Day/Week/Month/Year once recorded without network I/O.
        let cal = Calendar {
            id: "primary".into(),
            name: "Primary".into(),
        };
        let year_range = display_range("2026-06-15".parse()?, Mode::Year)?;
        let remote_events = slot.with(|state| -> Result<_> {
            Ok(state
                .local
                .cache
                .as_ref()
                .context("local cache")?
                .events
                .clone())
        })?;
        slot.with(|state| {
            state.remote.record(RemoteCacheUpdate {
                account: "alice@example.test".into(),
                calendars: vec![cal.clone()],
                calendar_id: Some(cal.id.clone()),
                range: year_range,
                events: remote_events,
            });
        });
        let nov_range = display_range("2026-11-25".parse()?, Mode::Month)?;
        assert!(slot.with(|state| {
            state
                .remote
                .cached_events("alice@example.test", "primary")
                .is_some_and(|entry| entry.covers(&nov_range))
        }));

        // Verify optimistic segmented switch updates shell immediately on Frame 0 and
        // routes to provider:calendar, while Year view renders cleanly with lean node count.
        let mut shell = ui_workspace()?;
        shell.send("shell", "shell", "calendars".into());
        for mode in ["year", "day", "week", "month"] {
            provider.receive(
                &host,
                "shell",
                data(json!({"action":"calendar_jump","mode":mode})),
            );
            let latest = data(slot.with(|cal| cal.snapshot()));
            let t_ui = Instant::now();
            shell.set_host("calendar", latest);
            let ui_elapsed = t_ui.elapsed();
            ensure!(
                shell.shell().view_diagnostics("shell").is_empty(),
                "{mode} diagnostics"
            );
            ensure!(
                ui_elapsed < Duration::from_millis(50),
                "{mode} Luau render took {ui_elapsed:?}"
            );
        }
        // Optimistic Year -> Day click updates shell and sends to provider:calendar immediately.
        let rev = slot
            .with(|state| state.view.as_ref().map(|v| v.revision.clone()))
            .context("revision")?;
        shell.take_outbox();
        shell.send(
            "shell",
            "shell",
            data(json!({"calendar_mode":"day","revision":rev})),
        );
        let outbox = shell.take_outbox();
        assert!(
            outbox.iter().any(|(to, _, msg)| {
                to == "calendar"
                    && msg.get("action").and_then(Data::as_str) == Some("calendar_jump")
                    && msg.get("mode").and_then(Data::as_str) == Some("day")
            }),
            "calendar_mode click must route directly to provider:calendar"
        );
        Ok(())
    }
}
