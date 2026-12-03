use {
    super::*,
    moonmail_network::{LiveAccount, LiveStatus},
    std::collections::BTreeMap,
};

#[derive(Default)]
pub(super) struct Workers {
    accounts: BTreeMap<String, Connection>,
    retiring: Vec<(String, LiveAccount)>,
    /// Accounts the user took offline: no worker runs for them.
    offline: Vec<String>,
    paused: bool,
}

impl Workers {
    /// Signal every live and retiring account worker to stop and detach them so
    /// app quit (Cmd-Q) never blocks on in-flight IMAP/JMAP network I/O.
    pub(super) fn stop_and_detach(&mut self) {
        for c in self.accounts.values_mut() {
            c.worker.stop_and_detach();
        }
        for (_, worker) in &mut self.retiring {
            worker.stop_and_detach();
        }
    }

    #[cfg(test)]
    pub(super) fn attach_test_worker(&mut self, account: Account, worker: LiveAccount) {
        self.accounts.insert(
            account.email.clone(),
            Connection {
                account,
                worker,
                status: LiveStatus::Syncing,
            },
        );
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.stop_and_detach();
    }
}

struct Connection {
    account: Account,
    worker: LiveAccount,
    status: LiveStatus,
}

impl Connection {
    fn label(&self) -> String {
        if self.worker.finished() {
            return "Worker stopped".into();
        }
        match &self.status {
            LiveStatus::Syncing => "Syncing".into(),
            LiveStatus::Idle => "Live".into(),
            LiveStatus::Manual => "Manual".into(),
            LiveStatus::Waiting => "Polling".into(),
            LiveStatus::Paused => "Paused".into(),
            LiveStatus::Error {
                error,
                retry: Some(after),
            } => format!("{error} · retry in {}s", after.as_secs()),
            LiveStatus::Error { error, retry: None } => format!("{error} · paused"),
        }
    }
}

impl Workers {
    pub fn configure(
        &mut self,
        root: &std::path::Path,
        accounts: Vec<Account>,
        minutes: u16,
        writer: Option<&ArchiveWriterHandle>,
    ) -> Result<()> {
        self.retiring.retain(|(_, worker)| !worker.finished());
        let (offline, accounts): (Vec<_>, Vec<_>) =
            accounts.into_iter().partition(|account| account.offline);
        self.offline = offline.into_iter().map(|account| account.email).collect();
        for email in self.accounts.keys().cloned().collect::<Vec<_>>() {
            if self
                .accounts
                .get(&email)
                .is_some_and(|c| !accounts.contains(&c.account) || c.worker.finished())
                && let Some(connection) = self.accounts.remove(&email)
            {
                let worker = connection.worker;
                worker.stop();
                self.retiring.push((email, worker));
            }
        }
        for account in accounts {
            if let Some(connection) = self.accounts.get(&account.email) {
                connection.worker.interval(minutes);
            } else if !self.paused
                && !self
                    .retiring
                    .iter()
                    .any(|(email, _)| *email == account.email)
            {
                let writer = writer.context("Archive writer is starting")?;
                let worker = LiveAccount::start_with_writer(
                    root.to_owned(),
                    account.clone(),
                    minutes,
                    writer.clone(),
                )?;
                let manual = minutes == 0 && account.mailbox_schedules.values().all(|m| *m == 0);
                self.accounts.insert(
                    account.email.clone(),
                    Connection {
                        account,
                        worker,
                        status: if manual {
                            LiveStatus::Manual
                        } else {
                            LiveStatus::Syncing
                        },
                    },
                );
            }
        }
        Ok(())
    }

    pub fn flush(&self, account: &str) {
        if let Some(connection) = self.accounts.get(account) {
            connection.worker.flush();
        }
    }

    /// Prioritize syncing the user's selected folder on its account worker.
    pub fn focus(&self, account: &str, folder: &str) {
        if self.paused {
            return;
        }
        for (email, connection) in &self.accounts {
            if email == account {
                connection.worker.focus(folder);
            } else {
                connection.worker.clear_focus();
            }
        }
    }

    /// Clear any pending folder focus when navigating away from a specific folder.
    pub fn clear_focus(&self) {
        for connection in self.accounts.values() {
            connection.worker.clear_focus();
        }
    }

    /// Wake every account's worker to upload queued changes.
    pub fn flush_all(&self) {
        for connection in self.accounts.values() {
            connection.worker.flush();
        }
    }

    pub fn pause(&mut self) {
        self.paused = true;
        for connection in self.accounts.values() {
            connection.worker.pause();
        }
    }

    pub fn running(&self) -> bool {
        !self.paused && !self.accounts.is_empty()
    }

    /// True while at least one live account worker is actively syncing.
    pub fn active(&self) -> bool {
        !self.paused
            && self
                .accounts
                .values()
                .any(|c| !c.worker.finished() && matches!(c.status, LiveStatus::Syncing))
    }

    pub fn label(&self) -> String {
        if self.paused {
            return "Sync paused · use Sync to resume".into();
        }
        if self.accounts.len() == 1
            && let Some(c) = self.accounts.values().next()
        {
            return c.label();
        }
        if self.accounts.is_empty() {
            return String::new();
        }
        let live = self
            .accounts
            .values()
            .filter(|c| matches!(c.status, LiveStatus::Idle))
            .count();
        let errors = self
            .accounts
            .values()
            .filter(|c| matches!(c.status, LiveStatus::Error { .. }) || c.worker.finished())
            .count();
        let syncing = self
            .accounts
            .values()
            .filter(|c| matches!(c.status, LiveStatus::Syncing))
            .count();
        let mut summary = vec![format!("{live}/{} live", self.accounts.len())];
        if syncing > 0 {
            summary.push(format!("{syncing} syncing"));
        }
        if errors > 0 {
            summary.push(format!("{errors} need attention"));
        }
        summary.join(" · ")
    }

    pub fn details(&self) -> Vec<String> {
        self.accounts
            .values()
            .map(|c| {
                let mode = if c.account.read_only {
                    " · Read-only"
                } else {
                    ""
                };
                format!("{} · {}{mode}", c.account.email, c.label())
            })
            .chain(
                self.offline
                    .iter()
                    .map(|email| format!("{email} · Offline")),
            )
            .collect()
    }

    fn poll(&mut self) -> bool {
        let mut changed = false;
        for c in self.accounts.values_mut() {
            if let Some(status) = c.worker.events().last() {
                c.status = status;
                changed = true;
            }
        }
        changed
    }
}

impl Mail {
    pub(super) fn configure_workers(&mut self) -> Result<()> {
        if !self.demo {
            let writer = self.writer_handle.as_ref();
            self.workers.configure(
                &self.root,
                Account::load_all(&self.root)?,
                self.preferences.sync_minutes,
                writer,
            )?;
        }
        Ok(())
    }

    pub(super) fn start_sync(&mut self) -> Result<()> {
        anyhow::ensure!(!self.demo, "Demo mode is offline");
        if self.preferences.sync_paused {
            let mut preferences = self.preferences.clone();
            preferences.sync_paused = false;
            preferences.save(&self.root)?;
            self.preferences = preferences;
        }
        self.workers.paused = false;
        self.configure_workers()?;
        anyhow::ensure!(
            !self.workers.accounts.is_empty(),
            if self.workers.offline.is_empty() {
                "Connect an account first"
            } else {
                "Every account is offline; take one online in Internet Accounts"
            }
        );
        self.focus_current_folder()?;
        for connection in self.workers.accounts.values_mut() {
            connection.status = LiveStatus::Syncing;
            connection.worker.sync();
        }
        Ok(())
    }

    pub(super) fn focus_current_folder(&self) -> Result<()> {
        if !self.workers.running() {
            return Ok(());
        }
        let Some(id) = self.query.mailbox else {
            return Ok(());
        };
        if let Some(folder) = self
            .sidebar_mailboxes()?
            .into_iter()
            .find(|folder| folder.id == id && folder.selectable && folder.sync_enabled)
        {
            self.workers.focus(&folder.account, &folder.name);
        }
        Ok(())
    }

    pub(super) fn poll_workers(&mut self) -> Result<bool> {
        if self
            .workers
            .retiring
            .iter()
            .any(|(_, worker)| worker.finished())
        {
            self.configure_workers()?;
        }
        Ok(self.workers.poll())
    }

    pub(super) fn flush_messages(&self, ids: &[MessageId]) -> Result<()> {
        if self.workers.running() {
            for id in ids {
                self.workers.flush(&self.archive()?.message_account(*id)?);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::{super::tests::data, *},
        std::time::Duration,
    };

    #[test]
    fn optimistic_edit_wakes_only_selected_account_and_stop_suppresses_writes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        moonmail_store::seed_demo(&mut Archive::open(dir.path())?, &FileBlobs::new(dir.path()))?;
        let mut mail = Mail::new(dir.path().into(), true);
        mail.initialize()?;
        let selected = mail.selected.as_ref().context("demo selection")?.summary.id;
        let email = mail.archive()?.message_account(selected)?;
        let (attempt, calls) = mpsc::channel();
        for email in [&email, "other@example.org"] {
            let account = Account::fastmail(email)?;
            let attempt = attempt.clone();
            let worker =
                LiveAccount::start_with(dir.path().into(), account.clone(), 0, move |account| {
                    let _ = attempt.send(account.email.clone());
                    Err(moonmail_network::Error::Invalid(
                        "Synthetic login rejection",
                    ))
                })?;
            mail.workers.accounts.insert(
                email.to_owned(),
                Connection {
                    account,
                    worker,
                    status: LiveStatus::Manual,
                },
            );
        }
        let starred = mail.archive()?.detail(selected)?.summary.starred;
        mail.handle(data(json!({"action":"star"})))?;
        assert_ne!(mail.archive()?.detail(selected)?.summary.starred, starred);
        assert_eq!(calls.recv_timeout(Duration::from_secs(2))?, email);
        mail.handle(data(json!({"action":"cancel_sync"})))?;
        mail.handle(data(json!({"action":"star"})))?;
        assert_eq!(mail.archive()?.detail(selected)?.summary.starred, starred);
        assert!(calls.recv_timeout(Duration::from_millis(350)).is_err());
        assert!(!mail.workers.running());
        let mut reopened = Mail::new(dir.path().into(), false);
        reopened.initialize()?;
        assert!(reopened.workers.paused);
        assert!(reopened.workers.accounts.is_empty());
        Ok(())
    }

    #[test]
    fn selecting_a_folder_wakes_only_its_account_worker_and_respects_pause() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let archive = Archive::open(dir.path())?;
        let target = archive.mailbox("you@example.com", "cardinalmercier")?;
        let other = archive.mailbox("other@example.org", "Projects")?;
        drop(archive);
        let mut mail = Mail::new(dir.path().into(), true);
        mail.initialize()?;
        let (attempt, calls) = mpsc::channel();
        for email in ["you@example.com", "other@example.org"] {
            let account = Account::fastmail(email)?;
            let attempt = attempt.clone();
            let worker =
                LiveAccount::start_with(dir.path().into(), account.clone(), 0, move |account| {
                    let _ = attempt.send(account.email.clone());
                    Err(moonmail_network::Error::Invalid(
                        "Synthetic login rejection",
                    ))
                })?;
            mail.workers.accounts.insert(
                email.to_owned(),
                Connection {
                    account,
                    worker,
                    status: LiveStatus::Manual,
                },
            );
        }
        mail.handle(data(json!({"action":"folder","id":target})))?;
        assert_eq!(
            calls.recv_timeout(Duration::from_secs(2))?,
            "you@example.com"
        );
        assert!(calls.recv_timeout(Duration::from_millis(200)).is_err());
        mail.handle(data(json!({"action":"cancel_sync"})))?;
        mail.handle(data(json!({"action":"folder","id":other})))?;
        assert!(calls.recv_timeout(Duration::from_millis(250)).is_err());
        Ok(())
    }

    #[test]
    fn sync_toolbar_icon_spins_only_while_a_worker_is_actively_syncing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        moonmail_store::seed_demo(&mut Archive::open(dir.path())?, &FileBlobs::new(dir.path()))?;
        let mut mail = Mail::new(dir.path().into(), true);
        mail.initialize()?;
        let account = Account::fastmail("you@example.com")?;
        let worker = LiveAccount::start_with(dir.path().into(), account.clone(), 0, |_| {
            Err(moonmail_network::Error::Invalid(
                "Synthetic login rejection",
            ))
        })?;
        mail.workers.accounts.insert(
            account.email.clone(),
            Connection {
                account,
                worker,
                status: LiveStatus::Idle,
            },
        );
        assert!(mail.workers.running());
        assert!(!mail.workers.active());
        let mut workspace = super::super::tests::ui_workspace()?;
        let render = |workspace: &mut moonframe::moonframe_core::Workspace,
                      snapshot: serde_json::Value|
         -> Result<String> {
            workspace.set_host("mail", data(snapshot));
            let shell = workspace.shell();
            let diagnostics = shell.view_diagnostics("shell");
            anyhow::ensure!(diagnostics.is_empty(), "{diagnostics:?}");
            Ok(format!("{:?}", shell.view().context("No shell view")?))
        };
        let idle_tree = render(&mut workspace, mail.snapshot()?)?;
        assert!(idle_tree.contains("refresh-cw"));
        assert!(!idle_tree.contains("spin: true"));

        if let Some(connection) = mail.workers.accounts.get_mut("you@example.com") {
            connection.status = LiveStatus::Syncing;
        }
        assert!(mail.workers.active());
        let active_snapshot = mail.snapshot()?;
        assert_eq!(active_snapshot["sync_active"], true);
        let active_tree = render(&mut workspace, active_snapshot)?;
        assert!(active_tree.contains("spin: true"));
        assert!(active_tree.contains("Syncing…"));
        assert!(!active_tree.contains("app-stop"));

        // Hovering the unified Sync/Stop control hides the spinning wheel and
        // swaps in the larger stop square; leaving restores the spinner.
        workspace.send(
            "shell",
            "shell",
            data(json!({ "sync_hover": true, "phase": "hover" })),
        );
        let hovered_tree = format!("{:?}", workspace.shell().view().context("No shell view")?);
        assert!(hovered_tree.contains("app-stop"));
        assert!(!hovered_tree.contains("spin: true"));
        assert!(workspace.shell().view_diagnostics("shell").is_empty());

        workspace.send(
            "shell",
            "shell",
            data(json!({ "sync_hover": true, "phase": "leave" })),
        );
        let left_tree = format!("{:?}", workspace.shell().view().context("No shell view")?);
        assert!(left_tree.contains("refresh-cw"));
        assert!(left_tree.contains("spin: true"));
        assert!(!left_tree.contains("app-stop"));

        // Clicking the unified button while syncing clears hover and routes
        // cancel_sync to provider:mail.
        workspace.send(
            "shell",
            "shell",
            data(json!({ "sync_hover": true, "phase": "hover" })),
        );
        let _ = workspace.take_outbox();
        workspace.send("shell", "shell", "stop-sync".into());
        let outbox = workspace.take_outbox();
        assert!(outbox.iter().any(|(provider, _, msg)| {
            provider == "mail" && msg.get("action").and_then(Data::as_str) == Some("cancel_sync")
        }));
        let after_stop = format!("{:?}", workspace.shell().view().context("No shell view")?);
        assert!(!after_stop.contains("app-stop"));

        mail.workers.pause();
        assert!(!mail.workers.active());
        Ok(())
    }

    #[test]
    fn layout_buttons_adapt_classes_across_all_three_layouts() -> Result<()> {
        use moonframe::moonframe_core::Node;

        fn walk<'a>(node: &'a Node, visit: &mut impl FnMut(&'a Node)) {
            visit(node);
            match node {
                Node::Stack(stack) => {
                    for child in &stack.children {
                        walk(child, visit);
                    }
                },
                Node::Split(split) => {
                    for pane in &split.panes {
                        for child in &pane.children {
                            walk(child, visit);
                        }
                    }
                },
                Node::List(list) => {
                    for row in &list.rows {
                        walk(row, visit);
                    }
                },
                Node::Panel(panel) => {
                    for child in &panel.children {
                        walk(child, visit);
                    }
                },
                Node::Popover(popover) => {
                    for child in &popover.anchor {
                        walk(child, visit);
                    }
                    walk(&popover.content, visit);
                },
                Node::Overlay(overlay) => {
                    walk(&overlay.content, visit);
                },
                _ => {},
            }
        }

        let dir = tempfile::tempdir()?;
        moonmail_store::seed_demo(&mut Archive::open(dir.path())?, &FileBlobs::new(dir.path()))?;
        let mut mail = Mail::new(dir.path().into(), true);
        mail.initialize()?;
        let mut workspace = super::super::tests::ui_workspace()?;

        for (layout_name, expected_btn, expected_seg, expected_search) in [
            ("mail", "mm-btn-mail", "mm-seg-mail", "mail-search-pill"),
            (
                "mailmate",
                "mm-btn-mailmate",
                "mm-seg-mailmate",
                "mail-search-box",
            ),
            (
                "moonmail",
                "mm-btn-moonmail",
                "mm-seg-moonmail",
                "mail-search-sq",
            ),
        ] {
            mail.handle(data(json!({"action":"layout","value":layout_name})))?;
            let mut snapshot = mail.snapshot()?;
            snapshot["more"] = json!(true);
            workspace.set_host("mail", data(snapshot));
            let shell = workspace.shell();
            let diagnostics = shell.view_diagnostics("shell");
            anyhow::ensure!(diagnostics.is_empty(), "{layout_name}: {diagnostics:?}");
            let tree = format!(
                "{:?}",
                shell.view().context("No shell view")?.snapshot().tree
            );
            assert!(
                tree.contains(expected_btn),
                "layout {layout_name} should render {expected_btn}"
            );

            // Switch to Mail Operations and verify the exact segment bar, Sync now
            // button, Tags button, and Filter operations wrapper each carry the
            // active layout's class (not just the outer shell toolbar).
            workspace.send("shell", "shell", "operations".into());
            let ops_diag = workspace.shell().view_diagnostics("shell");
            anyhow::ensure!(ops_diag.is_empty(), "{layout_name} ops: {ops_diag:?}");
            let ops_root = workspace.shell().view().context("No ops view")?;
            let mut ops_filter_classes: Option<Vec<String>> = None;
            let mut ops_seg_classes: Option<Vec<String>> = None;
            let mut sync_now_classes: Option<Vec<String>> = None;
            let mut tags_classes: Option<Vec<String>> = None;
            walk(ops_root, &mut |node| {
                let Node::Stack(stack) = node else { return };
                if stack.children.iter().any(|child| {
                    matches!(child, Node::Input(input) if input.id.as_deref() == Some("ops-filter-input"))
                }) {
                    ops_filter_classes = Some(stack.look.class.clone());
                }
                if stack.children.iter().any(|child| {
                    matches!(child, Node::Stack(seg) if seg.children.iter().any(|c| matches!(c, Node::Text(t) if t.text == "Needs attention")))
                }) {
                    ops_seg_classes = Some(stack.look.class.clone());
                }
                if stack
                    .children
                    .iter()
                    .any(|child| matches!(child, Node::Text(t) if t.text.starts_with("Sync now")))
                {
                    sync_now_classes = Some(stack.look.class.clone());
                }
                if stack
                    .children
                    .iter()
                    .any(|child| matches!(child, Node::Text(t) if t.text == "Tags…"))
                {
                    tags_classes = Some(stack.look.class.clone());
                }
            });
            let filter_classes = ops_filter_classes
                .with_context(|| format!("{layout_name}: missing ops-filter-input parent"))?;
            assert!(
                filter_classes.iter().any(|c| c == expected_search),
                "operations filter in {layout_name} should carry {expected_search}, got {filter_classes:?}"
            );
            let seg_classes = ops_seg_classes
                .with_context(|| format!("{layout_name}: missing Mail Operations segment bar"))?;
            assert!(
                seg_classes.iter().any(|c| c == expected_seg),
                "operations segment bar in {layout_name} should carry {expected_seg}, got {seg_classes:?}"
            );
            let sync_classes = sync_now_classes
                .with_context(|| format!("{layout_name}: missing Sync now button"))?;
            assert!(
                sync_classes.iter().any(|c| c == expected_btn),
                "Sync now button in {layout_name} should carry {expected_btn}, got {sync_classes:?}"
            );
            let tags_btn_classes =
                tags_classes.with_context(|| format!("{layout_name}: missing Tags button"))?;
            assert!(
                tags_btn_classes.iter().any(|c| c == expected_btn),
                "Tags button in {layout_name} should carry {expected_btn}, got {tags_btn_classes:?}"
            );
            workspace.send("shell", "shell", "mail".into());
        }
        Ok(())
    }
}
