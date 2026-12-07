//! Per-mailbox color and symbol: a local preference in `mailbox-styles.json`.
//! It changes only how the sidebar draws a folder, never the server.

use {
    anyhow::{Context, Result},
    std::{collections::BTreeMap, path::Path},
};

const FILE: &str = "mailbox-styles.json";
const MAX_STYLES: usize = 1000;

/// Named colors, so the sidebar stays legible in light and dark themes.
pub const COLORS: &[(&str, &str)] = &[
    ("red", "#ef4444"),
    ("orange", "#f28b35"),
    ("yellow", "#eab308"),
    ("green", "#22c55e"),
    ("teal", "#14b8a6"),
    ("blue", "#3478f6"),
    ("purple", "#8b5cf6"),
    ("pink", "#ec4899"),
    ("gray", "#8b929b"),
];

/// Lucide icon names the sidebar can draw.
pub const SYMBOLS: &[&str] = &[
    "folder",
    "inbox",
    "archive",
    "star",
    "heart",
    "flag",
    "bookmark",
    "tag",
    "users",
    "bell",
    "calendar",
    "globe",
    "house",
    "rocket",
    "code",
    "book-open",
    "file-text",
    "lock",
    "zap",
];

#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Style {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
}

/// Styles by mailbox id. Ids are this archive's, so the file lives beside it.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Styles(BTreeMap<i64, Style>);

impl Styles {
    pub fn load(root: &Path) -> Result<Self> {
        match std::fs::read(root.join(FILE)) {
            Ok(bytes) => {
                let styles: Self =
                    serde_json::from_slice(&bytes).context("Unreadable mailbox styles")?;
                // Drop entries an older or hand-edited file names but this build cannot draw.
                Ok(Self(
                    styles
                        .0
                        .into_iter()
                        .filter(|(_, style)| valid(style))
                        .take(MAX_STYLES)
                        .collect(),
                ))
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    /// Change one part of a mailbox's style; an empty value restores the default.
    pub fn set(&mut self, root: &Path, mailbox: i64, part: &str, value: &str) -> Result<()> {
        let mut style = self.0.get(&mailbox).cloned().unwrap_or_default();
        let value = (!value.is_empty()).then(|| value.to_owned());
        match part {
            "color" => style.color = value,
            "symbol" => style.symbol = value,
            _ => anyhow::bail!("Choose a color or a symbol"),
        }
        anyhow::ensure!(
            valid(&style),
            "Choose one of the offered colors and symbols"
        );
        let mut next = self.0.clone();
        if style == Style::default() {
            next.remove(&mailbox);
        } else {
            next.insert(mailbox, style);
        }
        anyhow::ensure!(next.len() <= MAX_STYLES, "Too many styled mailboxes");
        let path = root.join(FILE);
        let temporary = root.join(format!("{FILE}.tmp"));
        std::fs::write(&temporary, serde_json::to_vec_pretty(&next)?)?;
        std::fs::rename(temporary, path)?;
        self.0 = next;
        Ok(())
    }

    /// For the UI: mailbox id (as text, a Luau table key) to hex color and symbol.
    pub fn snapshot(&self) -> serde_json::Value {
        let mut map = serde_json::Map::new();
        for (id, style) in &self.0 {
            map.insert(
                id.to_string(),
                serde_json::json!({
                    "color": style.color.as_deref().and_then(hex),
                    "color_name": style.color,
                    "symbol": style.symbol,
                }),
            );
        }
        serde_json::Value::Object(map)
    }
}

fn hex(name: &str) -> Option<&'static str> {
    COLORS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, hex)| *hex)
}

fn valid(style: &Style) -> bool {
    style
        .color
        .as_deref()
        .is_none_or(|name| hex(name).is_some())
        && style
            .symbol
            .as_deref()
            .is_none_or(|symbol| SYMBOLS.contains(&symbol))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_persist_reject_unknown_values_and_reset_to_default() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut styles = Styles::load(dir.path())?;
        styles.set(dir.path(), 4, "color", "green")?;
        styles.set(dir.path(), 4, "symbol", "rocket")?;
        assert!(styles.set(dir.path(), 4, "color", "#123456").is_err());
        assert!(styles.set(dir.path(), 4, "symbol", "../../etc").is_err());
        let reloaded = Styles::load(dir.path())?;
        assert_eq!(reloaded.snapshot()["4"]["color"], "#22c55e");
        assert_eq!(reloaded.snapshot()["4"]["symbol"], "rocket");
        styles.set(dir.path(), 4, "color", "")?;
        styles.set(dir.path(), 4, "symbol", "")?;
        assert!(Styles::load(dir.path())?.snapshot().get("4").is_none());
        Ok(())
    }
}
