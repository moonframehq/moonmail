//! Back / Forward through viewed mailboxes and messages.

use {super::*, crate::history::Place};

impl Mail {
    fn place(&self) -> Place {
        Place {
            unified_inbox: self.query.unified_inbox,
            mailbox: self.query.mailbox,
            account: self.query.account.clone(),
            message: self.selected.as_ref().map(|detail| detail.summary.id),
        }
    }

    /// Called after each handled command; only a changed place is recorded.
    pub(super) fn record_history(&mut self) {
        let place = self.place();
        self.history.visit(place);
    }

    pub(super) fn history_snapshot(&self, snapshot: &mut serde_json::Value) {
        snapshot["history_back"] = json!(self.history.can_go(true));
        snapshot["history_forward"] = json!(self.history.can_go(false));
    }

    /// Restore the previous (or next) place. A mailbox that has gone is
    /// skipped; a message that has gone leaves its mailbox open.
    pub(super) fn go_history(&mut self, back: bool) -> Result<()> {
        while let Some(place) = self.history.step(back) {
            match self.restore(&place) {
                Ok(()) => {
                    let place = self.place();
                    self.history.arrived(place);
                    return Ok(());
                },
                Err(error) => {
                    self.history.unreachable(back);
                    tracing::debug!(%error, "skipped an unreachable history entry");
                },
            }
        }
        bail!(
            "No {} place in history",
            if back { "earlier" } else { "later" }
        )
    }

    fn restore(&mut self, place: &Place) -> Result<()> {
        let scope = if place.unified_inbox {
            Data::map([("action", Data::from("inbox"))])
        } else if let Some(account) = &place.account {
            Data::map([
                ("action", Data::from("account")),
                ("account", Data::from(account.as_str())),
            ])
        } else {
            Data::map([
                ("action", Data::from("folder")),
                ("id", Data::from(place.mailbox.unwrap_or(0))),
            ])
        };
        self.handle(scope)?;
        if let Some(id) = place.message
            && self.archive()?.live_summary(id)?.is_some()
        {
            self.select(id, true)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::data, *};

    #[test]
    fn back_and_forward_restore_mailboxes_and_messages() -> Result<()> {
        let dir = tempfile::tempdir()?;
        moonmail_store::seed_demo(&mut Archive::open(dir.path())?, &FileBlobs::new(dir.path()))?;
        let mut mail = Mail::new(dir.path().to_owned(), true);
        mail.initialize()?;
        mail.record_history();
        assert_eq!(mail.snapshot()?["history_back"], false);
        assert!(mail.handle(data(json!({"action":"history_back"}))).is_err());

        let first = mail.selected.as_ref().context("demo selection")?.summary.id;
        let second = mail
            .page
            .rows
            .iter()
            .map(|row| row.id)
            .find(|id| *id != first)
            .context("second demo message")?;
        mail.handle(data(json!({"action":"select","id":second.0})))?;
        let folder = mail
            .archive()?
            .mailboxes()?
            .into_iter()
            .find(|folder| folder.selectable && folder.total > 0)
            .context("demo folder")?
            .id;
        mail.handle(data(json!({"action":"folder","id":folder})))?;
        assert_eq!(mail.snapshot()?["history_back"], true);

        mail.handle(data(json!({"action":"history_back"})))?;
        assert_eq!(mail.query.mailbox, None);
        assert_eq!(mail.selected.as_ref().map(|s| s.summary.id), Some(second));
        mail.handle(data(json!({"action":"history_back"})))?;
        assert_eq!(mail.selected.as_ref().map(|s| s.summary.id), Some(first));
        assert_eq!(mail.snapshot()?["history_forward"], true);
        mail.handle(data(json!({"action":"history_forward"})))?;
        mail.handle(data(json!({"action":"history_forward"})))?;
        assert_eq!(mail.query.mailbox, Some(folder));
        assert_eq!(mail.snapshot()?["history_forward"], false);
        Ok(())
    }
}
