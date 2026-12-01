mod account_setup;
mod agent;
mod app_icon;
mod archive_backup;
mod cli;
mod columns;
mod composer_windows;
mod date_format;
mod file_export;
mod fonts;
mod forward;
mod history;
mod layout;
mod live_maildir;
mod local;
mod mail_import;
mod mailbox_styles;
mod msgvault;
mod native_list;
mod native_reader;
mod navigation;
mod page;
mod perf;
mod provider;
mod reader_backend;
mod reader_calendar;
mod reader_highlight;
mod reader_message;
mod reader_resources;
mod reader_unsubscribe;
mod reader_worker;
mod remote_images;
mod search_worker;
mod security_settings;
mod sync_slice;
mod toolbar;
mod unread_badges;

use {
    anyhow::Result,
    fs2::FileExt,
    moonframe::{
        Moonframe,
        gpui_kit::{AssetSource, SharedString},
    },
    std::{borrow::Cow, fs::OpenOptions, process::ExitCode},
};

#[derive(moonframe::rust_embed::RustEmbed)]
#[crate_path = "moonframe::rust_embed"]
#[folder = "app"]
struct AppFiles;

#[derive(moonframe::rust_embed::RustEmbed)]
#[crate_path = "moonframe::rust_embed"]
#[folder = "assets"]
#[include = "icons/*.svg"]
struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(Self::get(path).map(|file| file.data))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Self::iter()
            .filter(|name| name.starts_with(path))
            .map(|name| SharedString::from(name.into_owned()))
            .collect())
    }
}

fn run() -> Result<ExitCode> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    // Restore has an explicit new destination and must not initialize or lock
    // the currently selected archive before validating that destination.
    if args.first().is_some_and(|arg| arg == "restore") {
        anyhow::ensure!(
            args.len() == 3,
            "Usage: moonmail restore BACKUP NEW_ARCHIVE_DIRECTORY"
        );
        archive_backup::restore(args[1].as_ref(), args[2].as_ref())?;
        println!("Restored archive to {}.", args[2]);
        return Ok(ExitCode::SUCCESS);
    }
    #[cfg(all(feature = "capture", target_os = "macos"))]
    if let [command, output, helper] = args.as_slice()
        && command == "reader-bench"
    {
        provider::reader_bench::run(output.as_ref(), helper.as_ref())?;
        return Ok(ExitCode::SUCCESS);
    }
    let check = args.iter().any(|arg| arg == "--check")
        || matches!(args.first().map(String::as_str), Some("mockup" | "mockups"));
    let packaging = args.first().is_some_and(|arg| arg == "bundle");
    let temporary = if check || packaging {
        Some(tempfile::tempdir()?)
    } else {
        None
    };
    let root = if let Some(dir) = &temporary {
        dir.path().to_owned()
    } else {
        local::root()?
    };
    // Agent tools run beside the open app as a second archive client, so they
    // skip the app's exclusive lock and its startup recovery.
    match args.first().map(String::as_str) {
        Some("verify-sent") => {
            anyhow::ensure!(args.len() == 2, "Usage: moonmail verify-sent OUTBOX_ID");
            let id = args[1].parse::<i64>()?;
            moonmail_network::repair_sent_copy(&root, id)?;
            println!(
                "{}",
                moonmail_store::Archive::open(&root)?
                    .outbox_item(id)?
                    .sent_copy_detail
            );
            return Ok(ExitCode::SUCCESS);
        },
        Some("agent") => return Ok(agent::cli::run(&root, &args[1..])),
        Some("mcp") => {
            let stdin = std::io::stdin();
            agent::mcp::serve(&root, stdin.lock(), std::io::stdout().lock())?;
            return Ok(ExitCode::SUCCESS);
        },
        _ => {},
    }
    if args.first().is_some_and(|command| command == "import")
        && let Some(source) = args.get(1)
    {
        mail_import::check_destination(source.as_ref(), &root)?;
    }
    std::fs::create_dir_all(&root)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("app.lock"))?;
    lock.try_lock_exclusive().map_err(|_| {
        anyhow::anyhow!(
            "This archive is already open in Moonmail: {}",
            root.display()
        )
    })?;
    let archive = moonmail_store::Archive::open(&root)?;
    archive.recover_interrupted_sends()?;
    archive.recover_interrupted_sent_copies()?;
    archive.recover_interrupted_moves()?;
    archive.recover_interrupted_folders()?;
    drop(archive);
    let first = args.first().map(String::as_str);
    if !check
        && !packaging
        && std::env::var_os("MOONMAIL_DEMO").is_none()
        && first.is_none_or(|arg| arg == "msgvault" || arg.starts_with('-'))
        && let Some(database) = msgvault::locate()
    {
        match msgvault::detect(&root, &database) {
            Ok(added) => {
                for account in added {
                    eprintln!("Moonmail: connected {account} from {}", database.display());
                }
            },
            Err(error) => eprintln!("Moonmail: msgvault was not connected: {error:#}"),
        }
    }
    if cli::dispatch(&root, &args)? {
        return Ok(ExitCode::SUCCESS);
    }
    let demo = !packaging && (check || std::env::var_os("MOONMAIL_DEMO").is_some());
    if demo {
        moonmail_store::seed_demo(
            &mut moonmail_store::Archive::open(&root)?,
            &moonmail_store::FileBlobs::new(&root),
        )?;
    }
    // An unreadable preferences file gets the default icon here; the mail
    // provider loads the same file and reports the error in the window.
    let icon = fonts::Preferences::load(&root)
        .map(|preferences| preferences.app_icon)
        .unwrap_or_default();
    let mut app = Moonframe::new(if demo { "moonmail-demo" } else { "moonmail" })
        .title("Moonmail")
        .app_id("dev.moonmail.app")
        .version(env!("CARGO_PKG_VERSION"))
        .icon(icon.png())
        .keep(["feedback"])
        .assets(AppAssets)
        .embedded_app::<AppFiles>()
        .project_dir(env!("CARGO_MANIFEST_DIR"));
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/app");
    if cfg!(debug_assertions) {
        app = app.app_dir(source);
    }
    let font_config = args
        .windows(2)
        .find(|pair| pair[0] == "--user")
        .map(|pair| std::path::PathBuf::from(&pair[1]).join("style.luau"))
        .unwrap_or_else(|| {
            if check || args.iter().any(|arg| arg == "--no-user") {
                root.join("ui/style.luau")
            } else {
                fonts::path(demo)
            }
        });
    let documents = reader_backend::DocumentSlot::default();
    let view_documents = documents.clone();
    let outbox_documents = reader_backend::DocumentSlot::default();
    let view_outbox = outbox_documents.clone();
    let sync = sync_slice::SyncSlice::default();
    let sync_for_mail = sync.clone();
    let list_slot = native_list::ListSlot::default();
    let view_list = list_slot.clone();
    let related_slot = native_list::ListSlot::default();
    let view_related = related_slot.clone();
    let calendar = provider::CalendarSlot::new(root.clone(), demo);
    let mail_calendar = calendar.clone();
    let (app, windows) = composer_windows::Windows::install(app)?;
    Ok(app
        .view("mail-list", move |init, _, _| {
            native_list::MailListView::new(view_list.clone(), init)
        })
        .view("mail-related-list", move |init, _, _| {
            native_list::MailListView::new(view_related.clone(), init)
        })
        .view("mail-reader", move |init, _, _| {
            native_reader::ReaderView::new(view_documents.clone(), init.props())
        })
        .view("outbox-reader", move |init, _, _| {
            native_reader::ReaderView::new(view_outbox.clone(), init.props())
        })
        .native("sync", move || sync_slice::SyncProvider::new(sync.clone()))
        .native("calendar", move || {
            provider::CalendarProvider::new(calendar.clone())
        })
        .native("mail", move || {
            provider::Mail::new(root.clone(), demo)
                .with_calendar(mail_calendar.clone())
                .with_composers(windows.clone())
                .with_font_config(font_config.clone())
                .with_documents(documents.clone())
                .with_outbox_documents(outbox_documents.clone())
                .with_sync_slice(sync_for_mail.clone())
                .with_list_slot(list_slot.clone())
                .with_related_slot(related_slot.clone())
        })
        .run())
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("Moonmail: {error:#}");
            ExitCode::FAILURE
        },
    }
}
