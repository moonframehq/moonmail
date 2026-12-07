use {
    crate::{
        Archive, Error, Result,
        queries::{SUMMARY, summary},
    },
    moonmail_core::{MailSummary, PageCursor, RelatedPage, RelatedQuery, Relationship, SortField},
    rusqlite::{OptionalExtension, Transaction, params, params_from_iter, types::Value},
    std::{
        cmp::Ordering,
        collections::{HashMap, HashSet},
    },
};

const FREQ_CAP: i64 = 256;
const ID_CHUNK: usize = 400;

struct CandidateRow {
    id: i64,
    date: i64,
    sender: String,
    subject: String,
}

fn correspondence_candidates(tx: &Transaction<'_>, anchor_id: i64) -> Result<Vec<i64>> {
    let mut froms = Vec::new();
    let mut recips = Vec::new();
    {
        let mut stmt = tx.prepare_cached(
            "SELECT role, address FROM addresses WHERE message_id=?1 AND role IN ('from','to','cc')",
        )?;
        let rows = stmt.query_map([anchor_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (role, addr) = row?;
            if role == "from" {
                if !froms.contains(&addr) {
                    froms.push(addr);
                }
            } else if !recips.contains(&addr) {
                recips.push(addr);
            }
        }
    }
    if froms.is_empty() || recips.is_empty() {
        return Ok(Vec::new());
    }

    // Deduplicate unordered pairs {a, b} because Correspondence is bidirectional.
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    let mut seen_pairs: HashSet<(&str, &str)> = HashSet::new();
    for a in &froms {
        for b in &recips {
            let key = if a.as_str() <= b.as_str() {
                (a.as_str(), b.as_str())
            } else {
                (b.as_str(), a.as_str())
            };
            if seen_pairs.insert(key) {
                pairs.push(key);
            }
        }
    }

    // Probe capped frequency per unique address using `address_lookup(address, role, message_id)`
    // so both directions always drive from the rarer correspondent instead of the user's own address.
    let mut freq: HashMap<&str, i64> = HashMap::new();
    {
        let mut freq_stmt = tx.prepare_cached(
            "SELECT COUNT(*) FROM (SELECT 1 FROM addresses WHERE address=?1 LIMIT ?2)",
        )?;
        for &(a, b) in &pairs {
            for addr in [a, b] {
                if !freq.contains_key(addr) {
                    let count: i64 =
                        freq_stmt.query_row(params![addr, FREQ_CAP], |row| row.get(0))?;
                    freq.insert(addr, count);
                }
            }
        }
    }

    let mut candidates = HashSet::new();
    let mut dir_from_rare = tx.prepare_cached(
        "SELECT mf.message_id FROM addresses mf
         WHERE mf.address=?1 AND mf.role='from'
           AND EXISTS(SELECT 1 FROM addresses mr
                      WHERE mr.message_id=mf.message_id AND mr.role IN ('to','cc') AND mr.address=?2)",
    )?;
    let mut dir_to_rare = tx.prepare_cached(
        "SELECT mr.message_id FROM addresses mr
         WHERE mr.address=?1 AND mr.role IN ('to','cc')
           AND EXISTS(SELECT 1 FROM addresses mf
                      WHERE mf.message_id=mr.message_id AND mf.role='from' AND mf.address=?2)",
    )?;

    for &(a, b) in &pairs {
        let (rare, other) = if freq.get(a).copied().unwrap_or(FREQ_CAP)
            <= freq.get(b).copied().unwrap_or(FREQ_CAP)
        {
            (a, b)
        } else {
            (b, a)
        };
        for id in dir_from_rare.query_map(params![rare, other], |row| row.get::<_, i64>(0))? {
            let id = id?;
            if id != anchor_id {
                candidates.insert(id);
            }
        }
        if rare != other {
            for id in dir_to_rare.query_map(params![rare, other], |row| row.get::<_, i64>(0))? {
                let id = id?;
                if id != anchor_id {
                    candidates.insert(id);
                }
            }
        }
    }

    Ok(candidates.into_iter().collect())
}

fn thread_candidates(tx: &Transaction<'_>, anchor_id: i64) -> Result<Vec<i64>> {
    let row: Option<(String, String, Option<i64>)> = tx
        .query_row(
            "SELECT m.account, m.thread_key,
                    (SELECT n.component FROM thread_members t
                     JOIN thread_nodes n ON n.id=t.node_id
                     WHERE t.message_id=m.id)
             FROM messages m WHERE m.id=?1",
            [anchor_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((account, thread_key, component)) = row else {
        return Ok(Vec::new());
    };
    let mut candidates = Vec::new();
    if let Some(comp) = component {
        let mut stmt = tx.prepare_cached(
            "SELECT t.message_id FROM thread_nodes n
             JOIN thread_members t ON t.node_id=n.id
             JOIN messages m ON m.id=t.message_id
             WHERE n.component=?1 AND m.account=?2 AND t.message_id<>?3",
        )?;
        for id in stmt.query_map(params![comp, account, anchor_id], |row| {
            row.get::<_, i64>(0)
        })? {
            candidates.push(id?);
        }
    } else {
        let mut stmt = tx.prepare_cached(
            "SELECT m.id FROM messages m
             WHERE m.account=?1 AND m.thread_key=?2 AND m.id<>?3
               AND NOT EXISTS(SELECT 1 FROM thread_members t WHERE t.message_id=m.id)",
        )?;
        for id in stmt.query_map(params![account, thread_key, anchor_id], |row| {
            row.get::<_, i64>(0)
        })? {
            candidates.push(id?);
        }
    }
    Ok(candidates)
}

fn excluded_mailbox_ids(tx: &Transaction<'_>) -> Result<Vec<i64>> {
    let mut stmt = tx.prepare_cached(
        "SELECT id FROM mailboxes
         WHERE COALESCE(user_role, server_role,
               CASE WHEN lower(name) IN ('junk','spam') THEN 'junk'
                    WHEN lower(name) IN ('trash','deleted items') THEN 'trash' END)
               IN ('junk','trash')",
    )?;
    let ids = stmt
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

fn cmp_nocase(a: &str, b: &str) -> Ordering {
    // Match SQLite's built-in NOCASE collation (ASCII case-insensitive byte comparison).
    for (ba, bb) in a.bytes().zip(b.bytes()) {
        let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn cmp_candidate(a: &CandidateRow, b: &CandidateRow, sort: SortField, ascending: bool) -> Ordering {
    let base = match sort {
        SortField::Date => a.date.cmp(&b.date),
        SortField::Sender => cmp_nocase(&a.sender, &b.sender),
        SortField::Subject => cmp_nocase(&a.subject, &b.subject),
    }
    .then_with(|| a.id.cmp(&b.id));
    if ascending { base } else { base.reverse() }
}

fn passes_cursor(
    row: &CandidateRow,
    cursor: &PageCursor,
    sort: SortField,
    ascending: bool,
) -> bool {
    let base = match sort {
        SortField::Date => row.date.cmp(&cursor.date),
        SortField::Sender => cmp_nocase(&row.sender, &cursor.text),
        SortField::Subject => cmp_nocase(&row.subject, &cursor.text),
    }
    .then_with(|| row.id.cmp(&(cursor.id.0 as i64)));
    if ascending {
        base == Ordering::Greater
    } else {
        base == Ordering::Less
    }
}

pub(crate) fn page(archive: &Archive, query: &RelatedQuery, limit: usize) -> Result<RelatedPage> {
    let limit = limit.max(1);
    // Keep the pinned anchor and this page in one read snapshot while the sync
    // connection may be adding occurrences. No message bodies enter this query.
    // Deferred: a read must not take the write lock (the connection default),
    // or every writer, the UI's mark-as-read included, waits for this query.
    let transaction = crate::archive::read_transaction(&archive.connection)?;
    let anchor_id = query.anchor.0 as i64;
    let anchor = transaction
        .query_row(&format!("{SUMMARY} WHERE m.id=?1"), [anchor_id], summary)
        .optional()?
        .ok_or(Error::NotFound)?;

    let candidate_ids = match query.relationship {
        Relationship::Correspondence => correspondence_candidates(&transaction, anchor_id)?,
        Relationship::Thread => thread_candidates(&transaction, anchor_id)?,
    };
    if candidate_ids.is_empty() {
        transaction.commit()?;
        return Ok(RelatedPage {
            anchor,
            rows: Vec::new(),
            next: None,
        });
    }

    let junk_trash = if query.relationship == Relationship::Correspondence {
        excluded_mailbox_ids(&transaction)?
    } else {
        Vec::new()
    };

    let mut matched = Vec::new();
    for chunk in candidate_ids.chunks(ID_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let mut arguments: Vec<Value> = chunk.iter().map(|&id| Value::Integer(id)).collect();
        let exclude_clause = if junk_trash.is_empty() {
            String::new()
        } else {
            let ex_placeholders = vec!["?"; junk_trash.len()].join(",");
            arguments.extend(junk_trash.iter().map(|&id| Value::Integer(id)));
            format!(
                " AND NOT EXISTS(SELECT 1 FROM occurrences o WHERE o.message_id=m.id AND o.mailbox_id IN ({ex_placeholders}))"
            )
        };
        let sql = format!(
            "SELECT m.id, m.date, m.sender, m.subject
             FROM messages m
             WHERE m.id IN ({placeholders})
               AND EXISTS(SELECT 1 FROM occurrences o WHERE o.message_id=m.id){exclude_clause}"
        );
        let mut stmt = transaction.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(arguments), |row| {
            Ok(CandidateRow {
                id: row.get(0)?,
                date: row.get(1)?,
                sender: row.get(2)?,
                subject: row.get(3)?,
            })
        })?;
        for row in rows {
            let row = row?;
            if let Some(cursor) = &query.before
                && !passes_cursor(&row, cursor, query.sort, query.ascending)
            {
                continue;
            }
            matched.push(row);
        }
    }

    matched.sort_by(|a, b| cmp_candidate(a, b, query.sort, query.ascending));
    let more = limit < usize::MAX && matched.len() > limit;
    if limit < usize::MAX {
        matched.truncate(limit);
    }

    let mut rows = Vec::with_capacity(matched.len());
    if !matched.is_empty() {
        let mut by_id: HashMap<i64, MailSummary> = HashMap::with_capacity(matched.len());
        for chunk in matched.chunks(ID_CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let args: Vec<Value> = chunk.iter().map(|r| Value::Integer(r.id)).collect();
            let sql = format!("{SUMMARY} WHERE m.id IN ({placeholders})");
            let mut stmt = transaction.prepare(&sql)?;
            for item in stmt.query_map(params_from_iter(args), summary)? {
                let item = item?;
                by_id.insert(item.id.0 as i64, item);
            }
        }
        for candidate in &matched {
            if let Some(item) = by_id.remove(&candidate.id) {
                rows.push(item);
            }
        }
    }

    let next = more
        .then(|| {
            rows.last().map(|row| PageCursor {
                id: row.id,
                date: row.date,
                text: match query.sort {
                    SortField::Date => String::new(),
                    SortField::Sender => row.sender.clone(),
                    SortField::Subject => row.subject.clone(),
                },
            })
        })
        .flatten();
    transaction.commit()?;
    Ok(RelatedPage { anchor, rows, next })
}
