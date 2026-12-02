//! Junk / Not Junk and thread Mute / Unmute commands.

use super::*;

impl Mail {
    pub(super) fn junk_snapshot(&self, snapshot: &mut serde_json::Value) -> Result<()> {
        let archive = self.archive()?;
        snapshot["junk_report_folders"] = json!(archive.junk_report_folders()?);
        let selected = self.selected.as_ref().map(|detail| detail.summary.id);
        if cfg!(target_os = "macos") {
            let settings = archive.spamsieve_settings()?;
            snapshot["spamsieve"] = json!(settings);
            snapshot["spamsieve_error"] = json!(self.spamsieve.error);
            if settings.enabled
                && let Some(id) = selected
            {
                snapshot["spamsieve_score"] = json!(archive.spamsieve_score(id)?);
            }
        }
        let account = selected.map(|id| archive.message_account(id)).transpose()?;
        snapshot["selected_muted"] = json!(
            selected
                .map(|id| archive.thread_muted(id))
                .transpose()?
                .unwrap_or(false)
        );
        snapshot["mute_account"] = json!(account);
        snapshot["mute_archive"] = json!(
            account
                .as_deref()
                .map(|account| archive.mute_archives(account))
                .transpose()?
                .unwrap_or(false)
        );
        Ok(())
    }

    pub(super) fn handle_junk(&mut self, action: &str, message: &Data) -> Result<()> {
        match action {
            "junk_report_folder" => {
                let account = message
                    .get("account")
                    .and_then(Data::as_str)
                    .context("Missing account")?
                    .to_owned();
                let folder = message
                    .get("mailbox")
                    .and_then(Data::as_i64)
                    .context("Missing folder")?;
                self.write_high("junk_report_folder", move |a| {
                    a.set_junk_report_folder(&account, (folder != 0).then_some(folder))
                })?;
                self.status = "Report Junk destination saved".into();
            },
            "junk_messages" | "not_junk_messages" => {
                let ids = self.move_selection();
                anyhow::ensure!(!ids.is_empty(), "Select a message first");
                let junk = action == "junk_messages";
                let (source, unified) = (self.query.mailbox, self.query.unified_inbox);
                let ids_for_write = ids.clone();
                let outcome = self.write_high("set_junk", move |archive| {
                    archive.set_junk(&ids_for_write, source, unified, junk)
                })?;
                self.flush_messages(&ids)?;
                self.clear_checked();
                self.refresh()?;
                self.reload_selected()?;
                let label = if junk { "Junk" } else { "Not Junk" };
                self.status = match (outcome.moved, outcome.unmoved) {
                    (0, 0) => format!("{} message(s) marked {label}", outcome.marked),
                    (moved, 0) => format!(
                        "{} message(s) marked {label}; {moved} moved {}",
                        outcome.marked,
                        if junk {
                            "to the junk reporting folder"
                        } else {
                            "to the Inbox"
                        }
                    ),
                    (moved, unmoved) => format!(
                        "{} message(s) marked {label}; {moved} moved, {unmoved} left in place (no single Junk or Inbox folder, or several source folders)",
                        outcome.marked
                    ),
                };
            },
            "mute_thread" | "unmute_thread" => {
                let id = self
                    .selected
                    .as_ref()
                    .context("Select a message first")?
                    .summary
                    .id;
                if let Some(expected) = message.get("id").and_then(Data::as_i64) {
                    anyhow::ensure!(expected == id.0 as i64, "Thread selection changed");
                }
                let muted = action == "mute_thread";
                let outcome = self.write_high("set_thread_muted", move |archive| {
                    archive.set_thread_muted(id, muted)
                })?;
                self.flush_messages(&[id])?;
                self.refresh()?;
                self.reload_selected()?;
                self.status = if muted {
                    format!(
                        "Thread muted: {} message(s), {} marked read; new replies arrive read",
                        outcome.messages, outcome.marked_read
                    )
                } else {
                    format!("Thread unmuted: {} message(s)", outcome.messages)
                };
            },
            "mute_archive" => {
                let account = message
                    .get("account")
                    .and_then(Data::as_str)
                    .unwrap_or_default();
                anyhow::ensure!(
                    self.archive()?
                        .mailboxes()?
                        .iter()
                        .any(|folder| folder.account == account),
                    "Choose an existing account"
                );
                let value = message
                    .get("value")
                    .and_then(Data::as_bool)
                    .context("Choose whether muted replies are archived")?;
                let account_owned = account.to_owned();
                self.write_high("set_mute_archives", move |archive| {
                    archive.set_mute_archives(&account_owned, value)
                })?;
                self.status = if value {
                    "Muted replies that reach this account's Inbox move to its Archive".into()
                } else {
                    "Muted replies stay where they arrive".into()
                };
            },
            _ => bail!("Unknown junk or mute action"),
        }
        Ok(())
    }

    /// Show changed flags and keywords without treating it as reading mail.
    fn reload_selected(&mut self) -> Result<()> {
        if let Some(id) = self.selected.as_ref().map(|detail| detail.summary.id) {
            self.selected = Some(self.archive()?.detail(id)?);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::data, *};

    #[test]
    fn junk_and_mute_commands_act_on_the_selection_and_report_the_outcome() -> Result<()> {
        let dir = tempfile::tempdir()?;
        moonmail_store::seed_demo(&mut Archive::open(dir.path())?, &FileBlobs::new(dir.path()))?;
        let mut mail = Mail::new(dir.path().to_owned(), true);
        mail.initialize()?;
        let id = mail.selected.as_ref().context("demo selection")?.summary.id;

        mail.handle(data(json!({"action":"junk_messages"})))?;
        assert!(mail.status.contains("marked Junk"), "{}", mail.status);
        assert_eq!(mail.snapshot()?["selected_keywords"], json!(["$junk"]));
        mail.handle(data(json!({"action":"not_junk_messages"})))?;
        assert_eq!(mail.snapshot()?["selected_keywords"], json!(["$notjunk"]));

        assert_eq!(mail.snapshot()?["selected_muted"], false);
        assert!(
            mail.handle(data(
                json!({"action":"mute_thread","id":id.0 as i64 + 1000})
            ))
            .is_err()
        );
        mail.handle(data(json!({"action":"mute_thread","id":id.0})))?;
        assert_eq!(mail.snapshot()?["selected_muted"], true);
        assert!(mail.status.starts_with("Thread muted"), "{}", mail.status);
        mail.handle(data(json!({"action":"unmute_thread"})))?;
        assert_eq!(mail.snapshot()?["selected_muted"], false);

        let account = mail.archive()?.message_account(id)?;
        assert!(
            mail.handle(data(
                json!({"action":"mute_archive","account":"nobody@example.org","value":true})
            ))
            .is_err()
        );
        mail.handle(data(
            json!({"action":"mute_archive","account":account,"value":true}),
        ))?;
        assert_eq!(mail.snapshot()?["mute_archive"], true);
        Ok(())
    }
}
