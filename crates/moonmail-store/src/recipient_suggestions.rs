use {
    crate::{Archive, Result},
    serde::Serialize,
};

/// An address to offer while typing a recipient.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecipientSuggestion {
    pub address: String,
    /// The display name from the newest message this address sent, or empty.
    pub name: String,
    /// Whether an own address (an account or identity) has written to it.
    pub written_to: bool,
    /// The date of the newest message the address appears in.
    pub last: i64,
}

/// How many of the newest messages suggestions are drawn from, so each
/// keystroke reads a bounded slice of metadata however large the archive.
pub const SUGGESTION_WINDOW: i64 = 20_000;

/// The longest text matched; longer input matches nothing useful anyway.
const MOST_TEXT: usize = 254;

// Own addresses never suggest themselves. Matching is a case-insensitive
// substring of the address or the From display name. People written to
// rank first, then the newest correspondence, then the address.
const SQL: &str = "WITH own(address) AS (
        SELECT lower(account) FROM messages GROUP BY account
        UNION SELECT lower(address) FROM identities),
    recent AS (SELECT id, date, sender, lower(address) AS from_address FROM messages
        ORDER BY date DESC, id DESC LIMIT ?3),
    seen AS (SELECT lower(a.address) AS key, a.address, a.role, r.date, r.sender,
            a.role IN ('to','cc') AND r.from_address IN (SELECT address FROM own) AS outbound
        FROM recent r JOIN addresses a ON a.message_id=r.id
        WHERE instr(a.address, '@') > 0 AND lower(a.address) NOT IN (SELECT address FROM own)),
    named AS (SELECT key, sender AS name, MAX(date) FROM seen
        WHERE role='from' AND trim(sender)<>'' AND lower(sender)<>key GROUP BY key),
    people AS (SELECT key, MIN(address) AS address, MAX(outbound) AS outbound, MAX(date) AS last
        FROM seen GROUP BY key)
    SELECT p.address, COALESCE(n.name, ''), p.outbound, p.last
    FROM people p LEFT JOIN named n ON n.key=p.key
    WHERE instr(p.key, ?1) > 0 OR instr(lower(COALESCE(n.name, '')), ?1) > 0
    ORDER BY p.outbound DESC, p.last DESC, p.key LIMIT ?2";

impl Archive {
    /// Addresses containing `text` (in the address or the sender's name),
    /// from the newest [`SUGGESTION_WINDOW`] messages. Reads metadata only.
    /// Empty or blank text suggests nothing.
    pub fn recipient_suggestions(
        &self,
        text: &str,
        limit: usize,
    ) -> Result<Vec<RecipientSuggestion>> {
        let text = text.trim().to_lowercase();
        if text.is_empty() || text.len() > MOST_TEXT {
            return Ok(Vec::new());
        }
        let mut statement = self.connection.prepare_cached(SQL)?;
        let rows = statement.query_map(
            rusqlite::params![text, limit.clamp(1, 20) as i64, SUGGESTION_WINDOW],
            |row| {
                Ok(RecipientSuggestion {
                    address: row.get(0)?,
                    name: row.get(1)?,
                    written_to: row.get(2)?,
                    last: row.get(3)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
