//! Present Moonframe's installed application menus in the Linux title bar.
mod panel;

use moonframe::{Data, HostView, gpui_kit::*};

pub struct Bar {
    shortcuts: Data,
    headings: Vec<SharedString>,
    open: Option<OpenMenu>,
    focus: FocusHandle,
    _keys: Subscription,
}

struct OpenMenu {
    heading: usize,
    panels: Vec<Page>,
    // Hover previews a child while arrow keys still navigate the parent.
    active: usize,
    return_focus: Option<FocusHandle>,
}

impl OpenMenu {
    fn new(heading: usize, menu: OwnedMenu, return_focus: Option<FocusHandle>) -> Self {
        Self {
            heading,
            panels: vec![Page::new(menu)],
            active: 0,
            return_focus,
        }
    }

    fn select(&mut self, depth: usize, index: usize, enter: bool) {
        let Some(page) = self.panels.get_mut(depth) else {
            return;
        };
        let Some(item) = page.menu.items.get(index) else {
            return;
        };
        self.active = depth;
        page.selected = enabled(item).then_some(index);
        let child = match item {
            OwnedMenuItem::Submenu(menu) if !menu.disabled => Some(menu.clone()),
            _ => None,
        };
        self.panels.truncate(depth + 1);
        if let Some(child) = child {
            let mut panel = Page::new(child);
            if enter {
                self.active += 1;
            } else {
                panel.selected = None;
            }
            self.panels.push(panel);
        }
    }

    fn step(&mut self, key: &str) {
        self.panels.truncate(self.active + 1);
        self.panels[self.active].step(key);
    }

    fn back(&mut self) {
        if self.panels.len() > 1 {
            self.panels.pop();
            self.active = self.panels.len() - 1;
        }
    }
}

struct Page {
    menu: OwnedMenu,
    selected: Option<usize>,
    scroll: ScrollHandle,
}

fn enabled(item: &OwnedMenuItem) -> bool {
    match item {
        OwnedMenuItem::Action { disabled, .. } => !disabled,
        OwnedMenuItem::Submenu(menu) => !menu.disabled,
        _ => false,
    }
}

impl Page {
    fn new(menu: OwnedMenu) -> Self {
        Self {
            selected: menu.items.iter().position(enabled),
            menu,
            scroll: ScrollHandle::new(),
        }
    }

    fn step(&mut self, key: &str) {
        let items = &self.menu.items;
        let mut indices = (0..items.len()).filter(|&i| enabled(&items[i]));
        self.selected = match (key, self.selected) {
            ("down", Some(current)) => indices
                .clone()
                .find(|&i| i > current)
                .or_else(|| indices.next()),
            ("up", Some(current)) => indices
                .clone()
                .rfind(|&i| i < current)
                .or_else(|| indices.next_back()),
            ("end" | "up", _) => indices.next_back(),
            _ => indices.next(),
        };
        if let Some(index) = self.selected {
            self.scroll.scroll_to_item(index);
        }
    }
}

impl HostView for Bar {
    fn set_props(&mut self, props: &Data, cx: &mut Context<Self>) {
        self.shortcuts = props.clone();
        self.headings = headings(cx);
    }
}

fn headings(cx: &App) -> Vec<SharedString> {
    cx.get_menus()
        .unwrap_or_default()
        .into_iter()
        .map(|menu| menu.name)
        .collect()
}

// Keep the title bar's window buttons accessible when the headings don't fit.
fn compact(window: &Window) -> bool {
    window.viewport_size().width < px(620.)
}

impl Bar {
    pub fn new(props: &Data, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let owner = window.window_handle();
        let view = cx.weak_entity();
        let focus = cx.focus_handle();
        let menu_focus = focus.clone();
        // Handle navigation before the shell's own bindings (including Escape).
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != owner || event.keystroke.modifiers != Modifiers::default()
            {
                return;
            }
            let key = event.keystroke.key.as_str();
            if key == "f10" || menu_focus.is_focused(window) {
                let _ = view.update(cx, |bar, cx| {
                    if key == "f10" && bar.open.is_none() {
                        bar.show(0, window, cx);
                    } else {
                        bar.key_down(key, window, cx);
                    }
                    cx.stop_propagation();
                });
            }
        });
        cx.observe_window_activation(window, |bar, window, cx| {
            if !window.is_window_active() {
                bar.close(window, cx);
            }
        })
        .detach();
        cx.observe_window_bounds(window, Self::close).detach();
        cx.on_blur(&focus, window, |bar, _, cx| {
            if bar.open.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        Self {
            shortcuts: props.clone(),
            headings: headings(cx),
            open: None,
            focus,
            _keys: keys,
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.open.take() {
            if let Some(focus) = open.return_focus {
                focus.focus(window, cx);
            } else {
                window.blur(cx);
            }
            cx.notify();
        }
    }

    fn show(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menus) = cx.get_menus() else { return };
        let return_focus = self
            .open
            .as_ref()
            .map_or_else(|| window.focused(cx), |open| open.return_focus.clone());
        let mut root = if compact(window) {
            OwnedMenu {
                name: "Menu".into(),
                disabled: false,
                items: menus.into_iter().map(OwnedMenuItem::Submenu).collect(),
            }
        } else if let Some(menu) = menus.into_iter().nth(index) {
            menu
        } else {
            return;
        };
        // Check Edit against the field that owned focus before opening the bar.
        validate(&mut root, return_focus.as_ref(), window, cx);
        self.open = Some(OpenMenu::new(index, root, return_focus));
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn choose(&mut self, depth: usize, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        let Some(item) = open
            .panels
            .get(depth)
            .and_then(|page| page.menu.items.get(index))
            .filter(|item| enabled(item))
        else {
            return;
        };
        match item {
            OwnedMenuItem::Submenu(_) => {
                open.select(depth, index, true);
                cx.notify();
            },
            OwnedMenuItem::Action { action, .. } => {
                let action = action.boxed_clone();
                self.close(window, cx);
                window.dispatch_action(action, cx);
            },
            _ => {},
        }
    }

    fn key_down(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        let depth = open.active;
        let page = &open.panels[depth];
        let selected = page.selected;
        match key {
            "left" | "escape" if open.panels.len() > 1 => {
                open.back();
                cx.notify();
            },
            "escape" | "f10" => self.close(window, cx),
            key @ ("up" | "down" | "home" | "end") => {
                open.step(key);
                cx.notify();
            },
            "right"
                if let Some(index) = selected
                    && matches!(page.menu.items[index], OwnedMenuItem::Submenu(_)) =>
            {
                self.choose(depth, index, window, cx);
            },
            key @ ("left" | "right") if !compact(window) && !self.headings.is_empty() => {
                let count = self.headings.len();
                let delta = if key == "left" { count - 1 } else { 1 };
                let next = (open.heading + delta) % count;
                self.show(next, window, cx);
            },
            "enter" | "space" if let Some(index) = selected => {
                self.choose(depth, index, window, cx)
            },
            _ => {},
        }
    }
}

fn validate(menu: &mut OwnedMenu, focus: Option<&FocusHandle>, window: &Window, cx: &mut App) {
    for item in &mut menu.items {
        match item {
            OwnedMenuItem::Action {
                action, disabled, ..
            } => {
                *disabled |= !focus
                    .is_some_and(|handle| window.is_action_available_in(action.as_ref(), handle))
                    && !cx.is_action_available(action.as_ref());
            },
            OwnedMenuItem::Submenu(child) => validate(child, focus, window, cx),
            _ => {},
        }
    }
}

#[cfg(test)]
mod tests {
    use {
        super::{OpenMenu, OwnedMenu, OwnedMenuItem, Page},
        moonframe::gpui_kit::NoAction,
    };

    fn command(disabled: bool) -> OwnedMenuItem {
        OwnedMenuItem::Action {
            name: "Command".into(),
            action: Box::new(NoAction),
            checked: false,
            disabled,
            os_action: None,
        }
    }

    fn menu(items: Vec<OwnedMenuItem>) -> OwnedMenu {
        OwnedMenu {
            name: "Menu".into(),
            disabled: false,
            items,
        }
    }

    #[test]
    fn navigation_skips_disabled_items_and_separators_in_both_directions() {
        let mut page = Page::new(menu(vec![
            command(true),
            command(false),
            OwnedMenuItem::Separator,
            OwnedMenuItem::Submenu(menu(vec![command(false)])),
            command(true),
        ]));
        assert_eq!(page.selected, Some(1));
        for (key, expected) in [
            ("up", 3),
            ("down", 1),
            ("end", 3),
            ("home", 1),
            ("down", 3),
            ("up", 1),
        ] {
            page.step(key);
            assert_eq!(page.selected, Some(expected));
        }
    }

    #[test]
    fn hovering_previews_siblings_without_moving_keyboard_focus() {
        let mut open = OpenMenu::new(
            0,
            menu(vec![
                OwnedMenuItem::Submenu(menu(vec![command(true), command(false)])),
                OwnedMenuItem::Submenu(menu(vec![command(false)])),
                command(false),
            ]),
            None,
        );
        open.select(0, 0, false);
        assert_eq!(open.panels.len(), 2);
        assert_eq!(open.active, 0);
        assert_eq!(open.panels[0].selected, Some(0));
        assert_eq!(open.panels[1].selected, None);

        open.select(0, 1, false);
        assert_eq!(open.panels.len(), 2);
        assert_eq!(open.panels[1].menu.items.len(), 1);
        open.step("down");
        assert_eq!(open.panels.len(), 1);
        assert_eq!(open.panels[0].selected, Some(2));
    }

    #[test]
    fn entering_and_leaving_nested_menus_preserves_the_path() {
        let nested = menu(vec![command(true), command(false)]);
        let parent = menu(vec![command(false), OwnedMenuItem::Submenu(nested)]);
        let mut open = OpenMenu::new(0, menu(vec![OwnedMenuItem::Submenu(parent)]), None);
        open.select(0, 0, true);
        open.select(1, 1, true);
        assert_eq!(open.panels.len(), 3);
        assert_eq!(open.active, 2);
        assert_eq!(open.panels[2].selected, Some(1));
        open.back();
        assert_eq!(open.active, 1);
        assert_eq!(open.panels[1].selected, Some(1));
        open.back();
        assert_eq!(open.panels.len(), 1);
        assert_eq!(open.panels[0].selected, Some(0));
    }

    #[test]
    fn no_selection_in_empty_or_unavailable_menu() {
        for items in [vec![], vec![command(true), OwnedMenuItem::Separator]] {
            let mut page = Page::new(menu(items));
            for key in ["down", "up", "home", "end"] {
                page.step(key);
                assert_eq!(page.selected, None);
            }
        }
    }
}
