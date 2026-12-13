//! In-window menu bar and scrollable dropdown, using Sheprd's Linux geometry.
use {
    super::{Bar, OpenMenu, compact},
    moonframe::{
        Data,
        gpui_kit::{accesskit::Toggled, prelude::*, *},
    },
};

const EDGE: Pixels = px(8.);
const ROW_HEIGHT: Pixels = px(27.);
const COMPACT_WIDTH: Pixels = px(132.);
const INSET: Pixels = px(6.); // panel border and padding

fn shortcut(
    key: Option<&Data>,
    action: &dyn Action,
    focus: Option<&FocusHandle>,
    window: &Window,
) -> String {
    let os = OperatingSystem::Linux;
    if let Some(key) = key
        .and_then(Data::as_str)
        .and_then(|s| Keystroke::parse_with_os(s, os).ok())
    {
        return key.unparse(os);
    }
    focus
        .and_then(|handle| window.highest_precedence_binding_for_action_in(action, handle))
        .or_else(|| {
            window.highest_precedence_binding_for_action_in_context(action, KeyContext::default())
        })
        .map(|binding| {
            binding
                .keystrokes()
                .iter()
                .map(|k| k.unparse(os))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

impl Bar {
    fn panel(
        &self,
        open: &OpenMenu,
        depth: usize,
        colors: &base::ColorTokens,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let page = &open.panels[depth];
        let viewport = window.viewport_size();
        let inset = window.client_inset().unwrap_or_default();
        let available = (viewport.width - (EDGE + inset) * 2.).max(px(0.));
        let width = match (compact(window), depth) {
            (true, 0) => COMPACT_WIDTH.min(available),
            (true, _) => (available - COMPACT_WIDTH).clamp(px(0.), px(380.)),
            _ => px(380.).min(available),
        };
        let keys = self.shortcuts.get(&page.menu.name);
        let mut rows = div()
            .id("menu-rows")
            .flex()
            .flex_col()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&page.scroll);
        for (index, item) in page.menu.items.iter().enumerate() {
            let (name, disabled, checked, detail) = match item {
                OwnedMenuItem::Separator => {
                    rows = rows.child(
                        div()
                            .flex_none()
                            .h(px(1.))
                            .my(px(4.))
                            .mx(EDGE)
                            .bg(colors.border),
                    );
                    continue;
                },
                OwnedMenuItem::Action {
                    name,
                    action,
                    checked,
                    disabled,
                    ..
                } => (
                    name.clone(),
                    *disabled,
                    *checked,
                    shortcut(
                        keys.and_then(|keys| keys.get(name)),
                        action.as_ref(),
                        open.return_focus.as_ref(),
                        window,
                    ),
                ),
                OwnedMenuItem::Submenu(menu) => {
                    (menu.name.to_string(), menu.disabled, false, "›".to_owned())
                },
                OwnedMenuItem::SystemMenu(menu) => {
                    (menu.name.to_string(), true, false, String::new())
                },
            };
            let expanded = page.selected == Some(index) && open.panels.len() > depth + 1;
            let row = div()
                .id(("menu-item", index))
                .role(if checked {
                    Role::MenuItemCheckBox
                } else {
                    Role::MenuItem
                })
                .aria_label(name.clone())
                .relative()
                .when(matches!(item, OwnedMenuItem::Submenu(_)), |row| row.aria_expanded(expanded))
                .when(checked, |row| row.aria_toggled(Toggled::True))
                .flex()
                .flex_none()
                .items_center()
                .gap(EDGE)
                .px(EDGE)
                .min_h(ROW_HEIGHT)
                .rounded(EDGE)
                .when(page.selected == Some(index), |row| {
                    row.bg(colors.muted).when(depth == open.active, |row| row.aria_active_descendant())
                })
                .when(disabled, |row| {
                    row.text_color(colors.muted_foreground)
                        .a11y_synthetic_children(|builder| builder.parent_node().set_disabled())
                })
                .on_hover(cx.listener(move |bar, hovered, window, cx| {
                    if *hovered && !window.last_input_was_keyboard() && let Some(open) = &mut bar.open {
                        open.select(depth, index, false);
                        cx.notify();
                    }
                }))
                .when(!disabled, |row| {
                    row.cursor_pointer()
                        .on_click(cx.listener(move |bar, _, window, cx| {
                            cx.stop_propagation();
                            bar.choose(depth, index, window, cx);
                        }))
                })
                .child(
                    div()
                        .flex_none()
                        .w(px(14.))
                        .child(if checked { "✓" } else { "" }),
                )
                .child(div().flex_1().min_w_0().whitespace_normal().child(name))
                // Keep room for the label in especially narrow flyouts.
                .when(width >= px(210.) || matches!(item, OwnedMenuItem::Submenu(_)), |row| {
                    row.child(div().flex_none().text_color(colors.muted_foreground).child(detail))
                })
                .when(expanded, |row| {
                    // Attach to the full panel width so GPUI can flip to the left
                    // at the window edge. Deferred children escape the scroll clip.
                    let target = Bounds::new(point(-INSET, px(0.)), size(width, ROW_HEIGHT));
                    row.child(deferred(
                        div().absolute().top_0().left_0().child(
                            anchored()
                                .position_mode(AnchoredPositionMode::Local)
                                .attach(target, Anchor::TopRight)
                                .offset(point(-px(1.), -INSET))
                                .snap_to_window_with_margin(EDGE)
                                .child(self.panel(open, depth + 1, colors, window, cx))
                        )
                    ).with_priority(depth + 2))
                });
            rows = rows.child(row);
        }
        div()
            .id(("application-menu-panel", depth))
            .role(Role::Menu)
            .aria_label(page.menu.name.clone())
            .when(depth == open.active, |panel| panel.track_focus(&self.focus))
            .w(width)
            .max_h((viewport.height - px(44.) - inset * 2.).max(px(0.)))
            .flex()
            .flex_col()
            .overflow_hidden()
            .p(px(5.))
            .bg(colors.background)
            .text_color(colors.foreground)
            .text_size(px(12.))
            .line_height(px(17.))
            .border_1()
            .border_color(colors.border)
            .rounded(px(12.))
            .shadow_lg()
            .occlude()
            .cursor_default()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(rows)
    }
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = base::Theme::global(cx).tokens.colors;
        let single = [SharedString::from("Menu")];
        let headings = if compact(window) {
            &single[..]
        } else {
            &self.headings
        };
        let size = window.viewport_size();
        div()
            .id("application-menu")
            .role(Role::MenuBar)
            .relative()
            .flex()
            .size_full()
            .items_center()
            .font_family("DejaVu Sans")
            .text_size(px(12.))
            .text_color(colors.foreground)
            .line_height(px(17.))
            .when(self.open.is_some(), |bar| {
                bar.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|bar, _, window, cx| bar.close(window, cx)),
                )
                .child(deferred(
                    div()
                        .absolute()
                        .top_full()
                        .left(-px(6.))
                        .w(size.width)
                        .h(size.height)
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|bar, _, window, cx| {
                                cx.stop_propagation();
                                bar.close(window, cx);
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|bar, _, window, cx| {
                                cx.stop_propagation();
                                bar.close(window, cx);
                            }),
                        )
                        .on_scroll(|_, _, cx| cx.stop_propagation()),
                ))
            })
            .children(headings.iter().enumerate().map(|(index, name)| {
                let open = self.open.as_ref().filter(|open| open.heading == index);
                div()
                    .id(index)
                    .role(Role::MenuItem)
                    .aria_label(name.clone())
                    .aria_expanded(open.is_some())
                    .relative()
                    .flex_none()
                    .flex()
                    .items_center()
                    .h_full()
                    .rounded(EDGE)
                    .cursor_pointer()
                    .hover(|style| style.bg(colors.muted))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |bar, _, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            if bar.open.as_ref().is_some_and(|open| open.heading == index) {
                                bar.close(window, cx);
                            } else {
                                bar.show(index, window, cx);
                            }
                        }),
                    )
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_hover(cx.listener(move |bar, hovered, window, cx| {
                        if *hovered && bar.open.as_ref().is_some_and(|open| open.heading != index) {
                            bar.show(index, window, cx);
                        }
                    }))
                    .child(div().px(px(10.)).child(name.clone()))
                    .when_some(open, |button, open| {
                        button.bg(colors.muted).child(
                            deferred(
                                div().absolute().top_full().left_0().child(
                                    anchored()
                                        .offset(point(px(0.), px(2.)))
                                        .snap_to_window_with_margin(EDGE)
                                        .child(self.panel(open, 0, &colors, window, cx)),
                                ),
                            )
                            .with_priority(1),
                        )
                    })
            }))
    }
}
