//! Small metadata reads and writes used by the message reader.
use {
    crate::{Archive, Result, queries::EFFECTIVE_ROLE},
    moonmail_core::MessageId,
    rusqlite::params,
};

impl Archive {
    /// Record the attachment flag the reader derived from the verified original.
    /// Fills messages archived before the flag existed. Returns whether it changed.
    pub fn record_attachments(&self, id: MessageId, attachments: bool) -> Result<bool> {
        Ok(self.connection.execute(
            "UPDATE messages SET attachments=?2 WHERE id=?1 AND attachments IS NOT ?2",
            params![id.0 as i64, attachments],
        )? > 0)
    }

    /// Whether any live copy of the message is in a Sent or Drafts mailbox,
    /// where the stored original's Bcc header is the user's own record.
    pub fn in_outgoing_mailbox(&self, id: MessageId) -> Result<bool> {
        Ok(self.connection.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM occurrences o JOIN mailboxes b ON b.id=o.mailbox_id
                 WHERE o.message_id=?1 AND {EFFECTIVE_ROLE} IN ('sent','drafts'))"
            ),
            [id.0 as i64],
            |row| row.get(0),
        )?)
    }
}
