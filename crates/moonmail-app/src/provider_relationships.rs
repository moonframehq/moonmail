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
        self.checked.clear();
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
    /// the query worker running this is the last page it returned for the
    /// same query, or None while the first one is still being read.
    pub(super) fn related_page(&self) -> Result<Option<moonmail_core::RelatedPage>> {
        let Some(query) = self.related_query() else {
            return Ok(None);
        };
        if self.background.is_some() {
            let cache = &self.related_cache;
            return Ok((cache.key == related_key(&query))
                .then(|| cache.page.clone())
                .flatten());
        }
        Ok(Some(self.archive()?.related_page(&query, 50)?))
    }

    /// Ask the worker for the current related page. The data may have
    /// changed even for the same query, so this asks again on every refresh.
    pub(super) fn request_related(&mut self) {
        let Some(worker) = &self.background else {
            return;
        };
        let Some(query) = self.related_query() else {
            return;
        };
        self.related_cache.generation += 1;
        self.related_cache.pending = related_key(&query);
        let generation = self.related_cache.generation;
        if !worker.send(background::Request::Related { generation, query }) {
            tracing::warn!("query worker stopped; reading related messages inline");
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
        match result {
            Ok(page) => {
                cache.key = std::mem::take(&mut cache.pending);
                cache.page = Some(page);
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
        self.request_related();
        Ok(())
    }
}

/// The last related page the worker returned, and the query it answers.
#[derive(Default)]
pub(super) struct RelatedCache {
    key: String,
    page: Option<moonmail_core::RelatedPage>,
    pending: String,
    generation: u64,
}

fn related_key(query: &RelatedQuery) -> String {
    format!("{query:?}")
}
