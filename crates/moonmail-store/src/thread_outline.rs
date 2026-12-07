//! Parent links among a bounded page of visible messages. A hidden, absent or
//! ambiguous parent leaves a separate root. Break cycles deterministically.
use {
    crate::{Archive, Error, Result},
    moonmail_core::MessageId,
    std::collections::{BTreeMap, BTreeSet},
};

impl Archive {
    pub fn visible_reply_parents(
        &self,
        ids: &[MessageId],
    ) -> Result<BTreeMap<MessageId, MessageId>> {
        if ids.len() > 101 {
            return Err(Error::Invalid("Thread outline exceeds one page"));
        }
        let mut query = self.connection.prepare_cached("SELECT m.id,m.rfc_id,m.in_reply_to,m.references_json,
            EXISTS(SELECT 1 FROM messages d WHERE d.account=m.account AND d.rfc_id=m.rfc_id AND d.blob<>m.blob)
            FROM messages m WHERE m.id IN (SELECT value FROM json_each(?1)) ORDER BY m.id")?;
        let mut rows = query.query([serde_json::to_string(ids)?])?;
        let mut names = BTreeMap::new();
        let mut headers = Vec::new();
        while let Some(row) = rows.next()? {
            let id = MessageId(row.get::<_, i64>(0)? as u64);
            if let Some(name) = row.get::<_, Option<String>>(1)?
                && !row.get::<_, bool>(4)?
            {
                names.entry(name).or_insert(id);
            }
            let refs: Vec<String> =
                serde_json::from_str(row.get::<_, Option<String>>(3)?.as_deref().unwrap_or("[]"))?;
            headers.push((id, row.get::<_, Option<String>>(2)?, refs));
        }
        let mut parents = BTreeMap::new();
        for (id, reply, refs) in headers {
            if let Some(parent) = reply
                .iter()
                .chain(refs.iter().rev())
                .filter_map(|name| names.get(name))
                .find(|parent| **parent != id)
            {
                parents.insert(id, *parent);
            }
        }
        for id in ids {
            let mut path = BTreeSet::new();
            let mut cursor = *id;
            while let Some(&parent) = parents.get(&cursor) {
                if !path.insert(cursor) {
                    parents.remove(&cursor);
                    break;
                }
                cursor = parent;
            }
        }
        Ok(parents)
    }
}
