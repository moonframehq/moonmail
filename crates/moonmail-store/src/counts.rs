//! True totals for a list scope, separate from the bounded page it shows.

use {
    crate::{Archive, Error, Result, SearchError},
    moonmail_core::{MailPredicate, MailQuery, SearchIndex},
    rusqlite::{params, params_from_iter, types::Value},
    serde::Serialize,
};

/// What a scope holds. Counting stops at a cap so a refresh over a very large
/// archive stays bounded; a capped figure is a lower bound (`*_more`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct ScopeCount {
    /// Rows the list would page through: threads when threaded, else messages.
    pub total: u64,
    pub total_more: bool,
    /// Unread messages (not threads), as the sidebar counts them.
    pub unread: u64,
    pub unread_more: bool,
}

impl Archive {
    /// Count exactly the rows `page` would return for `query` across all
    /// pages, ignoring its cursor. Uses the same scope SQL as paging, so a
    /// prepared search is required whenever `query.search_matches` is set.
    pub fn count(&self, query: &MailQuery, cap: u64) -> Result<ScopeCount> {
        let Some(scope) = self.scope(query)? else {
            return Ok(ScopeCount::default());
        };
        let cap = cap.clamp(1, 10_000_000);
        let matching = if query.threaded {
            format!(
                "{}matching AS (SELECT m.id,m.account,{} AS thread_key,{} AS unread FROM messages m WHERE {})",
                scope.prefix,
                crate::thread_graph::KEY,
                scope.unread_flag,
                scope.clauses.join(" AND ")
            )
        } else {
            format!(
                "{}matching AS (SELECT {} AS unread FROM messages m WHERE {})",
                scope.prefix,
                scope.unread_flag,
                scope.clauses.join(" AND ")
            )
        };
        // Count both figures in one pass up to the display cap. A larger
        // scope can have unread messages beyond the first cap + 1 rows.
        let rows = if query.threaded {
            let filter = if query.unread_only {
                "HAVING SUM(unread)>0"
            } else {
                ""
            };
            format!("SELECT SUM(unread) AS n FROM matching GROUP BY account,thread_key {filter}")
        } else {
            let filter = if query.unread_only {
                "WHERE unread=1"
            } else {
                ""
            };
            format!("SELECT unread AS n FROM matching {filter}")
        };
        let sql =
            format!("WITH {matching} SELECT COUNT(*),COALESCE(SUM(n),0) FROM ({rows} LIMIT ?)");
        let mut args = scope.arguments;
        args.push(Value::Integer(cap as i64 + 1));
        let transaction = crate::archive::read_transaction(&self.connection)?;
        let (found, mut unread_found) = transaction
            .prepare_cached(&sql)?
            .query_row(params_from_iter(&args), |row| {
                Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64))
            })?;
        if found > cap && unread_found <= cap {
            let sql = format!(
                "WITH {matching} SELECT COUNT(*) FROM (SELECT 1 FROM matching WHERE unread=1 LIMIT ?)"
            );
            unread_found = transaction
                .prepare_cached(&sql)?
                .query_row(params_from_iter(&args), |row| row.get::<_, i64>(0))?
                as u64;
        }
        transaction.commit()?;
        let (total, total_more) = (found.min(cap), found > cap);
        let (unread, unread_more) = (unread_found.min(cap), unread_found > cap);
        Ok(ScopeCount {
            total,
            total_more,
            unread,
            unread_more,
        })
    }

    /// Count a saved search's messages (as All Messages shows them, unthreaded)
    /// without touching the prepared search the list is showing: its text
    /// terms are staged in a separate temporary table from one index snapshot.
    pub fn count_predicate<I: SearchIndex>(
        &mut self,
        index: &I,
        predicate: &MailPredicate,
        cap: u64,
    ) -> std::result::Result<ScopeCount, SearchError<I::Error>> {
        self.count_predicate_with_session(index, None, predicate, cap)
    }

    pub fn count_predicate_with_session<I: SearchIndex>(
        &mut self,
        index: &I,
        session: Option<&I>,
        predicate: &MailPredicate,
        cap: u64,
    ) -> std::result::Result<ScopeCount, SearchError<I::Error>> {
        let compiled = crate::predicates::compile(predicate)?;
        let Some(mut scope) = self.scope(&MailQuery::default())? else {
            return Ok(ScopeCount::default());
        };
        // Only the connection's TEMP database is written: no write lock.
        let transaction =
            crate::archive::read_transaction(&self.connection).map_err(Error::from)?;
        transaction
            .execute_batch(
                "CREATE TEMP TABLE IF NOT EXISTS count_terms(term INTEGER,id INTEGER,PRIMARY KEY(term,id)); DELETE FROM count_terms;",
            )
            .map_err(Error::from)?;
        let mut failure = None;
        {
            let mut insert = transaction
                .prepare_cached("INSERT OR IGNORE INTO count_terms VALUES (?1,?2)")
                .map_err(Error::from)?;
            for index in std::iter::once(index).chain(session) {
                index
                    .visit_terms(&compiled.terms, |term, id| {
                        let result = i64::try_from(id.0)
                            .map_err(|_| Error::Invalid("Invalid search ID"))
                            .and_then(|id| {
                                insert
                                    .execute(params![term as i64, id])
                                    .map_err(Error::from)
                            });
                        match result {
                            Ok(_) => true,
                            Err(error) => {
                                failure = Some(error);
                                false
                            },
                        }
                    })
                    .map_err(SearchError::Index)?;
                if failure.is_some() {
                    break;
                }
            }
        }
        if let Some(error) = failure {
            return Err(error.into());
        }
        scope.clauses.push(format!(
            "({})",
            compiled
                .sql
                .replace("FROM search_terms", "FROM count_terms")
        ));
        scope.arguments.extend(compiled.arguments);
        let cap = cap.clamp(1, 10_000_000);
        let sql = format!(
            "WITH {}matching AS (SELECT {} AS unread FROM messages m WHERE {})
             SELECT (SELECT COUNT(*) FROM (SELECT 1 FROM matching LIMIT ?)),
                    (SELECT COUNT(*) FROM (SELECT 1 FROM matching WHERE unread=1 LIMIT ?))",
            scope.prefix,
            scope.unread_flag,
            scope.clauses.join(" AND ")
        );
        let mut arguments = scope.arguments;
        arguments.push(Value::Integer(cap as i64 + 1));
        arguments.push(Value::Integer(cap as i64 + 1));
        let (total, unread) = transaction
            .prepare_cached(&sql)
            .and_then(|mut statement| {
                statement.query_row(params_from_iter(arguments), |row| {
                    Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64))
                })
            })
            .map_err(Error::from)?;
        transaction
            .execute("DELETE FROM count_terms", [])
            .map_err(Error::from)?;
        transaction.commit().map_err(Error::from)?;
        Ok(ScopeCount {
            total: total.min(cap),
            total_more: total > cap,
            unread: unread.min(cap),
            unread_more: unread > cap,
        })
    }
}
