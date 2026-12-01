//! Inbox classification is queued alongside mailbox entry. Human feedback
//! supersedes an outstanding score, even if SpamSieve is already computing it.
use {
    crate::{Archive, Error, Result},
    moonmail_core::MessageId,
    rusqlite::{Connection, OptionalExtension, params},
    serde::Serialize,
};

#[derive(Clone, Copy, Debug, Serialize)]
pub struct SpamSieveSettings {
    pub enabled: bool,
    pub train: bool,
    pub good_below: u8,
    /// None follows the effective Inbox in every account.
    pub mailbox: Option<i64>,
    pub smart_mailbox: Option<i64>,
}

pub struct SpamSieveJob {
    pub id: i64,
    pub blob: String,
    /// None requests a score. Some(true/false) trains as spam/good.
    pub training: Option<bool>,
    pub manual: bool,
    pub message: MessageId,
    pub smart_mailbox: Option<i64>,
}

fn filter_folders() -> String {
    format!(
        "SELECT b.id FROM mailboxes b, spamsieve_settings s
        WHERE b.active AND b.selectable AND
        (EXISTS(SELECT 1 FROM spamsieve_smart_scope) OR b.id=s.mailbox OR (s.mailbox IS NULL AND {}='inbox'))",
        crate::queries::EFFECTIVE_ROLE
    )
}

pub(crate) fn on_entry(db: &Connection, mailbox: i64, id: MessageId) -> Result<()> {
    db.prepare_cached(&format!(
        "INSERT OR IGNORE INTO spamsieve_queue(message,folder)
         SELECT ?1,?2 FROM spamsieve_settings WHERE enabled AND ?2 IN ({})
         AND EXISTS(SELECT 1 FROM occurrences WHERE message_id=?1 AND mailbox_id=?2 AND uid IS NOT NULL)
         AND NOT EXISTS(SELECT 1 FROM occurrence_keywords WHERE message_id=?1 AND keyword IN ('$junk','$notjunk'))
         AND NOT EXISTS(SELECT 1 FROM spamsieve_scores WHERE message=?1)",
        filter_folders()
    ))?.execute(params![id.0 as i64,mailbox])?;
    Ok(())
}

pub(crate) fn manual_feedback(db: &Connection, id: MessageId, junk: bool) -> Result<()> {
    db.execute(
        "DELETE FROM spamsieve_queue WHERE message=?1",
        [id.0 as i64],
    )?;
    db.execute("INSERT INTO spamsieve_queue(message,training) SELECT ?1,?2 FROM spamsieve_settings WHERE enabled AND train", params![id.0 as i64,junk])?;
    Ok(())
}

/// Only explicit moves through the transfer command reach this path. Automatic
/// filing, copies and deleting mail from Junk must never teach the classifier.
pub(crate) fn train_move(
    db: &Connection,
    id: MessageId,
    source: Option<i64>,
    destination: i64,
) -> Result<()> {
    let sql = format!(
        "SELECT b.id,{} FROM occurrences o JOIN mailboxes b ON b.id=o.mailbox_id
         WHERE o.message_id=?1 AND b.active AND b.selectable AND (?2 IS NULL OR b.id=?2) LIMIT 1",
        crate::queries::EFFECTIVE_ROLE
    );
    // transfer_one rejects an ambiguous source and rolls back the transaction.
    let Some((from, role)) = db
        .query_row(&sql, params![id.0 as i64, source], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .optional()?
    else {
        return Ok(());
    };
    if from == destination {
        return Ok(());
    }
    let target: Option<String> = db.query_row(
        &format!(
            "SELECT {} FROM mailboxes b WHERE b.id=?1",
            crate::queries::EFFECTIVE_ROLE
        ),
        [destination],
        |r| r.get(0),
    )?;
    let junk = match (role.as_deref(), target.as_deref()) {
        (Some("junk"), Some("trash" | "junk")) => return Ok(()),
        (_, Some("junk")) => true,
        (Some("junk"), _) => false,
        _ => return Ok(()),
    };
    crate::keywords::set_one(db, id, crate::JUNK_KEYWORD, junk)?;
    crate::keywords::set_one(db, id, crate::NOT_JUNK_KEYWORD, !junk)?;
    crate::junk::mark_filing_keywords_optional(db, id)?;
    manual_feedback(db, id, junk)
}

impl Archive {
    pub fn spamsieve_settings(&self) -> Result<SpamSieveSettings> {
        Ok(self.connection.query_row(
            "SELECT enabled,train,good_below,mailbox,(SELECT search_id FROM spamsieve_smart_scope) FROM spamsieve_settings",
            [],
            |r| {
                Ok(SpamSieveSettings {
                    enabled: r.get(0)?,
                    train: r.get(1)?,
                    good_below: r.get(2)?,
                    mailbox: r.get(3)?,
                    smart_mailbox: r.get(4)?,
                })
            },
        )?)
    }

    pub fn configure_spamsieve(&mut self, settings: SpamSieveSettings) -> Result<()> {
        if settings.good_below > 50 {
            return Err(Error::Invalid(
                "Not Junk threshold must be between 0 and 50",
            ));
        }
        let tx = self.connection.transaction()?;
        if settings.smart_mailbox.is_some() && settings.mailbox.is_some() {
            return Err(Error::Invalid("Select one mailbox to filter"));
        }
        let previous = tx
            .query_row("SELECT search_id FROM spamsieve_smart_scope", [], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?;
        if previous != settings.smart_mailbox {
            tx.execute(
                "DELETE FROM spamsieve_queue WHERE manual=0 AND training IS NULL",
                [],
            )?;
            tx.execute("DELETE FROM spamsieve_smart_scope", [])?;
            if let Some(search) = settings.smart_mailbox {
                crate::search_sources::resolve(search, &crate::saved_searches::list(&tx)?)?;
                tx.execute("INSERT INTO spamsieve_smart_scope VALUES(1,?1)", [search])?;
            }
        }
        if settings.enabled
            && let Some(folder) = settings.mailbox
        {
            // A saved folder can go offline. Keep the picker accessible so the
            // user can re-enable filtering and select a replacement.
            let available_or_saved: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM mailboxes WHERE id=?1 AND active AND selectable)
                    OR EXISTS(SELECT 1 FROM spamsieve_settings WHERE mailbox=?1)",
                [folder],
                |r| r.get(0),
            )?;
            if !available_or_saved {
                return Err(Error::Invalid("Choose an available mailbox"));
            }
        }
        tx.execute(
            "UPDATE spamsieve_settings SET enabled=?1,train=?2,good_below=?3,mailbox=?4",
            params![
                settings.enabled,
                settings.train,
                settings.good_below,
                settings.mailbox
            ],
        )?;
        if !settings.enabled {
            tx.execute("DELETE FROM spamsieve_queue", [])?;
        } else if !settings.train {
            tx.execute("DELETE FROM spamsieve_queue WHERE training IS NOT NULL", [])?;
        }
        let obsolete = format!(
            "DELETE FROM spamsieve_queue WHERE manual=0 AND training IS NULL AND folder NOT IN ({})",
            filter_folders()
        );
        tx.execute(&obsolete, [])?;
        tx.commit()?;
        Ok(())
    }

    pub fn spamsieve_scores(
        &self,
        ids: &[MessageId],
    ) -> Result<std::collections::HashMap<MessageId, u8>> {
        let mut q = self.connection.prepare_cached("SELECT message,score FROM spamsieve_scores WHERE message IN (SELECT value FROM json_each(?1))")?;
        Ok(q.query_map([serde_json::to_string(ids)?], |r| {
            Ok((MessageId(r.get::<_, i64>(0)? as u64), r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
    }

    pub fn spamsieve_score(&self, id: MessageId) -> Result<Option<u8>> {
        Ok(self
            .connection
            .query_row(
                "SELECT score FROM spamsieve_scores WHERE message=?1",
                [id.0 as i64],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// A manual score may inspect any original. Filing additionally needs a
    /// live, unambiguous source. Never supersede a pending training command.
    pub fn evaluate_spamsieve(
        &mut self,
        ids: &[MessageId],
        source: Option<i64>,
        score_only: bool,
    ) -> Result<()> {
        if ids.is_empty() || ids.len() > 100 {
            return Err(Error::Invalid("Choose between one and 100 messages"));
        }
        let tx = self.connection.transaction()?;
        let enabled: bool =
            tx.query_row("SELECT enabled FROM spamsieve_settings", [], |r| r.get(0))?;
        if !enabled {
            return Err(Error::Invalid(
                "Enable SpamSieve in Settings → Junk Mail first",
            ));
        }
        for &id in ids {
            let account: String = tx.query_row(
                "SELECT account FROM messages WHERE id=?1",
                [id.0 as i64],
                |r| r.get(0),
            )?;
            let folder = if score_only {
                None
            } else {
                crate::maildir::check_folder_editable(&tx, &account)?;
                Some(
                    crate::junk::junk_source(&tx, id, &account, source)?
                        .ok_or(Error::Invalid("Select the message in its source mailbox"))?,
                )
            };
            let pending: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM spamsieve_queue WHERE message=?1 AND training IS NOT NULL)",
                [id.0 as i64],
                |r| r.get(0),
            )?;
            if pending {
                return Err(Error::Invalid("Wait for SpamSieve training to finish"));
            }
            if score_only {
                tx.execute(
                    "INSERT OR IGNORE INTO spamsieve_queue(message,manual) VALUES (?1,1)",
                    [id.0 as i64],
                )?;
                continue;
            }
            tx.execute(
                "INSERT OR REPLACE INTO spamsieve_queue(message,folder,manual) VALUES (?1,?2,1)",
                params![id.0 as i64, folder],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn next_spamsieve_job(&self) -> Result<Option<SpamSieveJob>> {
        Ok(self
            .connection
            .query_row(
                "SELECT q.id,m.blob,q.training,q.manual,q.message,
                CASE WHEN q.training IS NULL AND q.manual=0 THEN (SELECT search_id FROM spamsieve_smart_scope) END
                FROM spamsieve_queue q
             JOIN messages m ON m.id=q.message ORDER BY q.id LIMIT 1",
                [],
                |r| {
                    Ok(SpamSieveJob {
                        id: r.get(0)?,
                        blob: r.get(1)?,
                        training: r.get(2)?,
                        manual: r.get(3)?,
                        message: MessageId(r.get::<_,i64>(4)? as u64),
                        smart_mailbox: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    /// Recheck the queue identity and current folder before acting on an
    /// asynchronous reply. The score, keywords, move and dequeue commit together.
    pub fn finish_spamsieve(&mut self, job: i64, score: Option<u8>) -> Result<Option<String>> {
        self.finish_spamsieve_checked(job, score, None)
    }

    pub fn finish_spamsieve_checked(
        &mut self,
        job: i64,
        score: Option<u8>,
        scope: Option<&crate::SpamSieveScope>,
    ) -> Result<Option<String>> {
        let tx = self.connection.transaction()?;
        let work = tx.query_row(
            "DELETE FROM spamsieve_queue WHERE id=?1 RETURNING message,folder,manual,
             CASE WHEN manual=0 AND training IS NULL THEN (SELECT search_id FROM spamsieve_smart_scope) END",
            [job], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, bool>(2)?, r.get::<_, Option<i64>>(3)?)),
        ).optional()?;
        let mut account = None;
        if let Some((id, folder, manual, search)) = work {
            let message = MessageId(id as u64);
            if scope.map(|s| (s.search, s.message)) != search.map(|s| (s, message)) {
                return Err(Error::Invalid(
                    "Missing or mismatched SpamSieve smart mailbox evaluation",
                ));
            }
            if let Some(scope) = scope {
                // Roll back the dequeue when a smart mailbox was edited mid-flight.
                if !scope.current(&tx)? {
                    return Ok(None);
                }
                if !scope.matches(&tx)? {
                    tx.commit()?;
                    return Ok(None);
                }
                // A previously excluded message entered the scope before commit.
                if score.is_none() {
                    return Ok(None);
                }
            }
            match (folder, score) {
                (Some(folder), Some(score @ 0..=100)) => {
                    let sql = format!(
                        "SELECT EXISTS(SELECT 1 FROM occurrences WHERE message_id=?1 AND mailbox_id=?2
                             AND (?3 OR mailbox_id IN ({})))
                         AND (?3 OR NOT EXISTS(SELECT 1 FROM occurrence_keywords WHERE message_id=?1
                             AND keyword IN ('$junk','$notjunk')))
                         AND NOT EXISTS(SELECT 1 FROM move_operations WHERE message_id=?1
                             AND state IN ('queued','running','unknown'))",
                        filter_folders()
                    );
                    let eligible: bool =
                        tx.query_row(&sql, params![id, folder, manual], |r| r.get(0))?;
                    if eligible {
                        let below: u8 =
                            tx.query_row("SELECT good_below FROM spamsieve_settings", [], |r| {
                                r.get(0)
                            })?;
                        if score >= 50 || score < below {
                            account = Some(tx.query_row(
                                "SELECT account FROM messages WHERE id=?1",
                                [id],
                                |r| r.get(0),
                            )?);
                            crate::junk::apply_junk(
                                &tx,
                                [MessageId(id as u64)],
                                Some(folder),
                                score >= 50,
                                false,
                            )?;
                        }
                        tx.execute(
                            "INSERT OR REPLACE INTO spamsieve_scores VALUES (?1,?2)",
                            params![id, score],
                        )?;
                    }
                },
                (None, Some(score @ 0..=100)) if manual => {
                    tx.execute(
                        "INSERT OR REPLACE INTO spamsieve_scores VALUES (?1,?2)",
                        params![id, score],
                    )?;
                },
                (None, None) if !manual => {},
                _ => return Err(Error::Invalid("Invalid SpamSieve reply")),
            }
        }
        tx.commit()?;
        Ok(account)
    }
}
