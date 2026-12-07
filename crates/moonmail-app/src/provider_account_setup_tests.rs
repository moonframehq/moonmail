//! Add Account dialog behavior in the bundled Luau settings mod.
use {
    super::{
        tests::{bundled_workspace, data, ui_workspace},
        *,
    },
    moonframe::moonframe_core::Workspace,
};

fn settings_view(workspace: &Workspace) -> Result<String> {
    Ok(format!(
        "{:?}",
        workspace.slot("settings").context("No settings")?.view()
    ))
}

fn workspace_with_mail() -> Result<(tempfile::TempDir, Workspace)> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().into(), true);
    mail.initialize()?;
    let mut workspace = bundled_workspace()?;
    workspace.set_host("mail", data(mail.snapshot()?));
    Ok((dir, workspace))
}

#[test]
fn connect_an_account_opens_internet_accounts_with_add_account_started() -> Result<()> {
    let (_dir, mut workspace) = workspace_with_mail()?;
    assert!(!settings_view(&workspace)?.contains("Enter your email address"));
    workspace.send("shell", "shell", "connect-first-account".into());
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let view = settings_view(&workspace)?;
    assert!(view.contains("Internet Accounts"), "{view}");
    assert!(view.contains("Enter your email address"), "{view}");
    Ok(())
}

#[test]
fn calendar_account_setup_lives_in_internet_accounts() -> Result<()> {
    let mut workspace = ui_workspace()?;
    let account = "cal@example.test";
    workspace.set_host(
        "mail",
        data(json!({"account_details":[
            {"provider":"other","email":account,"offline":false}
        ]})),
    );
    workspace.send("shell", "settings", "open-accounts".into());
    workspace.send(
        "shell",
        "settings",
        data(json!({
            "calendar_endpoint":account, "value":"https://calendar.example.test/"
        })),
    );
    let settings = settings_view(&workspace)?;
    for label in [
        "Internet Accounts",
        "Connect Calendar…",
        "CalDAV discovery URL",
        "https://calendar.example.test/",
        "provider:calendar",
        "calendar_connect",
    ] {
        assert!(
            settings.contains(label),
            "Missing {label} in account settings"
        );
    }
    workspace.set_host(
        "calendar",
        data(json!({"catalog":{
            (account):[{"id":"work","name":"Engineering meetings"}]
        }})),
    );
    assert!(settings_view(&workspace)?.contains("Reconnect Calendar…"));

    workspace.send("shell", "shell", "calendars".into());
    let shell = workspace.shell();
    let tree = format!("{:?}", shell.view().context("Missing calendar view")?);
    assert!(tree.contains("Engineering meetings"));
    assert!(tree.contains("Account Settings…"));
    assert!(!tree.contains("CalDAV discovery URL") && !tree.contains("calendar_connect"));
    Ok(())
}

#[test]
fn other_mail_account_stays_visible_below_the_provider_list() -> Result<()> {
    let (_dir, mut workspace) = workspace_with_mail()?;
    workspace.send("shell", "settings", data(json!({"page":"account"})));
    workspace.send("shell", "settings", "add-account".into());
    workspace.send("shell", "settings", "provider-list".into());
    let view = settings_view(&workspace)?;
    assert!(view.contains("Other Mail Account"), "{view}");
    assert!(view.contains("Scroll for more providers"), "{view}");
    Ok(())
}

#[test]
fn a_typed_port_survives_a_tls_mode_change_and_defaults_follow_it() -> Result<()> {
    let (_dir, mut workspace) = workspace_with_mail()?;
    for message in [
        json!("add-account"),
        json!({"provider":"other"}),
        json!({"msg":"email","value":"alice@stal.test"}),
        json!({"account_field":"imap_host","value":"mail.stal.test"}),
        json!({"account_field":"smtp_host","value":"mail.stal.test"}),
        // SMTP: a custom port is kept when the mode changes.
        json!({"account_field":"smtp_port","value":"1465"}),
        json!({"account_tls":"smtp","value":"implicit"}),
        // IMAP: the default port follows the mode, both ways.
        json!({"account_tls":"imap","value":"starttls"}),
        json!({"account_tls":"imap","value":"implicit"}),
        json!({"account_tls":"imap","value":"starttls"}),
        json!({"account_field":"name","value":"Alice Example"}),
        json!({"account_field":"label","value":"Stalwart"}),
        json!({"account_field":"address_pattern","value":"*@stal\\.test"}),
    ] {
        workspace.send("shell", "settings", data(message));
    }
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    workspace.take_outbox();
    workspace.send("shell", "settings", "connect-password".into());
    let outbox = workspace.take_outbox();
    let config = outbox
        .first()
        .and_then(|(_, _, message)| message.get("config"))
        .context("No connect message")?;
    let field = |key| config.get(key).and_then(Data::as_str);
    assert_eq!(field("smtp_port"), Some("1465"));
    assert_eq!(field("smtp_tls"), Some("implicit"));
    assert_eq!(field("imap_port"), Some("143"));
    assert_eq!(field("imap_tls"), Some("starttls"));
    assert_eq!(field("name"), Some("Alice Example"));
    assert_eq!(field("label"), Some("Stalwart"));
    assert_eq!(field("address_pattern"), Some(r"*@stal\.test"));

    // The dialog's fields become the account's From name, description and pattern.
    let account = accounts::configured(
        moonmail_network::Provider::Other,
        "alice@stal.test",
        Some(config),
    )?;
    assert_eq!(account.smtp_port, 1465);
    assert_eq!(account.name, "Alice Example");
    assert_eq!(account.label, "Stalwart");
    assert_eq!(account.address_pattern, r"*@stal\.test");
    Ok(())
}

#[test]
fn account_details_and_certificate_review_render() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut mail = Mail::new(dir.path().into(), true);
    mail.initialize()?;
    let mut snapshot = mail.snapshot()?;
    let sha = moonmail_network::fingerprint(b"synthetic");
    let account = json!({"email":"alice@stal.test","provider":"other","name":"Alice Example",
        "label":"Stalwart","address_pattern":"*@stal\\.test","offline":true,"transport":"imap",
        "certificate_pins":[{"host":"mail.stal.test","sha256":sha}]});
    snapshot["account_details"] = json!([account]);
    snapshot["certificate_refused"] = json!(true);
    snapshot["certificates_for"] = json!("alice@stal.test");
    snapshot["certificates"] = json!([{"service":"IMAP","host":"mail.stal.test","port":993,
        "subject":"CN=mail.stal.test","issuer":"CN=Synthetic CA","not_before":"","not_after":"",
        "names":["mail.stal.test"],"sha256":sha,"self_signed":false,"current":true,
        "system_trusted":false,"system_error":"unknown issuer"}]);
    let mut workspace = bundled_workspace()?;
    workspace.set_host("mail", data(snapshot));
    for message in [
        json!({"page":"account"}),
        json!({"account_details":account}),
        json!("add-account"),
        json!({"provider":"other"}),
        json!({"msg":"email","value":"alice@stal.test"}),
    ] {
        workspace.send("shell", "settings", data(message));
        assert!(
            workspace.problems().is_empty(),
            "{:?}",
            workspace.problems()
        );
    }
    let view = settings_view(&workspace)?;
    for expected in [
        "Stalwart",
        "Alice Example <alice@stal.test>",
        "Address pattern",
        r"Pattern *@stal\\.test",
        "Take Online",
        "Trusted certificate · mail.stal.test",
        "Trust This Certificate for This Account",
        "unknown issuer",
    ] {
        assert!(view.contains(expected), "{expected}");
    }
    Ok(())
}
