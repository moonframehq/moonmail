//! Hands a web link, or an attachment the user asked to open, to the system.
//! On macOS that is NSWorkspace in this process, which the App Sandbox
//! allows, rather than the `open` crate's `/usr/bin/open` child process.
//! Elsewhere it is the `open` crate.

use anyhow::Result;

/// Opens `url`, an address `reader_resources::external_url` accepted, in
/// the user's browser (or mail app, for `mailto:`).
pub fn url(url: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        anyhow::ensure!(
            ::url::Url::parse(url).is_ok(),
            "Moonmail could not read this link"
        );
        let url = url.to_owned();
        on_main(move || {
            objc2_foundation::NSURL::URLWithString(&objc2_foundation::NSString::from_str(&url))
        });
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        open::that_detached(url)?;
        Ok(())
    }
}

/// [`url`] for an OAuth sign-in page, in the form `moonmail_network::Auth`
/// takes.
pub fn browser(address: &str) -> std::io::Result<()> {
    url(address).map_err(|error| std::io::Error::other(format!("{error:#}")))
}

/// Opens the file at `path` with the application the system chooses for it.
/// The App Store build's Quick Look: files the sandbox writes are
/// quarantined, so Gatekeeper still checks anything executable.
#[cfg(not(feature = "helper-tools"))]
pub fn file(path: &std::path::Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let path = path.to_str().map(str::to_owned);
        let path =
            path.ok_or_else(|| anyhow::anyhow!("The attachment's name is not valid UTF-8"))?;
        on_main(move || {
            Some(objc2_foundation::NSURL::fileURLWithPath(
                &objc2_foundation::NSString::from_str(&path),
            ))
        });
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        open::that_detached(path)?;
        Ok(())
    }
}

/// Opens the URL `make` builds on the main thread, without waiting for it:
/// AppKit wants the main thread, and the provider never blocks on it.
#[cfg(target_os = "macos")]
fn on_main(
    make: impl FnOnce() -> Option<objc2::rc::Retained<objc2_foundation::NSURL>> + Send + 'static,
) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        let opened =
            make().is_some_and(|url| objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(&url));
        if !opened {
            tracing::warn!("the system could not open a link or file");
        }
    });
}
