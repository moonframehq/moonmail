-- Mailbox views: Mailing Lists, the Empty Mailbox confirmation, and a
-- folder's color and symbol. Kept out of main.luau so the shell stays small.

local layout_button = use "layout-button"

local function heading(title, subtitle, ...)
	return ui.row { class = "drafts-heading", height = 48, shrink = false, align = "center",
		ui.text { title, class = "title" }, if subtitle then ui.text { subtitle, tone = "muted", size = "small" } else nil, ui.row { grow = true }, ... }
end

local function cell(text, width, heading_cell, tone, last)
	return ui.column { width = width, height = if heading_cell then 25 else nil, gap = "none", grow = width == nil, shrink = width == nil,
		justify = "center", class = if heading_cell then (if last then "mail-table-heading-cell mail-table-heading-last" else "mail-table-heading-cell") else "mail-table-cell",
		ui.text { text, truncate = true, tone = tone, weight = if heading_cell then "semibold" else "normal" },
	}
end

local function resolve_layout(props)
	return props.layout or ((props.mail or {}).preferences or {}).layout or "mail"
end

local function lists_view(props)
	local mail, row_height = props.mail, props.row_height or 22
	local layout = resolve_layout(props)
	local lists = mail.mailing_lists or {}
	return ui.column { grow = true, gap = "none",
		heading("Mailing Lists", tostring(#lists) .. " lists with live messages",
			layout_button { layout = layout, label = "Refresh", icon = "refresh-cw", msg = { action = "mailing_lists" }, to = "provider:mail" }),
		ui.row { height = 25, shrink = false, gap = "none", class = "mail-table-heading", cell("List", 260, true), cell("List-Id", nil, true), cell("Messages ↓", 90, true), cell("Unread", 80, true, nil, true) },
		if #lists > 0 then ui.list { id = "mailing-lists", count = #lists, row_height = row_height, grow = true,
			row = function(i)
				local list = lists[i]
				return ui.row { height = row_height, shrink = false, align = "center", gap = "none", class = if i % 2 == 0 then "mail-table-row mail-table-row-even" else "mail-table-row",
					tooltip = "Show all mail from " .. list.name, msg = { action = "search", value = 'list:"' .. list.list_id .. '"', scope = "all" },
					cell(list.name, 260, false), cell(list.list_id, nil, false, "muted"), cell(tostring(list.total), 90, false), cell(tostring(list.unread), 80, false, if list.unread > 0 then "accent" else "muted"),
				}
			end,
		} else ui.column { grow = true, padding = "large", align = "center", justify = "center", ui.text { "No mailing lists yet: messages with a List-Id header appear here", tone = "muted" } },
		ui.row { class = "mail-table-footer", height = 30, shrink = false, align = "center", ui.text { "Grouped by the List-Id header across all accounts · click a list to search it with list: · largest 200 shown", size = "small", tone = "muted" } },
	}
end

local function empty_view(props)
	local state, item = props.state, props.state.empty
	local layout = resolve_layout(props)
	local typed = state.empty_confirm or ""
	return ui.column { class = "form", grow = true,
		ui.text { "Empty “" .. item.name .. "”", class = "title" },
		ui.text { "Permanently delete every message in the last synced inventory of " .. item.name .. " (" .. tostring(item.total or 0) .. " messages)?" },
		ui.text { item.account .. " · This removes the server copies and cannot be undone. Mail that arrives after you confirm is kept, as is mail with a pending move.", tone = "muted" },
		ui.text { "Each message is deleted alone with UID EXPUNGE, so the server needs UIDPLUS; messages other apps marked deleted are not removed.", tone = "muted" },
		ui.text { "Type the folder name to confirm", weight = "semibold" },
		ui.input { id = "empty-mailbox-confirm", value = typed, placeholder = item.name, change = "empty-confirm" },
		ui.row {
			layout_button { layout = layout, variant = "ghost", label = "Cancel", msg = "organize" },
			layout_button { layout = layout, variant = "danger", icon = "trash-2", label = "Empty Mailbox", disabled = typed ~= item.name, msg = { confirm_empty_mailbox = true } },
		},
	}
end

local function style_view(props)
	local mail = props.mail
	local layout = resolve_layout(props)
	local id = mail.mailbox
	local folder
	for _, candidate in mail.mailboxes or {} do if candidate.id == id then folder = candidate end end
	if not folder then
		return ui.column { class = "form", grow = true, ui.text { "Select a folder in the sidebar first", tone = "muted" }, layout_button { layout = layout, compact = true, label = "Back to mail", msg = "mail" } }
	end
	local style = (mail.mailbox_styles or {})[tostring(id)] or {}
	local colors = { ui.row { width = 26, height = 26, shrink = false, align = "center", justify = "center", class = "mailbox-swatch", selected = style.color_name == nil, tooltip = "Default color",
		msg = { action = "mailbox_style", id = id, part = "color", value = "" }, to = "provider:mail", ui.icon { name = "rotate-ccw", style = { font_size = 12, color = "muted-foreground" } } } }
	for _, color in mail.mailbox_colors or {} do
		table.insert(colors, ui.row { width = 26, height = 26, shrink = false, align = "center", justify = "center", class = "mailbox-swatch", selected = style.color_name == color.name, tooltip = color.name,
			msg = { action = "mailbox_style", id = id, part = "color", value = color.name }, to = "provider:mail",
			ui.row { width = 18, height = 18, shrink = false, style = { background = color.hex, radius = 999 } } })
	end
	local symbols = { layout_button { layout = layout, compact = true, label = "Default", variant = if style.symbol == nil then "primary" else "ghost", msg = { action = "mailbox_style", id = id, part = "symbol", value = "" }, to = "provider:mail" } }
	for _, symbol in mail.mailbox_symbols or {} do
		table.insert(symbols, ui.row { width = 30, height = 28, shrink = false, align = "center", justify = "center", class = "mailbox-swatch", selected = style.symbol == symbol, tooltip = symbol,
			msg = { action = "mailbox_style", id = id, part = "symbol", value = symbol }, to = "provider:mail",
			ui.icon { name = symbol, style = { font_size = 15, color = style.color or "muted-foreground" } } })
	end
	return ui.column { class = "form", grow = true, scroll = true,
		ui.text { "Color & symbol", class = "title" },
		ui.text { folder.account .. " · " .. (if folder.name == "INBOX" then "Inbox" else folder.name), weight = "semibold" },
		ui.text { "How the sidebar draws this folder on this Mac. The server and other apps are not changed.", tone = "muted" },
		ui.text { "Color", weight = "semibold" }, ui.row { wrap = true, table.unpack(colors) },
		ui.text { "Symbol", weight = "semibold" }, ui.row { wrap = true, align = "center", table.unpack(symbols) },
		ui.row { layout_button { layout = layout, compact = true, label = "Back to mail", msg = "mail" } },
	}
end

local function build(props)
	if props.view == "lists" then return lists_view(props)
	elseif props.view == "empty" then return empty_view(props)
	else return style_view(props) end
end

return component { title = "Mailbox views", example = { view = "style", mail = {}, state = {} }, build = build }
