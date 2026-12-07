//! Customize Toolbar: which main-window toolbar buttons show, in what order.
//!
//! `None` follows the current layout's default set; the first edit copies
//! that default so the user starts from what they see. The sidebar toggle,
//! the title, search and the Assistant stay fixed.

use {
    crate::layout::Layout,
    anyhow::{Result, bail, ensure},
};

/// Every button a toolbar can hold, and the separator that groups them.
pub const ITEMS: &[&str] = &[
    "back",
    "forward",
    "previous",
    "next",
    "compose",
    "reply",
    "reply_all",
    "forward_message",
    "archive",
    "trash",
    "move",
    "junk",
    "not_junk",
    "mute",
    "flag",
    "unread",
    "threaded",
    "sync",
    SEPARATOR,
];
pub const SEPARATOR: &str = "separator";
const LIMIT: usize = 40;

/// Each layout's toolbar as it was before customization existed.
pub fn default_for(layout: Layout) -> Vec<String> {
    let items: &[&str] = match layout {
        Layout::MailMate => &[
            "previous",
            "next",
            SEPARATOR,
            "compose",
            SEPARATOR,
            "reply",
            "reply_all",
            "forward_message",
            SEPARATOR,
            "archive",
            "junk",
            "trash",
            "move",
            SEPARATOR,
            "flag",
            "unread",
            SEPARATOR,
            "threaded",
            "sync",
        ],
        Layout::Moonmail => &[
            "compose",
            SEPARATOR,
            "reply",
            "reply_all",
            "forward_message",
            SEPARATOR,
            "archive",
            "junk",
            "trash",
            "move",
            SEPARATOR,
            "flag",
            "unread",
            "threaded",
            "sync",
        ],
        Layout::Mail => &[
            "compose",
            SEPARATOR,
            "reply",
            "reply_all",
            "forward_message",
            SEPARATOR,
            "archive",
            "junk",
            "trash",
            "move",
            SEPARATOR,
            "flag",
            "unread",
            SEPARATOR,
            "threaded",
            "sync",
        ],
    };
    items.iter().map(|item| (*item).to_owned()).collect()
}

/// A saved list: known items only, each button at most once.
pub fn validate(items: &[String]) -> Result<()> {
    ensure!(
        items.len() <= LIMIT,
        "A toolbar holds at most {LIMIT} items"
    );
    for (index, item) in items.iter().enumerate() {
        ensure!(ITEMS.contains(&item.as_str()), "Unknown toolbar item");
        ensure!(
            item == SEPARATOR || !items[..index].contains(item),
            "Each toolbar button can appear once"
        );
    }
    Ok(())
}

/// Apply one Customize Toolbar edit to the effective list. `reset` returns
/// `None`, which follows the layout default again.
pub fn edit(
    current: Option<&[String]>,
    layout: Layout,
    operation: &str,
    item: &str,
    index: Option<i64>,
) -> Result<Option<Vec<String>>> {
    if operation == "reset" {
        return Ok(None);
    }
    let mut items = current.map_or_else(|| default_for(layout), <[String]>::to_vec);
    let at = |items: &Vec<String>| {
        index
            .and_then(|index| usize::try_from(index).ok())
            .filter(|index| *index < items.len())
            .ok_or_else(|| anyhow::anyhow!("Toolbar changed; use the refreshed controls"))
    };
    match operation {
        "add" => {
            ensure!(ITEMS.contains(&item), "Unknown toolbar item");
            items.push(item.to_owned());
        },
        "remove" => {
            let index = at(&items)?;
            items.remove(index);
        },
        "left" | "right" => {
            let index = at(&items)?;
            let other = if operation == "left" {
                index.checked_sub(1)
            } else {
                Some(index + 1).filter(|other| *other < items.len())
            }
            .ok_or_else(|| anyhow::anyhow!("That item is already at the end"))?;
            items.swap(index, other);
        },
        _ => bail!("Unknown toolbar edit"),
    }
    validate(&items)?;
    Ok(Some(items))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_start_from_the_layout_default_and_reject_duplicates_and_stale_indexes() -> Result<()> {
        for layout in [Layout::Mail, Layout::MailMate, Layout::Moonmail] {
            let defaults = default_for(layout);
            validate(&defaults)?;
            assert!(defaults.windows(2).any(|pair| pair == ["archive", "junk"]));
        }
        let items = edit(None, Layout::Mail, "add", "not_junk", None)?.unwrap_or_default();
        assert_eq!(items.first().map(String::as_str), Some("compose"));
        assert_eq!(items.last().map(String::as_str), Some("not_junk"));
        assert!(edit(Some(&items), Layout::Mail, "add", "not_junk", None).is_err());
        assert!(edit(Some(&items), Layout::Mail, "add", "rm -rf", None).is_err());
        let items = edit(Some(&items), Layout::Mail, "add", SEPARATOR, None)?.unwrap_or_default();
        let items = edit(Some(&items), Layout::Mail, "add", SEPARATOR, None)?.unwrap_or_default();

        let moved = edit(Some(&items), Layout::Mail, "left", "", Some(1))?.unwrap_or_default();
        assert_eq!(&moved[..2], ["separator", "compose"]);
        assert!(edit(Some(&items), Layout::Mail, "left", "", Some(0)).is_err());
        let last = items.len() as i64 - 1;
        assert!(edit(Some(&items), Layout::Mail, "right", "", Some(last)).is_err());
        assert!(edit(Some(&items), Layout::Mail, "remove", "", Some(last + 1)).is_err());
        assert!(edit(Some(&items), Layout::Mail, "remove", "", Some(-1)).is_err());
        let fewer = edit(Some(&items), Layout::Mail, "remove", "", Some(0))?.unwrap_or_default();
        assert_eq!(fewer.len(), items.len() - 1);
        assert_eq!(edit(Some(&items), Layout::Mail, "reset", "", None)?, None);
        assert!(validate(&vec![SEPARATOR.to_owned(); LIMIT + 1]).is_err());
        Ok(())
    }
}
