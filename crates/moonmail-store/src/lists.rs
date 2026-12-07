//! Mailing lists, from each message's List-Id header (RFC 2919).
//!
//! The header is read once: at ingest from the bytes being stored, or for
//! older messages by a bounded backfill over their immutable blobs. Navigation
//! then groups and filters by the indexed id and never reads bodies.

use {
    crate::{Archive, Result},
    moonmail_core::MessageId,
    rusqlite::{Transaction, params},
    serde::Serialize,
};

/// Header scan limit: a header block larger than this is not searched further.
const HEADER_LIMIT: usize = 256 * 1024;
const ID_LIMIT: usize = 255;
const NAME_LIMIT: usize = 200;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ListId {
    /// Lowercased angle-bracketed identifier, such as `dev.lists.example.org`.
    pub id: String,
    /// The phrase before the identifier, or the identifier when there is none.
    /// Encoded words (RFC 2047) are kept as written.
    pub name: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct MailingList {
    pub list_id: String,
    pub name: String,
    /// Live messages carrying this List-Id, across every account and folder.
    pub total: u64,
    pub unread: u64,
}

/// List ids compare case-insensitively; a value typed with brackets matches too.
pub fn canonical_id(value: &str) -> String {
    value
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim()
        .to_ascii_lowercase()
}

/// The first List-Id header of a raw message, if it has a usable identifier.
pub fn extract(raw: &[u8]) -> Option<ListId> {
    let head = &raw[..raw.len().min(HEADER_LIMIT)];
    let mut value: Option<Vec<u8>> = None;
    for line in head.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            break;
        }
        let folded = matches!(line.first(), Some(b' ' | b'\t'));
        match &mut value {
            Some(current) if folded => {
                current.push(b' ');
                current.extend_from_slice(line.trim_ascii());
            },
            Some(_) => break,
            None if folded => {},
            None => {
                if let Some(colon) = line.iter().position(|byte| *byte == b':')
                    && line[..colon].trim_ascii().eq_ignore_ascii_case(b"list-id")
                {
                    value = Some(line[colon + 1..].trim_ascii().to_vec());
                }
            },
        }
    }
    parse(&String::from_utf8_lossy(&value?))
}

fn parse(value: &str) -> Option<ListId> {
    let (phrase, id) = match (value.rfind('<'), value.rfind('>')) {
        (Some(open), Some(close)) if open < close => (&value[..open], &value[open + 1..close]),
        _ => ("", value),
    };
    let id = canonical_id(id);
    if id.is_empty()
        || id.len() > ID_LIMIT
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'<')
    {
        return None;
    }
    let phrase = phrase.trim().trim_matches('"').trim();
    let name = if phrase.is_empty() || phrase.chars().any(char::is_control) {
        id.clone()
    } else {
        phrase.chars().take(NAME_LIMIT).collect()
    };
    Some(ListId { id, name })
}

pub(crate) fn record(
    transaction: &Transaction<'_>,
    message: i64,
    list: Option<&ListId>,
) -> Result<()> {
    if let Some(list) = list {
        transaction.execute(
            "INSERT INTO message_lists(message_id,list_id,name) VALUES (?1,?2,?3)
             ON CONFLICT(message_id) DO UPDATE SET list_id=excluded.list_id,name=excluded.name",
            params![message, list.id, list.name],
        )?;
    }
    Ok(())
}

impl Archive {
    /// Lists with live messages, largest first. Counts come from metadata only.
    pub fn mailing_lists(&self, limit: usize) -> Result<Vec<MailingList>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT l.list_id,MAX(l.name),COUNT(*),
                COALESCE(SUM(EXISTS(SELECT 1 FROM occurrences o WHERE o.message_id=m.id AND o.seen=0)),0)
             FROM message_lists l JOIN messages m ON m.id=l.message_id
             WHERE EXISTS(SELECT 1 FROM occurrences o WHERE o.message_id=m.id)
             GROUP BY l.list_id ORDER BY COUNT(*) DESC,l.list_id LIMIT ?1",
        )?;
        Ok(statement
            .query_map([limit.clamp(1, 500) as i64], |row| {
                Ok(MailingList {
                    list_id: row.get(0)?,
                    name: row.get(1)?,
                    total: row.get::<_, i64>(2)? as u64,
                    unread: row.get::<_, i64>(3)? as u64,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The next messages stored before List-Id indexing, with their blob hashes.
    pub fn list_backfill_work(&self, limit: usize) -> Result<Vec<(MessageId, String)>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT m.id,m.blob FROM messages m, list_backfill b
             WHERE m.id>b.cursor AND m.id<=b.upper ORDER BY m.id LIMIT ?1",
        )?;
        Ok(statement
            .query_map([limit.clamp(1, 500) as i64], |row| {
                Ok((MessageId(row.get::<_, i64>(0)? as u64), row.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Record one backfill batch and advance the cursor past it atomically.
    /// A batch that cannot be read is not passed here, so the cursor never
    /// moves beyond durable completed work.
    pub fn record_list_backfill(&mut self, batch: &[(MessageId, Option<ListId>)]) -> Result<()> {
        let Some(last) = batch.iter().map(|(id, _)| id.0 as i64).max() else {
            return Ok(());
        };
        let transaction = self.connection.transaction()?;
        for (id, list) in batch {
            record(&transaction, id.0 as i64, list.as_ref())?;
        }
        transaction.execute(
            "UPDATE list_backfill SET cursor=MAX(cursor,?1) WHERE id=1",
            [last],
        )?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_id_headers_unfold_lowercase_and_reject_unusable_ids() {
        let raw = b"From: a@example.org\r\nList-Id: \"Rust Dev\"\r\n <Dev.Lists.Example.ORG>\r\nSubject: x\r\n\r\nList-Id: <body.example>\r\n";
        assert_eq!(
            extract(raw),
            Some(ListId {
                id: "dev.lists.example.org".into(),
                name: "Rust Dev".into()
            })
        );
        assert_eq!(
            extract(b"list-id: bare.example\n\nbody"),
            Some(ListId {
                id: "bare.example".into(),
                name: "bare.example".into()
            })
        );
        assert_eq!(
            extract(b"Subject: x\r\n\r\nList-Id: <in.body.example>\r\n"),
            None,
            "a List-Id line in the body is not a header"
        );
        assert_eq!(extract(b"List-Id: <two words>\r\n\r\n"), None);
        assert_eq!(extract(b"List-Id: <>\r\n\r\n"), None);
        assert_eq!(canonical_id(" <Dev.Example> "), "dev.example");
    }
}
