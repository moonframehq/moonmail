//! The app folder this binary embeds: `app/` without the mods and providers
//! of capabilities it was built without, and with its own generated
//! `components/moonmail-build.luau` (see `features.rs`).

use {
    moonframe::rust_embed::{EmbeddedFile, RustEmbed},
    std::borrow::Cow,
};

#[derive(RustEmbed)]
#[crate_path = "moonframe::rust_embed"]
#[folder = "app"]
struct Source;

#[derive(RustEmbed)]
#[crate_path = "moonframe::rust_embed"]
#[folder = "$OUT_DIR/luau"]
struct Generated;

const BUILD: &str = "components/moonmail-build.luau";

/// Folders of `app/` that only a capability's feature ships.
const GATED: &[(&str, bool)] = &[
    // The assistant panel and the herdr-acp chats it runs.
    ("mods/mail-agent/", cfg!(feature = "assistant")),
    ("providers/chat/", cfg!(feature = "assistant")),
    // The ACP agents of Make it yours.
    ("providers/acp/", cfg!(feature = "customize")),
];

/// Whether this build ships `path`, an app-relative file name.
pub fn ships(path: &str) -> bool {
    GATED
        .iter()
        .all(|(prefix, on)| *on || !path.starts_with(prefix))
}

pub struct AppFiles;

impl RustEmbed for AppFiles {
    fn get(file_path: &str) -> Option<EmbeddedFile> {
        if file_path == BUILD {
            Generated::get("moonmail-build.luau")
        } else if ships(file_path) {
            Source::get(file_path)
        } else {
            None
        }
    }

    fn iter() -> impl Iterator<Item = Cow<'static, str>> + 'static {
        Source::iter().filter(|path| ships(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_build_component_is_the_generated_one() {
        let file = AppFiles::get(BUILD).map(|file| file.data.into_owned());
        assert_eq!(file.as_deref(), Some(crate::features::LUAU.as_bytes()));
        assert!(AppFiles::iter().any(|path| path == BUILD));
        assert!(AppFiles::get("main.luau").is_some());
    }

    #[test]
    fn gated_mods_and_providers_ship_only_with_their_feature() {
        let names: Vec<_> = AppFiles::iter().collect();
        let has = |prefix: &str| names.iter().any(|name| name.starts_with(prefix));
        assert_eq!(has("mods/mail-agent/"), cfg!(feature = "assistant"));
        assert_eq!(has("providers/chat/"), cfg!(feature = "assistant"));
        assert_eq!(has("providers/acp/"), cfg!(feature = "customize"));
        assert_eq!(
            AppFiles::get("providers/acp/provider.toml").is_some(),
            cfg!(feature = "customize")
        );
        assert!(has("providers/mail/") && has("mods/settings/"));
    }
}
