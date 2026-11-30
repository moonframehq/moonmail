//! Keep only references to the immutable ciphertext on disk. Unlocking reads
//! the originals again and constructs the text index in process memory.
use {
    crate::{Archive, Result},
    moonmail_core::MessageId,
    rusqlite::params,
};

pub const MAX_ENCRYPTED_SEARCH_MESSAGES: usize = 128;

impl Archive {
    pub fn include_encrypted_search(&mut self, id: MessageId) -> Result<()> {
        let tx = self.connection.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO encrypted_search(message_id) VALUES(?1)",
            [id.0 as i64],
        )?;
        tx.execute("DELETE FROM encrypted_search WHERE ordinal NOT IN (SELECT ordinal FROM encrypted_search ORDER BY ordinal DESC LIMIT ?1)",params![MAX_ENCRYPTED_SEARCH_MESSAGES as i64])?;
        tx.commit()?;
        Ok(())
    }

    pub fn encrypted_search_sources(&self) -> Result<Vec<(MessageId, String)>> {
        let mut query = self.connection.prepare(
            "SELECT m.id,m.blob FROM encrypted_search e JOIN messages m ON m.id=e.message_id ORDER BY e.ordinal"
        )?;
        let rows = query.query_map([], |row| {
            Ok((MessageId(row.get::<_, i64>(0)? as u64), row.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn forget_encrypted_search(&self) -> Result<()> {
        self.connection
            .execute("DELETE FROM encrypted_search", [])?;
        Ok(())
    }
}
