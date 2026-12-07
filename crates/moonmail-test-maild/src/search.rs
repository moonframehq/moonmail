//! The SEARCH keys the fixture evaluates. Others are refused with a tagged NO.
use {
    crate::{Error, Result, store::Message},
    imap_codec::imap_types::search::SearchKey,
};

/// Position of one message: its sequence number and the folder's extremes.
pub(crate) struct Position {
    pub seq: u32,
    pub count: u32,
    pub largest_uid: u32,
}

/// Evaluate `key`. With `header_misses`, HEADER keys match nothing, as
/// Stalwart 0.15.5 does for `HEADER Message-ID`.
pub(crate) fn matches(
    key: &SearchKey<'_>,
    message: &Message,
    at: &Position,
    header_misses: bool,
) -> Result<bool> {
    let flag = |name: &str| message.flags.iter().any(|f| f.eq_ignore_ascii_case(name));
    Ok(match key {
        SearchKey::All => true,
        SearchKey::And(keys) => {
            for key in keys.as_ref() {
                if !matches(key, message, at, header_misses)? {
                    return Ok(false);
                }
            }
            true
        },
        SearchKey::Or(a, b) => {
            matches(a, message, at, header_misses)? || matches(b, message, at, header_misses)?
        },
        SearchKey::Not(key) => !matches(key, message, at, header_misses)?,
        SearchKey::SequenceSet(set) => crate::imap::contains(set, at.seq, at.count),
        SearchKey::Uid(set) => crate::imap::contains(set, message.uid, at.largest_uid),
        SearchKey::Seen => flag("\\Seen"),
        SearchKey::Unseen => !flag("\\Seen"),
        SearchKey::Flagged => flag("\\Flagged"),
        SearchKey::Unflagged => !flag("\\Flagged"),
        SearchKey::Deleted => flag("\\Deleted"),
        SearchKey::Undeleted => !flag("\\Deleted"),
        SearchKey::Answered => flag("\\Answered"),
        SearchKey::Unanswered => !flag("\\Answered"),
        SearchKey::Draft => flag("\\Draft"),
        SearchKey::Undraft => !flag("\\Draft"),
        SearchKey::Recent | SearchKey::New => false,
        SearchKey::Old => true,
        SearchKey::Keyword(atom) => flag(atom.as_ref()),
        SearchKey::Unkeyword(atom) => !flag(atom.as_ref()),
        SearchKey::Larger(size) => message.raw.len() > *size as usize,
        SearchKey::Smaller(size) => message.raw.len() < *size as usize,
        SearchKey::Header(name, value) => {
            if header_misses {
                return Ok(false);
            }
            let name = std::str::from_utf8(name.as_ref())
                .map_err(|_| Error::Invalid("Header name must be ASCII"))?;
            let needle = String::from_utf8_lossy(value.as_ref()).to_ascii_lowercase();
            let header = &message.raw[crate::mime::parse(&message.raw).header];
            // RFC 3501: a case-insensitive substring of the field value.
            crate::mime::fields(header, name)
                .iter()
                .any(|v| v.to_ascii_lowercase().contains(&needle))
        },
        _ => return Err(Error::Invalid("Unsupported SEARCH criteria")),
    })
}
