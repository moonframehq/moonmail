use super::*;

impl Mail {
    pub(super) fn outline_rows(
        &self,
        group: MessageId,
        page: &[moonmail_core::MailSummary],
        rows: &mut Vec<serde_json::Value>,
    ) -> Result<()> {
        let mut ids: Vec<_> = page.iter().map(|m| m.id).collect();
        if !ids.contains(&group) {
            ids.push(group);
        }
        let parents = self.archive()?.visible_reply_parents(&ids)?;
        let mut branches = HashMap::<Option<MessageId>, Vec<_>>::new();
        for item in page.iter().filter(|m| m.id != group) {
            let parent = parents.get(&item.id).copied().filter(|id| *id != group);
            branches.entry(parent).or_default().push(item);
        }
        let mut stack: Vec<_> = branches
            .remove(&None)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .map(|m| (m, 1))
            .collect();
        while let Some((item, depth)) = stack.pop() {
            let children = branches.remove(&Some(item.id)).unwrap_or_default();
            let open = !self.collapsed_branches.contains(&(group, item.id));
            let mut row = serde_json::to_value(item)?;
            row["depth"] = json!(depth);
            row["group"] = json!(group);
            row["branch"] = json!(!children.is_empty());
            row["expanded"] = json!(open);
            rows.push(row);
            if open {
                stack.extend(children.into_iter().rev().map(|m| (m, depth + 1)));
            }
        }
        Ok(())
    }

    pub(super) fn outline_list_rows(
        &self,
        group: MessageId,
        page: &[moonmail_core::MailSummary],
        rows: &mut Vec<crate::list_source::MailListRow>,
    ) -> Result<()> {
        let mut ids: Vec<_> = page.iter().map(|m| m.id).collect();
        if !ids.contains(&group) {
            ids.push(group);
        }
        let parents = self.archive()?.visible_reply_parents(&ids)?;
        let mut branches = HashMap::<Option<MessageId>, Vec<_>>::new();
        for item in page.iter().filter(|m| m.id != group) {
            let parent = parents.get(&item.id).copied().filter(|id| *id != group);
            branches.entry(parent).or_default().push(item);
        }
        let mut stack: Vec<_> = branches
            .remove(&None)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .map(|m| (m, 1u8))
            .collect();
        while let Some((item, depth)) = stack.pop() {
            let children = branches.remove(&Some(item.id)).unwrap_or_default();
            let open = !self.collapsed_branches.contains(&(group, item.id));
            rows.push(crate::list_source::MailListRow::Message(
                crate::list_source::MailMessageRow {
                    id: item.id.0,
                    sender: item.sender.clone().into(),
                    subject: item.subject.clone().into(),
                    recipients: item.recipients.clone().into(),
                    date: item.date,
                    unread: item.unread,
                    starred: item.starred,
                    attachments: item.attachments,
                    checked: !self.related_focus && self.checked.contains(&item.id),
                    thread_count: item.thread_count,
                    depth,
                    group: group.0,
                    branch: !children.is_empty(),
                    expanded: open,
                    spamsieve_score: None,
                },
            ));
            if open {
                stack.extend(
                    children
                        .into_iter()
                        .rev()
                        .map(|m| (m, depth.saturating_add(1))),
                );
            }
        }
        Ok(())
    }

    pub(super) fn expanded_query(&self, id: MessageId) -> MailQuery {
        let mut query = self.query.clone();
        query.threaded = false;
        query.thread = Some(id);
        query.before = self.expanded.get(&id).cloned().flatten();
        query.sort = SortField::Date;
        query.ascending = true;
        query
    }

    pub(super) fn handle_thread_page(&mut self, action: &str, message: &Data) -> Result<()> {
        let id = MessageId(
            message
                .get("id")
                .and_then(Data::as_i64)
                .context("Missing expanded thread")? as u64,
        );
        anyhow::ensure!(
            self.query.threaded
                && self.expanded.contains_key(&id)
                && self.page.rows.iter().any(|row| row.id == id),
            "This expanded thread is no longer visible"
        );
        let query = self.expanded_query(id);
        anyhow::ensure!(
            message.get("cursor").and_then(Data::as_i64)
                == Some(query.before.as_ref().map_or(0, |cursor| cursor.id.0 as i64)),
            "This expanded-thread page is stale"
        );
        if action == "thread_first" {
            self.expanded.insert(id, None);
        } else {
            self.ensure_prepared_search()?;
            if let Some(next) = self.archive()?.page(&self.expanded_query(id), 100)?.next {
                self.expanded.insert(id, Some(next));
            }
        }
        self.clear_checked();
        Ok(())
    }

    pub(super) fn related_query(&self) -> Option<RelatedQuery> {
        self.anchor.map(|anchor| RelatedQuery {
            anchor,
            relationship: self.relationship,
            sort: self.related_sort,
            ascending: self.related_ascending,
            before: self.related_before.clone(),
        })
    }

    /// The Correspondence or Reply Thread page for the current anchor. With
    /// the query worker running this returns an immediate LRU hit when warm, or
    /// None while the first uncached read is in flight.
    pub(super) fn related_page(&self) -> Result<Option<moonmail_core::RelatedPage>> {
        let Some(query) = self.related_query() else {
            return Ok(None);
        };
        if self.background.is_some() {
            let key = related_key(&query);
            return Ok(self.related_cache.get(&key));
        }
        Ok(Some(
            self.archive()?
                .related_page(&query, self.related_page_size)?,
        ))
    }

    /// Ask the worker for the current related page. Warm LRU hits stay
    /// visible immediately while stale/uncached entries load off-thread.
    pub(super) fn request_related(&mut self) {
        let Some(worker) = &self.background else {
            return;
        };
        let Some(query) = self.related_query() else {
            return;
        };
        let key = related_key(&query);
        if self.related_cache.get(&key).is_some() {
            self.related_cache.clear_pending();
            return;
        }
        if self.related_cache.pending_gen.is_some() && self.related_cache.pending == key {
            return;
        }
        self.related_cache.generation += 1;
        self.related_cache.pending = key;
        self.related_cache.pending_gen = Some(self.related_cache.generation);
        let generation = self.related_cache.generation;
        if !worker.send(background::Request::Related {
            generation,
            query,
            limit: self.related_page_size,
        }) {
            tracing::warn!("query worker stopped; reading related messages inline");
            self.related_cache.clear_pending();
            self.background = None;
        }
    }

    pub(super) fn apply_related(
        &mut self,
        generation: u64,
        result: std::result::Result<moonmail_core::RelatedPage, String>,
    ) -> bool {
        let cache = &mut self.related_cache;
        if generation != cache.generation {
            return false;
        }
        cache.pending_gen = None;
        match result {
            Ok(page) => {
                let key = std::mem::take(&mut cache.pending);
                cache.insert(key, page);
                self.related_dirty = true;
                true
            },
            Err(error) => {
                tracing::warn!(%error, "related messages unavailable");
                false
            },
        }
    }

    pub(super) fn handle_relationship(&mut self, action: &str, message: &Data) -> Result<()> {
        let anchor = message
            .get("anchor")
            .and_then(Data::as_i64)
            .map(|id| MessageId(id as u64));
        anyhow::ensure!(
            anchor.is_some() && anchor == self.anchor,
            "This related-message view is stale"
        );
        match action {
            "related_first" => self.related_before = None,
            "related_next" => {
                if let Some(next) = self.related_page()?.and_then(|page| page.next) {
                    self.related_before = Some(next);
                }
            },
            "related_sort" => {
                let sort = match message.get("field").and_then(Data::as_str) {
                    Some("date") => SortField::Date,
                    Some("sender") => SortField::Sender,
                    Some("subject") => SortField::Subject,
                    _ => bail!("Invalid related-message sort"),
                };
                self.related_ascending = if sort == self.related_sort {
                    !self.related_ascending
                } else {
                    sort != SortField::Date
                };
                self.related_sort = sort;
                self.related_before = None;
                if sort == SortField::Date {
                    self.preferences.related_ascending = self.related_ascending;
                    let _ = self.preferences.save(&self.root);
                }
            },
            "related_mode" => {
                self.relationship = if self.relationship == Relationship::Thread {
                    Relationship::Correspondence
                } else {
                    Relationship::Thread
                };
                self.related_before = None;
            },
            _ => {},
        }
        self.related_dirty = true;
        self.request_related();
        Ok(())
    }
}

const RELATED_CACHE_CAP: usize = 128;

/// Bounded LRU cache of Correspondence/Thread pages returned by `moonmail-related`.
#[derive(Default)]
pub(super) struct RelatedCache {
    entries: std::collections::VecDeque<(String, moonmail_core::RelatedPage)>,
    pending: String,
    pending_gen: Option<u64>,
    generation: u64,
}

impl RelatedCache {
    pub(super) fn get(&self, key: &str) -> Option<moonmail_core::RelatedPage> {
        self.entries
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, page)| page.clone())
    }

    pub(super) fn insert(&mut self, key: String, page: moonmail_core::RelatedPage) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(pos);
        }
        if self.entries.len() >= RELATED_CACHE_CAP {
            self.entries.pop_front();
        }
        self.entries.push_back((key, page));
    }

    pub(super) fn invalidate(&mut self) {
        self.entries.clear();
        self.pending_gen = None;
    }

    pub(super) fn has_pending(&self) -> bool {
        self.pending_gen.is_some()
    }

    pub(super) fn pending_generation(&self) -> u64 {
        self.pending_gen.unwrap_or(self.generation)
    }

    pub(super) fn clear_pending(&mut self) {
        self.pending_gen = None;
    }
}

fn related_key(query: &RelatedQuery) -> String {
    format!("{query:?}")
}
