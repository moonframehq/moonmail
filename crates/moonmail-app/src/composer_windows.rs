//! Each open draft gets a Moonframe entry and a native window. All entries
//! use the same embedded composer and the archive still owns every edit.
use {
    anyhow::{Result, anyhow},
    moonframe::{Data, Entries, EntryKind, EntryState, Moonframe, RootPolicy},
    std::{
        collections::{HashMap, HashSet},
        sync::{Arc, Mutex},
    },
};

type LoadNotices = Arc<Mutex<Vec<(String, Result<(), String>)>>>;
#[derive(Clone)]
pub struct Windows {
    entries: Entries,
    source: Arc<tempfile::TempDir>,
    loaded: LoadNotices,
    closed: Arc<Mutex<Vec<String>>>,
    drafts: HashMap<String, String>,
    pending: HashSet<String>,
}

impl Windows {
    pub fn install(app: Moonframe) -> Result<(Moonframe, Self)> {
        let source = Arc::new(tempfile::tempdir()?);
        std::fs::write(
            source.path().join("main.luau"),
            include_str!("../app/mods/mail-composer/main.luau"),
        )?;
        let loaded = Arc::new(Mutex::new(Vec::new()));
        let notices = Arc::clone(&loaded);
        let app = app
            .root("compose", source.path(), RootPolicy::default())
            .on_entry_status(move |status| {
                if status.kind == EntryKind::Mod && status.name.starts_with("compose:") {
                    let result = if status.state == EntryState::Ok {
                        Ok(())
                    } else {
                        Err(status
                            .error
                            .unwrap_or_else(|| "Could not load compose window".into()))
                    };
                    notices
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push((status.name, result));
                }
            });
        let closed = Arc::new(Mutex::new(Vec::new()));
        let events = Arc::clone(&closed);
        let tracked = std::rc::Rc::new(std::cell::RefCell::new(HashMap::new()));
        let observing = std::cell::Cell::new(false);
        let app = app.view("composer-lifetime", move |init, window, cx| {
            tracked
                .borrow_mut()
                .insert(window.window_handle().window_id(), init.owner().to_owned());
            if !observing.replace(true) {
                let tracked = tracked.clone();
                let events = events.clone();
                moonframe::gpui_kit::App::on_window_closed(cx, move |_, id| {
                    if let Some(name) = tracked.borrow_mut().remove(&id) {
                        events
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(name);
                    }
                })
                .detach();
            }
            WindowLifetime
        });
        let entries = app.entry_handle();
        Ok((
            app,
            Self {
                source,
                entries,
                loaded,
                closed,
                drafts: HashMap::new(),
                pending: HashSet::new(),
            },
        ))
    }

    pub fn contains(&self, id: &str) -> bool {
        self.drafts.contains_key(id)
    }

    pub fn ids(&self) -> Vec<String> {
        self.drafts.keys().cloned().collect()
    }

    pub fn open(&mut self, id: &str) -> Result<Option<String>> {
        if let Some(name) = self.drafts.get(id) {
            return Ok((!self.pending.contains(name)).then(|| name.clone()));
        }
        let key = uuid::Uuid::new_v4().to_string();
        self.entries
            .add_entry("compose", &key, self.source.path())
            .map_err(|e| anyhow!(e))?;
        let name = format!("compose:{key}");
        self.drafts.insert(id.to_owned(), name.clone());
        self.pending.insert(name);
        Ok(None)
    }

    pub fn ready(&mut self) -> Vec<(String, String, Result<(), String>)> {
        for name in self
            .closed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
        {
            self.drafts.retain(|_, entry| *entry != name);
            self.pending.remove(&name);
            if let Some(key) = name.strip_prefix("compose:") {
                self.entries.remove_entry("compose", key);
            }
        }
        let mut ready = Vec::new();
        for (name, status) in self
            .loaded
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
        {
            if self.pending.remove(&name)
                && let Some((id, _)) = self.drafts.iter().find(|(_, n)| **n == name)
            {
                ready.push((id.clone(), name, status));
            }
        }
        ready
    }

    pub fn close(&mut self, id: &str, host: &moonframe::Handle) {
        if let Some(name) = self.drafts.remove(id) {
            self.pending.remove(&name);
            host.send(
                "mail-composer",
                Data::map([("close_window", Data::from(name.as_str()))]),
            );
            if let Some(key) = name.strip_prefix("compose:") {
                self.entries.remove_entry("compose", key);
            }
        }
    }

    pub fn name(&self, id: &str) -> Option<&str> {
        self.drafts.get(id).map(String::as_str)
    }
}

struct WindowLifetime;

impl moonframe::HostView for WindowLifetime {}

impl moonframe::gpui_kit::Render for WindowLifetime {
    fn render(
        &mut self,
        _: &mut moonframe::gpui_kit::Window,
        _: &mut moonframe::gpui_kit::Context<Self>,
    ) -> impl moonframe::gpui_kit::IntoElement {
        moonframe::gpui_kit::div()
    }
}
