//! Main window layout presets selectable from the macOS View menu and Settings.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListPosition {
    #[default]
    Automatic,
    Top,
    Left,
}

impl ListPosition {
    pub fn parse(name: &str) -> anyhow::Result<Self> {
        match name {
            "automatic" => Ok(Self::Automatic),
            "top" => Ok(Self::Top),
            "left" => Ok(Self::Left),
            other => anyhow::bail!("Unknown list position: {other}"),
        }
    }

    /// The concrete list position rendered for `layout` (`Top` or `Left`).
    pub fn effective(self, layout: Layout) -> Self {
        match self {
            Self::Automatic => match layout {
                Layout::Mail => Self::Left,
                Layout::MailMate | Layout::Moonmail => Self::Top,
            },
            explicit => explicit,
        }
    }

    /// Flip between `Left` and `Top` based on what the user currently sees.
    pub fn toggle(self, layout: Layout) -> Self {
        match self.effective(layout) {
            Self::Left => Self::Top,
            Self::Top | Self::Automatic => Self::Left,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Preset",
            Self::Top => "Top",
            Self::Left => "Left",
        }
    }

    pub fn status_label(self, layout: Layout) -> String {
        match self {
            Self::Left => "Message list on left".into(),
            Self::Top => "Message list on top".into(),
            Self::Automatic => format!(
                "Message list follows {} layout ({})",
                layout.label(),
                self.effective(layout).label()
            ),
        }
    }
}

/// One of Moonmail's main window layouts, stored in `preferences.json`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Layout {
    /// Compact unified toolbar, slim workspace rail, and MailMate correspondence split.
    #[serde(rename = "mailmate")]
    MailMate,
    /// Settings-matched modern chrome with tinted sidebar icon badges and Correspondence split.
    Moonmail,
    /// Apple Mail–style capsule toolbar, activity bar + sidebar, and 3-column reading view.
    #[default]
    #[serde(other)]
    Mail,
}

impl Layout {
    pub fn parse(name: &str) -> anyhow::Result<Self> {
        match name {
            "mailmate" => Ok(Self::MailMate),
            "mail" => Ok(Self::Mail),
            "moonmail" => Ok(Self::Moonmail),
            other => anyhow::bail!("Unknown layout: {other}"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MailMate => "MailMate",
            Self::Mail => "Mail.app",
            Self::Moonmail => "Moonmail",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, ListPosition};

    #[test]
    fn names_round_trip_and_unknown_names_fall_back() -> anyhow::Result<()> {
        for layout in [Layout::MailMate, Layout::Mail, Layout::Moonmail] {
            let name = serde_json::to_value(layout)?;
            assert_eq!(Layout::parse(name.as_str().unwrap_or_default())?, layout);
            assert!(!layout.label().is_empty());
        }
        assert!(Layout::parse("classic").is_err());
        let stored: Layout = serde_json::from_str("\"from-the-future\"")?;
        assert_eq!(stored, Layout::Mail);
        Ok(())
    }

    #[test]
    fn list_position_parses_resolves_and_toggles_across_layouts() -> anyhow::Result<()> {
        for position in [
            ListPosition::Automatic,
            ListPosition::Top,
            ListPosition::Left,
        ] {
            let name = serde_json::to_value(position)?;
            assert_eq!(
                ListPosition::parse(name.as_str().unwrap_or_default())?,
                position
            );
            assert!(!position.label().is_empty());
            assert!(!position.status_label(Layout::Mail).is_empty());
        }
        assert!(ListPosition::parse("bottom").is_err());

        assert_eq!(
            ListPosition::Automatic.effective(Layout::Mail),
            ListPosition::Left
        );
        assert_eq!(
            ListPosition::Automatic.effective(Layout::MailMate),
            ListPosition::Top
        );
        assert_eq!(
            ListPosition::Automatic.effective(Layout::Moonmail),
            ListPosition::Top
        );
        assert_eq!(ListPosition::Top.effective(Layout::Mail), ListPosition::Top);
        assert_eq!(
            ListPosition::Left.effective(Layout::MailMate),
            ListPosition::Left
        );

        assert_eq!(
            ListPosition::Automatic.toggle(Layout::Mail),
            ListPosition::Top
        );
        assert_eq!(ListPosition::Top.toggle(Layout::Mail), ListPosition::Left);
        assert_eq!(
            ListPosition::Automatic.toggle(Layout::MailMate),
            ListPosition::Left
        );
        assert_eq!(
            ListPosition::Left.toggle(Layout::MailMate),
            ListPosition::Top
        );
        Ok(())
    }
}
