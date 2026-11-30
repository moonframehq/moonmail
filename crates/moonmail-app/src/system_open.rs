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

/// Kinds of file the App Store build opens directly: documents, images and
/// media that the apps macOS picks for them display without running code.
/// Anything else, such as a `.command`, `.app` archive, `.terminal`, `.jar`,
/// `.html` or `.fileloc`, could run something with one click.
#[cfg(not(feature = "helper-tools"))]
const PASSIVE: &[&str] = &[
    "bmp", "csv", "docx", "gif", "heic", "heif", "jpeg", "jpg", "key", "m4a", "mov", "mp3", "mp4",
    "numbers", "pages", "pdf", "png", "pptx", "rtf", "tif", "tiff", "txt", "wav", "webp", "xlsx",
];

/// Whether [`file`] opens `path` rather than showing it in Finder.
#[cfg(not(feature = "helper-tools"))]
pub fn passive(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| PASSIVE.contains(&extension.to_ascii_lowercase().as_str()))
}

/// The App Store build's Quick Look. A [`passive`] file opens with the
/// application the system chooses for it; any other kind is only selected
/// in Finder, so the person decides whether to open it there. Files the
/// sandbox writes are quarantined, so Gatekeeper still checks those.
#[cfg(not(feature = "helper-tools"))]
pub fn file(path: &std::path::Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let path = path.to_str().map(str::to_owned);
        let path =
            path.ok_or_else(|| anyhow::anyhow!("The attachment's name is not valid UTF-8"))?;
        if passive(std::path::Path::new(&path)) {
            on_main(move || {
                Some(objc2_foundation::NSURL::fileURLWithPath(
                    &objc2_foundation::NSString::from_str(&path),
                ))
            });
        } else {
            dispatch2::DispatchQueue::main().exec_async(move || {
                let shown = objc2_app_kit::NSWorkspace::sharedWorkspace()
                    .selectFile_inFileViewerRootedAtPath(
                        Some(&objc2_foundation::NSString::from_str(&path)),
                        &objc2_foundation::NSString::from_str(""),
                    );
                if !shown {
                    tracing::warn!("Finder could not show an attachment");
                }
            });
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        anyhow::ensure!(
            passive(path),
            "Save this attachment and open it yourself: it could run code"
        );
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

#[cfg(all(test, not(feature = "helper-tools")))]
mod tests {
    use std::path::Path;

    #[test]
    fn only_passive_kinds_open_directly() {
        for name in ["report.pdf", "photo.JPG", "notes.txt", "sheet.xlsx"] {
            assert!(super::passive(Path::new(name)), "{name}");
        }
        for name in [
            "invoice.command",
            "run.terminal",
            "page.html",
            "tool.jar",
            "link.fileloc",
            "setup.pkg",
            "archive.zip",
            "script.sh",
            "README",
            "doc.pdf.app",
        ] {
            assert!(!super::passive(Path::new(name)), "{name}");
        }
    }
}
