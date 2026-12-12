use {
    super::*,
    moonframe::moonframe_core::{AppLayer, Roots, Workspace},
    serde_json::Value,
};

pub(super) fn data(value: Value) -> Data {
    match value {
        Value::Null => Data::Nil,
        Value::Bool(value) => Data::Bool(value),
        Value::Number(value) => value.as_i64().map_or_else(
            || Data::Number(value.as_f64().unwrap_or_default()),
            Data::Integer,
        ),
        Value::String(value) => Data::String(value),
        Value::Array(values) => Data::List(values.into_iter().map(data).collect()),
        Value::Object(values) => {
            Data::map(values.into_iter().map(|(key, value)| (key, data(value))))
        },
    }
}

pub(super) fn ui_workspace() -> Result<Workspace> {
    // Use the same toolbox components as the running app, located from Cargo
    // metadata rather than a machine-specific checkout path or copied fixtures.
    let metadata = std::process::Command::new("cargo")
        .args(["metadata", "--locked", "--format-version=1"])
        .output()?;
    assert!(metadata.status.success());
    let metadata: Value = serde_json::from_slice(&metadata.stdout)?;
    let manifest = metadata["packages"]
        .as_array()
        .context("No packages")?
        .iter()
        .find(|p| p["name"] == "moonframe")
        .and_then(|p| p["manifest_path"].as_str())
        .context("No Moonframe package")?;
    let toolbox = PathBuf::from(manifest)
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .context("No toolbox root")?
        .join("app");
    Ok(Workspace::open(
        Roots::bundled(
            toolbox,
            Vec::new(),
            AppLayer {
                path: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/app")),
                keep: vec!["feedback".into()],
            },
        ),
        false,
    ))
}

#[test]
fn linux_title_bar_shares_shell_menu_shortcuts_and_stays_out_of_macos() -> Result<()> {
    use moonframe::moonframe_core::{Node, Platform, Titlebar, WindowState};

    fn menu_props(node: &Node) -> Option<&Data> {
        match node {
            Node::View(view) if view.name == "application-menu" => Some(&view.props),
            Node::Stack(stack) => stack.children.iter().find_map(menu_props),
            _ => None,
        }
    }

    fn has_icon(node: &Node, name: &str) -> bool {
        match node {
            Node::Icon(icon) => icon.name.name() == name,
            Node::Stack(stack) => stack.children.iter().any(|child| has_icon(child, name)),
            _ => false,
        }
    }

    let mut workspace = ui_workspace()?;
    for (platform, titlebar, maximized) in [
        (Platform::Macos, Titlebar::Hidden, false),
        (Platform::Linux, Titlebar::System, false),
        (Platform::Linux, Titlebar::Hidden, false),
        (Platform::Linux, Titlebar::Hidden, true),
    ] {
        workspace.set_window(WindowState {
            platform,
            titlebar,
            maximized,
            ..WindowState::default()
        });
        let tree = workspace.shell().view().context("No shell view")?;
        let controls = platform == Platform::Linux && titlebar == Titlebar::Hidden;
        assert_eq!(has_icon(tree, "window-close"), controls);
        assert_eq!(has_icon(tree, "window-minimize"), controls);
        assert_eq!(has_icon(tree, "window-maximize"), controls && !maximized);
        assert_eq!(has_icon(tree, "window-restore"), controls && maximized);
        let props = menu_props(tree);
        if platform == Platform::Macos {
            assert!(props.is_none());
            continue;
        }
        let props = props.context("Missing Linux application menu")?;
        assert_eq!(
            props
                .get("File")
                .and_then(|items| items.get("New Message"))
                .and_then(Data::as_str),
            Some("secondary-n")
        );
        assert_eq!(
            props
                .get("View")
                .and_then(|items| items.get("Toggle Sidebar"))
                .and_then(Data::as_str),
            Some("secondary-alt-s")
        );
    }
    Ok(())
}

#[test]
fn assistant_sends_only_changed_mail_context() -> Result<()> {
    let mut workspace = ui_workspace()?;
    let mut mail = json!({
        "agent": { "dir": "/demo" },
        "selected": { "summary": { "id": 1, "subject": "Hello", "sender": "A", "address": "a@example.test" } },
        "search": "unread"
    });
    workspace.set_host("mail", data(mail.clone()));
    let instance = "agent-chat#mail-assistant-1";
    let submit = |workspace: &mut Workspace| -> Result<Option<String>> {
        workspace.send(
            "mail-agent",
            instance,
            data(json!({"msg":"send","value":"Tell me more"})),
        );
        let (_, _, prompt) = workspace
            .take_outbox()
            .into_iter()
            .find(|(provider, _, msg)| provider == "chat" && msg.get("prompt").is_some())
            .context("No outgoing Assistant prompt")?;
        Ok(prompt
            .get("context")
            .and_then(Data::as_str)
            .map(str::to_owned))
    };
    workspace.send(
        "provider:chat",
        "mail-agent",
        data(json!({"msg":"chat-started","generation":1,"chat":"one"})),
    );
    let initial = submit(&mut workspace)?.context("No initial context")?;
    assert!(initial.contains("Open email: message 1"));
    assert!(initial.contains("Mail view: search unread"));
    let previous = json!({"kind":{"type":"user","text":format!("<app-context>\n{initial}\n</app-context>\n\nTell me more")}});
    let mut service =
        json!({"chats":[{"id":"one","status":"live","transcript":{"entries":[previous]}}]});
    workspace.set_host("chat", data(service.clone()));
    assert_eq!(submit(&mut workspace)?, None);

    mail["related"] = json!({"anchor":{"id":17}});
    workspace.set_host("mail", data(mail.clone()));
    let pinned = submit(&mut workspace)?.context("Missing pinned correspondence")?;
    assert!(pinned.starts_with("Mail view: correspondence pane pinned to message 17 "));
    assert!(!pinned.contains("Open email:"));
    mail["related"] = Value::Null;
    mail["search"] = json!("flagged");
    workspace.set_host("mail", data(mail.clone()));
    assert_eq!(
        submit(&mut workspace)?.as_deref(),
        Some("Mail view: search flagged")
    );
    mail["search"] = json!("unread");
    mail["selected"]["summary"]["id"] = json!(2);
    workspace.set_host("mail", data(mail.clone()));
    let changed = submit(&mut workspace)?.context("Missing new selection")?;
    assert!(changed.starts_with("Open email: message 2"));
    assert!(!changed.contains("Mail view"));
    // A queued change can be removed before the agent sees it.
    let frame = format!("<app-context>\n{changed}\n</app-context>\n\nSummarize");
    service["chats"][0]["transcript"]["queued"] = json!([{ "text": frame }]);
    workspace.set_host("chat", data(service.clone()));
    assert_eq!(submit(&mut workspace)?, Some(changed));
    // Reselect the delivered email while a different one is queued. The agent
    // needs email 1 again in case the queued prompt runs before this follow-up.
    mail["selected"]["summary"]["id"] = json!(1);
    workspace.set_host("mail", data(mail.clone()));
    assert_eq!(submit(&mut workspace)?.as_deref(), initial.lines().next());

    mail["selected"]["summary"]["id"] = json!(2);
    workspace.set_host("mail", data(mail.clone()));
    // Once delivered, this partial update replaces the open email only.
    service["chats"][0]["transcript"]["queued"] = json!([]);
    service["chats"][0]["transcript"]["entries"] = json!([
        previous, {"kind":{"type":"user","text":frame}}
    ]);
    workspace.set_host("chat", data(service));
    assert_eq!(submit(&mut workspace)?, None);
    mail["selected"] = Value::Null;
    workspace.set_host("mail", data(mail));
    assert_eq!(submit(&mut workspace)?.as_deref(), Some("Open email: none"));

    workspace.send(
        "provider:chat",
        "mail-agent",
        data(json!({"msg":"chat-started","generation":1,"chat":"two"})),
    );
    assert!(
        submit(&mut workspace)?
            .context("Missing new chat context")?
            .contains("Mail view: search unread")
    );
    Ok(())
}

#[test]
fn assistant_follows_calendar_view_suggestions_and_context() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = tempfile::tempdir()?;
    std::fs::write(
        folder.path().join("studio.ics"),
        include_bytes!("../../../fixtures/caldav/studio.ics"),
    )?;
    let mut mail = Mail::new(root.path().to_owned(), true);
    mail.initialize()?;
    mail.handle(data(
        json!({"action":"calendar_attach","paths":[folder.path()],"anchor":"2026-11-25"}),
    ))?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while mail.calendar_slot.with(|cal| cal.view.is_none()) {
        mail.poll_calendar_folder()?;
        anyhow::ensure!(std::time::Instant::now() < until, "Calendar load timed out");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }

    // `app_state` exposes calendar data (including cached events in Year mode),
    // while mutations such as `calendar_invite` stay user-only.
    mail.handle(data(json!({"action":"calendar_jump","mode":"year"})))?;
    let state = mail.calendar_agent_state();
    assert_eq!(state["mode"], "year");
    assert_eq!(state["read_only_folder"], true);
    assert!(
        state["events"]
            .as_array()
            .is_some_and(|events| events.iter().any(|e| e["title"] == "Drawings review")),
        "Year view app_state still exposes cached events for the assistant"
    );
    assert!(AGENT_ACTIONS.contains(&"calendar_jump"));
    for user_only in [
        "calendar_attach",
        "calendar_connect",
        "calendar_invite",
        "calendar_accept",
        "calendar_mail_accept",
    ] {
        assert!(
            !AGENT_ACTIONS.contains(&user_only),
            "{user_only} must stay user-only"
        );
    }

    let mut workspace = ui_workspace()?;
    workspace.set_host("mail", data(mail.snapshot()?));
    let assistant_tree = |workspace: &Workspace| -> Result<String> {
        let panel = workspace.slot("mail-agent").context("Missing Assistant")?;
        let diag = panel.view_diagnostics("mail-agent");
        anyhow::ensure!(diag.is_empty(), "mail-agent diagnostics: {diag:?}");
        let chat = workspace
            .slot("mail-agent/agent-chat#mail-assistant-1")
            .context("Missing agent-chat instance")?;
        Ok(format!(
            "{:?}",
            chat.view().context("Missing agent-chat view")?
        ))
    };
    let submit = |workspace: &mut Workspace| -> Result<Option<String>> {
        workspace.take_outbox();
        workspace.send(
            "mail-agent",
            "agent-chat#mail-assistant-1",
            data(json!({"msg":"send","value":"What is on my schedule?"})),
        );
        let (_, _, prompt) = workspace
            .take_outbox()
            .into_iter()
            .find(|(provider, _, msg)| provider == "chat" && msg.get("prompt").is_some())
            .context("No outgoing Assistant prompt")?;
        Ok(prompt
            .get("context")
            .and_then(Data::as_str)
            .map(str::to_owned))
    };

    // On Mail, the assistant starts about mail.
    assert!(assistant_tree(&workspace)?.contains("Ask about your mail"));

    // Opening Calendar switches the assistant UI and prompt context to calendar.
    workspace.send("shell", "shell", "calendars".into());
    workspace.send("shell", "shell", "toggle-agent".into());
    let cal_panel = assistant_tree(&workspace)?;
    assert!(cal_panel.contains("Ask about your calendar"));
    assert!(cal_panel.contains("What's on my schedule?"));
    assert!(!cal_panel.contains("Summarize my unread mail"));

    workspace.send(
        "provider:chat",
        "mail-agent",
        data(json!({"msg":"chat-started","generation":1,"chat":"cal-chat"})),
    );
    let year_ctx = submit(&mut workspace)?.context("Missing Year calendar context")?;
    assert!(year_ctx.contains("Active view: calendar"));
    assert!(year_ctx.contains("Calendar view: year view for 2026"));
    assert!(year_ctx.contains("Selected event: none"));
    assert!(year_ctx.contains("Calendar events: November ("));
    assert!(!year_ctx.contains("Open email:"));

    let delivered_year = json!({"kind":{"type":"user","text":format!("<app-context>\n{year_ctx}\n</app-context>\n\nWhat is on my schedule?")}});
    workspace.set_host(
        "chat",
        data(json!({"chats":[{"id":"cal-chat","status":"live","transcript":{"entries":[delivered_year.clone()]}}]})),
    );
    assert_eq!(submit(&mut workspace)?, None);

    // Switching to Month view and selecting an event sends only the changed calendar fields.
    mail.handle(data(json!({"action":"calendar_jump","mode":"month"})))?;
    let month_snapshot = mail.snapshot()?;
    let revision = month_snapshot["calendar"]["revision"]
        .as_str()
        .context("calendar revision")?
        .to_owned();
    let drawings_index = month_snapshot["calendar"]["events"]
        .as_array()
        .context("events")?
        .iter()
        .position(|e| e["title"] == "Drawings review")
        .context("Drawings review")?
        + 1;
    workspace.set_host("mail", data(month_snapshot));
    workspace.send(
        "shell",
        "shell",
        data(json!({"calendar_event": format!("{revision}/{drawings_index}")})),
    );
    let month_ctx = submit(&mut workspace)?.context("Missing Month calendar context")?;
    assert!(!month_ctx.contains("Active view:"));
    assert!(month_ctx.contains("Calendar view: month view for November 2026"));
    assert!(month_ctx.contains("Selected event: ") && month_ctx.contains("Drawings review"));
    assert!(month_ctx.contains("Calendar events: ") && month_ctx.contains("Studio workshop"));

    // Switching back to Mail restores the mail assistant UI and informs the active chat.
    workspace.send("shell", "shell", "mail".into());
    let chat_node = format!(
        "{:?}",
        workspace
            .slot("mail-agent/agent-chat#mail-assistant-1")
            .context("Missing agent-chat")?
            .view()
            .context("Missing agent-chat node")?
    );
    assert!(chat_node.contains("Ask about your mail…"));
    let back_to_mail = submit(&mut workspace)?.context("Missing mail context after switch")?;
    assert!(back_to_mail.contains("Active view: mail"));
    assert!(back_to_mail.contains("Open email:"));
    assert!(back_to_mail.contains("Mail view:"));
    workspace.send("shell", "mail-agent", "new".into());
    let fresh_mail = format!(
        "{:?}",
        workspace
            .slot("mail-agent/agent-chat#mail-assistant-2")
            .context("Missing fresh agent-chat")?
            .view()
            .context("Missing fresh agent-chat view")?
            .snapshot()
            .tree
    );
    assert!(fresh_mail.contains("Ask about your mail"));
    assert!(fresh_mail.contains("Summarize my unread mail"));
    Ok(())
}

#[test]
fn assistant_inspects_delivered_prompts_and_starts_a_fresh_chat() -> Result<()> {
    let mut workspace = ui_workspace()?;
    workspace.set_host(
        "mail",
        data(json!({
            "agent": {"dir": "/demo"}, "search": "current-selection"
        })),
    );
    let started = data(json!({"msg":"chat-started","generation":1,"chat":"old"}));
    workspace.send("provider:chat", "mail-agent", started.clone());
    workspace.set_host("chat", data(json!({"chats":[
        {"id":"other","transcript":{"entries":[{"kind":{"type":"user","text":"different-chat"}}]}},
        {"id":"old","status":"live","transcript":{
            "entries":[
                {"kind":{"type":"user","text":"<app-context>\nMail view: search original-selection\n</app-context>\n\nfirst question"}},
                {"kind":{"type":"agent","text":"assistant-reply"}},
                {"kind":{"type":"user","text":"follow-up question"}}
            ],
            "queued":[{"text":"queued-question"}]
        }}
    ]})));
    let panel = |workspace: &Workspace| -> Result<String> {
        let slot = workspace.slot("mail-agent").context("Missing Assistant")?;
        Ok(format!(
            "{:?}",
            slot.view()
                .context("Missing Assistant view")?
                .snapshot()
                .tree
        ))
    };
    workspace.send("shell", "mail-agent", "prompt".into());
    let history = panel(&workspace)?;
    assert!(
        history
            .find("follow-up question")
            .context("Missing follow-up")?
            < history
                .find("first question")
                .context("Missing original prompt")?
    );
    assert!(history.contains("<app-context>") && history.contains("original-selection"));
    for absent in [
        "current-selection",
        "assistant-reply",
        "queued-question",
        "different-chat",
    ] {
        assert!(!history.contains(absent), "{absent}");
    }

    workspace.send("shell", "mail-agent", "new".into());
    // A delayed notification from the first instance cannot reclaim the panel.
    workspace.send("provider:chat", "mail-agent", started);
    workspace.send("shell", "mail-agent", "prompt".into());
    let empty = panel(&workspace)?;
    assert!(empty.contains("No prompt sent yet."));
    assert!(!empty.contains("original-selection"));
    workspace.send("shell", "mail-agent", "prompt".into());
    workspace.take_outbox();
    workspace.send(
        "mail-agent",
        "agent-chat#mail-assistant-2",
        data(json!({"msg":"send","value":"New question"})),
    );
    let (_, instance, start) = workspace
        .take_outbox()
        .into_iter()
        .find(|(to, _, msg)| to == "chat" && msg.get("start").is_some())
        .context("New chat did not start a session")?;
    assert_eq!(start.get("cwd").and_then(Data::as_str), Some("/demo"));
    workspace.send(
        "provider:chat",
        &instance,
        data(json!({"reply":"agent-chat-start","ok":true,"chat":"fresh"})),
    );
    let (_, _, sent) = workspace
        .take_outbox()
        .into_iter()
        .find(|(to, _, msg)| to == "chat" && msg.get("prompt").is_some())
        .context("First prompt was not sent")?;
    assert_eq!(sent.get("chat").and_then(Data::as_str), Some("fresh"));
    assert_eq!(
        sent.get("prompt").and_then(Data::as_str),
        Some("New question")
    );
    assert!(
        sent.get("context")
            .and_then(Data::as_str)
            .context("Missing fresh mail context")?
            .contains("current-selection")
    );
    workspace.send("shell", "mail-agent", "prompt".into());
    assert!(panel(&workspace)?.contains("Waiting for the conversation transcript"));
    Ok(())
}

#[test]
fn populated_ui_actions_reader_search_draft_and_all_panes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail =
        Mail::new(dir.path().to_owned(), true).with_font_config(dir.path().join("ui/style.luau"));
    let mut archive = Archive::open(dir.path())?;
    moonmail_store::seed_demo(&mut archive, &FileBlobs::new(dir.path()))?;
    let mut index = crate::local::open_index(dir.path(), &archive)?;
    while crate::local::index_batch(dir.path(), &archive, &mut index)? {}
    mail.index = Some(index);
    mail.attach_test_archive(archive)?;
    mail.reader_dir = Some(tempfile::tempdir_in(dir.path())?);
    mail.refresh()?;
    let id = mail.page.rows[0].id;
    mail.select(id, true)?;
    let mut workspace = ui_workspace()?;
    workspace.set_host("mail", data(mail.snapshot()?));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    // Exercise the Luau branch for a live hosted view as well as the browser.
    let mut native = mail.snapshot()?;
    native["preferences"]["reader_renderer"] = json!("native");
    workspace.set_host("mail", data(native));
    let shell = workspace.shell();
    let diagnostics = shell.view_diagnostics("shell");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(
        format!(
            "{:?}",
            shell.view().context("No shell view")?.snapshot().tree
        )
        .contains("mail-reader")
    );
    workspace.set_host("mail", data(mail.snapshot()?));
    mail.handle(data(json!({"action":"threaded"})))?;
    assert_eq!(mail.page.rows.len(), 24);
    let root = mail.page.rows[0].id;
    mail.handle(data(json!({"action":"expand","id":root})))?;
    assert_eq!(mail.listing()?.len(), 26);
    let child = mail.listing()?[1]["id"]
        .as_u64()
        .context("No expanded child")?;
    mail.handle(data(json!({"action":"select","id":child})))?;
    assert_eq!(
        mail.selected.as_ref().context("No selection")?.summary.id.0,
        child
    );
    assert_eq!(mail.listing()?.len(), 26);
    workspace.set_host("mail", data(mail.snapshot()?));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    mail.handle(data(json!({"action":"expand","id":root})))?;
    assert_eq!(mail.listing()?.len(), 24);
    mail.handle(data(json!({"action":"sort","field":"sender"})))?;
    assert!(mail.query.ascending);
    mail.handle(data(json!({"action":"settings_save","interface_family":".AppleSystemUIFont","list_family":"Menlo","font_size":"14","reader_family":"Helvetica","reader_size":"15","threaded":false,"mark_read":false})))?;
    assert_eq!(
        crate::fonts::Preferences::load(dir.path())?.list_family,
        "Menlo"
    );
    // Without a saved choice the wax seal is the icon; a save may pick
    // another, a client that omits the field keeps it, and an unknown name
    // is refused without changing it.
    use crate::app_icon::AppIcon;
    assert_eq!(
        crate::fonts::Preferences::load(dir.path())?.app_icon,
        AppIcon::WaxSeal
    );
    let save = |icon: Option<&str>| {
        let mut request = json!({"action":"settings_save","interface_family":".AppleSystemUIFont","list_family":"Menlo","font_size":"14","reader_family":"Helvetica","reader_size":"15","threaded":false,"mark_read":false});
        if let Some(icon) = icon {
            request["app_icon"] = json!(icon);
        }
        data(request)
    };
    mail.handle(save(Some("orbit")))?;
    assert_eq!(
        crate::fonts::Preferences::load(dir.path())?.app_icon,
        AppIcon::Orbit
    );
    mail.handle(save(None))?;
    assert_eq!(
        crate::fonts::Preferences::load(dir.path())?.app_icon,
        AppIcon::Orbit
    );
    assert!(mail.handle(save(Some("sunset"))).is_err());
    assert_eq!(
        crate::fonts::Preferences::load(dir.path())?.app_icon,
        AppIcon::Orbit
    );
    assert_eq!(mail.page.rows.len(), 72);
    let unread = mail
        .page
        .rows
        .iter()
        .find(|row| row.unread)
        .context("No unread message")?
        .id;
    mail.select(unread, true)?;
    assert!(mail.archive()?.detail(unread)?.summary.unread);
    workspace.set_host("mail", data(mail.snapshot()?));
    mail.handle(data(json!({"action":"fonts_load"})))?;
    assert!(mail.font_families.contains(&".AppleSystemUIFont".into()));
    mail.handle(data(
        json!({"action":"font_preview","family":"Menlo","size":"14"}),
    ))?;
    assert!(mail.font_preview_url.contains("font-"));
    // Previewing is transient and must not change saved preferences.
    assert_eq!(crate::fonts::Preferences::load(dir.path())?.reader.size, 15);
    workspace.set_host("mail", data(mail.snapshot()?));
    for page in [
        "appearance",
        "fonts",
        "reading",
        "junk",
        "sync",
        "account",
        "storage",
    ] {
        workspace.send("shell", "settings", data(json!({"page":page})));
        assert!(
            workspace.problems().is_empty(),
            "{page}: {:?}",
            workspace.problems()
        );
    }
    workspace.send("shell", "settings", data(json!({"page":"junk"})));
    workspace.take_outbox();
    workspace.send(
        "shell",
        "settings",
        data(json!({"report_picker":"you@example.com"})),
    );
    workspace.send("shell", "settings", data(json!({"report_folder":"0"})));
    workspace.send("shell", "settings", data(json!({"sieve_folder":"smart:7"})));
    let actions = workspace.take_outbox();
    assert!(
        actions
            .iter()
            .any(
                |(_, _, m)| m.get("action").and_then(Data::as_str) == Some("junk_report_folder")
                    && m.get("mailbox").and_then(Data::as_i64) == Some(0)
            )
    );
    assert!(
        actions
            .iter()
            .any(|(_, _, m)| m.get("smart_mailbox").and_then(Data::as_i64) == Some(7))
    );
    workspace.send("shell", "settings", data(json!({"page":"account"})));
    for message in [
        json!("add-account"),
        json!("provider-list"),
        json!({"provider":"google"}),
        json!({"provider":"fastmail"}),
        json!({"msg":"email","value":"synthetic@fastmail.com"}),
        json!("cancel-account"),
    ] {
        workspace.send("shell", "settings", data(message));
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
    }
    workspace.take_outbox();
    workspace.send("shell", "settings", "add-account".into());
    workspace.send("shell", "settings", data(json!({"provider":"google"})));
    workspace.send(
        "shell",
        "settings",
        data(json!({"msg":"email","value":"synthetic@gmail.com"})),
    );
    workspace.send("shell", "settings", "connect-account".into());
    let google = workspace.take_outbox();
    assert_eq!(google.len(), 1);
    assert_eq!(
        google[0].2.get("action").and_then(Data::as_str),
        Some("login")
    );
    assert_eq!(
        google[0].2.get("email").and_then(Data::as_str),
        Some("synthetic@gmail.com")
    );
    assert_eq!(
        google[0].2.get("provider").and_then(Data::as_str),
        Some("google")
    );
    assert_eq!(
        google[0]
            .2
            .get("config")
            .and_then(|config| config.get("smtp_host"))
            .and_then(Data::as_str),
        Some("smtp.gmail.com")
    );
    workspace.send("shell", "settings", "cancel-account".into());
    workspace.send("shell", "settings", "add-account".into());
    workspace.send("shell", "settings", data(json!({"provider":"fastmail"})));
    workspace.send(
        "shell",
        "settings",
        data(json!({"msg":"email","value":" synthetic@custom.test "})),
    );
    workspace.send("shell", "settings", "connect-account".into());
    let outbox = workspace.take_outbox();
    assert_eq!(
        outbox.len(),
        1,
        "manual provider choice must survive entering the email"
    );
    assert_eq!(
        outbox[0].2.get("action").and_then(Data::as_str),
        Some("login")
    );
    assert_eq!(
        outbox[0].2.get("email").and_then(Data::as_str),
        Some("synthetic@custom.test")
    );
    workspace.send("shell", "settings", "cancel-account".into());
    mail.handle(data(json!({"action":"search","value":"quieter"})))?;
    assert!(!mail.page.rows.is_empty());
    assert!(
        mail.page
            .rows
            .iter()
            .all(|row| row.subject.contains("quieter"))
    );
    // The reader never keeps a message the results do not contain.
    assert!(
        mail.selected
            .as_ref()
            .is_none_or(|detail| { mail.page.rows.iter().any(|row| row.id == detail.summary.id) })
    );
    let result = mail.page.rows[0].id;
    mail.handle(data(json!({"action":"select","id":result.0})))?;
    mail.handle(data(json!({"action":"reply"})))?;
    let draft = mail.draft.as_ref().context("No reply draft")?;
    assert!(draft.subject.starts_with("Re:"));
    let draft_id = draft.id.clone();
    mail.handle(data(
        json!({"action":"draft","id":draft_id,"field":"body","value":"Synthetic reply"}),
    ))?;
    assert_eq!(
        mail.archive()?
            .latest_draft()?
            .context("No saved draft")?
            .body,
        "Synthetic reply"
    );
    let attached_file = dir.path().join("synthetic.txt");
    std::fs::write(&attached_file, b"Synthetic attachment")?;
    mail.handle(data(
        json!({"action":"draft_attach","id":draft_id,"paths":[attached_file]}),
    ))?;
    let outbox_draft = Draft {
        id: "outbox-layout".into(),
        subject: "Synthetic queued message".into(),
        recipients: "peer@example.org".into(),
        ..Default::default()
    };
    let blob = FileBlobs::new(dir.path()).put(b"From: you@example.com\r\n\r\nSynthetic")?;
    mail.write_high("test_queue", move |archive| {
        archive.queue(
            &outbox_draft,
            "you@example.com",
            &blob,
            &["peer@example.org".into()],
        )
    })?;
    workspace.set_host("mail", data(mail.snapshot()?));
    for pane in [
        "compose",
        "drafts",
        "settings",
        "outbox",
        "organize",
        "operations",
        "mail",
        "rich",
        "thread",
        "links",
        "mailbox-chooser",
        "move-chooser",
        "copy-chooser",
        "folders",
        "tags",
        "rules",
        "export-selected",
        "identities",
    ] {
        workspace.send("shell", "shell", pane.into());
        assert!(
            workspace.problems().is_empty(),
            "{pane}: {:?}",
            workspace.problems()
        );
    }
    // A composer requests a separate native window. Opening it leaves the
    // mailbox view in place, and mailbox navigation cannot retarget its draft.
    workspace.send("shell", "shell", "mail".into());
    let mailbox_view = format!("{:?}", workspace.slot("shell").context("No shell")?.view());
    workspace.take_requests();
    workspace.send("provider:mail", "mail-composer", "open".into());
    assert!(
        workspace
            .take_requests()
            .iter()
            .any(|(_, request)| matches!(
                request,
                moonframe::moonframe_core::Request::Window(
                    moonframe::moonframe_core::WindowRequest::Open { name, .. }
                ) if name == "mail-composer"
            ))
    );
    assert_eq!(
        mailbox_view,
        format!("{:?}", workspace.slot("shell").context("No shell")?.view())
    );
    for toggle in ["toggle-cc", "toggle-from", "toggle-send"] {
        workspace.send("mail-composer", "mail-composer", toggle.into());
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
    }
    workspace.send("mail-composer", "mail-composer", "close-from".into());
    Account::fastmail("you@example.com")?.save(dir.path())?;
    Account::fastmail("work@example.org")?.save(dir.path())?;
    workspace.set_host("mail", data(mail.snapshot()?));
    workspace.take_outbox();
    workspace.send("mail-composer", "mail-composer", "toggle-from".into());
    workspace.send(
        "mail-composer",
        "mail-composer",
        data(json!({"from_step":1,"id":draft_id})),
    );
    workspace.send(
        "mail-composer",
        "mail-composer",
        data(json!({"from_choose":true,"id":draft_id})),
    );
    let events = workspace.take_outbox();
    let selection = events
        .iter()
        .find(|event| event.2.get("action").and_then(Data::as_str) == Some("draft_account"))
        .context("Missing From account selection")?;
    assert_eq!(
        selection.2.get("account").and_then(Data::as_str),
        Some("work@example.org")
    );
    assert_eq!(
        selection.2.get("id").and_then(Data::as_str),
        Some(draft_id.as_str())
    );
    // Escape and a changed registry both invalidate queued menu key events.
    for change_accounts in [false, true] {
        workspace.send("mail-composer", "mail-composer", "toggle-from".into());
        if change_accounts {
            Account::remove(dir.path(), "work@example.org")?;
            workspace.set_host("mail", data(mail.snapshot()?));
        } else {
            workspace.send("mail-composer", "mail-composer", "close-from".into());
        }
        workspace.send(
            "mail-composer",
            "mail-composer",
            data(json!({"from_choose":true,"id":draft_id})),
        );
        assert!(workspace.take_outbox().is_empty());
    }
    workspace.take_requests();
    workspace.send("mail-composer", "mail-composer", "toggle-from".into());
    workspace.send(
        "mail-composer",
        "mail-composer",
        data(json!({"from_step":-1,"id":draft_id})),
    );
    workspace.send(
        "mail-composer",
        "mail-composer",
        data(json!({"from_choose":true,"id":draft_id})),
    );
    assert!(workspace.take_requests().iter().any(|(_, request)| matches!(request,
        moonframe::moonframe_core::Request::Window(moonframe::moonframe_core::WindowRequest::Open { name, .. }) if name == "settings")));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let saved = mail.draft.clone().context("No composer draft")?;
    mail.handle(data(json!({"action":"move","value":"down"})))?;
    assert_eq!(
        mail.draft.as_ref().context("No draft after navigation")?.id,
        saved.id
    );
    mail.handle(data(json!({"action":"draft","id":saved.id,"field":"body","value":"Written while reading another message"})))?;
    mail.handle(data(json!({"action":"draft_close","id":saved.id})))?;
    assert_eq!(
        mail.archive()?
            .draft(&saved.id)?
            .context("Close lost draft")?
            .body,
        "Written while reading another message"
    );
    assert!(
        mail.handle(data(json!({"action":"draft_close","id":"stale-window"})))
            .is_err()
    );
    assert_eq!(
        mail.composer_window_event(&data(
            json!({"action":"draft_discard","id":"another-draft"})
        )),
        None
    );
    workspace.send("provider:mail", "mail-composer", "close".into());
    assert!(
        workspace
            .take_requests()
            .iter()
            .any(|(_, request)| matches!(
                request,
                moonframe::moonframe_core::Request::Window(
                    moonframe::moonframe_core::WindowRequest::Close(name)
                ) if name == "mail-composer"
            ))
    );
    workspace.send("shell", "shell", data(json!({"edit_identity":{"id":"form","account":"you@example.com","name":"You","address":"work@example.org","reply_to":"","signature":"Synthetic signature"}})));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    mail.handle(data(json!({"action":"columns_edit","base":mail.snapshot()?["columns_key"],"operation":"toggle","field":"sender"})))?;
    mail.handle(data(json!({"action":"columns_edit","base":mail.snapshot()?["columns_key"],"operation":"toggle","field":"recipients"})))?;
    mail.handle(data(json!({"action":"columns_edit","base":mail.snapshot()?["columns_key"],"operation":"left","field":"date"})))?;
    workspace.set_host("mail", data(mail.snapshot()?));
    workspace.send("shell", "shell", "mail".into());
    workspace.send("settings", "settings", data(json!({"page":"reading"})));
    assert!(
        workspace.problems().is_empty(),
        "custom columns: {:?}",
        workspace.problems()
    );
    let inbox = mail
        .archive()?
        .role_mailbox("you@example.com", MailboxRole::Inbox)?;
    let stored = moonmail_store::StoredMime::prepare(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        include_bytes!("../../moonmail-mime/tests/fixtures/attachments.eml"),
    )?;
    let fixture = mail.write_high("test_ingest_fixture", move |archive| {
        archive.ingest_stored_with_keywords(
            moonmail_store::IncomingMessage {
                account: "you@example.com",
                mailbox: inbox,
                origin: "attachment-layout",
                epoch: 0,
                uid: None,
                seen: true,
                starred: false,
                received_at: 1,
                raw: stored,
            },
            &[],
        )
    })?;
    mail.select(fixture, true)?;
    mail.handle(data(json!({"action":"attachments","message":fixture})))?;
    workspace.set_host("mail", data(mail.snapshot()?));
    workspace.send(
        "shell",
        "shell",
        data(json!({"action":"attachments","message":fixture})),
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    workspace.take_outbox();
    workspace.take_requests();
    workspace.send("shell", "shell", data(json!({"attach_draft":draft_id})));
    let requests = workspace.take_requests();
    let [(_, moonframe::moonframe_core::Request::Pick(pick))] = requests.as_slice() else {
        bail!("Missing native attachment picker: {requests:?}");
    };
    assert!(pick.multiple);
    let answer = pick.answer(Some(vec![dir.path().join("synthetic.txt")]));
    workspace.send("shell", "shell", answer);
    let outgoing = workspace.take_outbox();
    assert_eq!(outgoing.len(), 1);
    assert_eq!(
        outgoing[0].2.get("action").and_then(Data::as_str),
        Some("draft_attach")
    );
    assert_eq!(
        outgoing[0].2.get("id").and_then(Data::as_str),
        Some(draft_id.as_str())
    );
    workspace.send(
        "shell",
        "shell",
        data(json!({"save_attachment":"0.1","message":fixture,"name":"sample.bin"})),
    );
    let requests = workspace.take_requests();
    let [(_, moonframe::moonframe_core::Request::Pick(pick))] = requests.as_slice() else {
        bail!("Missing native export picker: {requests:?}");
    };
    assert_eq!(pick.name.as_deref(), Some("sample.bin"));
    workspace.send(
        "shell",
        "shell",
        pick.answer(Some(vec![dir.path().join("export.bin")])),
    );
    let outgoing = workspace.take_outbox();
    assert_eq!(outgoing.len(), 1);
    assert_eq!(
        outgoing[0].2.get("action").and_then(Data::as_str),
        Some("attachment_save")
    );
    assert_eq!(
        outgoing[0].2.get("message").and_then(Data::as_i64),
        Some(fixture.0 as i64)
    );
    workspace.send(
        "shell",
        "shell",
        data(json!({"action":"draft_attach","id":draft_id,"cancelled":true})),
    );
    assert!(
        workspace.take_outbox().is_empty(),
        "cancelled native pickers must not edit a draft"
    );
    assert!(
        mail.handle(data(json!({"action":"queue"}))).is_err(),
        "demo cannot send"
    );
    assert!(
        mail.handle(data(json!({"action":"sync"}))).is_err(),
        "demo cannot connect"
    );
    Ok(())
}

#[test]
fn column_edits_reject_stale_events_and_failed_saves_without_changing_navigation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    moonmail_store::seed_demo(&mut Archive::open(dir.path())?, &FileBlobs::new(dir.path()))?;
    let mut mail =
        Mail::new(dir.path().to_owned(), true).with_font_config(dir.path().join("ui/style.luau"));
    mail.initialize()?;
    let base = mail.snapshot()?["columns_key"].clone();
    let request =
        json!({"action":"columns_edit","base":base,"operation":"toggle","field":"sender"});
    let old_query = format!("{:?}", mail.query);
    let old_selected = mail.selected.as_ref().map(|detail| detail.summary.id);
    mail.handle(data(request.clone()))?;
    assert!(
        mail.handle(data(request)).is_err(),
        "old layout cannot toggle current state"
    );
    assert_eq!(format!("{:?}", mail.query), old_query);
    assert_eq!(
        mail.selected.as_ref().map(|detail| detail.summary.id),
        old_selected
    );
    let saved = mail.preferences.columns.clone();
    assert_eq!(crate::fonts::Preferences::load(dir.path())?.columns, saved);
    mail.handle(data(json!({"action":"settings_save","interface_family":".AppleSystemUIFont","list_family":"Menlo","font_size":"12","reader_family":"Helvetica","reader_size":"12"})))?;
    assert_eq!(
        mail.preferences.columns, saved,
        "other settings preserve column preferences"
    );
    std::fs::remove_file(dir.path().join("preferences.json"))?;
    std::fs::create_dir(dir.path().join("preferences.json"))?;
    assert!(mail.handle(data(json!({"action":"columns_edit","base":mail.snapshot()?["columns_key"],"operation":"reset"}))).is_err());
    assert_eq!(
        mail.preferences.columns, saved,
        "failed disk publication keeps current layout"
    );
    Ok(())
}

#[test]
fn subject_truncates_and_columns_resize_with_adaptive_dates() -> Result<()> {
    use moonframe::moonframe_core::{Cursor, Node};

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

    fn collect_texts(node: &Node) -> Vec<String> {
        let mut texts = Vec::new();
        walk(node, &mut |n| {
            if let Node::Text(text) = n {
                texts.push(text.text.clone());
            }
        });
        texts
    }

    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let long_subject = "Synthetic very long shipping logistics status update that must truncate cleanly instead of overflowing into the date column";
    let raw = format!(
        "From: Logistics Desk <desk@example.org>\r\n\
         To: You <you@example.com>\r\n\
         Date: Mon, 26 Oct 2026 08:44:00 +0000\r\n\
         Subject: {long_subject}\r\n\
         Message-ID: <long-subj-1@example.org>\r\n\r\n\
         Synthetic message body.\r\n"
    );
    let fixed_ts = 1_792_994_640i64; // 2026-10-26 08:44:00 UTC
    archive.ingest(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        moonmail_store::IncomingMessage {
            account: "you@example.com",
            mailbox: inbox,
            origin: "synthetic-columns",
            epoch: 0,
            uid: Some(1),
            seen: true,
            starred: false,
            received_at: fixed_ts,
            raw: raw.as_bytes(),
        },
    )?;
    drop(archive);

    let mut mail =
        Mail::new(dir.path().to_owned(), true).with_font_config(dir.path().join("ui/style.luau"));
    mail.initialize()?;
    mail.handle(data(json!({"action":"layout","value":"mailmate"})))?;
    // Wait for background correspondence page if needed so both lists are populated.
    let initial_snapshot = mail.snapshot()?;
    let row0 = &initial_snapshot["rows"][0];
    let full_date = row0["date_fmt"]["full"]
        .as_str()
        .context("missing date_fmt.full")?
        .to_owned();
    let medium_date = row0["date_fmt"]["medium"]
        .as_str()
        .context("missing date_fmt.medium")?
        .to_owned();
    let short_date = row0["date_fmt"]["short"]
        .as_str()
        .context("missing date_fmt.short")?
        .to_owned();
    let compact_date = row0["date_fmt"]["compact"]
        .as_str()
        .context("missing date_fmt.compact")?
        .to_owned();
    let clock_time = row0["date_fmt"]["time"]
        .as_str()
        .context("missing date_fmt.time")?
        .to_owned();
    let initial_list_key = initial_snapshot["list_key"]
        .as_str()
        .context("missing list_key")?
        .to_owned();
    let base_key = initial_snapshot["columns_key"]
        .as_str()
        .context("missing columns_key")?
        .to_owned();

    let mut workspace = ui_workspace()?;
    workspace.set_host("mail", data(initial_snapshot.clone()));
    workspace.set_host("sync", data(json!({"syncing":false})));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );

    // 1. Verify Subject cell is unsized flex_1 (width=None, height=None, grow=true, shrink=true)
    //    with truncate=true text, and resize handles expose col-resize cursor.
    let tree = workspace.shell().view().context("No shell view")?;
    let mut found_subject_cell = false;
    let mut found_col_resize_handle = false;
    let mut found_medium_date_split = false;
    walk(tree, &mut |node| {
        if let Node::Stack(stack) = node {
            if stack
                .pointer
                .as_ref()
                .is_some_and(|p| p.cursor == Some(Cursor::ColResize))
            {
                found_col_resize_handle = true;
            }
            if stack.children.len() == 1
                && let Node::Text(text) = &stack.children[0]
                && text.text == long_subject
            {
                found_subject_cell = true;
                assert!(text.truncate, "subject text must truncate");
                assert!(
                    stack.frame.grow && stack.frame.shrink,
                    "subject cell must grow and shrink"
                );
                assert_eq!(
                    stack.frame.width, None,
                    "subject cell must not have a fixed width"
                );
                assert_eq!(
                    stack.frame.height, None,
                    "subject cell must not set fixed height so Moonframe uses flex_1 instead of flex_shrink_0"
                );
            }
            if stack.frame.width == Some(156.0) {
                let texts = collect_texts(node);
                if texts == vec![medium_date.clone(), clock_time.clone()] {
                    found_medium_date_split = true;
                }
            }
        }
    });
    assert!(found_subject_cell, "expected rendered subject cell");
    assert!(
        found_col_resize_handle,
        "expected col-resize handle in table header"
    );
    assert!(
        found_medium_date_split,
        "default 156pt Date column should display medium date + aligned time"
    );

    // 2. Drag Date column wider (156 -> 226pt): live-adapts to full month + time, persists on up.
    workspace.take_outbox();
    workspace.send(
        "shell",
        "shell",
        data(json!({
            "col_resize": "date",
            "phase": "down",
            "button": "left",
            "clicks": 1,
            "start": 156,
            "sign": -1,
            "related": false,
            "base": base_key,
            "other_fixed": 220,
            "dx": 0.0
        })),
    );
    workspace.send(
        "shell",
        "shell",
        data(json!({
            "col_resize": "date",
            "phase": "move",
            "dx": -70.0
        })),
    );
    let wide_tree = workspace.shell().view().context("No shell view")?.clone();
    let mut found_full_date = false;
    walk(&wide_tree, &mut |node| {
        if let Node::Stack(stack) = node
            && stack.frame.width == Some(226.0)
            && collect_texts(node) == vec![full_date.clone(), clock_time.clone()]
        {
            found_full_date = true;
        }
    });
    assert!(
        found_full_date,
        "dragging Date column to 226pt should live-adapt to full month + time"
    );
    workspace.send(
        "shell",
        "shell",
        data(json!({
            "col_resize": "date",
            "phase": "up",
            "dx": -70.0
        })),
    );
    let outbox = workspace.take_outbox();
    assert_eq!(outbox.len(), 1, "mouse-up should emit columns_edit");
    assert_eq!(
        outbox[0].2.get("action").and_then(Data::as_str),
        Some("columns_edit")
    );
    assert_eq!(
        outbox[0].2.get("field").and_then(Data::as_str),
        Some("date")
    );
    assert_eq!(outbox[0].2.get("width").and_then(Data::as_i64), Some(226));

    // Apply persisted edit to provider and confirm list_key stays unchanged (no scroll reset).
    mail.handle(outbox[0].2.clone())?;
    assert_eq!(mail.preferences.columns.0[2].width, 226);
    let wide_snapshot = mail.snapshot()?;
    assert_eq!(
        wide_snapshot["list_key"].as_str(),
        Some(initial_list_key.as_str()),
        "resizing column width must not reset list_key / scroll position"
    );
    let wide_base = wide_snapshot["columns_key"]
        .as_str()
        .context("missing columns_key")?
        .to_owned();
    workspace.set_host("mail", data(wide_snapshot));

    // 3. Drag Date column narrow (226 -> 136pt) and ultra-compact (226 -> 80pt).
    workspace.send(
        "shell",
        "shell",
        data(json!({
            "col_resize": "date",
            "phase": "down",
            "button": "left",
            "clicks": 1,
            "start": 226,
            "sign": -1,
            "related": false,
            "base": wide_base,
            "other_fixed": 220,
            "dx": 0.0
        })),
    );
    workspace.send(
        "shell",
        "shell",
        data(json!({
            "col_resize": "date",
            "phase": "move",
            "dx": 90.0
        })),
    );
    let narrow_tree = workspace.shell().view().context("No shell view")?.clone();
    let mut found_short_date = false;
    walk(&narrow_tree, &mut |node| {
        if let Node::Stack(stack) = node
            && stack.frame.width == Some(136.0)
            && collect_texts(node) == vec![short_date.clone(), clock_time.clone()]
        {
            found_short_date = true;
        }
    });
    assert!(
        found_short_date,
        "dragging Date column to 136pt should adapt to numeric short date + time"
    );

    workspace.send(
        "shell",
        "shell",
        data(json!({
            "col_resize": "date",
            "phase": "move",
            "dx": 146.0
        })),
    );
    let compact_tree = workspace.shell().view().context("No shell view")?.clone();
    let mut found_compact_date = false;
    walk(&compact_tree, &mut |node| {
        if let Node::Stack(stack) = node
            && stack.frame.width == Some(80.0)
            && collect_texts(node) == vec![compact_date.clone()]
        {
            found_compact_date = true;
        }
    });
    assert!(
        found_compact_date,
        "dragging Date column to 80pt should adapt to compact date without time"
    );
    workspace.send(
        "shell",
        "shell",
        data(json!({
            "col_resize": "date",
            "phase": "up",
            "dx": 146.0
        })),
    );
    workspace.take_outbox();

    // 4. Double-clicking the Date divider resets to default 156pt.
    workspace.send(
        "shell",
        "shell",
        data(json!({
            "col_resize": "date",
            "phase": "down",
            "button": "left",
            "clicks": 2,
            "start": 80,
            "sign": -1,
            "related": false,
            "base": wide_base,
            "other_fixed": 220,
            "dx": 0.0
        })),
    );
    let reset_outbox = workspace.take_outbox();
    assert_eq!(reset_outbox.len(), 1);
    assert_eq!(
        reset_outbox[0].2.get("width").and_then(Data::as_i64),
        Some(156)
    );

    // 5. Correspondence Date column resizes cleanly in shell state.
    workspace.send(
        "shell",
        "shell",
        data(json!({
            "col_resize": "date",
            "phase": "down",
            "button": "left",
            "clicks": 1,
            "start": 106,
            "sign": -1,
            "related": true,
            "base": "",
            "other_fixed": 0,
            "dx": 0.0
        })),
    );
    workspace.send(
        "shell",
        "shell",
        data(json!({
            "col_resize": "date",
            "phase": "up",
            "dx": -60.0
        })),
    );
    assert!(
        workspace.problems().is_empty(),
        "no state persistence or Luau problems: {:?}",
        workspace.problems()
    );
    assert!(
        workspace.shell().view_diagnostics("shell").is_empty(),
        "no shell view diagnostics: {:?}",
        workspace.shell().view_diagnostics("shell")
    );
    Ok(())
}

#[test]
fn attachment_actions_copy_files_atomically_bind_drafts_and_export_without_overwrite() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    let mut archive = Archive::open(dir.path())?;
    let inbox = archive.mailbox("you@example.com", "INBOX")?;
    let id = archive.ingest(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        moonmail_store::IncomingMessage {
            account: "you@example.com",
            mailbox: inbox,
            origin: "attachment-fixture",
            epoch: 0,
            uid: None,
            seen: true,
            starred: false,
            received_at: 1,
            raw: include_bytes!("../../moonmail-mime/tests/fixtures/attachments.eml"),
        },
    )?;
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    mail.reader_dir = Some(tempfile::tempdir_in(dir.path())?);
    mail.select(id, true)?;
    mail.handle(data(json!({"action":"attachments","message":id})))?;
    assert_eq!(mail.attachments.len(), 4);
    let part = mail.attachments[0].id.clone();
    assert_eq!(mail.attachments[0].name, "sample.bin");
    let destination = dir.path().join("saved.bin");
    let save = json!({"action":"attachment_save","message":id,"part":part,"path":destination});
    mail.handle(data(save.clone()))?;
    assert_eq!(std::fs::read(&destination)?, [0, 1, 2, 3, 255, 254]);
    std::fs::write(&destination, b"existing user file")?;
    assert!(mail.handle(data(save.clone())).is_err());
    assert_eq!(std::fs::read(&destination)?, b"existing user file");
    mail.select(id, true)?;
    assert!(
        mail.handle(data(save)).is_err(),
        "stale panels must not act after changing selection"
    );

    mail.handle(data(json!({"action":"compose"})))?;
    let draft_id = mail.draft.as_ref().context("missing draft")?.id.clone();
    let source = dir.path().join("notes.txt");
    std::fs::write(&source, b"original attachment")?;
    mail.handle(data(
        json!({"action":"draft_attach","id":draft_id,"paths":[source]}),
    ))?;
    let attached = mail.draft.as_ref().context("missing draft")?.attachments[0].clone();
    assert_eq!(
        FileBlobs::attachments(dir.path()).get(&attached.blob)?,
        b"original attachment"
    );
    std::fs::write(&source, b"changed source")?;
    assert_eq!(
        FileBlobs::attachments(dir.path()).get(&attached.blob)?,
        b"original attachment"
    );
    assert!(mail.handle(data(json!({"action":"draft_attach","id":draft_id,"paths":[source,dir.path().join("missing")]}))).is_err());
    assert_eq!(
        mail.archive()?
            .draft(&draft_id)?
            .context("missing saved draft")?
            .attachments
            .len(),
        1
    );
    assert_eq!(
        mail.draft
            .as_ref()
            .context("missing draft")?
            .attachments
            .len(),
        1
    );
    mail.handle(data(
        json!({"action":"draft_attach","id":draft_id,"cancelled":true}),
    ))?;
    mail.handle(data(json!({"action":"compose"})))?;
    assert!(
        mail.handle(data(
            json!({"action":"draft_attach","id":draft_id,"paths":[source]})
        ))
        .is_err()
    );
    assert!(
        mail.handle(data(
            json!({"action":"draft_detach","id":draft_id,"part":attached.id})
        ))
        .is_err()
    );
    std::fs::remove_file(&source)?;
    mail.handle(data(json!({"action":"draft_open","id":draft_id})))?;
    assert_eq!(
        mail.draft
            .as_ref()
            .context("missing reopened draft")?
            .attachments
            .len(),
        1
    );
    mail.handle(data(
        json!({"action":"draft_detach","id":draft_id,"part":attached.id}),
    ))?;
    assert!(
        mail.archive()?
            .draft(&draft_id)?
            .context("missing saved draft")?
            .attachments
            .is_empty()
    );
    Ok(())
}

#[test]
fn checked_messages_move_atomically_and_role_overrides_drive_archive_action() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    let mut archive = Archive::open(dir.path())?;
    moonmail_store::seed_demo(&mut archive, &FileBlobs::new(dir.path()))?;
    let inbox = archive.role_mailbox("you@example.com", MailboxRole::Inbox)?;
    let archive_folder = archive.role_mailbox("you@example.com", MailboxRole::Archive)?;
    let custom = archive.mailbox("you@example.com", "Filed manually")?;
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    mail.handle(data(json!({"action":"folder","id":inbox})))?;
    let ids: Vec<_> = mail.page.rows.iter().take(2).map(|row| row.id).collect();
    for id in &ids {
        mail.handle(data(json!({"action":"toggle_selection","id":id})))?;
    }
    assert_eq!(mail.snapshot()?["checked_count"], 2);
    mail.handle(data(
        json!({"action":"folder_role","id":custom,"role":"archive"}),
    ))?;
    mail.handle(data(json!({"action":"archive_messages"})))?;
    assert_eq!(mail.snapshot()?["checked_count"], 0);
    let moved = mail
        .archive()?
        .page(
            &MailQuery {
                mailbox: Some(custom),
                ..Default::default()
            },
            10,
        )?
        .rows;
    assert_eq!(moved.len(), 2);
    assert!(moved.iter().all(|row| ids.contains(&row.id)));
    assert!(mail.page.rows.iter().all(|row| !ids.contains(&row.id)));
    assert_eq!(
        mail.archive()?
            .role_mailbox("you@example.com", MailboxRole::Archive)?,
        custom
    );
    mail.handle(data(
        json!({"action":"folder_role","id":custom,"role":"default"}),
    ))?;
    assert_eq!(
        mail.archive()?
            .role_mailbox("you@example.com", MailboxRole::Archive)?,
        archive_folder
    );
    let visible = mail.page.rows[0].id;
    mail.handle(data(json!({"action":"toggle_selection","id":visible})))?;
    mail.handle(data(json!({"action":"folder","id":custom})))?;
    assert!(
        mail.checked.is_empty(),
        "new scope must not silently retain hidden selections"
    );
    assert!(
        mail.handle(data(json!({"action":"toggle_selection","id":visible})))
            .is_err()
    );
    Ok(())
}

#[test]
fn active_search_refreshes_after_indexing_and_applies_live_flag_filters() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    let inbox = Archive::open(dir.path())?.mailbox("me@example.org", "INBOX")?;
    mail.initialize()?;
    mail.handle(data(json!({"action":"folder","id":inbox})))?;
    mail.handle(data(json!({"action":"search","value":"ccneedle"})))?;
    assert!(mail.page.rows.is_empty());
    let stored = moonmail_store::StoredMime::prepare(
        &moonmail_mime::StalwartParser::default(),
        &FileBlobs::new(dir.path()),
        b"From: Nickname <sender@example.org>\r\nTo: me@example.org\r\nCc: ccneedle@example.org\r\nSubject: Synthetic\r\n\r\nBody",
    )?;
    let id = mail.write_high("test_ingest", move |archive| {
        archive.ingest_stored_with_keywords(
            moonmail_store::IncomingMessage {
                account: "me@example.org",
                mailbox: inbox,
                origin: "synthetic",
                epoch: 1,
                uid: Some(1),
                seen: false,
                starred: false,
                received_at: 1,
                raw: stored,
            },
            &[],
        )
    })?;
    assert!(mail.index_pending()?);
    mail.refresh()?;
    assert_eq!(
        mail.page.rows[0].id, id,
        "active search includes newly indexed mail"
    );
    assert!(!mail.index_pending()?);
    mail.handle(data(json!({"action":"filter","value":"unread"})))?;
    assert_eq!(mail.page.rows.len(), 1);
    mail.write_high("test_set_flag", move |archive| {
        archive.set_flag(id, "seen", true)
    })?;
    mail.refresh()?;
    assert!(
        mail.page.rows.is_empty(),
        "flags are not frozen in the search set"
    );
    mail.handle(data(json!({"action":"filter","value":"all"})))?;
    mail.handle(data(json!({"action":"search","value":"Nickname"})))?;
    assert_eq!(mail.page.rows[0].id, id);
    mail.handle(data(json!({"action":"search","value":"missing"})))?;
    assert!(mail.page.rows.is_empty());
    mail.handle(data(json!({"action":"search","value":""})))?;
    assert_eq!(mail.page.rows[0].id, id);
    Ok(())
}

#[test]
fn reply_action_propagates_references_and_falls_back_to_in_reply_to() -> Result<()> {
    use moonmail_core::MimeParser;
    let parser = moonmail_mime::StalwartParser::default();
    for (uid, ancestry) in [
        (
            1,
            "References: <root@example.org> <ancestor@example.org>\r\nIn-Reply-To: <ancestor@example.org>\r\n",
        ),
        (2, "In-Reply-To: <root@example.org>\r\n"),
    ] {
        let dir = tempfile::tempdir()?;
        let mut mail = Mail::new(dir.path().to_owned(), true);
        let inbox = Archive::open(dir.path())?.mailbox("me@example.org", "INBOX")?;
        mail.initialize()?;
        let raw = format!(
            "From: sender@example.org\r\nTo: me@example.org\r\nCc: peer@example.org\r\nMessage-ID: <parent{uid}@example.org>\r\nSubject: Synthetic\r\n{ancestry}\r\nBody"
        );
        let stored = moonmail_store::StoredMime::prepare(
            &parser,
            &FileBlobs::new(dir.path()),
            raw.as_bytes(),
        )?;
        let origin = uid.to_string();
        let id = mail.write_high("test_ingest", move |archive| {
            archive.ingest_stored_with_keywords(
                moonmail_store::IncomingMessage {
                    account: "me@example.org",
                    mailbox: inbox,
                    origin: &origin,
                    epoch: 1,
                    uid: Some(uid),
                    seen: false,
                    starred: false,
                    received_at: 1,
                    raw: stored,
                },
                &[],
            )
        })?;
        mail.selected = Some(mail.archive()?.detail(id)?);
        mail.handle(data(
            json!({"action":if uid == 1 {"reply"} else {"reply_all"}}),
        ))?;
        let draft_id = mail.draft.as_ref().context("No reply draft")?.id.clone();
        mail.handle(data(
            json!({"action":"draft","id":draft_id,"field":"body","value":"Synthetic reply"}),
        ))?;
        let draft = mail
            .archive()?
            .latest_draft()?
            .context("missing reply draft")?;
        let expected = if uid == 1 {
            vec!["root@example.org", "ancestor@example.org"]
        } else {
            vec!["root@example.org"]
        };
        assert_eq!(draft.references, expected);
        let account = Account::fastmail("me@example.org")?;
        let (raw, recipients) = moonmail_network::prepare_message(&account, &draft)?;
        assert_eq!(
            recipients,
            if uid == 1 {
                vec!["sender@example.org"]
            } else {
                vec!["sender@example.org", "peer@example.org"]
            }
        );
        let parsed = parser.parse(&raw)?;
        let mut expected: Vec<String> = expected.into_iter().map(str::to_owned).collect();
        expected.push(format!("parent{uid}@example.org"));
        assert_eq!(parsed.references, expected);
    }
    Ok(())
}

#[test]
fn independent_drafts_reject_stale_events_and_failed_edits_preserve_saved_content() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), false);
    let archive = Archive::open(dir.path())?;
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    Account::fastmail("me@example.org")?.save(dir.path())?;
    mail.handle(data(json!({"action":"compose"})))?;
    let first = mail
        .draft
        .as_ref()
        .context("missing first draft")?
        .id
        .clone();
    mail.handle(data(
        json!({"action":"draft","id":first,"field":"body","value":"First body"}),
    ))?;
    mail.handle(data(json!({"action":"compose"})))?;
    let second = mail
        .draft
        .as_ref()
        .context("missing second draft")?
        .id
        .clone();
    assert_ne!(first, second);
    mail.handle(data(
        json!({"action":"draft","id":first,"field":"body","value":"Stale body"}),
    ))?;
    assert!(
        mail.draft
            .as_ref()
            .context("missing second")?
            .body
            .is_empty()
    );
    assert_eq!(
        mail.archive()?.draft(&first)?.context("lost first")?.body,
        "First body"
    );
    assert!(
        mail.handle(data(json!({"action":"queue","id":first})))
            .is_err()
    );
    assert!(mail.archive()?.outbox()?.is_empty());
    mail.handle(data(json!({"action":"draft_open","id":first})))?;
    // A failed disk write must not make the provider advertise unsaved content.
    Account::fastmail("other@example.org")?.save(dir.path())?;
    let connection = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    connection.execute_batch("CREATE TRIGGER reject_edit BEFORE UPDATE ON drafts BEGIN SELECT RAISE(ABORT,'synthetic write failure'); END;")?;
    assert!(
        mail.handle(data(
            json!({"action":"draft","id":first,"field":"body","value":"Unsaved edit"})
        ))
        .is_err()
    );
    assert_eq!(
        mail.draft.as_ref().context("lost active")?.body,
        "First body"
    );
    assert!(
        mail.handle(data(
            json!({"action":"draft_account","id":first,"account":"other@example.org"})
        ))
        .is_err()
    );
    assert_eq!(
        mail.draft.as_ref().context("lost active")?.account,
        "me@example.org"
    );
    assert_eq!(
        mail.archive()?
            .draft(&first)?
            .context("lost saved")?
            .account,
        "me@example.org"
    );
    connection.execute_batch("DROP TRIGGER reject_edit;")?;
    mail.handle(data(
        json!({"action":"draft","id":first,"field":"recipients","value":"peer@example.org"}),
    ))?;
    Account::remove(dir.path(), "me@example.org")?;
    assert!(
        mail.handle(data(json!({"action":"queue","id":first})))
            .is_err()
    );
    assert!(mail.archive()?.outbox()?.is_empty());
    assert!(mail.job.is_none());
    mail.handle(data(json!({"action":"draft_discard","id":first})))?;
    mail.handle(data(
        json!({"action":"draft","id":first,"field":"body","value":"Resurrected"}),
    ))?;
    assert!(mail.draft.is_none());
    assert!(mail.archive()?.draft(&first)?.is_none());
    assert!(
        mail.handle(data(json!({"action":"draft_open","id":first})))
            .is_err()
    );
    assert!(mail.archive()?.draft(&second)?.is_some());
    for _ in 0..51 {
        mail.handle(data(json!({"action":"compose"})))?;
    }
    let snapshot = mail.snapshot()?;
    assert_eq!(snapshot["draft_count"], 52);
    assert_eq!(
        snapshot["drafts"]["rows"]
            .as_array()
            .context("missing rows")?
            .len(),
        50
    );
    mail.handle(data(json!({"action":"drafts_next"})))?;
    assert_eq!(
        mail.snapshot()?["drafts"]["rows"]
            .as_array()
            .context("missing next page")?
            .len(),
        2
    );
    mail.handle(data(json!({"action":"drafts_first"})))?;
    assert!(mail.draft_before.is_none());
    Ok(())
}

#[test]
fn queue_only_restoration_and_cancellation_preserve_other_drafts_without_network() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    let archive = Archive::open(dir.path())?;
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    mail.handle(data(json!({"action":"compose"})))?;
    let draft_id = mail.draft.as_ref().context("missing draft")?.id.clone();
    for (field, value) in [
        ("recipients", "Peer <peer@example.org>"),
        ("bcc", "hidden@example.org"),
        ("body", "Saved body"),
    ] {
        mail.handle(data(
            json!({"action":"draft","id":draft_id,"field":field,"value":value}),
        ))?;
    }
    let path = dir.path().join("file.txt");
    std::fs::write(&path, b"Saved attachment")?;
    mail.handle(data(
        json!({"action":"draft_attach","id":draft_id,"paths":[path]}),
    ))?;
    let expected = mail.draft.clone().context("missing draft")?;
    mail.handle(data(json!({"action":"queue_only","id":draft_id})))?;
    assert!(mail.draft.is_none() && mail.job.is_none());
    let item = mail.archive()?.outbox()?.remove(0);
    assert_eq!(item.state, "queued");
    assert_eq!(item.recipients, ["peer@example.org", "hidden@example.org"]);
    mail.handle(data(json!({"action":"compose"})))?;
    let other = mail
        .draft
        .as_ref()
        .context("missing other draft")?
        .id
        .clone();
    mail.handle(data(json!({"action":"outbox_edit","id":item.id})))?;
    let restored = mail.draft.as_ref().context("missing restored draft")?;
    assert_ne!(restored.id, expected.id);
    assert_eq!(restored.body, expected.body);
    assert_eq!(restored.bcc, expected.bcc);
    assert_eq!(restored.attachments[0].blob, expected.attachments[0].blob);
    let restored_id = restored.id.clone();
    assert!(mail.archive()?.draft(&other)?.is_some());
    assert!(
        mail.handle(data(json!({"action":"outbox_edit","id":item.id})))
            .is_err()
    );
    mail.handle(data(json!({"action":"queue_only","id":restored_id})))?;
    let second = mail.archive()?.outbox()?.remove(0);
    mail.handle(data(json!({"action":"outbox_cancel","id":second.id})))?;
    assert_eq!(mail.archive()?.outbox_item(second.id)?.state, "cancelled");
    assert!(
        mail.handle(data(json!({"action":"outbox_retry","id":second.id})))
            .is_err()
    );
    assert!(mail.job.is_none());
    Ok(())
}

pub(super) fn bundled_workspace() -> Result<Workspace> {
    let metadata = std::process::Command::new("cargo")
        .args(["metadata", "--locked", "--format-version=1"])
        .output()?;
    assert!(metadata.status.success());
    let metadata: Value = serde_json::from_slice(&metadata.stdout)?;
    let manifest = metadata["packages"]
        .as_array()
        .context("No packages")?
        .iter()
        .find(|p| p["name"] == "moonframe")
        .and_then(|p| p["manifest_path"].as_str())
        .context("No Moonframe package")?;
    let toolbox = PathBuf::from(manifest)
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .context("No toolbox root")?
        .join("app");
    Ok(Workspace::open(
        Roots::bundled(
            toolbox,
            Vec::new(),
            AppLayer {
                path: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/app")),
                keep: vec!["feedback".into()],
            },
        ),
        false,
    ))
}

#[test]
fn folder_spacing_updates_live_and_survives_other_settings_saves() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("preferences.json"), r#"{"font_size":13}"#)?;
    let mut mail =
        Mail::new(dir.path().into(), true).with_font_config(dir.path().join("ui/style.luau"));
    mail.initialize()?;
    assert_eq!(mail.preferences.folder_row_height, 20);

    let mut workspace = bundled_workspace()?;
    for (step, expected) in [(-2, 20), (2, 22), (2, 24), (-2, 22)] {
        mail.handle(data(json!({"action":"folder_spacing","step":step})))?;
        let snapshot = mail.snapshot()?;
        assert_eq!(snapshot["preferences"]["folder_row_height"], expected);
        workspace.set_host("mail", data(snapshot));
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        let settings = workspace.slot("settings").context("No settings")?;
        assert!(format!("{:?}", settings.view()).contains(&format!("{expected} pt")));
    }
    mail.handle(data(json!({"action":"settings_save","interface_family":"Helvetica","list_family":"Menlo","font_size":"13","reader_family":"Helvetica","reader_size":"12"})))?;
    assert_eq!(
        crate::fonts::Preferences::load(dir.path())?.folder_row_height,
        22
    );
    Ok(())
}

#[test]
fn layout_switching_persists_validates_and_renders_all_three_modes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    moonmail_store::seed_demo(&mut Archive::open(dir.path())?, &FileBlobs::new(dir.path()))?;
    let mut mail =
        Mail::new(dir.path().to_owned(), true).with_font_config(dir.path().join("ui/style.luau"));
    mail.initialize()?;
    assert_eq!(mail.preferences.layout, crate::layout::Layout::Mail);
    assert!(
        mail.handle(data(json!({"action":"layout","value":"unknown"})))
            .is_err()
    );
    assert_eq!(mail.preferences.layout, crate::layout::Layout::Mail);

    let mut workspace = bundled_workspace()?;
    for (name, expected) in [
        ("mailmate", crate::layout::Layout::MailMate),
        ("mail", crate::layout::Layout::Mail),
        ("moonmail", crate::layout::Layout::Moonmail),
    ] {
        mail.handle(data(json!({"action":"layout","value":name})))?;
        assert_eq!(mail.preferences.layout, expected);
        assert_eq!(
            crate::fonts::Preferences::load(dir.path())?.layout,
            expected
        );
        workspace.set_host("mail", data(mail.snapshot()?));
        assert!(
            workspace.problems().is_empty(),
            "layout {name} problems: {:?}",
            workspace.problems()
        );
        // Mail and Calendar share each layout's navigation, including live badges.
        let markers = [
            "activity-bar-item",
            "activity-bar-count",
            "rail-btn",
            "sidebar-footer",
        ];
        let navigation = |workspace: &Workspace| -> Result<_> {
            let shell = workspace.shell();
            let tree = format!(
                "{:?}",
                shell.view().context("Missing shell")?.snapshot().tree
            );
            Ok(markers.map(|class| tree.matches(class).count()))
        };
        let mail_navigation = navigation(&workspace)?;
        assert!(mail_navigation.iter().any(|n| *n > 0));
        workspace.send("shell", "shell", "calendars".into());
        assert_eq!(
            navigation(&workspace)?,
            mail_navigation,
            "{name} calendar navigation"
        );
        workspace.send("shell", "shell", "mail".into());
    }
    mail.handle(data(json!({"action":"settings_save","interface_family":".AppleSystemUIFont","list_family":"Menlo","font_size":"12","reader_family":"Helvetica","reader_size":"12"})))?;
    assert_eq!(
        mail.preferences.layout,
        crate::layout::Layout::Moonmail,
        "other settings preserve chosen layout"
    );
    for (name, position, marker) in [
        (
            "top",
            crate::layout::ListPosition::Top,
            "mail-table-heading",
        ),
        (
            "left",
            crate::layout::ListPosition::Left,
            "mail-list-header",
        ),
    ] {
        mail.handle(data(json!({"action":"list_position","value":name})))?;
        let saved = crate::fonts::Preferences::load(dir.path())?;
        assert_eq!(saved.list_position, position);
        assert_eq!(saved.layout, crate::layout::Layout::Moonmail);
        workspace.set_host("mail", data(mail.snapshot()?));
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
        let shell_tree = format!(
            "{:?}",
            workspace
                .shell()
                .view()
                .context("Missing shell")?
                .snapshot()
                .tree
        );
        assert!(
            shell_tree.contains("mail-layout-switch-moonmail"),
            "toolbar layout switcher missing in {name} mode"
        );
        assert!(
            shell_tree.contains(marker),
            "expected {marker} in {name} mode"
        );
    }
    assert!(
        mail.handle(data(json!({"action":"list_position","value":"bottom"})))
            .is_err()
    );
    assert_eq!(
        mail.preferences.list_position,
        crate::layout::ListPosition::Left
    );
    mail.handle(data(json!({"action":"list_position","value":"toggle"})))?;
    assert_eq!(
        mail.preferences.list_position,
        crate::layout::ListPosition::Top
    );
    assert_eq!(mail.status, "Message list on top");
    mail.handle(data(json!({"action":"list_position","value":"toggle"})))?;
    assert_eq!(
        mail.preferences.list_position,
        crate::layout::ListPosition::Left
    );
    assert_eq!(mail.status, "Message list on left");
    mail.handle(data(json!({"action":"settings_save","interface_family":".AppleSystemUIFont","list_family":"Menlo","font_size":"12","reader_family":"Helvetica","reader_size":"12","layout":"mailmate"})))?;
    assert_eq!(
        mail.preferences.list_position,
        crate::layout::ListPosition::Left
    );
    assert_eq!(mail.preferences.layout, crate::layout::Layout::MailMate);
    // Restore Defaults resets list_position when passed explicitly.
    mail.handle(data(json!({"action":"settings_save","interface_family":".AppleSystemUIFont","list_family":"Menlo","font_size":"12","reader_family":"Helvetica","reader_size":"12","layout":"mail","list_position":"automatic"})))?;
    assert_eq!(
        mail.preferences.list_position,
        crate::layout::ListPosition::Automatic
    );
    assert_eq!(
        crate::fonts::Preferences::load(dir.path())?.list_position,
        crate::layout::ListPosition::Automatic
    );
    // Verify the Settings mod renders the visual list layout chooser cleanly.
    workspace.set_host("mail", data(mail.snapshot()?));
    let settings_tree = format!(
        "{:?}",
        workspace
            .slot("settings")
            .context("Missing settings slot")?
            .view()
            .context("Missing settings view")?
            .snapshot()
            .tree
    );
    assert!(
        settings_tree.contains("mm-layout-choice"),
        "Settings Appearance should render visual layout chooser"
    );
    assert!(
        workspace.problems().is_empty(),
        "settings problems: {:?}",
        workspace.problems()
    );
    Ok(())
}

#[test]
fn connect_live_maildir_from_picker_and_resume_on_launch() -> Result<()> {
    let store = tempfile::tempdir()?;
    let tree = tempfile::tempdir()?;
    for name in ["cur", "new", "tmp"] {
        std::fs::create_dir(tree.path().join(name))?;
    }
    std::fs::write(
        tree.path().join("new/synthetic"),
        b"Subject: Shared mailbox\r\n\r\nSynthetic message",
    )?;
    let mut mail = Mail::new(store.path().into(), false);
    mail.initialize()?;
    mail.handle(data(
        json!({"action":"maildir_attach","paths":[tree.path()]}),
    ))?;
    let timeout = std::time::Duration::from_secs(20);
    match mail
        .job
        .take()
        .context("attach job")?
        .recv_timeout(timeout)?
    {
        Event::Done(Ok(())) => {},
        _ => bail!("Maildir attachment failed"),
    }
    drop(mail);
    let mut mail = Mail::new(store.path().into(), false);
    mail.initialize()?;
    let wait = |mail: &Mail| -> Result<()> {
        mail.maildir
            .as_ref()
            .context("Maildir worker")?
            .events
            .recv_timeout(timeout)?
            .map_err(anyhow::Error::msg)
    };
    wait(&mail)?;
    mail.refresh()?;
    let id = mail.page.rows.first().context("live row")?.id;
    mail.handle(data(json!({"action":"select","id":id})))?;
    mail.handle(data(json!({"action":"star"})))?;
    wait(&mail)?;
    assert!(tree.path().join("cur/synthetic:2,FS").exists());
    assert!(mail.archive()?.detail(id)?.summary.starred);
    Ok(())
}

#[test]
fn unified_inbox_switches_between_accounts_and_files_each_messages_inbox_occurrence() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    let blobs = FileBlobs::new(dir.path());
    let personal = archive.mailbox("personal@example.test", "inBox")?;
    let work = archive.mailbox("work@example.test", "Incoming")?;
    archive.mailbox_server_role(work, Some(MailboxRole::Inbox))?;
    let filed = archive.mailbox("work@example.test", "Archive")?;
    archive.set_mailbox_role(filed, Some(MailboxRole::Archive))?;
    let project = archive.mailbox("work@example.test", "Project")?;
    let mut ids = Vec::new();
    for (account, mailbox, subject) in [
        ("personal@example.test", personal, "Weekend"),
        ("work@example.test", work, "Review"),
        ("work@example.test", filed, "Old review"),
    ] {
        let raw = format!("From: a@example.test\r\nSubject: {subject}\r\n\r\nbody");
        ids.push(archive.ingest(
            &moonmail_mime::StalwartParser::default(),
            &blobs,
            moonmail_store::IncomingMessage {
                account,
                mailbox,
                origin: subject,
                epoch: 0,
                uid: None,
                seen: false,
                starred: false,
                received_at: 0,
                raw: raw.as_bytes(),
            },
        )?);
    }
    archive.queue_copies(
        &ids[1..2],
        Some(work),
        moonmail_store::MoveTarget::Folder(project),
    )?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    mail.handle(data(json!({"action":"inbox"})))?;
    let snapshot = mail.snapshot()?;
    assert_eq!(snapshot["unified_inbox"], true);
    assert_eq!(snapshot["inbox_unread"], 2);
    let merged: HashSet<_> = mail.page.rows.iter().map(|row| row.id).collect();
    assert_eq!(merged, ids[..2].iter().copied().collect());

    // The label is independently actionable even when the branch is expanded.
    let mut workspace = ui_workspace()?;
    workspace.set_host("mail", data(snapshot));
    workspace.send(
        "shell",
        "shell",
        data(json!({"folder_toggle":"role:INBOX"})),
    );
    assert!(
        workspace
            .take_outbox()
            .iter()
            .all(|(target, _, _)| target != "mail")
    );
    workspace.send("shell", "shell", data(json!({"action":"inbox"})));
    assert!(
        workspace
            .take_outbox()
            .iter()
            .any(|(target, _, msg)| target == "mail"
                && msg.get("action").and_then(Data::as_str) == Some("inbox"))
    );

    mail.handle(data(json!({"action":"folder","id":personal})))?;
    assert!(!mail.query.unified_inbox);
    assert_eq!(mail.page.rows.len(), 1);
    assert_eq!(mail.page.rows[0].id, ids[0]);
    mail.handle(data(json!({"action":"inbox"})))?;
    mail.checked.insert(ids[1]);
    mail.handle(data(json!({"action":"archive_messages"})))?;
    assert_eq!(mail.page.rows.len(), 1);
    assert_eq!(mail.page.rows[0].id, ids[0]);
    assert_eq!(mail.archive()?.unified_inbox_unread()?, 1);
    mail.handle(data(json!({"action":"folder","id":project})))?;
    assert_eq!(mail.page.rows[0].id, ids[1]);
    mail.handle(data(json!({"action":"folder","id":0})))?;
    assert!(!mail.query.unified_inbox);
    assert_eq!(mail.page.rows.len(), 3);
    Ok(())
}

#[test]
fn an_account_root_shows_only_that_accounts_mail() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    let mut archive = Archive::open(dir.path())?;
    let blobs = FileBlobs::new(dir.path());
    moonmail_store::seed_demo(&mut archive, &blobs)?;
    let raw = b"From: a@example.test\r\nSubject: Mirrored only\r\n\r\nbody";
    for account in ["msgvault you@example.com", "you@example.com"] {
        let mailbox = archive.mailbox(account, "INBOX")?;
        archive.ingest(
            &moonmail_mime::StalwartParser::default(),
            &blobs,
            moonmail_store::IncomingMessage {
                account,
                mailbox,
                origin: "duplicate",
                epoch: 0,
                uid: None,
                seen: false,
                starred: false,
                received_at: 0,
                raw,
            },
        )?;
    }
    mail.index = Some(crate::local::open_index(dir.path(), &archive)?);
    mail.attach_test_archive(archive)?;
    mail.handle(data(
        json!({"action":"account","account":"msgvault you@example.com"}),
    ))?;
    assert_eq!(mail.snapshot()?["account"], "msgvault you@example.com");
    assert_eq!(mail.page.rows.len(), 1);
    assert_eq!(mail.page.rows[0].subject, "Mirrored only");
    mail.handle(data(json!({"action":"folder","id":0})))?;
    assert!(mail.snapshot()?["account"].is_null());
    assert!(mail.page.rows.len() > 1);
    assert!(
        mail.handle(data(
            json!({"action":"account","account":"gone@example.test"})
        ))
        .is_err()
    );
    Ok(())
}

#[test]
fn scramble_masks_rendered_mail_and_restores_the_original_view() -> Result<()> {
    let dir = tempfile::tempdir()?;
    moonmail_store::seed_demo(&mut Archive::open(dir.path())?, &FileBlobs::new(dir.path()))?;
    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    let mut workspace = ui_workspace()?;
    let toggle = || data(json!({"action":"toggle_scramble"}));
    for layout in ["mail", "mailmate", "moonmail"] {
        mail.handle(data(json!({"action":"layout","value":layout})))?;
        for enabled in [false, true, false] {
            if mail.scrambled != enabled {
                mail.handle(toggle())?;
            }
            let mut snapshot = mail.snapshot()?;
            snapshot["preferences"]["reader_renderer"] = json!(if layout == "mailmate" {
                "native"
            } else {
                "webkit"
            });
            snapshot["selected"]["summary"]["address"] = json!("private@hidden.test");
            snapshot["selected"]["summary"]["subject"] = json!("Private selected subject");
            snapshot["reader_selected"]["summary"]["address"] = json!("private@hidden.test");
            snapshot["reader_selected"]["summary"]["subject"] = json!("Private selected subject");
            snapshot["rows"][0]["subject"] = json!("Private list subject");
            snapshot["status"] = json!("Private sync status");
            snapshot["draft"] = json!({"id":"demo","recipients":"Private recipient","subject":"Private draft","body":"Private body","account":"private@example.test","cc":"","bcc":"","reply_id":""});
            workspace.set_host("mail", data(snapshot));
            assert!(
                workspace.problems().is_empty(),
                "{:?}",
                workspace.problems()
            );
            let shell = format!("{:?}", workspace.shell().view().context("missing shell")?);
            assert_eq!(shell.contains("Nela soren,"), enabled);
            assert_eq!(shell.contains("@example.invalid"), enabled);
            assert_eq!(shell.contains("private@hidden.test"), !enabled);
            assert!(!shell.contains("•••"));
            for (slot, secret) in [
                (workspace.shell(), "Private selected subject"),
                (
                    workspace.slot("mail-composer").context("composer")?,
                    "Private body",
                ),
                (workspace.slot("settings").context("settings")?, ""),
            ] {
                let tree = format!("{:?}", slot.view().context("missing view")?);
                assert_eq!(tree.contains("Scramble Mode"), enabled);
                if !secret.is_empty() {
                    assert_eq!(tree.contains(secret), !enabled);
                }
                if enabled {
                    assert!(!tree.contains("Private"));
                    assert!(!tree.contains("message-reader"));
                    assert!(!tree.contains("private@example.test"));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn outbox_browses_frozen_messages_without_touching_the_inbox_selection() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let blobs = FileBlobs::new(dir.path());
    moonmail_store::seed_demo(&mut Archive::open(dir.path())?, &blobs)?;
    let mut mail = Mail::new(dir.path().into(), true);
    mail.initialize()?;
    let inbox_anchor = mail.anchor;
    mail.handle(data(json!({"action":"outbox_open"})))?;
    assert!(mail.outbox_reader.id.is_none());

    let frozen = blobs.put(b"From: you@example.com\r\nTo: peer@example.org\r\nSubject: Review\r\n\r\nFrozen review body")?;
    let mut ids = Vec::new();
    for number in 0..51 {
        let blob = if number == 1 {
            "missing".to_owned()
        } else {
            frozen.clone()
        };
        ids.push(mail.write_high("test_queue", move |archive| {
            archive.queue(
                &Draft {
                    id: format!("outbox-{number}"),
                    subject: format!("Review {number}"),
                    ..Default::default()
                },
                "you@example.com",
                &blob,
                &["peer@example.org".into()],
            )
        })?);
    }
    mail.handle(data(json!({"action":"outbox_open"})))?;
    let snapshot = mail.snapshot()?;
    let preview = &snapshot["outbox_reader"];
    assert_eq!(preview["id"], ids[50]);
    let url = url::Url::parse(preview["url"].as_str().context("Missing Outbox URL")?)?;
    let path = url
        .to_file_path()
        .map_err(|_| anyhow::anyhow!("Invalid URL"))?;
    assert!(std::fs::read_to_string(path)?.contains("Frozen review body"));
    assert!(!snapshot.to_string().contains("Frozen review body"));
    mail.handle(data(json!({"action":"outbox_select","id":ids[1]})))?;
    let stale = mail.snapshot()?;
    assert_eq!(stale["outbox_reader"]["id"], ids[1]);
    assert_eq!(stale["outbox_reader"]["unavailable"], true);
    assert_eq!(stale["outbox_reader"]["url"], "");

    mail.handle(data(json!({"action":"outbox_move","value":"down"})))?;
    assert_eq!(mail.outbox_reader.id, Some(ids[0]));
    assert_eq!(mail.snapshot()?["outbox_previous"], true);
    mail.handle(data(json!({"action":"outbox_move","value":"up"})))?;
    assert_eq!(mail.outbox_reader.id, Some(ids[1]));
    assert_eq!(mail.snapshot()?["outbox_previous"], false);
    assert_eq!(mail.anchor, inbox_anchor);
    assert!(
        mail.archive()?
            .outbox()?
            .iter()
            .all(|row| row.state == "queued")
    );

    let mut workspace = bundled_workspace()?;
    workspace.set_host("mail", data(mail.snapshot()?));
    workspace.send("shell", "shell", "outbox".into());
    workspace.take_outbox();
    workspace.send("shell", "shell", data(json!({"action":"archive_messages"})));
    assert!(workspace.take_outbox().is_empty());
    workspace.send(
        "shell",
        "shell",
        data(json!({"action":"move","value":"down"})),
    );
    assert!(
        workspace
            .take_outbox()
            .iter()
            .any(|(_, _, msg)| msg.get("action").and_then(Data::as_str) == Some("outbox_move"))
    );
    workspace.send("shell", "shell", "mail".into());
    workspace.take_outbox();
    workspace.send("shell", "shell", data(json!({"action":"archive_messages"})));
    assert!(workspace.take_outbox().iter().any(|(_,_,msg)| msg.get("action").and_then(Data::as_str)==Some("archive_messages")));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    Ok(())
}

#[test]
fn activity_bar_and_operations_table_shell_behavior() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut archive = Archive::open(dir.path())?;
    moonmail_store::seed_demo(&mut archive, &FileBlobs::new(dir.path()))?;
    let inbox = archive
        .mailboxes()?
        .into_iter()
        .find(|m| m.name == "INBOX")
        .context("demo INBOX")?
        .id;
    let trash = archive
        .mailboxes()?
        .into_iter()
        .find(|m| m.name == "Trash")
        .context("demo Trash")?
        .id;
    let messages = archive.page(
        &MailQuery {
            mailbox: Some(inbox),
            ..Default::default()
        },
        10,
    )?;
    let first = messages.rows[0].id;
    let second = messages.rows[1].id;
    drop(archive);

    let db = rusqlite::Connection::open(dir.path().join("archive.sqlite3"))?;
    db.execute(
        "INSERT INTO move_operations(message_id,source_id,destination_id,epoch,uid,state,detail) VALUES (?1,?2,?3,7,11,'failed','Destination folder disappeared')",
        rusqlite::params![first.0 as i64, inbox, trash],
    )?;
    db.execute(
        "INSERT INTO move_operations(message_id,source_id,destination_id,epoch,uid,state,detail) VALUES (?1,?2,?3,7,12,'queued','')",
        rusqlite::params![second.0 as i64, inbox, trash],
    )?;
    db.execute(
        "INSERT INTO keyword_operations(mailbox_id,epoch,uid,keyword,value,state,detail) VALUES (?1,7,11,'$label1',1,'blocked','Server rejected keyword')",
        [inbox],
    )?;
    drop(db);

    let mut mail = Mail::new(dir.path().to_owned(), true);
    mail.initialize()?;
    let snapshot = mail.snapshot()?;
    assert_eq!(snapshot["unresolved_operations"], 3);
    assert_eq!(
        snapshot["all_keyword_operations"].as_array().map(Vec::len),
        Some(1)
    );
    assert_eq!(
        snapshot["all_keyword_operations"][0]["account"],
        "you@example.com"
    );

    let mut workspace = bundled_workspace()?;
    workspace.set_host("mail", data(snapshot));

    // Saved searches screen is removed; "searches" does not change pane.
    workspace.send("shell", "shell", "searches".into());
    let mail_tree = format!("{:?}", workspace.slot("shell").context("No shell")?.view());
    assert!(!mail_tree.contains("Saved Searches"));
    assert!(mail_tree.contains("Contacts"));
    assert!(mail_tree.contains("Drafts"));
    assert!(mail_tree.contains("Outbox"));

    // Operations screen renders unified table + right inspector.
    workspace.send("shell", "shell", "operations".into());
    let ops_tree = format!("{:?}", workspace.slot("shell").context("No shell")?.view());
    assert!(ops_tree.contains("Mail Operations"));
    assert!(ops_tree.contains("3 operations shown"));
    assert!(ops_tree.contains("Destination folder disappeared"));
    assert!(ops_tree.contains("Cancel failed operation"));
    assert!(ops_tree.contains("Server ID"));
    assert!(ops_tree.contains("Folder / Route"));
    assert!(ops_tree.contains("Account"));

    // Narrow table widths progressively hide secondary columns so Subject never collapses.
    workspace.send(
        "shell",
        "shell",
        data(json!({"ops_measure":true,"width":480,"height":600})),
    );
    let narrow_tree = format!("{:?}", workspace.slot("shell").context("No shell")?.view());
    assert!(narrow_tree.contains("Subject / Item"));
    assert!(!narrow_tree.contains("Folder / Route"));
    workspace.send(
        "shell",
        "shell",
        data(json!({"ops_measure":true,"width":640,"height":600})),
    );
    let medium_tree = format!("{:?}", workspace.slot("shell").context("No shell")?.view());
    assert!(medium_tree.contains("Folder / Route"));
    workspace.send(
        "shell",
        "shell",
        data(json!({"ops_measure":true,"width":900,"height":600})),
    );

    // Filtering, sorting, selection, and bulk cancel work cleanly.
    workspace.send("shell", "shell", data(json!({"ops_filter":"queued"})));
    let queued_tree = format!("{:?}", workspace.slot("shell").context("No shell")?.view());
    assert!(queued_tree.contains("1 operation shown"));

    workspace.send("shell", "shell", data(json!({"ops_filter":"all"})));
    workspace.send("shell", "shell", data(json!({"ops_sort":"subject"})));
    workspace.send("shell", "shell", data(json!({"ops_select":"keyword:1"})));
    let kw_tree = format!("{:?}", workspace.slot("shell").context("No shell")?.view());
    assert!(kw_tree.contains("Retry keyword edit"));
    assert!(kw_tree.contains("Discard local intent"));

    workspace.take_outbox();
    workspace.send(
        "shell",
        "shell",
        data(json!({"ops_bulk_cancel":[{"action":"cancel_move","id":1},{"action":"cancel_move","id":2}]})),
    );
    let cancels: Vec<_> = workspace
        .take_outbox()
        .into_iter()
        .filter(|(_, _, msg)| msg.get("action").and_then(Data::as_str) == Some("cancel_move"))
        .collect();
    assert_eq!(cancels.len(), 2);

    // A queued move offers Undo, alone or checked with others.
    workspace.send("shell", "shell", data(json!({"ops_select":"move:2"})));
    workspace.send("shell", "shell", data(json!({"ops_toggle":"move:2"})));
    let undo_tree = format!("{:?}", workspace.slot("shell").context("No shell")?.view());
    assert!(undo_tree.contains("Undo cancels it before anything reaches the server"));
    assert!(undo_tree.contains("Undo selected (1)"));
    mail.handle(data(json!({"action":"undo_move","id":2})))?;
    assert!(mail.status.contains("INBOX"), "{}", mail.status);
    let undone = mail.snapshot()?;
    assert_eq!(undone["unresolved_operations"], 2);

    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    Ok(())
}
