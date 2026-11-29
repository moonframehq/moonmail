//! Customize Toolbar: the persisted list of main-window toolbar buttons.

use super::*;

impl Mail {
    fn toolbar_items(&self) -> Vec<String> {
        self.preferences
            .toolbar
            .clone()
            .unwrap_or_else(|| crate::toolbar::default_for(self.preferences.layout))
    }

    pub(super) fn toolbar_snapshot(&self, snapshot: &mut serde_json::Value) -> Result<()> {
        let items = self.toolbar_items();
        snapshot["toolbar_key"] = json!(serde_json::to_string(&items)?);
        snapshot["toolbar_items"] = json!(items);
        snapshot["toolbar_custom"] = json!(self.preferences.toolbar.is_some());
        snapshot["toolbar_choices"] = json!(crate::toolbar::ITEMS);
        Ok(())
    }

    /// One edit against the list the user was looking at (`base`), so a
    /// stale editor cannot move the wrong button.
    pub(super) fn edit_toolbar(&mut self, message: &Data) -> Result<()> {
        let text = |key| message.get(key).and_then(Data::as_str).unwrap_or_default();
        anyhow::ensure!(
            text("base") == serde_json::to_string(&self.toolbar_items())?,
            "Toolbar changed; use the refreshed controls"
        );
        let mut settings = self.preferences.clone();
        settings.toolbar = crate::toolbar::edit(
            self.preferences.toolbar.as_deref(),
            self.preferences.layout,
            text("operation"),
            text("item"),
            message.get("index").and_then(Data::as_i64),
        )?;
        settings.save(&self.root)?;
        self.preferences = settings;
        self.status = "Toolbar saved".into();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::data, *};

    #[test]
    fn toolbar_edits_persist_and_reject_stale_editors() -> Result<()> {
        let dir = tempfile::tempdir()?;
        moonmail_store::seed_demo(&mut Archive::open(dir.path())?, &FileBlobs::new(dir.path()))?;
        let mut mail = Mail::new(dir.path().to_owned(), true);
        mail.initialize()?;
        let base = mail.snapshot()?["toolbar_key"].clone();
        assert_eq!(mail.snapshot()?["toolbar_custom"], false);
        mail.handle(data(
            json!({"action":"toolbar_edit","base":base,"operation":"add","item":"mute"}),
        ))?;
        assert!(
            mail.handle(data(
                json!({"action":"toolbar_edit","base":base,"operation":"add","item":"junk"})
            ))
            .is_err(),
            "stale base"
        );
        let mut reopened = Mail::new(dir.path().to_owned(), true);
        reopened.initialize()?;
        let snapshot = reopened.snapshot()?;
        assert_eq!(snapshot["toolbar_custom"], true);
        assert_eq!(
            snapshot["toolbar_items"]
                .as_array()
                .and_then(|items| items.last()),
            Some(&json!("mute"))
        );
        reopened.handle(data(
            json!({"action":"toolbar_edit","base":snapshot["toolbar_key"],"operation":"reset"}),
        ))?;
        assert_eq!(reopened.snapshot()?["toolbar_custom"], false);
        Ok(())
    }
}
