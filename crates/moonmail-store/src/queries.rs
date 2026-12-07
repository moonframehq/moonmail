use {
    crate::{Archive, Error, Result},
    moonmail_core::{
        MailDetail, MailPage, MailQuery, MailRepository, MailSummary, Mailbox, MailboxRole,
        MessageId, PageCursor, SortField, ViewFilter,
    },
    rusqlite::{OptionalExtension, params, params_from_iter, types::Value},
    time::{OffsetDateTime, format_description::well_known::Rfc2822},
};

pub(crate) const SUMMARY: &str =
    "SELECT m.id,m.subject,m.sender,m.address,m.recipients,m.date,m.snippet,
    EXISTS(SELECT 1 FROM occurrences o WHERE o.message_id=m.id AND seen=0),
    EXISTS(SELECT 1 FROM occurrences o WHERE o.message_id=m.id AND flagged=1),
    COALESCE(m.attachments,0),1 FROM messages m";
const LIVE: &str = "EXISTS(SELECT 1 FROM occurrences o WHERE o.message_id=m.id)";
pub(crate) const EFFECTIVE_ROLE: &str =
    "COALESCE(b.user_role,b.server_role,CASE WHEN b.name='INBOX' COLLATE NOCASE THEN 'inbox' END)";

pub(crate) fn inbox_folders() -> String {
    format!(
        "SELECT b.id FROM mailboxes b WHERE b.active=1 AND b.selectable=1 AND {EFFECTIVE_ROLE}='inbox'"
    )
}

/// The occurrence `o` is leaving its folder: a queued or running move takes
/// it out, so lists and counts show it gone before the server confirms. A
/// move that failed, or whose outcome is unknown, shows it there again. A
/// copy leaves it in place. The state list repeats `move_active_source`'s, so
/// that partial index answers the lookup.
const LEAVING: &str = "EXISTS(SELECT 1 FROM move_operations mo
    WHERE mo.source_id=o.mailbox_id AND mo.epoch=o.epoch AND mo.uid=o.uid
    AND mo.state IN ('queued','running','unknown') AND mo.state<>'unknown' AND mo.kind='move')";

/// The message `m` is on its way into folder `?`: a queued or running move
/// or copy files it there, so the destination lists it at once. Served by the
/// `move_active_message` partial index.
const ARRIVING: &str = "EXISTS(SELECT 1 FROM move_operations mo
    WHERE mo.message_id=m.id AND mo.destination_id=?
    AND mo.state IN ('queued','running','unknown') AND mo.state<>'unknown')";

fn inbox_occurrences() -> String {
    format!(
        "inbox_occurrences AS NOT MATERIALIZED (SELECT o.* FROM occurrences o WHERE o.mailbox_id IN ({}) AND NOT {LEAVING})",
        inbox_folders()
    )
}

/// In views across accounts, show a message once: drop a msgvault mirror's
/// copy when another account holds a live copy of the same message. The
/// sender chooses the Message-ID, so sender, subject and body text must match
/// too; a different message reusing a Message-ID cannot hide another.
fn hide_mirrored(occurrences: &str) -> String {
    // Narrow by Message-ID, sender and subject before comparing bodies: as a
    // join, SQLite read every msgvault message's body first, which made
    // each All Messages count read the whole bodies table.
    format!(
        "NOT (m.rfc_id IS NOT NULL
    AND m.account IN (SELECT account FROM msgvault_accounts)
    AND EXISTS(SELECT 1 FROM messages d
        WHERE d.rfc_id=m.rfc_id AND d.address=m.address AND d.subject=m.subject
        AND d.account NOT IN (SELECT account FROM msgvault_accounts)
        AND EXISTS(SELECT 1 FROM {occurrences} o WHERE o.message_id=d.id)
        AND (SELECT text FROM bodies WHERE message_id=d.id)
            = (SELECT text FROM bodies WHERE message_id=m.id)))"
    )
}

impl Archive {
    pub fn unified_inbox_unread(&self) -> Result<u64> {
        let sql = format!(
            "WITH {} SELECT COUNT(*) FROM messages m
            WHERE m.id IN (SELECT message_id FROM inbox_occurrences WHERE seen=0) AND {}",
            inbox_occurrences(),
            hide_mirrored("inbox_occurrences")
        );
        Ok(self
            .connection
            .prepare_cached(&sql)?
            .query_row([], |row| row.get::<_, i64>(0))? as u64)
    }

    /// Whether this message currently has any unread occurrence.
    pub fn has_unread(&self, id: MessageId) -> Result<bool> {
        Ok(self
            .connection
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM occurrences WHERE message_id=?1 AND seen=0)",
            )?
            .query_row([id.0 as i64], |row| row.get(0))?)
    }

    /// Unread occurrences that marking this one message seen will clear.
    pub(super) fn unread_locations(&self, id: MessageId) -> Result<Vec<(i64, u64)>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT mailbox_id,COUNT(*) FROM occurrences WHERE message_id=?1 AND seen=0 GROUP BY mailbox_id",
        )?;
        Ok(statement
            .query_map([id.0 as i64], |row| {
                Ok((row.get(0)?, row.get::<_, i64>(1)? as u64))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Whether a live unread message contributes to All Messages and Inbox.
    pub(super) fn unread_membership(&self, id: MessageId) -> Result<(bool, bool)> {
        let sql = format!(
            "WITH {} SELECT {}, EXISTS(SELECT 1 FROM inbox_occurrences o
            WHERE o.message_id=m.id AND o.seen=0) AND {} FROM messages m WHERE m.id=?1",
            inbox_occurrences(),
            hide_mirrored("occurrences"),
            hide_mirrored("inbox_occurrences")
        );
        Ok(self
            .connection
            .prepare_cached(&sql)?
            .query_row([id.0 as i64], |row| Ok((row.get(0)?, row.get(1)?)))?)
    }

    pub fn live_summary(&self, id: MessageId) -> Result<Option<MailSummary>> {
        Ok(self
            .connection
            .query_row(
                &format!("{SUMMARY} WHERE m.id=?1 AND {LIVE}"),
                [id.0 as i64],
                summary,
            )
            .optional()?)
    }
}

/// The SQL that selects a query's messages, shared by paging and counting so
/// a count can never describe a different set than the list shows.
pub(crate) struct Scope {
    /// A `WITH` member (ending in ", ") the clauses need, or empty.
    pub prefix: String,
    pub unread_flag: String,
    pub starred_flag: String,
    pub clauses: Vec<String>,
    pub arguments: Vec<Value>,
}

impl Archive {
    /// None when the query selects nothing by construction (an empty ID list).
    pub(crate) fn scope(&self, query: &MailQuery) -> Result<Option<Scope>> {
        let (prefix, occurrences, live) = if query.unified_inbox {
            (
                format!("{}, ", inbox_occurrences()),
                "inbox_occurrences",
                "m.id IN (SELECT message_id FROM inbox_occurrences)",
            )
        } else {
            (String::new(), "occurrences", LIVE)
        };
        let unread_flag =
            format!("EXISTS(SELECT 1 FROM {occurrences} o WHERE o.message_id=m.id AND o.seen=0)");
        let starred_flag = format!(
            "EXISTS(SELECT 1 FROM {occurrences} o WHERE o.message_id=m.id AND o.flagged=1)"
        );
        let mut clauses = vec![live.to_owned()];
        let mut arguments = Vec::<Value>::new();
        if let Some(mailbox) = query.mailbox {
            clauses.push(format!(
                "(EXISTS(SELECT 1 FROM occurrences o WHERE o.message_id=m.id AND o.mailbox_id=? AND NOT {LEAVING}) OR {ARRIVING})"
            ));
            arguments.push(mailbox.into());
            arguments.push(mailbox.into());
        }
        if let Some(account) = &query.account {
            clauses.push("m.account=?".into());
            arguments.push(account.clone().into());
        } else if query.mailbox.is_none() {
            clauses.push(hide_mirrored(occurrences));
        }
        match query.filter {
            ViewFilter::Unread => clauses.push(unread_flag.clone()),
            ViewFilter::Starred => clauses.push(starred_flag.clone()),
            ViewFilter::All => {},
        }
        if let Some(id) = query.thread {
            clauses.push(crate::thread_graph::relation("?"));
            arguments.push((id.0 as i64).into());
        }
        if query.search_matches {
            if !self.search_prepared {
                return Err(Error::Invalid("prepare search matches before querying"));
            }
            if let Some(predicate) = &self.search_predicate {
                clauses.push(format!("({})", predicate.sql));
                arguments.extend(predicate.arguments.iter().cloned());
            } else {
                clauses.push("m.id IN (SELECT id FROM temp.search_matches)".into());
            }
        }
        if let Some(ids) = &query.ids {
            if ids.is_empty() {
                return Ok(None);
            }
            if ids.len() > 1000 {
                return Err(Error::Invalid("explicit ID filter limit is 1000"));
            }
            clauses.push(format!("m.id IN ({})", vec!["?"; ids.len()].join(",")));
            arguments.extend(ids.iter().map(|id| Value::Integer(id.0 as i64)));
        }
        Ok(Some(Scope {
            prefix,
            unread_flag,
            starred_flag,
            clauses,
            arguments,
        }))
    }
}

impl MailRepository for Archive {
    type Error = Error;

    fn mailboxes(&self) -> Result<Vec<Mailbox>> {
        let mut statement = self.connection.prepare_cached(&format!("SELECT b.id,b.account,b.name,COUNT(o.message_id),COALESCE(SUM(o.seen=0),0),b.delimiter,b.selectable,{EFFECTIVE_ROLE},b.epoch,b.sync_enabled FROM mailboxes b LEFT JOIN occurrences o ON o.mailbox_id=b.id AND NOT {LEAVING} WHERE b.active=1 GROUP BY b.id ORDER BY b.name COLLATE NOCASE"))?;
        let rows = statement.query_map([], |row| {
            Ok(Mailbox {
                epoch: row.get(8)?,
                sync_enabled: row.get(9)?,
                id: row.get(0)?,
                account: row.get(1)?,
                name: row.get(2)?,
                total: row.get::<_, i64>(3)? as u64,
                unread: row.get::<_, i64>(4)? as u64,
                delimiter: row.get(5)?,
                selectable: row.get(6)?,
                role: row
                    .get::<_, Option<String>>(7)?
                    .as_deref()
                    .and_then(MailboxRole::parse),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn page(&self, query: &MailQuery, limit: usize) -> Result<MailPage> {
        let limit = limit.max(1);
        let Some(Scope {
            prefix,
            unread_flag,
            starred_flag,
            clauses,
            mut arguments,
        }) = self.scope(query)?
        else {
            return Ok(MailPage {
                rows: Vec::new(),
                next: None,
                first: None,
                last: None,
            });
        };
        // Group and page metadata first; enrich only the bounded IDs. Thread
        // members respect the same folder/filter/search scope as their header.
        // Skip thread-graph subqueries when rendering an unthreaded flat list.
        let (matching, groups) = if query.threaded {
            (
                format!(
                    "SELECT m.id,m.account,{} AS thread_key,m.date,m.sender,m.subject,
                     EXISTS(SELECT 1 FROM thread_edges e WHERE e.source=m.id AND e.kind='reference') AS has_parent
                     ,{unread_flag} AS unread
                     FROM messages m WHERE {}",
                    crate::thread_graph::KEY,
                    clauses.join(" AND ")
                ),
                "SELECT id,sender,subject,MAX(date) OVER w AS activity,COUNT(*) OVER w AS members,MAX(unread) OVER w AS unread,
                 ROW_NUMBER() OVER (PARTITION BY account,thread_key ORDER BY has_parent,date,id) AS rank
                 FROM matching WINDOW w AS (PARTITION BY account,thread_key)",
            )
        } else {
            (
                format!(
                    "SELECT m.id,m.date,m.sender,m.subject,{unread_flag} AS unread
                     FROM messages m WHERE {}",
                    clauses.join(" AND ")
                ),
                "SELECT id,sender,subject,date AS activity,1 AS members,1 AS rank,unread FROM matching",
            )
        };
        let text = match query.sort {
            SortField::Date => "''",
            SortField::Sender => "sender",
            SortField::Subject => "subject",
        };
        let key = if query.sort == SortField::Date {
            "activity"
        } else {
            "sort_text COLLATE NOCASE"
        };
        let direction = if query.ascending { "ASC" } else { "DESC" };
        let comparison = if query.ascending { ">" } else { "<" };
        let after = if let Some(cursor) = &query.before {
            arguments.push(if query.sort == SortField::Date {
                cursor.date.into()
            } else {
                cursor.text.clone().into()
            });
            arguments.push((cursor.id.0 as i64).into());
            format!("WHERE ({key},id){comparison}(?,?)")
        } else {
            String::new()
        };
        let sql_limit: i64 = if limit == usize::MAX {
            -1
        } else {
            i64::try_from(limit.saturating_add(1)).unwrap_or(-1)
        };
        arguments.push(sql_limit.into());
        let enrichment = SUMMARY
            .replace(
                ",1 FROM messages m",
                ",p.members,p.activity,p.sort_text FROM messages m JOIN paged p ON p.id=m.id",
            )
            .replace(
                "EXISTS(SELECT 1 FROM occurrences o WHERE o.message_id=m.id AND seen=0)",
                "p.unread",
            )
            .replace(
                "EXISTS(SELECT 1 FROM occurrences o WHERE o.message_id=m.id AND flagged=1)",
                &starred_flag,
            );
        let final_key = if query.sort == SortField::Date {
            "p.activity"
        } else {
            "p.sort_text COLLATE NOCASE"
        };
        let unread = if query.unread_only {
            "AND unread=1"
        } else {
            ""
        };
        let sql = format!("WITH {prefix}matching AS ({matching}), ranked AS ({groups}), representatives AS (
            SELECT id,activity,members,unread,{text} AS sort_text FROM ranked WHERE rank=1 {unread}
        ), paged AS (SELECT * FROM representatives {after} ORDER BY {key} {direction},id {direction} LIMIT ?)
        {enrichment} ORDER BY {final_key} {direction},m.id {direction}");
        let mut statement = self.connection.prepare_cached(&sql)?;
        let mut rows = statement
            .query_map(params_from_iter(arguments), |row| {
                Ok((
                    summary(row)?,
                    PageCursor {
                        date: row.get(11)?,
                        id: MessageId(row.get::<_, i64>(0)? as u64),
                        text: row.get(12)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = limit < usize::MAX && rows.len() > limit;
        if limit < usize::MAX {
            rows.truncate(limit);
        }
        let first = rows.first().map(|(_, cursor)| cursor.clone());
        let last = rows.last().map(|(_, cursor)| cursor.clone());
        let next = more
            .then(|| rows.last().map(|(_, cursor)| cursor.clone()))
            .flatten();
        Ok(MailPage {
            rows: rows.into_iter().map(|(row, _)| row).collect(),
            next,
            first,
            last,
        })
    }

    fn detail(&self, id: MessageId) -> Result<MailDetail> {
        let summary = self
            .connection
            .query_row(&format!("{SUMMARY} WHERE m.id=?1"), [id.0 as i64], summary)
            .optional()?
            .ok_or(Error::NotFound)?;
        let (text,html,blob,rfc_message_id,header_date,received_at) = self.connection.query_row("SELECT b.text,b.html,m.blob,m.rfc_id,m.header_date,m.received_at FROM bodies b JOIN messages m ON m.id=b.message_id WHERE m.id=?1",[id.0 as i64],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?)))?;
        Ok(MailDetail {
            summary,
            text,
            html,
            blob,
            rfc_message_id,
            header_date,
            received_at,
        })
    }

    fn correspondence(&self, id: MessageId, limit: usize) -> Result<Vec<MailSummary>> {
        let limit = limit.max(1);
        let extra = limit.saturating_sub(1);
        let page = self.related_page(
            &moonmail_core::RelatedQuery {
                anchor: id,
                relationship: moonmail_core::Relationship::Correspondence,
                sort: SortField::Date,
                ascending: false,
                before: None,
            },
            extra.max(1),
        )?;
        let mut rows = page.rows;
        if extra < usize::MAX {
            rows.truncate(extra);
        }
        rows.push(page.anchor);
        rows.sort_by_key(|row| std::cmp::Reverse((row.date, row.id)));
        Ok(rows)
    }

    fn thread(&self, id: MessageId, limit: usize) -> Result<Vec<MailSummary>> {
        let sql = format!(
            "{SUMMARY} WHERE {LIVE} AND {} ORDER BY m.date DESC,m.id DESC LIMIT ?2",
            crate::thread_graph::relation("?1")
        );
        let sql_limit = i64::try_from(limit.max(1)).unwrap_or(-1);
        let mut statement = self.connection.prepare_cached(&sql)?;
        Ok(statement
            .query_map(params![id.0 as i64, sql_limit], summary)?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn related_page(
        &self,
        query: &moonmail_core::RelatedQuery,
        limit: usize,
    ) -> Result<moonmail_core::RelatedPage> {
        crate::relationships::page(self, query, limit)
    }
}

pub(crate) fn summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<MailSummary> {
    let date: i64 = row.get(5)?;
    let date_label = OffsetDateTime::from_unix_timestamp(date)
        .ok()
        .and_then(|date| date.format(&Rfc2822).ok())
        .unwrap_or_default();
    Ok(MailSummary {
        id: MessageId(row.get::<_, i64>(0)? as u64),
        subject: row.get(1)?,
        sender: row.get(2)?,
        address: row.get(3)?,
        recipients: row.get(4)?,
        date,
        date_label,
        snippet: row.get(6)?,
        unread: row.get(7)?,
        starred: row.get(8)?,
        attachments: row.get(9)?,
        thread_count: row.get::<_, i64>(10)? as u64,
    })
}
