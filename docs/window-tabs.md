# Window tabs: the Moonframe change Moonmail needs

MailMate can open a mailbox in a new tab and show the macOS tab bar. Moonmail
does not have this yet. The pinned Moonframe (`7a87b15`) cannot open a main
window as a native tab, and its second windows cannot show a different
mailbox. Moonmail does not fake tabs with an in-window strip. This note
records what is missing and the smallest Moonframe change that would fix it.

## What exists

- GPUI (`gpui-pre` 0.3.12, in `Cargo.lock`) supports native macOS window
  tabs. `WindowOptions::tabbing_identifier` groups windows that share an
  identifier into one tabbed window. `Window::set_tabbing_identifier`,
  `tabbed_windows`, `merge_all_windows`, `move_tab_to_new_window`,
  `toggle_window_tab_overview`, and `SystemWindowTabController` cover the
  Window menu's tab commands.
- Moonframe can open more main windows: `moonframe::open_main_window` and the
  shell command `new-window` (`crates/moonframe/src/app/hub.rs`). Each window
  has its own copy of the Luau layout and shares the app's providers.

## What is missing

1. **No tabbing identifier.** Moonframe builds every main window's
   `WindowOptions` from `cli::framed(chrome)`, which never sets
   `tabbing_identifier`. AppKit therefore never groups Moonmail's windows into
   tabs, and View → Show Tab Bar does nothing useful.
2. **No new-tab command.** A shell can run `new-window`, but nothing opens a
   window as a tab of the front window.
3. **Provider state is per app, not per window.** A provider's
   `Handle::publish_json` goes to every window. Moonmail's `Mail` provider keeps
   one query, one selection, and one history. A second window or tab would
   mirror the first one's mailbox instead of showing its own.

## Proposed Moonframe change

1. **Opt-in native tabs.** Add `tabs = true` to a mod's `window` table. When it
   is set, give every main window (the first one and those from
   `open_main_window`) `tabbing_identifier: Some(app_id())`. AppKit then
   provides the tab bar, Show/Hide Tab Bar, Merge All Windows, and dragging a
   tab out to a new window.
2. **A `new-tab` shell command** (`command = "new-tab"`). It runs
   `open_main_window` and adds the new window as a tab of the front window. It
   can also take a message for the new window's mods, so that "Open mailbox in
   new tab" can name the mailbox.
3. **Window identity for providers.** Tell `Native::receive` which window sent
   a message (for example, a `window` id beside `from`). Add a
   `Handle::publish_json_to(window, value)` and a "window closed" event. A
   provider could then keep per-window state and publish one snapshot per
   window.

With these, Moonmail's change is contained. It would key its navigation
state (`MailQuery`, the selection, checked messages, reader, and `History`) by
window id, and add **Open in New Tab** to the sidebar and to the Window menu.
Archive, workers, and preferences stay shared.

Steps 1 and 2 alone would give real native tabs, but every tab would show the
same mailbox. That would look like tab support without being it, so Moonmail
waits for step 3.
