//! Present Moonframe's installed application menus in the Linux title bar.
use {
    moonframe::{
        Data, HostView,
        gpui_kit::{
            base::actions::{SelectLeft, SelectRight},
            component::{
                kbd::Kbd,
                menu::{PopupMenu, PopupMenuItem},
            },
            prelude::*,
            *,
        },
    },
    std::rc::Rc,
};

pub struct Bar {
    shortcuts: Rc<Data>,
    headings: Vec<SharedString>,
    open: Option<OpenMenu>,
    _keys: Subscription,
}

struct OpenMenu {
    index: usize,
    popup: Entity<PopupMenu>,
    focus: Option<FocusHandle>,
    _dismiss: Subscription,
}

impl HostView for Bar {
    fn set_props(&mut self, props: &Data, cx: &mut Context<Self>) {
        self.shortcuts = Rc::new(props.clone());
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
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() == owner
                && event.keystroke.key == "f10"
                && event.keystroke.modifiers == Modifiers::default()
            {
                let _ = view.update(cx, |bar, cx| {
                    if bar.open.is_some() {
                        bar.close(window, cx);
                    } else {
                        bar.show(0, window, cx);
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
        Self {
            shortcuts: Rc::new(props.clone()),
            headings: headings(cx),
            open: None,
            _keys: keys,
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.open.take() {
            if let Some(focus) = open.focus {
                focus.focus(window, cx);
            }
            cx.notify();
        }
    }

    fn show(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // Re-read check marks and action availability when opening. Edit targets
        // the original field even after moving between menus.
        let Some(menus) = cx.get_menus() else { return };
        let menu = if compact(window) {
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
        let focus = self
            .open
            .as_ref()
            .map_or_else(|| window.focused(cx), |open| open.focus.clone());
        let popup = PopupMenu::build(window, cx, |mut popup, window, cx| {
            if let Some(handle) = &focus {
                popup = popup.action_context(handle.clone());
            }
            populate(popup, menu, &self.shortcuts, focus.as_ref(), window, cx)
        });
        let dismiss = cx.subscribe(&popup, |bar, _, _: &DismissEvent, cx| {
            bar.open = None;
            cx.notify();
        });
        popup.focus_handle(cx).focus(window, cx);
        self.open = Some(OpenMenu {
            index,
            popup,
            focus,
            _dismiss: dismiss,
        });
        cx.notify();
    }

    fn step(&mut self, right: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = &self.open
            && !compact(window)
            && !self.headings.is_empty()
        {
            let n = self.headings.len();
            self.show((open.index + if right { 1 } else { n - 1 }) % n, window, cx);
        }
    }
}

fn menu_item(name: String, shortcut: Option<&Data>) -> PopupMenuItem {
    let Some(key) = shortcut
        .and_then(Data::as_str)
        .and_then(|key| Keystroke::parse_with_os(key, OperatingSystem::Linux).ok())
    else {
        return PopupMenuItem::new(name);
    };
    let label = SharedString::from(name);
    let hint = SharedString::from(Kbd::format(&key));
    PopupMenuItem::element(move |_, _| {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_between()
            .gap_6()
            .child(label.clone())
            .child(div().opacity(0.7).text_xs().child(hint.clone()))
    })
}

fn populate(
    mut popup: PopupMenu,
    menu: OwnedMenu,
    shortcuts: &Rc<Data>,
    focus: Option<&FocusHandle>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let keys = shortcuts.get(&menu.name);
    for item in menu.items {
        popup = match item {
            OwnedMenuItem::Separator => popup.separator(),
            OwnedMenuItem::Action {
                name,
                action,
                checked,
                disabled,
                ..
            } => {
                let available = focus
                    .is_some_and(|handle| window.is_action_available_in(action.as_ref(), handle))
                    || cx.is_action_available(action.as_ref());
                let shortcut = keys.and_then(|keys| keys.get(&name));
                popup.item(
                    menu_item(name, shortcut)
                        .action(action)
                        .checked(checked)
                        .disabled(disabled || !available),
                )
            },
            OwnedMenuItem::Submenu(menu) => {
                let focus = focus.cloned();
                let shortcuts = Rc::clone(shortcuts);
                popup.submenu(menu.name.clone(), window, cx, move |popup, window, cx| {
                    populate(popup, menu.clone(), &shortcuts, focus.as_ref(), window, cx)
                })
            },
            OwnedMenuItem::SystemMenu(_) => continue,
        };
    }
    popup
        .scrollable(true)
        .max_h((window.viewport_size().height - px(60.)).max(px(40.)))
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let single = [SharedString::from("Menu")];
        let headings = if compact(window) {
            &single[..]
        } else {
            &self.headings
        };
        let theme = base::Theme::global(cx);
        let hover = theme.tokens.colors.foreground.opacity(0.08);
        let active = theme.tokens.colors.foreground.opacity(0.15);
        div()
            .id("application-menu")
            .role(Role::MenuBar)
            .flex()
            .size_full()
            .items_center()
            .on_action(cx.listener(|bar, _: &SelectLeft, window, cx| bar.step(false, window, cx)))
            .on_action(cx.listener(|bar, _: &SelectRight, window, cx| bar.step(true, window, cx)))
            .children(headings.iter().enumerate().map(|(index, name)| {
                let open = self.open.as_ref().filter(|open| open.index == index);
                div()
                    .id(index)
                    .role(Role::MenuItem)
                    .aria_label(name.clone())
                    .aria_expanded(open.is_some())
                    .relative()
                    .flex_none()
                    .text_size(px(13.))
                    .px(px(9.))
                    .py(px(4.))
                    .rounded_md()
                    .hover(move |style| style.bg(hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |bar, _, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            if bar.open.as_ref().is_some_and(|open| open.index == index) {
                                bar.close(window, cx);
                            } else {
                                bar.show(index, window, cx);
                            }
                        }),
                    )
                    .on_hover(cx.listener(move |bar, hovered, window, cx| {
                        if *hovered && bar.open.as_ref().is_some_and(|open| open.index != index) {
                            bar.show(index, window, cx);
                        }
                    }))
                    .child(name.clone())
                    .when_some(open, |button, open| {
                        button.bg(active).child(deferred(
                            anchored()
                                .snap_to_window_with_margin(px(6.))
                                .child(div().top(px(5.)).child(open.popup.clone())),
                        ))
                    })
            }))
    }
}
