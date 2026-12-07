//! User-selected decrypted bodies. Both FTS and content live in RAM and
//! disappear on exit. The oldest selected body is evicted at the session cap.
use {
    moonmail_core::{IndexChange, MessageId, SearchDocument, SearchIndex},
    moonmail_search::SqliteIndex,
    std::{
        collections::VecDeque,
        sync::{Arc, Mutex, MutexGuard},
    },
};

#[derive(Clone, Default)]
pub(super) struct SessionSearch(Arc<Mutex<Bodies>>);
#[derive(Default)]
pub(super) struct Bodies {
    pub index: Option<SqliteIndex>,
    ids: VecDeque<MessageId>,
}
impl SessionSearch {
    pub fn lock(&self) -> MutexGuard<'_, Bodies> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn include(&self, id: MessageId, text: &str) -> anyhow::Result<()> {
        let mut state = self.lock();
        let body: String = text.chars().take(65536).collect();
        let document = SearchDocument {
            body,
            ..Default::default()
        };
        if state.index.is_none() {
            state.index = Some(SqliteIndex::in_memory()?);
        }
        let mut changes = vec![IndexChange::Upsert(id, &document)];
        let evict = !state.ids.contains(&id)
            && state.ids.len() >= moonmail_store::MAX_ENCRYPTED_SEARCH_MESSAGES;
        if evict && let Some(first) = state.ids.front() {
            changes.push(IndexChange::Delete(*first));
        }
        if let Some(index) = &mut state.index {
            index.apply(&changes)?;
        }
        if evict {
            state.ids.pop_front();
        }
        state.ids.retain(|existing| *existing != id);
        state.ids.push_back(id);
        Ok(())
    }
}
