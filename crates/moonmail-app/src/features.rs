//! What this binary was built with. The Mac App Store build turns off each
//! capability the App Sandbox or App Review rules out (docs/app-store.md);
//! the code behind it is compiled out, and the Luau UI hides its menus,
//! buttons and settings: through `app.mail.features` in views, and through
//! the generated `moonmail-build` component in the static menus.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Features {
    /// The assistant panel, `moonmail agent`, `moonmail mcp`, the agent folder.
    pub assistant: bool,
    /// Make it yours, Developer Mode and live reload of the app folder.
    pub customize: bool,
    /// osascript, launchctl, dig and qlmanage.
    pub helper_tools: bool,
    pub live_maildir: bool,
    pub msgvault: bool,
    pub openpgp: bool,
    /// Built for the Mac App Store and its sandbox.
    pub app_store: bool,
}

pub const BUILD: Features = Features {
    assistant: cfg!(feature = "assistant"),
    customize: cfg!(feature = "customize"),
    helper_tools: cfg!(feature = "helper-tools"),
    live_maildir: cfg!(feature = "live-maildir"),
    msgvault: cfg!(feature = "msgvault"),
    openpgp: cfg!(feature = "openpgp"),
    app_store: cfg!(feature = "mas"),
};

/// The Luau copy build.rs wrote for this binary.
#[cfg(test)]
pub const LUAU: &str = include_str!(concat!(env!("OUT_DIR"), "/luau/moonmail-build.luau"));

#[cfg(test)]
mod tests {
    use super::*;

    fn table(source: &str) -> Option<&str> {
        source
            .lines()
            .find(|line| line.starts_with("local BUILD = "))
    }

    /// Every field reaches the Luau table with this build's value.
    #[test]
    fn the_generated_luau_names_each_capability_as_built() -> serde_json::Result<()> {
        let line = table(LUAU).unwrap_or_default();
        let fields = serde_json::to_value(BUILD)?;
        let fields = fields.as_object().map(|map| map.len()).unwrap_or_default();
        assert_eq!(line.matches(" = ").count(), fields + 1, "{line}");
        for (key, on) in serde_json::to_value(BUILD)?
            .as_object()
            .into_iter()
            .flatten()
        {
            assert!(line.contains(&format!("{key} = {on}")), "{key} in {line}");
        }
        Ok(())
    }

    /// The checked-in copy, which the app folder run from source reads, is
    /// a default build's.
    #[cfg(all(
        feature = "assistant",
        feature = "customize",
        feature = "helper-tools",
        feature = "live-maildir",
        feature = "msgvault",
        feature = "openpgp",
        not(feature = "mas")
    ))]
    #[test]
    fn the_source_copy_is_the_default_build() {
        let source = include_str!("../app/components/moonmail-build.luau");
        assert_eq!(table(source), table(LUAU));
    }

    #[cfg(feature = "mas")]
    #[test]
    fn the_app_store_build_leaves_out_what_the_sandbox_or_review_refuses() {
        assert_eq!(
            BUILD,
            Features {
                assistant: false,
                customize: false,
                helper_tools: false,
                live_maildir: false,
                msgvault: false,
                openpgp: false,
                app_store: true,
            }
        );
    }
}
