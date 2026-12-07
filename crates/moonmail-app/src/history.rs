//! Back / Forward history of viewed mailboxes and messages (⌘[ / ⌘]).

use moonmail_core::MessageId;

/// Where the main window was: its mailbox scope and the message in the reader.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub unified_inbox: bool,
    pub mailbox: Option<i64>,
    pub account: Option<String>,
    pub message: Option<MessageId>,
}

impl Place {
    fn same_scope(&self, other: &Self) -> bool {
        (self.unified_inbox, self.mailbox, &self.account)
            == (other.unified_inbox, other.mailbox, &other.account)
    }
}

/// A bounded, browser-style history. Visiting a new place drops the forward
/// entries; Back and Forward move a cursor without recording anything.
#[derive(Debug, Default)]
pub struct History {
    entries: Vec<Place>,
    index: usize,
    /// Set while a Back/Forward restores a place, so that restore's own
    /// navigation is not recorded as a new visit.
    navigating: bool,
}

impl History {
    pub const LIMIT: usize = 100;

    /// Record where the window is now. Opening a mailbox and then reading a
    /// message in it makes one entry, not two.
    pub fn visit(&mut self, place: Place) {
        if self.navigating {
            return;
        }
        if let Some(current) = self.entries.get_mut(self.index) {
            if *current == place {
                return;
            }
            if current.message.is_none() && current.same_scope(&place) {
                *current = place;
                self.entries.truncate(self.index + 1);
                return;
            }
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.index + 1);
        }
        self.entries.push(place);
        if self.entries.len() > Self::LIMIT {
            self.entries.remove(0);
        }
        self.index = self.entries.len() - 1;
    }

    pub fn can_go(&self, back: bool) -> bool {
        if back {
            self.index > 0
        } else {
            self.index + 1 < self.entries.len()
        }
    }

    /// Move one step and return the place to restore. Pair it with
    /// [`History::arrived`] or [`History::unreachable`].
    pub fn step(&mut self, back: bool) -> Option<Place> {
        if !self.can_go(back) {
            return None;
        }
        self.index = if back { self.index - 1 } else { self.index + 1 };
        self.navigating = true;
        self.entries.get(self.index).cloned()
    }

    /// The restore finished at `place`, which may differ from the entry when
    /// its message has gone.
    pub fn arrived(&mut self, place: Place) {
        self.navigating = false;
        if let Some(current) = self.entries.get_mut(self.index) {
            *current = place;
        }
    }

    /// The entry's mailbox no longer exists: forget it and stay put, so the
    /// next step goes on in the same direction.
    pub fn unreachable(&mut self, back: bool) {
        self.navigating = false;
        if self.index < self.entries.len() {
            self.entries.remove(self.index);
        }
        if !back {
            self.index = self.index.saturating_sub(1);
        }
        self.index = self.index.min(self.entries.len().saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(mailbox: i64, message: Option<u64>) -> Place {
        Place {
            mailbox: Some(mailbox),
            message: message.map(MessageId),
            ..Default::default()
        }
    }

    #[test]
    fn visits_merge_a_mailbox_with_its_first_message_and_drop_forward_entries() {
        let mut history = History::default();
        assert!(!history.can_go(true) && history.step(true).is_none());
        history.visit(at(1, None));
        history.visit(at(1, Some(10)));
        history.visit(at(1, Some(10)));
        history.visit(at(2, None));
        history.visit(at(2, Some(20)));
        assert_eq!(history.entries, [at(1, Some(10)), at(2, Some(20))]);

        assert_eq!(history.step(true), Some(at(1, Some(10))));
        // The restore's own navigation is not a visit.
        history.visit(at(1, None));
        history.arrived(at(1, Some(10)));
        assert!(history.can_go(false));
        history.visit(at(3, Some(30)));
        assert!(!history.can_go(false));
        assert_eq!(history.entries, [at(1, Some(10)), at(3, Some(30))]);
    }

    #[test]
    fn unreachable_entries_are_skipped_in_both_directions_and_history_is_bounded() {
        let mut history = History::default();
        for id in 0..3 {
            history.visit(at(id, Some(id as u64 + 1)));
        }
        assert_eq!(history.step(true), Some(at(1, Some(2))));
        history.unreachable(true);
        assert_eq!(history.step(true), Some(at(0, Some(1))));
        history.arrived(at(0, Some(1)));
        assert_eq!(history.step(false), Some(at(2, Some(3))));
        history.arrived(at(2, Some(3)));
        assert!(!history.can_go(false));

        history.visit(at(5, Some(5)));
        assert_eq!(history.step(false), None);
        assert_eq!(history.step(true), Some(at(2, Some(3))));
        history.arrived(at(2, Some(3)));
        assert_eq!(history.step(false), Some(at(5, Some(5))));
        history.unreachable(false);
        assert_eq!(history.entries.last(), Some(&at(2, Some(3))));
        assert!(!history.can_go(false));

        for id in 0..(History::LIMIT as i64 + 20) {
            history.visit(at(100 + id, Some(1)));
        }
        assert_eq!(history.entries.len(), History::LIMIT);
        assert_eq!(history.index, History::LIMIT - 1);
    }
}
