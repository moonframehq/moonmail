//! Unread counts outside the window: the Dock badge and a menu bar item.
//!
//! The provider computes what to show and sends it to the shell mod only
//! when it changes; the shell turns it into `app:dock` and `app:status-item`
//! requests, which Moonframe carries out on macOS.

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Badges {
    /// Unread messages in the unified Inbox on the Dock icon.
    pub dock: bool,
    /// Unread Inbox and flagged counts in the menu bar, as MailMate offers.
    pub menu_bar: bool,
}

impl Default for Badges {
    fn default() -> Self {
        Self {
            dock: true,
            menu_bar: false,
        }
    }
}

/// What the badges show, from the counts Moonmail already computes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counts {
    pub inbox_unread: u64,
    pub flagged: u64,
    /// The flagged count stopped at its cap and is a lower bound.
    pub flagged_more: bool,
}

fn number(count: u64, more: bool) -> String {
    if more {
        format!("{count}+")
    } else {
        count.to_string()
    }
}

/// The shell message for these settings and counts. `false` clears a badge.
pub fn message(badges: Badges, counts: Counts) -> Value {
    let dock = if badges.dock && counts.inbox_unread > 0 {
        json!(counts.inbox_unread.to_string())
    } else {
        json!(false)
    };
    let status = if badges.menu_bar {
        let flagged = number(counts.flagged, counts.flagged_more);
        let title = if counts.flagged > 0 {
            format!("{} ⚑{flagged}", counts.inbox_unread)
        } else {
            counts.inbox_unread.to_string()
        };
        json!({
            "symbol": "envelope",
            "title": title,
            "tooltip": format!("Moonmail: {} unread in Inbox, {flagged} flagged", counts.inbox_unread),
            "items": [
                {"label": format!("{} unread in Inbox", counts.inbox_unread)},
                {"label": format!("{flagged} flagged")},
                "-",
                {"label": "Sync", "msg": {"action": "sync"}, "to": "provider:mail"},
            ],
        })
    } else {
        json!(false)
    };
    json!({"unread_badges": {"dock": dock, "status": status}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_clear_when_off_or_empty_and_mark_capped_counts() {
        let counts = Counts {
            inbox_unread: 12,
            flagged: 10_000,
            flagged_more: true,
        };
        let shown = message(
            Badges {
                dock: true,
                menu_bar: true,
            },
            counts,
        );
        assert_eq!(shown["unread_badges"]["dock"], "12");
        assert_eq!(shown["unread_badges"]["status"]["title"], "12 ⚑10000+");
        let off = message(
            Badges {
                dock: false,
                menu_bar: false,
            },
            counts,
        );
        assert_eq!(off["unread_badges"]["dock"], false);
        assert_eq!(off["unread_badges"]["status"], false);
        let empty = message(Badges::default(), Counts::default());
        assert_eq!(empty["unread_badges"]["dock"], false, "no 0 badge");
    }
}
