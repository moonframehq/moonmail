//! What a build without the App Store's gated capabilities offers: its
//! embedded app folder, menus, toolbar, composer and actions. Each test checks
//! the current build, so `cargo test --features mas --no-default-features`
//! proves the gated parts are gone and the default build that they remain.
use {
    super::{
        tests::{data, toolbox},
        *,
    },
    moonframe::{
        moonframe_core::{AppLayer, MenuEntry, Roots, Workspace},
        rust_embed::RustEmbed,
    },
};

/// The app folder this binary embeds, written out, as a bundle ships it.
fn embedded_workspace() -> Result<(tempfile::TempDir, Workspace)> {
    let dir = tempfile::tempdir()?;
    for name in crate::app_files::AppFiles::iter() {
        let file = crate::app_files::AppFiles::get(&name).context("Embedded file vanished")?;
        let path = dir.path().join(name.as_ref());
        std::fs::create_dir_all(path.parent().context("No parent")?)?;
        std::fs::write(path, &file.data)?;
    }
    let keep = if cfg!(feature = "customize") {
        vec!["feedback".into()]
    } else {
        Vec::new()
    };
    let workspace = Workspace::open(
        Roots::bundled(
            toolbox()?,
            Vec::new(),
            AppLayer {
                path: dir.path().to_owned(),
                keep,
            },
        ),
        false,
    );
    Ok((dir, workspace))
}

fn labels(workspace: &Workspace) -> Vec<String> {
    workspace
        .menus()
        .iter()
        .flat_map(|menu| &menu.items)
        .filter_map(|entry| match entry {
            MenuEntry::Item(item) => Some(item.label.clone()),
            MenuEntry::Separator => None,
        })
        .collect()
}

fn shell_tree(workspace: &Workspace) -> Result<String> {
    let shell = workspace.shell();
    let diagnostics = shell.view_diagnostics("shell");
    anyhow::ensure!(diagnostics.is_empty(), "{diagnostics:?}");
    Ok(format!(
        "{:?}",
        shell.view().context("No shell view")?.snapshot().tree
    ))
}

/// A demo archive with mail, so the window draws its toolbar.
fn demo_mail() -> Result<(tempfile::TempDir, Mail)> {
    let root = tempfile::tempdir()?;
    moonmail_store::seed_demo(
        &mut Archive::open(root.path())?,
        &FileBlobs::new(root.path()),
    )?;
    let mut mail = Mail::new(root.path().into(), true);
    mail.initialize()?;
    Ok((root, mail))
}

#[test]
fn menus_and_toolbar_offer_only_what_this_build_has() -> Result<()> {
    let (_root, mail) = demo_mail()?;
    let snapshot = mail.snapshot()?;
    assert_eq!(snapshot["features"], json!(crate::features::BUILD));
    let (_dir, mut workspace) = embedded_workspace()?;
    workspace.set_host("mail", data(snapshot));
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let labels = labels(&workspace);
    let has = |label: &str| labels.iter().any(|item| item == label);
    assert!(has("New Message") && has("Import Mail Folder…"));
    assert_eq!(has("Toggle Assistant"), cfg!(feature = "assistant"));
    assert_eq!(has("Connect Live Maildir…"), cfg!(feature = "live-maildir"));
    let tree = shell_tree(&workspace)?;
    let mounts = |tree: &str, name: &str| {
        tree.contains(&format!(
            "\"kind\": String(\"mount\"), \"name\": String(\"{name}\")"
        ))
    };
    assert!(
        tree.contains("Saved Searches"),
        "the mailbox window is drawn"
    );
    // The toolbar's Assistant button, and Make it yours' sparkle.
    assert_eq!(
        tree.contains("\"icon\": String(\"bot\")"),
        cfg!(feature = "assistant")
    );
    assert_eq!(mounts(&tree, "feedback"), cfg!(feature = "customize"));
    // ⌘J and the menu's message do nothing where the assistant is left out.
    workspace.send("shell", "shell", "toggle-agent".into());
    let tree = shell_tree(&workspace)?;
    assert_eq!(mounts(&tree, "mail-agent"), cfg!(feature = "assistant"));
    Ok(())
}

#[test]
fn the_composer_offers_openpgp_only_with_gpg() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut mail = Mail::new(root.path().into(), true);
    mail.initialize()?;
    mail.handle(data(json!({"action":"compose"})))?;
    let id = mail.draft.as_ref().context("No draft")?.id.clone();
    let choose = |mail: &mut Mail, value: &str| {
        mail.handle(data(json!({
            "action": "draft_protection", "id": id, "field": "protocol", "value": value
        })))
    };
    choose(&mut mail, "smime")?;
    assert_eq!(
        choose(&mut mail, "openpgp").is_ok(),
        cfg!(feature = "openpgp")
    );
    // The composer's protocol button cycles only through what exists.
    let (_dir, mut workspace) = embedded_workspace()?;
    let mut snapshot = mail.snapshot()?;
    snapshot["draft_protection"] = json!({ "protocol": "smime" });
    workspace.set_host("mail", data(snapshot.clone()));
    workspace.send(
        "provider:mail",
        "mail-composer",
        data(json!({ "bound_draft": snapshot["draft"], "window_name": "mail-composer", "can_send": true })),
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let tree = format!(
        "{:?}",
        workspace
            .slot("mail-composer")
            .context("No composer")?
            .view()
    );
    let next = if cfg!(feature = "openpgp") {
        "Switch to OpenPGP"
    } else {
        "Switch to No security"
    };
    assert!(tree.contains(next), "{next}");
    Ok(())
}

#[test]
fn gated_actions_do_nothing_in_a_build_without_them() -> Result<()> {
    // Not a demo: it refuses every background job.
    let root = tempfile::tempdir()?;
    let mut mail = Mail::new(root.path().into(), false);
    mail.initialize()?;
    let folder = tempfile::tempdir()?;
    for (action, built) in [
        (
            json!({"action":"maildir_attach","paths":[folder.path()]}),
            cfg!(feature = "live-maildir"),
        ),
        (
            json!({"action":"msgvault_restore"}),
            cfg!(feature = "msgvault"),
        ),
    ] {
        let _ = mail.handle(data(action.clone()));
        assert_eq!(mail.job.is_some(), built, "{action}");
        mail.job = None;
    }
    // The assistant's send approval exists only with the assistant.
    let answered = mail.handle(data(json!({"action":"agent_request","id":1})));
    assert_eq!(answered.is_err(), cfg!(feature = "assistant"));
    Ok(())
}

#[test]
fn help_lists_only_the_commands_this_build_has() {
    let help = crate::cli::help_text();
    assert_eq!(help.contains("\n  agent "), cfg!(feature = "assistant"));
    assert_eq!(help.contains("\n  mcp "), cfg!(feature = "assistant"));
    assert_eq!(help.contains("\n  msgvault "), cfg!(feature = "msgvault"));
    assert!(help.contains("\n  import PATH"));
}
