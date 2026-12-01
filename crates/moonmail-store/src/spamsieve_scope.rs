//! Match the one incoming message against a smart mailbox. Indexed terms
//! come from a single FTS snapshot; metadata is rechecked when filing.
use {
    crate::{Archive, Result},
    moonmail_core::{MailPredicate, MessageId, TextTerm},
    rusqlite::{Connection, params_from_iter, types::Value},
};

pub struct SpamSieveScope {
    pub(crate) search: i64,
    pub(crate) message: MessageId,
    predicate: MailPredicate,
    compiled: crate::predicates::CompiledPredicate,
    hits: Vec<usize>,
}

impl SpamSieveScope {
    pub fn load(archive: &Archive, search: i64, message: MessageId) -> Result<Self> {
        let (_, predicate) = archive.resolve_search(search)?;
        let compiled = crate::predicates::compile(&predicate)?;
        Ok(Self {
            search,
            message,
            predicate,
            compiled,
            hits: Vec::new(),
        })
    }

    pub fn terms(&self) -> &[TextTerm] {
        &self.compiled.terms
    }
    pub fn set_matches(&mut self, hits: Vec<usize>) {
        self.hits = hits;
    }

    pub fn includes(&self, archive: &Archive) -> Result<bool> {
        self.matches(&archive.connection)
    }

    pub(crate) fn current(&self, db: &Connection) -> Result<bool> {
        Ok(self.predicate
            == crate::search_sources::resolve(self.search, &crate::saved_searches::list(db)?)?)
    }

    pub(crate) fn matches(&self, db: &Connection) -> Result<bool> {
        let sql = format!(
            "WITH search_terms(term,id) AS (SELECT value,?1 FROM json_each(?2))
            SELECT EXISTS(SELECT 1 FROM messages m WHERE m.id=?1 AND ({}))",
            self.compiled.sql
        );
        let mut args = vec![
            Value::from(self.message.0 as i64),
            Value::from(serde_json::to_string(&self.hits)?),
        ];
        args.extend_from_slice(&self.compiled.arguments);
        Ok(db.query_row(&sql, params_from_iter(args), |r| r.get(0))?)
    }
}
