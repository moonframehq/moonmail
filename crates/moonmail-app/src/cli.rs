use {
    anyhow::{Context, Result, bail},
    moonmail_core::{MailQuery, MailRepository},
    moonmail_network::{Account, Auth, Keychain},
    moonmail_store::{Archive, FileBlobs},
    std::path::Path,
};

pub fn dispatch(root: &Path, args: &[String]) -> Result<bool> {
    let Some(command) = args.first().map(String::as_str) else {
        return Ok(false);
    };
    match command {
        #[cfg(feature = "capture")]
        "capture-snapshot" => {
            let view = args.get(1).context("Missing capture view")?;
            println!(
                "{}",
                serde_json::to_string(&crate::provider::Mail::capture_snapshot(root, view)?)?
            );
        },
        "login" | "password" => {
            let email = args
                .get(1)
                .context("Usage: moonmail login EMAIL (or password EMAIL)")?;
            let provider = args
                .get(2)
                .map(String::as_str)
                .or_else(|| {
                    email
                        .rsplit_once('@')
                        .and_then(|(_, domain)| crate::account_setup::domain_provider(domain))
                })
                .unwrap_or("fastmail");
            let account = Account::preset(crate::account_setup::provider(provider)?, email)?;
            account.check_registration(root)?;
            let auth = Auth::new(Keychain);
            if command == "login" {
                auth.authorize_provider(account.provider, email)?;
                moonmail_network::check_account(&account, &auth.credentials_for(&account)?)?;
            } else {
                let secret = moonmail_network::LoginSecret {
                    bearer: false,
                    value: rpassword::prompt_password("App password: ")?.into(),
                };
                moonmail_network::check_account(&account, &secret)?;
                auth.password(email, secret.value.clone())?;
            }
            account.save(root)?;
            println!("Connected {email}. Run `just sync` to download mail.");
        },
        "connect" => {
            let path = args
                .get(1)
                .context("Usage: moonmail connect ACCOUNT.json")?;
            let mut account: Account = serde_json::from_slice(&std::fs::read(path)?)?;
            if account.generic_jmap() {
                // Accept a bare host or a session URL, as the account form does.
                account.jmap_url = moonmail_network::jmap_session_url(&account.jmap_url)?;
            }
            account.check_registration(root)?;
            let bearer = crate::account_setup::bearer(&account);
            let prompt = match (account.transport, bearer) {
                (moonmail_network::Transport::Imap, _) => "Mail server password: ",
                (moonmail_network::Transport::Jmap, true) => "JMAP API token: ",
                (moonmail_network::Transport::Jmap, false) => "JMAP password: ",
            };
            let secret = moonmail_network::LoginSecret {
                bearer,
                value: rpassword::prompt_password(prompt)?.into(),
            };
            moonmail_network::check_account(&account, &secret)?;
            Auth::new(Keychain).save_login(&account, secret.value)?;
            account.save(root)?;
            println!(
                "Connected {}. Run `just sync` to download mail.",
                account.email
            );
        },
        "oauth-client" => {
            use std::io::Read;
            let provider = crate::account_setup::provider(
                args.get(1)
                    .context("Usage: moonmail oauth-client PROVIDER CLIENT.json")?,
            )?;
            let path = args.get(2).context("Choose an OAuth client JSON file")?;
            let mut bytes = Vec::new();
            std::fs::File::open(path)?
                .take(65537)
                .read_to_end(&mut bytes)?;
            Auth::new(Keychain).import_oauth_client(provider, &bytes)?;
            println!("OAuth desktop client saved in macOS Keychain.");
        },
        "disconnect" => {
            let account = if let Some(email) = args.get(1) {
                Account::load_for(root, email)?
                    .context("Account is not connected")?
                    .into()
            } else {
                Account::load(root)?
            };
            if let Some(account) = account {
                Auth::new(Keychain).forget_calendar(account.provider, &account.email)?;
                Auth::new(Keychain).disconnect(&account.email)?;
                Account::remove(root, &account.email)?;
            }
            println!("Disconnected. Local mail is retained.");
        },
        "sync" => {
            moonmail_network::sync_account(root, |status| println!("{status}"))?;
            crate::local::index_all(root)?;
        },
        "msgvault" if args.get(1).is_some_and(|arg| arg == "remove") => {
            let account = args
                .get(2)
                .context("Usage: moonmail msgvault remove ACCOUNT (see `moonmail status`)")?;
            Archive::open(root)?.remove_msgvault(account)?;
            println!("Removed {account}. Run `moonmail msgvault restore` to add it again.");
        },
        "msgvault" if args.get(1).is_some_and(|arg| arg == "restore") => {
            Archive::open(root)?.forget_removed_msgvault()?;
            let database = crate::msgvault::locate()
                .context("No msgvault archive found in $MSGVAULT_HOME or ~/.msgvault")?;
            for account in crate::msgvault::detect(root, &database)? {
                println!("Connected {account}.");
            }
        },
        "msgvault" => {
            let mut archive = Archive::open(root)?;
            anyhow::ensure!(
                !archive.msgvault_accounts()?.is_empty(),
                "No msgvault archive found in $MSGVAULT_HOME or ~/.msgvault"
            );
            let changed = crate::msgvault::sync(root, &mut archive, |account, count| {
                eprintln!("{account}: {count} messages mirrored…");
            })?;
            crate::local::index_all(root)?;
            println!("msgvault mirrored; {changed} messages added or updated.");
        },
        "reindex" => {
            Archive::open(root)?.reset_index()?;
            crate::local::index_all(root)?;
            println!("Search projection rebuilt.");
        },
        "backup" => {
            anyhow::ensure!(args.len() == 2, "Usage: moonmail backup NEW_DIRECTORY");
            let summary = crate::archive_backup::backup(root, Path::new(&args[1]))?;
            println!(
                "Backed up {} files ({} bytes) to {}.",
                summary.files,
                summary.bytes,
                summary.destination.display()
            );
        },
        "import" => {
            let path =
                Path::new(args.get(1).context(
                    "Usage: moonmail import PATH (Maildir, mbox, .eml file or directory)",
                )?);
            let count = crate::mail_import::from_path(path, root)?;
            crate::local::index_all(root)?;
            println!("Imported {count} messages.");
        },
        "seed-demo" => {
            moonmail_store::seed_demo(&mut Archive::open(root)?, &FileBlobs::new(root))?;
            crate::local::index_all(root)?;
        },
        "export" => {
            anyhow::ensure!(
                args.len() == 3,
                "Usage: moonmail export MESSAGE_ID DESTINATION.eml"
            );
            let id = args[1]
                .parse::<u64>()
                .context("Message ID must be a positive local ID")?;
            anyhow::ensure!(id > 0 && id <= i64::MAX as u64, "Invalid local message ID");
            let destination = std::path::absolute(&args[2])?;
            crate::file_export::message(
                &Archive::open(root)?,
                &FileBlobs::new(root),
                moonmail_core::MessageId(id),
                &destination,
            )?;
            println!("Saved original message to {}", destination.display());
        },
        "export-many" => {
            anyhow::ensure!(
                (3..=102).contains(&args.len()),
                "Usage: moonmail export-many DIRECTORY MESSAGE_ID [MESSAGE_ID ...] (up to 100)"
            );
            let ids = args[2..]
                .iter()
                .map(|value| {
                    let id = value
                        .parse::<u64>()
                        .context("Message ID must be a positive local ID")?;
                    anyhow::ensure!(id > 0 && id <= i64::MAX as u64, "Invalid local message ID");
                    Ok(moonmail_core::MessageId(id))
                })
                .collect::<Result<Vec<_>>>()?;
            let destination = crate::file_export::messages(
                &Archive::open(root)?,
                &FileBlobs::new(root),
                &ids,
                &std::path::absolute(&args[1])?,
            )?;
            println!("Exported originals to {}", destination.display());
        },
        "status" => {
            let archive = Archive::open(root)?;
            println!(
                "Archive: {}\nMessages: {}",
                root.display(),
                archive.total()?
            );
            for mailbox in archive.mailboxes()? {
                println!(
                    "{}: {} messages, {} unread",
                    mailbox.name, mailbox.total, mailbox.unread
                );
            }
        },
        "smoke" => {
            let mut archive = Archive::open(root)?;
            moonmail_store::seed_demo(&mut archive, &FileBlobs::new(root))?;
            crate::local::index_all(root)?;
            let page = archive.page(&MailQuery::default(), 20)?;
            anyhow::ensure!(
                page.rows.len() == 20 && page.next.is_some(),
                "demo pagination failed"
            );
            let detail = archive.detail(page.rows[0].id)?;
            anyhow::ensure!(
                !detail.text.is_empty()
                    && archive.correspondence(detail.summary.id, 100)?.len() > 1,
                "reader/correspondence failed"
            );
            println!("Demo archive, search journal, pagination, reader and Correspondence passed.");
        },
        "--help" | "help" => println!(
            "Moonmail\n\n  (no arguments)                Open the mail client\n  login EMAIL [PROVIDER]         Browser OAuth + PKCE; provider inferred from domain\n  password EMAIL [PROVIDER]      Verify IMAP/SMTP and store an app password\n  connect ACCOUNT.json           Connect custom IMAP/SMTP using a hidden password prompt\n  oauth-client PROVIDER FILE     Import Google/Microsoft desktop client JSON into Keychain\n  sync                          Sync all accounts and finish pending Sent copies\n  verify-sent OUTBOX_ID          Check and file an accepted message in IMAP Sent\n  import PATH                   Read Maildir, mboxrd, or .eml files\n  backup DIRECTORY              Create a verified archive backup in a new directory\n  restore BACKUP DIRECTORY      Restore a verified backup into a new archive directory\n  msgvault                      Mirror the detected msgvault archive now\n  msgvault remove ACCOUNT       Hide a msgvault account and stop detecting it\n  msgvault restore              Detect msgvault accounts removed earlier\n  export ID PATH                Save original bytes as a new .eml file\n  export-many DIR IDs            Export up to 100 originals into a new folder\n  reindex                       Replay the search journal\n  status                        Show local archive counts\n  agent [TOOL --param value]    JSON tools for agents; works while the app is open\n  mcp                           Serve the agent tools over MCP (stdio)\n  disconnect [EMAIL]            Disconnect one account; retain local mail\n  --check                       Isolated Moonframe UI validation\n\nProviders: fastmail, google, microsoft, icloud, yahoo, aol, other.\nGoogle browser login uses an imported or packaged desktop OAuth client. Microsoft requires an imported client.\nmsgvault is found through $MSGVAULT_HOME or ~/.msgvault and mirrored read-only; MOONMAIL_MSGVAULT=0 turns detection off.\nMOONMAIL_DATA_DIR overrides the archive directory. MOONMAIL_DEMO=1 selects synthetic demo mail."
        ),
        value if value.starts_with('-') || matches!(value, "bundle" | "mockup" | "mockups") => {
            return Ok(false);
        },
        _ => bail!("Unknown command {command}; use --help"),
    }
    Ok(true)
}
