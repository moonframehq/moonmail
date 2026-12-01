//! Native GPUI virtualized message list (`ui.view { name = "mail-list" }`).
//!
//! Renders thousands of messages directly from an `Arc<NativeListData>` via
//! GPUI's `uniform_list` with zero JSON serialization, zero Luau table
//! marshaling on scroll, and lazy date formatting for visible rows only.

use {
    crate::date_format,
    moonframe::{
        Data, HostView, Messenger, ViewInit,
        gpui_kit::{
            component::{
                ActiveTheme as _, Icon as GpuiIcon,
                scroll::{Scrollbar, ScrollbarMode},
            },
            *,
        },
    },
    std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    },
};

const TABLE_ROW_HEIGHT: f32 = 22.0;
const CARD_ROW_HEIGHT: f32 = 50.0;

#[derive(Clone, Debug)]
pub enum NativeListRow {
    Message(NativeMessageRow),
    ThreadPager {
        id: u64,
        thread_more: bool,
        thread_cursor: u64,
    },
}

#[derive(Clone, Debug)]
pub struct NativeMessageRow {
    pub id: u64,
    pub sender: SharedString,
    pub subject: SharedString,
    pub recipients: SharedString,
    pub date: i64,
    pub unread: bool,
    pub starred: bool,
    pub attachments: bool,
    pub checked: bool,
    pub thread_count: u64,
    pub depth: u8,
    pub group: u64,
    pub branch: bool,
    pub expanded: bool,
}

#[derive(Clone, Debug, Default)]
pub struct NativeListData {
    pub revision: u64,
    pub key: String,
    pub rows: Vec<NativeListRow>,
    pub threaded: bool,
    pub date_ascending: bool,
    pub scroll_to_row: Option<usize>,
    pub scroll_seq: u64,
}

/// Shared zero-copy slot bridging `provider:mail` and [`MailListView`].
#[derive(Clone, Default)]
pub struct ListSlot {
    inner: Arc<Mutex<Arc<NativeListData>>>,
}

impl ListSlot {
    pub fn replace(&self, data: NativeListData) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Arc::new(data);
    }

    pub fn read(&self) -> Arc<NativeListData> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[derive(Clone, Debug)]
struct ColumnSpec {
    field: String,
    width: f32,
}

#[derive(Clone, Copy)]
struct Palette {
    bg: Rgba,
    stripe: Rgba,
    hover: Rgba,
    selection: Rgba,
    fg: Rgba,
    muted: Rgba,
    accent: Rgba,
    border: Rgba,
}

impl Palette {
    fn for_theme(dark: bool) -> Self {
        if dark {
            Self {
                bg: rgb(0x202020),
                stripe: rgb(0x282828),
                hover: rgb(0x363636),
                selection: rgb(0x2e5079),
                fg: rgb(0xededed),
                muted: rgb(0xa6a6aa),
                accent: rgb(0x529fff),
                border: rgb(0x454545),
            }
        } else {
            Self {
                bg: rgb(0xffffff),
                stripe: rgb(0xf3f3f5),
                hover: rgb(0xe5e5e7),
                selection: rgb(0xcce0f8),
                fg: rgb(0x202020),
                muted: rgb(0x6b6b70),
                accent: rgb(0x1473d3),
                border: rgb(0xc9c9cd),
            }
        }
    }
}

/// MailMate-style width-adaptive date formatting for a single visible row.
pub(crate) fn adaptive_date_parts(
    timestamp: i64,
    now: chrono::DateTime<chrono::FixedOffset>,
    width: f32,
    font_size: f32,
) -> (String, Option<String>) {
    let Some(fmt) = date_format::format_local(timestamp, now) else {
        return (String::new(), None);
    };
    let em = font_size.max(8.0);
    let chars = (width - 14.0) / (em * 0.62);
    if chars >= 25.0 {
        (fmt.full, Some(fmt.time))
    } else if chars >= 19.0 {
        (fmt.medium, Some(fmt.time))
    } else if chars >= 15.0 {
        (fmt.short, Some(fmt.time))
    } else if chars >= 11.0 {
        if let Some(rel) = fmt.relative {
            (rel, None)
        } else if chars >= 12.5 {
            (fmt.medium, None)
        } else {
            (fmt.short, None)
        }
    } else {
        (fmt.compact, None)
    }
}

pub struct MailListView {
    slot: ListSlot,
    messenger: Messenger,
    scroll_handle: UniformListScrollHandle,
    data: Arc<NativeListData>,
    visible_indices: Arc<Vec<usize>>,
    selected_id: Option<u64>,
    cards_mode: bool,
    related: bool,
    loading: bool,
    font_family: SharedString,
    font_size: f32,
    columns: Arc<Vec<ColumnSpec>>,
    opt_unread: Arc<HashMap<u64, bool>>,
    opt_starred: Arc<HashMap<u64, bool>>,
    opt_hidden_count: usize,
    last_revision: u64,
    last_key: String,
    last_count: usize,
    last_scroll_seq: u64,
}

impl MailListView {
    pub fn new(slot: ListSlot, init: &ViewInit) -> Self {
        let mut view = Self {
            slot,
            messenger: init.messenger(),
            scroll_handle: UniformListScrollHandle::new(),
            data: Arc::new(NativeListData::default()),
            visible_indices: Arc::new(Vec::new()),
            selected_id: None,
            cards_mode: false,
            related: false,
            loading: false,
            font_family: SharedString::from("JetBrains Mono"),
            font_size: 12.0,
            columns: Arc::new(default_columns()),
            opt_unread: Arc::new(HashMap::new()),
            opt_starred: Arc::new(HashMap::new()),
            opt_hidden_count: 0,
            last_revision: 0,
            last_key: String::new(),
            last_count: 0,
            last_scroll_seq: 0,
        };
        view.apply_props(init.props());
        view
    }

    fn is_near_bottom(&self) -> bool {
        let state = self.scroll_handle.0.borrow();
        let offset = state.base_handle.offset();
        let max = state.base_handle.max_offset();
        if max.y <= px(1.0) {
            return true;
        }
        -offset.y >= max.y - px(48.0)
    }

    fn apply_props(&mut self, props: &Data) {
        let revision = props
            .get("revision")
            .and_then(Data::as_i64)
            .unwrap_or_default() as u64;
        self.selected_id = props
            .get("selected")
            .and_then(Data::as_i64)
            .filter(|id| *id > 0)
            .map(|id| id as u64);
        self.cards_mode = props.get("mode").and_then(Data::as_str) == Some("cards");
        self.related = props
            .get("related")
            .and_then(Data::as_bool)
            .unwrap_or(false);
        self.loading = props
            .get("loading")
            .and_then(Data::as_bool)
            .unwrap_or(false);
        if let Some(family) = props
            .get("font_family")
            .and_then(Data::as_str)
            .filter(|s| !s.is_empty())
        {
            self.font_family = SharedString::from(family.to_owned());
        }
        if let Some(size) = props.get("font_size").and_then(Data::as_i64) {
            self.font_size = (size.clamp(8, 32)) as f32;
        }
        if let Some(Data::List(cols)) = props.get("columns") {
            let parsed: Vec<ColumnSpec> = cols
                .iter()
                .filter_map(|col| {
                    let field = col.get("field").and_then(Data::as_str)?.to_owned();
                    let width = col.get("width").and_then(Data::as_i64).unwrap_or(0) as f32;
                    Some(ColumnSpec { field, width })
                })
                .collect();
            if !parsed.is_empty() {
                self.columns = Arc::new(parsed);
            }
        }

        self.opt_unread = Arc::new(parse_bool_map(props.get("opt_unread")));
        self.opt_starred = Arc::new(parse_bool_map(props.get("opt_starred")));
        let hidden = parse_bool_map(props.get("opt_hidden"));

        let data_changed = revision != self.last_revision || self.data.revision != revision;
        if data_changed {
            self.data = self.slot.read();
            self.last_revision = self.data.revision;
        }
        if data_changed || hidden.len() != self.opt_hidden_count {
            self.opt_hidden_count = hidden.len();
            let indices: Vec<usize> = if hidden.is_empty() {
                (0..self.data.rows.len()).collect()
            } else {
                self.data
                    .rows
                    .iter()
                    .enumerate()
                    .filter_map(|(ix, row)| match row {
                        NativeListRow::Message(m) if hidden.get(&m.id) == Some(&true) => None,
                        _ => Some(ix),
                    })
                    .collect()
            };
            self.visible_indices = Arc::new(indices);
        }

        let count = self.visible_indices.len();
        let data = &self.data;
        if data.key != self.last_key {
            self.last_key = data.key.clone();
            self.last_scroll_seq = data.scroll_seq;
            self.last_count = count;
            if count > 0 {
                if data.date_ascending {
                    self.scroll_handle
                        .scroll_to_item_strict(count - 1, ScrollStrategy::Bottom);
                } else if let Some(row) = data.scroll_to_row
                    && row >= 1
                {
                    let ix = (row - 1).min(count - 1);
                    self.scroll_handle
                        .scroll_to_item_strict(ix, ScrollStrategy::Top);
                } else {
                    self.scroll_handle
                        .scroll_to_item_strict(0, ScrollStrategy::Top);
                }
            }
        } else {
            let was_near_bottom = self.is_near_bottom();
            if data.scroll_seq != self.last_scroll_seq {
                self.last_scroll_seq = data.scroll_seq;
                if count > 0
                    && let Some(row) = data.scroll_to_row
                    && row >= 1
                {
                    let ix = (row - 1).min(count - 1);
                    let strategy = if data.date_ascending && ix + 1 == count {
                        ScrollStrategy::Bottom
                    } else if ix == 0 {
                        ScrollStrategy::Top
                    } else {
                        ScrollStrategy::Nearest
                    };
                    self.scroll_handle.scroll_to_item(ix, strategy);
                }
            } else if data.date_ascending && count > self.last_count && was_near_bottom && count > 0
            {
                self.scroll_handle
                    .scroll_to_item_strict(count - 1, ScrollStrategy::Bottom);
            }
            self.last_count = count;
        }
    }
}

impl HostView for MailListView {
    fn set_props(&mut self, props: &Data, _: &mut Context<Self>) {
        self.apply_props(props);
    }
}

impl Render for MailListView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = cx.theme().is_dark();
        let palette = Palette::for_theme(dark);
        let count = self.visible_indices.len();

        if count == 0 {
            let empty_label = if self.loading {
                "Loading…"
            } else if self.related {
                "No related messages"
            } else {
                "No messages"
            };
            return div()
                .size_full()
                .bg(palette.bg)
                .flex()
                .items_center()
                .justify_center()
                .text_color(palette.muted)
                .text_size(px(self.font_size))
                .child(empty_label)
                .into_any_element();
        }

        let data = Arc::clone(&self.data);
        let visible_indices = Arc::clone(&self.visible_indices);
        let columns = Arc::clone(&self.columns);
        let opt_unread = Arc::clone(&self.opt_unread);
        let opt_starred = Arc::clone(&self.opt_starred);
        let messenger = self.messenger.clone();
        let selected_id = self.selected_id;
        let cards_mode = self.cards_mode;
        let related = self.related;
        let font_family = self.font_family.clone();
        let font_size = self.font_size;
        let row_height = (font_size + 10.0).max(TABLE_ROW_HEIGHT);
        let threaded = data.threaded && !related;
        let now = chrono::Local::now().fixed_offset();

        let disclosure_field = if columns.iter().any(|c| c.field == "sender") {
            "sender"
        } else {
            "subject"
        };

        let list_id = if related {
            "mail-related-uniform-list"
        } else {
            "mail-native-uniform-list"
        };
        let list = uniform_list(list_id, count, move |range, _, _| {
            let mut out = Vec::with_capacity(range.len());
            for vis_ix in range {
                let Some(&row_ix) = visible_indices.get(vis_ix) else {
                    continue;
                };
                let Some(row) = data.rows.get(row_ix) else {
                    continue;
                };
                if cards_mode && !related {
                    out.push(render_card_row(
                        vis_ix,
                        row,
                        selected_id,
                        threaded,
                        &opt_unread,
                        &opt_starred,
                        palette,
                        now,
                        &messenger,
                    ));
                } else {
                    out.push(render_table_row(
                        vis_ix,
                        row,
                        selected_id,
                        related,
                        threaded,
                        disclosure_field,
                        &columns,
                        &opt_unread,
                        &opt_starred,
                        palette,
                        &font_family,
                        font_size,
                        row_height,
                        now,
                        &messenger,
                    ));
                }
            }
            out
        })
        .track_scroll(&self.scroll_handle)
        .size_full();

        let scrollbar = Scrollbar::vertical(&self.scroll_handle)
            .mode(ScrollbarMode::Always)
            .styles(|styles| {
                styles
                    .thumb(|t| t.min_length(px(22.0)).radius(px(3.0)))
                    .thumb_hover(|t| t.min_length(px(22.0)).radius(px(4.0)))
                    .thumb_active(|t| t.min_length(px(22.0)).radius(px(4.0)))
            });

        div()
            .size_full()
            .relative()
            .bg(palette.bg)
            .child(list)
            .child(scrollbar)
            .into_any_element()
    }
}

#[allow(clippy::too_many_arguments)]
fn render_table_row(
    vis_ix: usize,
    row: &NativeListRow,
    selected_id: Option<u64>,
    related: bool,
    threaded: bool,
    disclosure_field: &str,
    columns: &[ColumnSpec],
    opt_unread: &HashMap<u64, bool>,
    opt_starred: &HashMap<u64, bool>,
    palette: Palette,
    font_family: &SharedString,
    font_size: f32,
    row_height: f32,
    now: chrono::DateTime<chrono::FixedOffset>,
    messenger: &Messenger,
) -> AnyElement {
    let base_bg = if vis_ix % 2 == 1 {
        palette.stripe
    } else {
        palette.bg
    };
    match row {
        NativeListRow::ThreadPager {
            id,
            thread_more,
            thread_cursor,
        } => {
            let msg_first = messenger.clone();
            let id_copy = *id;
            let cursor_copy = *thread_cursor;
            let mut el = div()
                .id(("mail-pager", vis_ix))
                .w_full()
                .h(px(row_height))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .bg(base_bg)
                .font_family(font_family.clone())
                .text_size(px(font_size))
                .child(div().w(px(74.0)).flex_shrink_0())
                .child(div().text_color(palette.muted).child("Replies"))
                .child(
                    div()
                        .id(("pager-first", vis_ix))
                        .cursor_pointer()
                        .text_color(palette.accent)
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            msg_first.send(Data::map([
                                ("action", Data::from("thread_first")),
                                ("id", Data::Integer(id_copy as i64)),
                                ("cursor", Data::Integer(cursor_copy as i64)),
                            ]));
                        })
                        .child("First"),
                );
            if *thread_more {
                let msg_next = messenger.clone();
                el = el.child(
                    div()
                        .id(("pager-next", vis_ix))
                        .cursor_pointer()
                        .text_color(palette.accent)
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            msg_next.send(Data::map([
                                ("action", Data::from("thread_next")),
                                ("id", Data::Integer(id_copy as i64)),
                                ("cursor", Data::Integer(cursor_copy as i64)),
                            ]));
                        })
                        .child("Next 100"),
                );
            } else {
                el = el.child(div().text_color(palette.muted).child("End of thread"));
            }
            el.into_any_element()
        },
        NativeListRow::Message(msg) => {
            let id = msg.id;
            let selected = selected_id == Some(id);
            let unread = opt_unread.get(&id).copied().unwrap_or(msg.unread);
            let starred = opt_starred.get(&id).copied().unwrap_or(msg.starred);
            let row_bg = if selected { palette.selection } else { base_bg };
            let hover_bg = if selected {
                palette.selection
            } else {
                palette.hover
            };

            let msg_select = messenger.clone();
            let row_id = if related {
                ("rel-row", vis_ix)
            } else {
                ("mail-row", vis_ix)
            };
            let click_action = if related { "related" } else { "select" };
            let mut row_el = div()
                .id(row_id)
                .w_full()
                .h(px(row_height))
                .flex()
                .flex_row()
                .items_center()
                .bg(row_bg)
                .hover(move |s| s.bg(hover_bg))
                .text_color(palette.fg)
                .font_family(font_family.clone())
                .text_size(px(font_size))
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                    msg_select.send(Data::map([
                        ("action", Data::from(click_action)),
                        ("id", Data::Integer(id as i64)),
                    ]));
                });

            if !related {
                let msg_check = messenger.clone();
                let check_cell = div()
                    .id(("chk", vis_ix))
                    .w(px(24.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(if msg.checked {
                        palette.accent
                    } else {
                        palette.muted
                    })
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        msg_check.send(Data::map([
                            ("action", Data::from("toggle_selection")),
                            ("id", Data::Integer(id as i64)),
                        ]));
                    })
                    .child(if msg.checked { "☑" } else { "□" });

                let unread_cell = div()
                    .w(px(24.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(palette.accent)
                    .child(if unread { "●" } else { "" });

                let star_cell = div()
                    .w(px(24.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(palette.fg)
                    .child(if starred { "⚑" } else { "" });

                let attach_cell = div()
                    .w(px(22.0))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(palette.muted)
                    .children(msg.attachments.then(|| {
                        GpuiIcon::default()
                            .path("icons/paperclip.svg")
                            .size(px(12.0))
                            .text_color(palette.muted)
                    }));

                row_el = row_el
                    .child(check_cell)
                    .child(unread_cell)
                    .child(star_cell)
                    .child(attach_cell);
            }

            for col in columns {
                let cell = if col.field == "date" {
                    let w = if col.width > 0.0 { col.width } else { 156.0 };
                    let (left, right) = adaptive_date_parts(msg.date, now, w, font_size);
                    let mut date_el = div()
                        .w(px(w))
                        .h_full()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .px(px(7.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().flex_1().min_w_0().truncate().child(left));
                    if let Some(time) = right {
                        date_el = date_el.child(div().flex_shrink_0().child(time));
                    }
                    date_el.into_any_element()
                } else {
                    let text: SharedString = match col.field.as_str() {
                        "sender" => msg.sender.clone(),
                        "subject" => {
                            if threaded && msg.thread_count > 1 {
                                SharedString::from(format!(
                                    "{}  ({})",
                                    msg.subject, msg.thread_count
                                ))
                            } else {
                                msg.subject.clone()
                            }
                        },
                        "recipients" => msg.recipients.clone(),
                        _ => SharedString::default(),
                    };
                    let is_flex = col.width <= 0.0;
                    if threaded && col.field == disclosure_field {
                        let indent = 20.0 + f32::from(msg.depth.min(5)) * 14.0;
                        let show_chevron = msg.branch || msg.thread_count > 1;
                        let mut container = div()
                            .h_full()
                            .overflow_hidden()
                            .flex()
                            .flex_row()
                            .items_center();
                        container = if is_flex {
                            container.flex_1().min_w_0()
                        } else {
                            container.w(px(col.width)).flex_shrink_0()
                        };
                        let mut chevron_wrap = div()
                            .w(px(indent))
                            .h_full()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_end();
                        if show_chevron {
                            let msg_exp = messenger.clone();
                            let branch = msg.branch;
                            let group = msg.group;
                            let expanded = msg.expanded;
                            chevron_wrap = chevron_wrap.child(
                                div()
                                    .id(("disc", vis_ix))
                                    .w(px(20.0))
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        cx.stop_propagation();
                                        msg_exp.send(Data::map([
                                            (
                                                "action",
                                                Data::from(if branch {
                                                    "thread_branch"
                                                } else {
                                                    "expand"
                                                }),
                                            ),
                                            ("group", Data::Integer(group as i64)),
                                            ("id", Data::Integer(id as i64)),
                                        ]));
                                    })
                                    .child(
                                        GpuiIcon::default()
                                            .path(if expanded {
                                                "icons/chevron-down.svg"
                                            } else {
                                                "icons/chevron-right.svg"
                                            })
                                            .size(px(12.0))
                                            .text_color(palette.muted),
                                    ),
                            );
                        }
                        container
                            .child(chevron_wrap)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .overflow_hidden()
                                    .px(px(7.0))
                                    .flex()
                                    .items_center()
                                    .child(div().w_full().min_w_0().truncate().child(text)),
                            )
                            .into_any_element()
                    } else {
                        let mut cell_el = div()
                            .h_full()
                            .overflow_hidden()
                            .px(px(7.0))
                            .flex()
                            .items_center()
                            .child(div().w_full().min_w_0().truncate().child(text));
                        cell_el = if is_flex {
                            cell_el.flex_1().min_w_0()
                        } else {
                            cell_el.w(px(col.width)).flex_shrink_0()
                        };
                        cell_el.into_any_element()
                    }
                };
                row_el = row_el.child(cell);
            }

            row_el.into_any_element()
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn render_card_row(
    vis_ix: usize,
    row: &NativeListRow,
    selected_id: Option<u64>,
    threaded: bool,
    opt_unread: &HashMap<u64, bool>,
    opt_starred: &HashMap<u64, bool>,
    palette: Palette,
    now: chrono::DateTime<chrono::FixedOffset>,
    messenger: &Messenger,
) -> AnyElement {
    match row {
        NativeListRow::ThreadPager {
            id,
            thread_more,
            thread_cursor,
        } => {
            let msg_first = messenger.clone();
            let id_copy = *id;
            let cursor_copy = *thread_cursor;
            let mut el = div()
                .id(("card-pager", vis_ix))
                .w_full()
                .h(px(CARD_ROW_HEIGHT))
                .px(px(12.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .bg(palette.bg)
                .border_b_1()
                .border_color(palette.border)
                .child(div().text_color(palette.muted).child("Replies"))
                .child(
                    div()
                        .id(("card-pager-first", vis_ix))
                        .cursor_pointer()
                        .text_color(palette.accent)
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            msg_first.send(Data::map([
                                ("action", Data::from("thread_first")),
                                ("id", Data::Integer(id_copy as i64)),
                                ("cursor", Data::Integer(cursor_copy as i64)),
                            ]));
                        })
                        .child("First"),
                );
            if *thread_more {
                let msg_next = messenger.clone();
                el = el.child(
                    div()
                        .id(("card-pager-next", vis_ix))
                        .cursor_pointer()
                        .text_color(palette.accent)
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            cx.stop_propagation();
                            msg_next.send(Data::map([
                                ("action", Data::from("thread_next")),
                                ("id", Data::Integer(id_copy as i64)),
                                ("cursor", Data::Integer(cursor_copy as i64)),
                            ]));
                        })
                        .child("Next 100"),
                );
            }
            el.into_any_element()
        },
        NativeListRow::Message(msg) => {
            let id = msg.id;
            let selected = selected_id == Some(id);
            let unread = opt_unread.get(&id).copied().unwrap_or(msg.unread);
            let starred = opt_starred.get(&id).copied().unwrap_or(msg.starred);
            let row_bg = if selected {
                palette.selection
            } else {
                palette.bg
            };
            let hover_bg = if selected {
                palette.selection
            } else {
                palette.hover
            };
            let date = date_format::format_local(msg.date, now)
                .map(|f| f.compact)
                .unwrap_or_default();
            let subject: SharedString = if threaded && msg.thread_count > 1 {
                SharedString::from(format!("{}  ({})", msg.subject, msg.thread_count))
            } else {
                msg.subject.clone()
            };
            let msg_select = messenger.clone();
            div()
                .id(("mail-card", vis_ix))
                .w_full()
                .h(px(CARD_ROW_HEIGHT))
                .px(px(12.0))
                .py(px(6.0))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(2.0))
                .bg(row_bg)
                .hover(move |s| s.bg(hover_bg))
                .border_b_1()
                .border_color(palette.border)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                    msg_select.send(Data::map([
                        ("action", Data::from("select")),
                        ("id", Data::Integer(id as i64)),
                    ]));
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(if unread {
                            div()
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(palette.accent)
                        } else {
                            div().w(px(7.0)).flex_shrink_0()
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.0))
                                .text_color(palette.fg)
                                .font_weight(if unread {
                                    FontWeight::BOLD
                                } else {
                                    FontWeight::SEMIBOLD
                                })
                                .child(msg.sender.clone()),
                        )
                        .children(msg.attachments.then(|| {
                            GpuiIcon::default()
                                .path("icons/paperclip.svg")
                                .size(px(11.0))
                                .text_color(palette.muted)
                        }))
                        .children(starred.then(|| {
                            GpuiIcon::default()
                                .path("icons/flag.svg")
                                .size(px(11.0))
                                .text_color(rgb(0xf59e0b))
                        }))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .text_color(palette.muted)
                                .child(date),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .pl(px(13.0))
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(if unread { palette.fg } else { palette.muted })
                        .child(subject),
                )
                .into_any_element()
        },
    }
}

fn default_columns() -> Vec<ColumnSpec> {
    vec![
        ColumnSpec {
            field: "sender".into(),
            width: 220.0,
        },
        ColumnSpec {
            field: "subject".into(),
            width: 0.0,
        },
        ColumnSpec {
            field: "date".into(),
            width: 156.0,
        },
    ]
}

fn parse_bool_map(value: Option<&Data>) -> HashMap<u64, bool> {
    let mut out = HashMap::new();
    if let Some(Data::Map(entries)) = value {
        for (k, v) in entries {
            if let (Ok(id), Some(flag)) = (k.parse::<u64>(), v.as_bool()) {
                out.insert(id, flag);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use {
        super::adaptive_date_parts,
        anyhow::{Context, Result},
        chrono::{FixedOffset, TimeZone},
    };

    #[test]
    fn native_list_adaptive_date_scales_across_widths() -> Result<()> {
        let tz = FixedOffset::west_opt(8 * 3600).context("valid tz")?;
        let now = tz
            .with_ymd_and_hms(2026, 11, 29, 20, 0, 0)
            .single()
            .context("valid now")?;
        let ts = tz
            .with_ymd_and_hms(2026, 10, 26, 8, 44, 0)
            .single()
            .context("valid ts")?
            .timestamp();

        let (wide_l, wide_r) = adaptive_date_parts(ts, now, 220.0, 12.0);
        assert!(wide_l.contains("October"), "wide: {wide_l}");
        assert!(wide_r.is_some());

        let (med_l, med_r) = adaptive_date_parts(ts, now, 156.0, 12.0);
        assert!(med_l.contains("Oct"), "medium: {med_l}");
        assert!(med_r.is_some());

        let (narrow_l, narrow_r) = adaptive_date_parts(ts, now, 136.0, 12.0);
        assert!(narrow_l.contains('/'), "narrow: {narrow_l}");
        assert!(narrow_r.is_some());

        let (compact_l, compact_r) = adaptive_date_parts(ts, now, 80.0, 12.0);
        assert!(compact_l.contains('/'), "compact: {compact_l}");
        assert!(compact_r.is_none());
        Ok(())
    }
}
