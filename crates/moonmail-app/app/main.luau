local scramble_view = use "scramble-view"
local function action(label, name, extra)
	local msg = extra or {}
	msg.action = name
	return ui.button { label = label, small = true, msg = msg, to = "provider:mail" }
end

local ROW = 22
local calendars = use "calendars"
local calendar_switch = use "segmented"
local activity_bar = use "activity-bar"
local mailbox_chooser = use "mailbox-chooser"
local folder_manager = use "folder-manager"
local tags = use "keyword-manager"
local entry_rules = use "entry-rules"
local search_partitions = use "search-partitions"
local mailbox_views = use "mailbox-views"
local mail_toolbar = use "mail-toolbar"
local toolbar_editor = use "toolbar-editor"
local security_notice = use "security-notice"
local DEFAULT_COLUMNS = { { field = "sender", width = 220, visible = true }, { field = "subject", width = 0, visible = true }, { field = "date", width = 156, visible = true } }
local COLUMN_LABELS = { sender = "From", subject = "Subject", date = "Date", recipients = "To" }
local COLUMN_DEFAULTS = { sender = 220, date = 156, recipients = 220 }
local RELATED_DATE_DEFAULT = 106
local MIN_COL_WIDTH = 64
local MAX_COL_WIDTH = 520
local MAX_FIXED_TOTAL = 1200
local HANDLE_W = 5

local function effective_col_width(field, base_width, related, state, mail)
	if state and state.col_drag and state.col_drag.related == related and state.col_drag.field == field then
		return state.col_drag.width
	end
	if related then
		return (state and state.related_date_width) or RELATED_DATE_DEFAULT
	end
	if state and state.col_pending and state.col_pending.field == field and state.col_pending.base == mail.columns_key then
		return state.col_pending.width
	end
	return base_width
end

local function columns(mail, related, state)
	if related then
		return {
			{ field = "subject", width = 0 },
			{ field = "date", width = effective_col_width("date", RELATED_DATE_DEFAULT, true, state, mail) },
		}
	end
	local visible = {}
	for _, column in (mail.preferences or {}).columns or DEFAULT_COLUMNS do
		if column.visible then
			local width = if column.field == "subject" then 0 else effective_col_width(column.field, column.width, false, state, mail)
			table.insert(visible, { field = column.field, width = width, visible = true })
		end
	end
	return visible
end

local function cell(text, width, is_heading, tone, last, extra_class)
	local cls = if is_heading then (if last then "mail-table-heading-cell mail-table-heading-last" else "mail-table-heading-cell") else "mail-table-cell"
	if extra_class then cls ..= " " .. extra_class end
	return ui.column {
		width = width,
		gap = "none",
		grow = width == nil,
		shrink = width == nil,
		justify = "center",
		class = cls,
		ui.text { text, truncate = true, tone = tone, weight = if is_heading then "semibold" else "normal" },
	}
end

local function adaptive_date_parts(mail, width, font_size, related)
	local fmt = mail.date_fmt
	if not fmt then
		return string.sub(mail.date_label or "", 6, if related then 16 else 22), nil
	end
	local w = width or 156
	local em = math.max(font_size or 12, 8)
	local chars = (w - 14) / (em * 0.62)
	if chars >= 25 then
		return fmt.full, fmt.time
	elseif chars >= 19 then
		return fmt.medium, fmt.time
	elseif chars >= 15 then
		return fmt.short, fmt.time
	elseif chars >= 11 then
		if fmt.relative then return fmt.relative, nil end
		if chars >= 12.5 then return fmt.medium, nil end
		return fmt.short, nil
	else
		return fmt.compact, nil
	end
end

local function date_cell(mail, width, font_size, related)
	local left, right = adaptive_date_parts(mail, width, font_size, related)
	if not right then
		return cell(left, width, false)
	end
	return ui.row {
		width = width,
		shrink = false,
		align = "center",
		gap = "small",
		class = "mail-table-cell",
		ui.column { grow = true, shrink = true, ui.text { left, truncate = true } },
		ui.text { right },
	}
end

local function heading(label, width, field, related, state, mail, extra_class)
	local opt = state and state.optimistic
	local mail_seq = mail.snapshot_seq or 0
	local sort_pending = opt ~= nil and (if related then mail_seq <= (opt.related_sort_seq or -1) else mail_seq <= (opt.sort_seq or -1))
	local sorted = if sort_pending then (if related then opt.related_sort_field else opt.sort_field)
		elseif related then mail.related_sort
		else mail.sort or "date"
	local ascending = if sort_pending then (if related then opt.related_sort_ascending else opt.sort_ascending)
		elseif related then mail.related_ascending
		else mail.ascending
	local cls = "mail-table-heading-cell"
	if extra_class then cls ..= " " .. extra_class end
	return ui.row {
		width = width,
		grow = width == nil,
		shrink = width == nil,
		align = "center",
		gap = "none",
		class = cls,
		msg = if related then { action = "related_sort", field = field, anchor = mail.anchor } else { action = "sort", field = field },
		ui.column { grow = true, shrink = true, ui.text { if sort_pending and sorted == field then label .. " · Sorting…" else label, truncate = true, weight = "semibold" } },
		if sorted == field then ui.icon { name = if ascending then "chevron-up" else "chevron-down", size = "small" } else nil,
	}
end

local function col_handle(field, width, sign, related, active, base, other_fixed)
	return ui.row {
		width = HANDLE_W,
		shrink = false,
		justify = "center",
		class = if active then "mail-col-handle mail-col-handle-active" else "mail-col-handle",
		cursor = "col-resize",
		pointer = {
			col_resize = field,
			start = width,
			sign = sign,
			related = related,
			base = base,
			other_fixed = other_fixed,
		},
		ui.column { width = 1, shrink = false, class = "mail-col-handle-line" },
	}
end

local function table_header(related, state, mail)
	local headings = {}
	local layout = columns(mail, related, state)
	local subject_idx = #layout + 1
	local total_fixed = 0
	for index, column in layout do
		if column.field == "subject" then
			subject_idx = index
		else
			total_fixed += column.width
		end
	end
	local drag = state and state.col_drag
	local base = mail.columns_key or ""
	for index, column in layout do
		local is_subject = column.field == "subject"
		local before_subject = index < subject_idx
		local after_subject = index > subject_idx
		local active = drag ~= nil and drag.related == related and drag.field == column.field
		local other_fixed = total_fixed - column.width
		local inner_width = if is_subject then nil else math.max(1, column.width - HANDLE_W)
		local extra_class = if is_subject then "mail-table-heading-no-border"
			elseif before_subject then "mail-table-heading-trim-right"
			else "mail-table-heading-trim-left"
		local node = if column.field == "recipients" then cell("To", inner_width, true, nil, false, extra_class)
			else heading(COLUMN_LABELS[column.field], inner_width, column.field, related, state, mail, extra_class)
		if after_subject then
			table.insert(headings, col_handle(column.field, column.width, -1, related, active, base, other_fixed))
			table.insert(headings, node)
		elseif before_subject then
			table.insert(headings, node)
			table.insert(headings, col_handle(column.field, column.width, 1, related, active, base, other_fixed))
		else
			table.insert(headings, node)
		end
	end
	return ui.row { height = 25, shrink = false, gap = "none", class = "mail-table-heading",
		if not related then cell("✓", 24, true) else nil,
		if not related then cell("●", 24, true) else nil,
		if not related then cell("⚑", 24, true) else nil,
		if not related then ui.row { width = 22, shrink = false, align = "center", justify = "center", class = "mail-table-heading-cell", tooltip = "Attachments", ui.icon { name = "paperclip", size = "small" } } else nil,
		table.unpack(headings),
	}
end

local function first_sync_prompt(mail, sync)
	if not mail.account or #(mail.mailboxes or {}) > 0 then return nil end
	local paused = (mail.preferences or {}).sync_paused
	local schedule = (sync and sync.sync_schedule) or mail.sync_schedule
	if not paused and schedule ~= "Manual" then return nil end
	return ui.column { grow = true, padding = "large", justify = "center", align = "center",
		ui.text { if paused then "Sync is paused" else "Ready for your first sync", tone = "muted" },
		action(if paused then "Resume sync" else "Sync now", "sync"),
	}
end

local function thread_disclosure(mail)
	if not mail.branch and (mail.thread_count or 1) <= 1 then return nil end
	return ui.row { width = 20, height = ROW, align = "center", justify = "center", tooltip = if mail.expanded then "Collapse replies" else "Expand replies",
		msg = { action = if mail.branch then "thread_branch" else "expand", group = mail.group, id = mail.id }, to = "provider:mail",
		ui.icon { name = if mail.expanded then "chevron-down" else "chevron-right", size = "small" } }
end

local function rows(messages, selected_id, related, key, threaded, layout, outgoing, font_size, scroll_to, track_range, loading)
	local items = messages or {}
	if #items == 0 then
		return ui.column { grow = true, padding = "large", justify = "center", align = "center",
			ui.text { if loading then "Loading…" elseif related then "No related messages" else "No messages", tone = "muted" },
		}
	end
	return ui.list {
		id = (if related then "related-" else "messages-") .. key,
		count = #items, row_height = ROW, grow = true,
		scroll_to = scroll_to,
		range = if track_range then { list_range = true } else nil,
		row = function(i)
			local mail = items[i]
			if mail.thread_pager then
				return ui.row { key = "pager-" .. tostring(mail.id), height = ROW, shrink = false, gap = "normal", align = "center", padding = "none", class = "mail-table-row",
					ui.column { width = 74 }, ui.text { "Replies", tone = "muted" },
					ui.row { height = ROW, msg = { action = "thread_first", id = mail.id, cursor = mail.thread_cursor }, to = "provider:mail", ui.text { "First", tone = "accent" } },
					if mail.thread_more then ui.row { height = ROW, msg = { action = "thread_next", id = mail.id, cursor = mail.thread_cursor }, to = "provider:mail", ui.text { "Next 100", tone = "accent" } } else ui.text { "End of thread", tone = "muted" },
				}
			end
			local cells = {}
			local disclosure = "subject"
			for _, column in layout do if column.field == "sender" then disclosure = "sender" end end
			for _, column in layout do
				local width = if column.width == 0 then nil else column.width
				if column.field == "date" then
					table.insert(cells, date_cell(mail, width, font_size, related))
				else
					local value = mail[column.field] or ""
					if column.field == "subject" and threaded and (mail.thread_count or 1) > 1 then value ..= "  (" .. tostring(mail.thread_count) .. ")" end
					if not related and threaded and column.field == disclosure then
						table.insert(cells, ui.row {
							width = width,
							grow = width == nil,
							shrink = width == nil,
							align = "center",
							gap = "none",
							class = "mail-table-cell",
							style = { padding = 0 },
							ui.row { width = 20 + math.min(mail.depth or 0, 5) * 14, shrink = false, justify = "end", align = "center",
								thread_disclosure(mail),
							},
							cell(value, nil, false),
						})
					else
						table.insert(cells, cell(value, width, false))
					end
				end
			end
			return ui.row {
				key = tostring(mail.id),
				height = ROW, shrink = false, gap = "none", padding = "none",
				class = if i % 2 == 0 then "mail-table-row mail-table-row-even" else "mail-table-row",
				selected = selected_id == mail.id,
				msg = { action = if outgoing then "outbox_select" elseif related then "related" else "select", id = mail.id },
				if not related and not outgoing then ui.row { width = 24, shrink = false, align = "center", justify = "center", msg = { action = "toggle_selection", id = mail.id }, tooltip = "Select this message for a bulk move (a thread row selects only its representative)", ui.text { if mail.checked then "☑" else "□", tone = if mail.checked then "accent" else "muted" } } else nil,
				if not related and not outgoing then cell(if mail.unread then "●" else "", 24, false, "accent") else nil,
				if not related and not outgoing then cell(if mail.starred then "⚑" else "", 24, false) else nil,
				if not related and not outgoing then ui.row { width = 22, shrink = false, align = "center", justify = "center", if mail.attachments then ui.icon { name = "paperclip", size = "small", tone = "muted" } else nil } else nil,
				table.unpack(cells),
			}
		end,
	}
end

local function mail_app_rows(messages, selected_id, key, threaded, outgoing, list_font_size, scroll_to, track_range)
	local items = messages or {}
	if #items == 0 then
		return ui.column { grow = true, padding = "large", justify = "center", align = "center",
			ui.text { "No messages", tone = "muted" },
		}
	end
	local font_size = list_font_size or 12
	local card_height = math.max(50, font_size * 4 + 2)
	local sender_size = font_size + 1
	local meta_size = math.max(10, font_size - 1)
	return ui.list {
		id = "mail-cards-" .. key,
		count = #items, row_height = card_height, grow = true,
		scroll_to = scroll_to,
		range = if track_range then { list_range = true } else nil,
		row = function(i)
			local mail = items[i]
			if mail.thread_pager then
				return ui.row { key = "pager-" .. tostring(mail.id), height = card_height, shrink = false, gap = "normal", align = "center", class = "mail-card-row",
					ui.text { "Replies", tone = "muted" },
					ui.row { msg = { action = "thread_first", id = mail.id, cursor = mail.thread_cursor }, to = "provider:mail", ui.text { "First", tone = "accent" } },
					if mail.thread_more then ui.row { msg = { action = "thread_next", id = mail.id, cursor = mail.thread_cursor }, to = "provider:mail", ui.text { "Next 100", tone = "accent" } } else ui.text { "End of thread", tone = "muted" },
				}
			end
			local subject = mail.subject or ""
			if threaded and (mail.thread_count or 1) > 1 then subject ..= "  (" .. tostring(mail.thread_count) .. ")" end
			local date = if mail.date_fmt then mail.date_fmt.compact else string.sub(mail.date_label or "", 6, 16)
			local thread_width = if threaded then 20 + math.min(mail.depth or 0, 5) * 12 else 0
			local marker_width = if mail.checked then 14 else 7
			local subject_pad = marker_width + 6 + (if threaded then thread_width + 6 else 0)
			return ui.column { key = tostring(mail.id), height = card_height, shrink = false, justify = "center", class = "mail-card-row", selected = selected_id == mail.id,
				msg = { action = if outgoing then "outbox_select" else "select", id = mail.id },
				ui.row { align = "center", shrink = false, style = { gap = 6 },
					if threaded then ui.row { width = thread_width, shrink = false, justify = "end", align = "center", thread_disclosure(mail) } else nil,
					if mail.checked then ui.row { width = marker_width, shrink = false, align = "center", justify = "center", msg = { action = "toggle_selection", id = mail.id }, tooltip = "Uncheck message", ui.text { "☑", tone = "accent", style = { font_size = meta_size } } }
					elseif mail.unread then ui.row { width = marker_width, height = 7, shrink = false, style = { background = "accent", radius = 999 } }
					else ui.row { width = marker_width, shrink = false },
					ui.column { grow = true, ui.text { mail.sender or "", truncate = true, style = { font_size = sender_size, weight = if mail.unread then "bold" else "semibold" } } },
					if mail.attachments then ui.icon { name = "paperclip", style = { font_size = meta_size, color = "muted-foreground" } } else nil,
					if mail.starred then ui.icon { name = "flag", style = { font_size = meta_size, color = "#f59e0b" } } else nil,
					if outgoing then ui.text { mail.delivery, size = "small", tone = "muted" } else nil,
					ui.text { date, style = { font_size = meta_size, color = "muted-foreground" } },
				},
				ui.row { align = "center", shrink = false, style = { gap = 6, padding = { 0, 0, 0, subject_pad } },
					ui.column { grow = true, ui.text { subject, truncate = true, style = { font_size = font_size, color = if mail.unread then "foreground" else "muted-foreground" } } },
				},
			}
		end,
	}
end

local function left_list_header(state, mail, outgoing)
	if outgoing then
		return ui.row { height = 25, shrink = false, align = "center", class = "mail-list-header",
			ui.text { "Queued & Sent", size = "small", weight = "semibold", tone = "muted" },
		}
	end
	local opt = state and state.optimistic
	local mail_seq = mail.snapshot_seq or 0
	local sort_pending = opt ~= nil and mail_seq <= (opt.sort_seq or -1)
	local sorted = if sort_pending then opt.sort_field else mail.sort or "date"
	local ascending = if sort_pending then opt.sort_ascending == true else mail.ascending == true
	local buttons = {}
	for _, option in { { "date", "Date" }, { "sender", "From" }, { "subject", "Subject" } } do
		local active = sorted == option[1]
		table.insert(buttons, ui.row {
			height = 19, shrink = false, align = "center", class = "mail-sort-pill", selected = active,
			tooltip = "Sort by " .. option[2] .. (if active then " (click to reverse)" else ""),
			msg = { action = "sort", field = option[1] },
			ui.text { if sort_pending and active then option[2] .. "…" else option[2], size = "small", weight = if active then "semibold" else "normal" },
			if active then ui.icon { name = if ascending then "chevron-up" else "chevron-down", style = { font_size = 11 } } else nil,
		})
	end
	return ui.row { height = 25, shrink = false, align = "center", class = "mail-list-header",
		ui.text { "Sort", size = "small", tone = "muted" },
		ui.row { shrink = false, align = "center", style = { gap = 3 }, table.unpack(buttons) },
	}
end

local function list_layout_switch(layout, effective_position)
	local track_class = if layout == "mailmate" then "mail-layout-switch-mailmate" elseif layout == "moonmail" then "mail-layout-switch-moonmail" else "mail-layout-switch-mail"
	local btn_class = if layout == "mailmate" then "mail-layout-btn-mailmate" elseif layout == "moonmail" then "mail-layout-btn-moonmail" else "mail-layout-btn-mail"
	local track_h = if layout == "mailmate" then 28 elseif layout == "moonmail" then 30 else 32
	local btn_w = if layout == "mail" then 28 else 26
	local btn_h = if layout == "mailmate" then 22 else 24
	local icon_size = if layout == "mail" then 14 else 13
	local function segment(value, icon, tip)
		local active = effective_position == value
		return ui.row {
			width = btn_w, height = btn_h, shrink = false, align = "center", justify = "center",
			class = btn_class, selected = active, tooltip = tip,
			msg = { action = "list_position", value = value }, to = "provider:mail",
			ui.icon { name = icon, style = { font_size = icon_size, color = if active then "foreground" else "muted-foreground" } },
		}
	end
	return ui.row {
		height = track_h, shrink = false, align = "center", class = track_class,
		segment("left", "columns-2", "Message list on left (beside reader) · ⇧⌘L"),
		segment("top", "rows-2", "Message list on top (MailMate-style) · ⇧⌘L"),
	}
end

local function flat_tool(icon, tip, msg, to, disabled, on, color)
	return ui.row { width = 30, height = 28, shrink = false, align = "center", justify = "center", class = "mail-tool-flat",
		state = if disabled then "disabled" elseif on then "on" else nil,
		tooltip = tip, msg = if disabled then nil else msg, to = if disabled then nil else to,
		ui.icon { name = icon, style = { font_size = 15, color = if on then "accent" else color } },
	}
end

local function circle_btn(icon, tip, msg, to, disabled, on)
	return ui.row { width = 32, height = 32, shrink = false, align = "center", justify = "center", class = "mail-circle-btn",
		state = if disabled then "disabled" elseif on then "on" else nil,
		tooltip = tip, msg = if disabled then nil else msg, to = if disabled then nil else to,
		ui.icon { name = icon, style = { font_size = 15, color = if on then "accent" else nil } },
	}
end

local function sq_btn(icon, tip, msg, to, disabled, on, color)
	return ui.row { width = 28, height = 26, shrink = false, align = "center", justify = "center", class = "mail-sq-btn",
		state = if disabled then "disabled" elseif on then "on" else nil,
		tooltip = tip, msg = if disabled then nil else msg, to = if disabled then nil else to,
		ui.icon { name = icon, style = { font_size = 14, color = if on then "accent" else color } },
	}
end

local function rail_btn(icon, tip, selected, msg)
	return ui.row { width = 32, height = 32, shrink = false, align = "center", justify = "center", class = "rail-btn",
		selected = selected, tooltip = tip, msg = msg,
		ui.icon { name = icon, style = { font_size = 16 } },
	}
end

local function mail_activity_bar(pane, mail, total_unread)
	return activity_bar {
		selected = pane,
		items = {
			{ id = "mail", icon = "mails", tooltip = "Mail", count = total_unread, msg = "mail" },
			{ id = "calendars", icon = "calendar", tooltip = "Calendars", msg = "calendars" },
			{ id = "drafts", icon = "file-text", tooltip = "Drafts", count = mail.draft_count or 0, msg = "drafts" },
			{ id = "outbox", icon = "send", tooltip = "Outbox", count = mail.outbox_pending_count or 0, msg = "outbox" },
			{ id = "searches", icon = "search", tooltip = "Saved searches", msg = "searches" },
			{ id = "operations", icon = "list-checks", tooltip = "Mail operations", count = mail.unresolved_operations or 0, msg = "operations" },
		},
		bottom = {
			{ id = "people", icon = "users", tooltip = "People you write to most", msg = "people" },
			{ id = "settings", icon = "settings", tooltip = "Settings", msg = "settings" },
		},
	}
end

local function search_field(class_name, width, height, placeholder, state)
	return ui.row { width = width, height = height, shrink = false, align = "center", class = class_name,
		ui.icon { name = "search", style = { font_size = 13, color = "muted-foreground" } },
		ui.input { id = "search", class = "mail-search-input", grow = true, value = state.query, placeholder = placeholder, change = "query", submit = { action = "search" }, focus = state.focus },
	}
end

-- A count from the provider's capped scope counts: "10000+" past the cap.
local function scope_number(count, more)
	return tostring(count or 0) .. (if more then "+" else "")
end

-- MailMate's search bar Save: name the current search as a smart mailbox.
local function search_save(mail)
	if (mail.search or "") == "" or mail.active_saved_search then return nil end
	return ui.button { label = "Save", small = true, variant = "ghost", tooltip = "Save this search as a smart mailbox", msg = "save-search" }
end

local folder_icons = { INBOX = "inbox", Inbox = "inbox", Sent = "send", ["Sent Mail"] = "send", Archive = "archive", Drafts = "file-text", Junk = "ban", Spam = "ban", Trash = "trash-2" }
local folder_colors = { INBOX = "accent", Inbox = "accent", Sent = "accent", ["Sent Mail"] = "accent", Archive = "muted-foreground", Drafts = "muted-foreground", Junk = "muted-foreground", Spam = "muted-foreground", Trash = "muted-foreground" }
local folder_badges = { INBOX = "#3478f6", Inbox = "#3478f6", Sent = "#3894ef", ["Sent Mail"] = "#3894ef", Archive = "#8b929b", Drafts = "#8b929b", Junk = "#8b929b", Spam = "#8b929b", Trash = "#8b929b" }

-- Last observed committed mail snapshot metadata for Frame-0 optimistic state
-- reconciliation when `update` runs before `provider:mail` publishes.
local observed = {
	seq = 0,
	write_gen = 0,
	selected_id = nil,
	selected_starred = false,
	selected_unread = false,
	move_selection = {},
	mark_read = true,
	in_folder_or_inbox = false,
	in_trash = false,
}

-- Viewport tracker for the main virtualized message list (kept module-local so
-- scrolling never mutates persisted shell state).
local list_viewport = {
	key = "",
	count = 0,
	last = 0,
	at_bottom = true,
	auto_seq = 0,
	last_provider_seq = 0,
}

local function new_optimistic()
	return {
		nav_seq = -1,
		selected_id = nil,
		scope = nil,
		sort_seq = -1,
		sort_field = nil,
		sort_ascending = false,
		related_sort_seq = -1,
		related_sort_field = nil,
		related_sort_ascending = false,
		mut_seq = -1,
		mut_write_gen = -1,
		unread = {},
		starred = {},
		hidden = {},
	}
end

local function reset_stale_mutations(opt)
	if observed.seq > (opt.mut_seq or -1) or observed.write_gen > (opt.mut_write_gen or -1) then
		opt.unread = {}
		opt.starred = {}
		opt.hidden = {}
	end
end

local function apply_optimistic_action(state, msg)
	local opt = state.optimistic
	if not opt then
		opt = new_optimistic()
		state.optimistic = opt
	end
	local act = msg.action
	if act == "select" and msg.id then
		opt.selected_id = msg.id
		opt.nav_seq = observed.seq
		if observed.mark_read then
			reset_stale_mutations(opt)
			opt.unread[tostring(msg.id)] = false
			opt.mut_seq = observed.seq
			opt.mut_write_gen = observed.write_gen
		end
	elseif act == "inbox" or act == "folder" or act == "account" then
		opt.scope = { kind = act, id = msg.id, account = msg.account }
		opt.selected_id = nil
		opt.nav_seq = observed.seq
	elseif act == "sort" and msg.field then
		local cur_field = if observed.seq <= (opt.sort_seq or -1) and opt.sort_field then opt.sort_field else (observed.sort or "date")
		local cur_asc = if observed.seq <= (opt.sort_seq or -1) and opt.sort_field then opt.sort_ascending else (observed.ascending == true)
		opt.sort_field = msg.field
		opt.sort_ascending = if msg.field == cur_field then not cur_asc else msg.field ~= "date"
		opt.sort_seq = observed.seq
	elseif act == "related_sort" and msg.field then
		local cur_field = if observed.seq <= (opt.related_sort_seq or -1) and opt.related_sort_field then opt.related_sort_field else (observed.related_sort or "date")
		local cur_asc = if observed.seq <= (opt.related_sort_seq or -1) and opt.related_sort_field then opt.related_sort_ascending else (observed.related_ascending == true)
		opt.related_sort_field = msg.field
		opt.related_sort_ascending = if msg.field == cur_field then not cur_asc else msg.field ~= "date"
		opt.related_sort_seq = observed.seq
	elseif act == "star" and observed.selected_id then
		reset_stale_mutations(opt)
		local key = tostring(observed.selected_id)
		local current = if opt.starred[key] ~= nil then opt.starred[key] else observed.selected_starred
		opt.starred[key] = not current
		opt.mut_seq = observed.seq
		opt.mut_write_gen = observed.write_gen
	elseif act == "unread" and observed.selected_id then
		reset_stale_mutations(opt)
		local key = tostring(observed.selected_id)
		local current = if opt.unread[key] ~= nil then opt.unread[key] else observed.selected_unread
		opt.unread[key] = not current
		opt.mut_seq = observed.seq
		opt.mut_write_gen = observed.write_gen
	elseif act == "selection_flag" then
		reset_stale_mutations(opt)
		local targets = msg.messages or observed.move_selection or {}
		for _, id in targets do
			local key = tostring(id)
			if msg.kind == "seen" then
				opt.unread[key] = not msg.value
			elseif msg.kind == "flagged" then
				opt.starred[key] = msg.value == true
			end
		end
		opt.mut_seq = observed.seq
		opt.mut_write_gen = observed.write_gen
	elseif act == "archive_messages" and observed.in_folder_or_inbox then
		reset_stale_mutations(opt)
		local targets = observed.move_selection
		if #targets == 0 and observed.selected_id then targets = { observed.selected_id } end
		for _, id in targets do opt.hidden[tostring(id)] = true end
		opt.mut_seq = observed.seq
		opt.mut_write_gen = observed.write_gen
	elseif act == "trash_messages" and not observed.in_trash then
		reset_stale_mutations(opt)
		local targets = observed.move_selection
		if #targets == 0 and observed.selected_id then targets = { observed.selected_id } end
		for _, id in targets do opt.hidden[tostring(id)] = true end
		opt.mut_seq = observed.seq
		opt.mut_write_gen = observed.write_gen
	end
end

-- msgvault mirrors are named "msgvault ADDRESS"; keep the source visible when truncated.
-- An account's description from Internet Accounts, when it has one.
local account_names = {}
local function account_label(account)
	local address = string.match(account, "^msgvault (.+)$")
	return if address then "msgvault · " .. address else account_names[account] or account
end

local function account_icon(account)
	return if string.match(account, "^msgvault ") then "database" else "at-sign"
end

local function mailbox_row(layout, row_height, label, icon, icon_color, badge_bg, count, selected, msg)
	local row_class = if layout == "moonmail" then "mailbox-row-moonmail" elseif layout == "mail" then "mailbox-row-mail" else "mailbox-row"
	local glyph
	if layout == "moonmail" and badge_bg then
		glyph = ui.row { width = 20, height = 20, shrink = false, align = "center", justify = "center", style = { background = badge_bg, radius = 5 },
			ui.icon { name = icon, style = { font_size = 12, color = "#ffffff" } },
		}
	elseif layout == "moonmail" then
		glyph = ui.row { width = 20, height = 20, shrink = false, align = "center", justify = "center",
			ui.icon { name = icon, style = { font_size = 15, color = icon_color or "muted-foreground" } },
		}
	else
		glyph = ui.icon { name = icon, style = { font_size = if layout == "mail" then 15 else 14, color = icon_color or "accent" } }
	end
	return ui.row { height = row_height, shrink = false, align = "center", class = row_class, selected = selected, msg = msg,
		glyph,
		ui.column { grow = true, ui.text { label, truncate = true } },
		if count and count > 0 then ui.text { tostring(count), class = "mailbox-count" } else nil,
	}
end

local function folder_nodes(layout, row_height, children, nodes, state, mail, depth, use_badges)
	local row_class = if layout == "moonmail" then "mailbox-row-moonmail" elseif layout == "mail" then "mailbox-row-mail" else "mailbox-row"
	for _, node in nodes do
		local branch = #(node.children or {}) > 0
		local closed = state.closed[node.key] == true
		local custom = if node.id then (mail.mailbox_styles or {})[tostring(node.id)] else nil
		local icon = (custom and custom.symbol) or node.icon or folder_icons[node.name] or "folder"
		local icon_color = (custom and custom.color) or (if node.icon == "at-sign" or node.icon == "database" then "muted-foreground" else (folder_colors[node.name] or "muted-foreground"))
		local badge_bg = if use_badges and depth == 0 then (custom and custom.color) or folder_badges[node.name] else nil
		local glyph
		if layout == "moonmail" and badge_bg then
			glyph = ui.row { width = 20, height = 20, shrink = false, align = "center", justify = "center", style = { background = badge_bg, radius = 5 },
				ui.icon { name = icon, style = { font_size = 12, color = "#ffffff" } },
			}
		else
			glyph = ui.row { width = 20, height = 20, shrink = false, align = "center", justify = "center",
				ui.icon { name = icon, style = { font_size = if layout == "mailmate" then 14 else 15, color = icon_color } },
			}
		end
		local selected = state.pane == "mail" and ((node.unified_inbox and mail.unified_inbox) or (node.id ~= nil and mail.mailbox == node.id) or (node.account ~= nil and mail.account == node.account and not mail.mailbox))
		local msg = if node.unified_inbox then { action = "inbox" } elseif node.id then { action = "folder", id = node.id } elseif node.account then { action = "account", account = node.account } elseif branch then { folder_toggle = node.key } else nil
		table.insert(children, ui.row { height = row_height, shrink = false, align = "center", gap = "none", class = row_class, selected = selected, msg = msg,
			if depth > 0 or branch then ui.row { width = depth * 14 + 14, shrink = false, justify = "end", align = "center",
				if branch then ui.row { width = 14, height = row_height, align = "center", msg = { folder_toggle = node.key }, ui.icon { name = if closed then "chevron-right" else "chevron-down", style = { font_size = 11, color = "muted-foreground" } } } else nil,
			} else nil,
			ui.row { width = 28, shrink = false, align = "center", glyph },
			ui.column { grow = true, ui.text { if node.account then account_label(node.account) elseif node.name == "INBOX" then "Inbox" else node.name, truncate = true } },
			if node.unread and node.unread > 0 then ui.text { tostring(node.unread), class = "mailbox-count" } else nil,
		})
		if branch and not closed then folder_nodes(layout, row_height, children, node.children, state, mail, depth + 1, false) end
	end
end

local function delivery_label(item)
	local state = item.state
	if state == "sent" and item.sent_copy_state ~= "verified" and item.sent_status ~= "visible" then return "Submitted" end
	return ({ queued = "Queued", sending = "Sending", sent = "Sent", failed = "Failed", unknown = "Delivery unknown", cancelled = "Cancelled" })[state] or state
end

local function security_notice_visible(mail, selected)
	local security = mail.security or {}
	return security.message == selected.summary.id and ((security.label or "") ~= "" or security.checking or security.decrypting or (security.error or "") ~= "")
end

local function header_field(label, value, width)
	return ui.row { height = 19, shrink = false, gap = "small",
		ui.row { width = width or 52, shrink = false, justify = "end", ui.text { label .. ":", tone = "muted" } },
		ui.column { grow = true, ui.text { value, truncate = true, copy = value } },
	}
end

local function file_size(bytes)
	return if bytes < 1024 then tostring(bytes) .. " B" elseif bytes < 1048576 then string.format("%.1f KiB", bytes / 1024) else string.format("%.1f MiB", bytes / 1048576)
end

local function reader_fields(mail, selected)
	local fields = {}
	for _, field in mail.reader_fields or {} do
		table.insert(fields, header_field(field.label, field.value))
	end
	if #fields == 0 and selected.summary.recipients ~= "" then table.insert(fields, header_field("To", selected.summary.recipients)) end
	return fields
end

local function reader_strip(mail)
	local files = mail.reader_attachments or {}
	if #files == 0 then return nil end
	local chips = {}
	for index, item in files do
		if index > 12 then
			table.insert(chips, ui.button { label = tostring(#files - 12) .. " more…", small = true, variant = "ghost", msg = { action = "attachments", message = mail.attachment_message } })
			break
		end
		table.insert(chips, ui.row { class = "reader-attachment", align = "center", shrink = false, gap = "small", tooltip = item.media_type,
			ui.icon { name = "paperclip", size = "small" },
			ui.text { item.name, truncate = true, size = "small", weight = "semibold" },
			ui.text { file_size(item.bytes), size = "small", tone = "muted" },
			ui.button { label = "Quick Look", small = true, variant = "ghost", msg = { action = "attachment_preview", message = mail.attachment_message, part = item.id }, to = "provider:mail" },
			ui.button { label = "Save…", small = true, variant = "ghost", msg = { save_attachment = item.id, message = mail.attachment_message, name = item.name } },
		})
	end
	return ui.row { class = "reader-attachments", wrap = true, shrink = false, align = "center", gap = "small", padding = "small", table.unpack(chips) }
end

local function unsubscribe_row(state, mail, selected)
	local unsubscribe = mail.unsubscribe or {}
	if not unsubscribe.available then return nil end
	local id = selected.summary.id
	if state.unsubscribe_open ~= id then
		if unsubscribe.status and unsubscribe.status ~= "" then
			return ui.row { class = "reader-notice", height = 27, shrink = false, align = "center", ui.text { unsubscribe.status, size = "small" } }
		end
		return nil
	end
	return ui.row { class = "reader-notice", height = 30, shrink = false, align = "center", gap = "small",
		ui.text { if unsubscribe.one_click then "Send a one-click unsubscribe request to " .. unsubscribe.host .. "? Moonmail cannot verify that the sender signed this header." else "Unsubscribe from this list:", size = "small", truncate = true },
		ui.spacer {},
		if unsubscribe.one_click then ui.button { label = if unsubscribe.running then "Sending…" else "Unsubscribe", small = true, disabled = unsubscribe.running, msg = { action = "reader_unsubscribe", method = "one_click", confirmed = true, message = id }, to = "provider:mail" } else nil,
		if unsubscribe.mail then ui.button { label = "Write unsubscribe email…", small = true, variant = "ghost", tooltip = "Opens a draft; nothing is sent until you send it", msg = { action = "reader_unsubscribe", method = "mail", message = id }, to = "provider:mail" } else nil,
		if unsubscribe.web then ui.button { label = "Open page", small = true, variant = "ghost", tooltip = "Open the list's unsubscribe page in your browser", msg = { action = "reader_unsubscribe", method = "web", message = id }, to = "provider:mail" } else nil,
		ui.button { label = "Cancel", small = true, variant = "ghost", msg = { unsubscribe_cancel = true } },
	}
end

local function identities_view(state, mail)
	local items = { ui.text { "Sending identities & signatures", class = "title" },
		ui.text { "Configure addresses authorized by your mail provider. Credentials stay with the account. Existing drafts retain their saved sender and signature text.", tone = "muted" },
		ui.text { "Account: " .. (mail.identity_account or ""), tone = "muted" },
		ui.row { ui.button { label = "New identity", small = true, disabled = not mail.identity_new_id or mail.identity_account == "", msg = { edit_identity = { id = mail.identity_new_id, account = mail.identity_account, name = "", address = "", reply_to = "", signature = "" } } }, ui.button { label = "Back to mail", small = true, msg = "mail" }, if mail.draft then ui.button { label = "Back to draft", small = true, msg = { action = "draft_open", id = mail.draft.id } } else nil },
	}
	for _, account in mail.accounts or {} do
		table.insert(items, ui.button { label = account, small = true, variant = if account == mail.identity_account then "primary" else "ghost", msg = { action = "identity_account", account = account } })
	end
	if mail.draft and mail.draft.account == mail.identity_account then
		table.insert(items, ui.button { label = "Use account address for this draft", small = true, msg = { action = "draft_identity", id = mail.draft.id, identity = "" } })
	end
	for _, identity in mail.identities or {} do
		table.insert(items, ui.row { shrink = false, align = "center", padding = "small",
			ui.column { grow = true, ui.text { identity.name .. " <" .. identity.address .. ">" .. (if identity.is_default then " · default" else ""), truncate = true }, ui.text { if identity.reply_to ~= "" then "Reply-To: " .. identity.reply_to else "Replies go to the sending address", tone = "muted" } },
			ui.button { label = "Edit", small = true, msg = { edit_identity = identity } },
			action("Make default", "identity_default", { account = identity.account, id = identity.id }),
			action("Remove", "identity_delete", { account = identity.account, id = identity.id }),
			if mail.draft and mail.draft.account == identity.account then ui.button { label = "Use for draft", small = true, msg = { action = "draft_identity", id = mail.draft.id, identity = identity.id } } else nil,
		})
	end
	local edit = state.identity_edit
	if edit then
		table.insert(items, ui.text { "Edit identity", weight = "bold" })
		for _, field in { { "Display name", "name" }, { "Sending address", "address" }, { "Reply-To (optional)", "reply_to" }, { "Signature", "signature" } } do
			table.insert(items, ui.text { field[1], tone = "muted" })
			table.insert(items, ui.input { id = "identity-" .. edit.id .. "-" .. field[2], value = edit[field[2]] or "", multiline = field[2] == "signature", rows = if field[2] == "signature" then 4 else nil, change = { identity_field = field[2] } })
		end
		table.insert(items, action("Save identity", "identity_save", { id = edit.id, account = edit.account, name = edit.name, address = edit.address, reply_to = edit.reply_to, signature = edit.signature }))
	end
	return ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
end

-- Menu commands that start a draft (or a redirect) from the selected message.
local COMPOSE_FROM_MESSAGE = { reply = true, reply_all = true, reply_list = true, forward = true, forward_text = true, forward_attachment = true, redirect = true }
local GUIDE = "https://github.com/moonframehq/moonmail/blob/main/docs/guide.md"
local HELP_LINKS = { ["help-guide"] = GUIDE, ["help-shortcuts"] = GUIDE .. "#keyboard-shortcuts", ["help-issue"] = "https://github.com/moonframehq/moonmail/issues" }

return mod {
	window = { size = { width = 1500, height = 940 }, titlebar = "hidden", traffic_lights = { x = 20, y = 20 } },
	about = { version = "0.1", description = "Local-first mail, with Correspondence." },
	-- MailMate's order: File, Edit, View, Mailbox, Message, Window, Help.
	-- Moonframe adds the standard Edit items and its View items; macOS lists
	-- the open windows in Window.
	menus = {
		{ title = "File", items = {
			{ label = "New Message", msg = "compose", shortcut = "secondary-n" },
			{ label = "Drafts", msg = "drafts" },
			"-",
			{ label = "Import Mail File…", msg = "import-file" },
			{ label = "Import Mail Folder…", msg = "import-folder" },
			{ label = "Connect Live Maildir…", msg = "connect-maildir" },
			{ label = "Export Selected Originals…", msg = "export-selected" },
			"-",
			{ label = "Identities & Signatures…", msg = "identities" },
			{ label = "Settings…", msg = "open", to = "settings", shortcut = "secondary-," },
		} },
		{ title = "Edit", items = {
			{ label = "Find…", msg = "focus-search", shortcut = "secondary-f" },
		} },
		{ title = "View", items = {
			{ label = "Message List on Left", msg = { action = "list_position", value = "left" }, to = "provider:mail" },
			{ label = "Message List on Top", msg = { action = "list_position", value = "top" }, to = "provider:mail" },
			{ label = "Toggle Message List Layout", msg = { action = "list_position", value = "toggle" }, to = "provider:mail", shortcut = "secondary-shift-l" },
			{ label = "Use Layout’s Default List Position", msg = { action = "list_position", value = "automatic" }, to = "provider:mail" },
			"-",
			{ label = "MailMate Layout", msg = { action = "layout", value = "mailmate" }, to = "provider:mail", shortcut = "secondary-1" },
			{ label = "Mail.app Layout", msg = { action = "layout", value = "mail" }, to = "provider:mail", shortcut = "secondary-2" },
			{ label = "Moonmail Layout", msg = { action = "layout", value = "moonmail" }, to = "provider:mail", shortcut = "secondary-3" },
			"-",
			{ label = "First Message Page", msg = { action = "first" } },
			{ label = "Previous Message Page", msg = { action = "previous" } },
			{ label = "Next Message Page", msg = { action = "next" } },
			"-",
			{ label = "Toggle Scramble Mode", msg = { action = "toggle_scramble" }, to = "provider:mail" },
			{ label = "Toggle Sidebar", msg = "toggle-sidebar", shortcut = "secondary-alt-s" },
			{ label = "Toggle Assistant", msg = "toggle-agent", shortcut = "secondary-j" },
			"-",
			{ label = "Actual Size", msg = { action = "reader_zoom", value = "actual" }, to = "provider:mail", shortcut = "secondary-0" },
			{ label = "Zoom In", msg = { action = "reader_zoom", value = "in" }, to = "provider:mail", shortcut = "secondary-=" },
			{ label = "Zoom Out", msg = { action = "reader_zoom", value = "out" }, to = "provider:mail", shortcut = "secondary--" },
			{ label = "Show Raw Message", msg = { action = "reader_source", value = "raw" }, to = "provider:mail", shortcut = "secondary-alt-u" },
			{ label = "Show HTML Source", msg = { action = "reader_source", value = "html" }, to = "provider:mail" },
			"-",
			{ label = "Back", msg = { action = "history_back" }, shortcut = "secondary-[" },
			{ label = "Forward", msg = { action = "history_forward" }, shortcut = "secondary-]" },
			{ label = "Customize Toolbar…", msg = "customize-toolbar" },
		} },
		{ title = "Mailbox", items = {
			{ label = "Go to Mailbox…", msg = "mailbox-chooser", shortcut = "secondary-l" },
			{ label = "Mark All as Read", msg = { action = "mark_mailbox_read" }, to = "provider:mail" },
			"-",
			{ label = "Sync", msg = { action = "sync" }, to = "provider:mail", shortcut = "secondary-r" },
			{ label = "Stop Sync", msg = { action = "cancel_sync" }, to = "provider:mail" },
			"-",
			{ label = "Saved Searches…", msg = "searches" },
			{ label = "Mailing Lists", msg = "lists" },
			{ label = "Manage Folders…", msg = "folders" },
			{ label = "Tags & Keywords…", msg = "tags" },
			{ label = "Folder-Entry Rules…", msg = "rules" },
		} },
		{ title = "Message", items = {
			{ label = "Reply", msg = "reply" },
			{ label = "Reply All", msg = "reply_all" },
			{ label = "Reply to List", msg = "reply_list" },
			{ label = "Forward", msg = "forward", shortcut = "secondary-shift-f" },
			{ label = "Forward Text Only", msg = "forward_text" },
			{ label = "Forward as Attachment", msg = "forward_attachment" },
			{ label = "Redirect…", msg = "redirect" },
			"-",
			{ label = "Move to Mailbox…", msg = "move-chooser", shortcut = "secondary-shift-m" },
			{ label = "Copy to Mailbox…", msg = "copy-chooser", shortcut = "secondary-alt-m" },
			{ label = "Archive", msg = { action = "archive_messages" }, shortcut = "secondary-shift-a" },
			"-",
			{ label = "Mark as Unread", msg = { action = "unread" }, shortcut = "secondary-shift-u" },
			{ label = "Mark Entire Thread Read", msg = { action = "thread_read" } },
			{ label = "Mark Entire Thread Unread", msg = { action = "thread_unread" } },
			"-",
			{ label = "Mark as Junk", msg = { action = "junk_messages" }, shortcut = "secondary-shift-j" },
			{ label = "Mark as Not Junk (Move Out of Junk)", msg = { action = "not_junk_messages" }, shortcut = "secondary-alt-shift-j" },
			{ label = "Mute Thread", msg = { action = "mute_thread" }, shortcut = "secondary-ctrl-m" },
			{ label = "Unmute Thread", msg = { action = "unmute_thread" } },
			"-",
			{ label = "Decrypt Message", msg = { action = "reader_decrypt" }, to = "provider:mail" },
			"-",
			{ label = "Next Message", msg = { action = "move", value = "down" }, shortcut = "secondary-down" },
			{ label = "Previous Message", msg = { action = "move", value = "up" }, shortcut = "secondary-up" },
			{ label = "Next Unread", msg = { action = "seek_unread", value = "down" }, shortcut = "secondary-alt-down" },
			{ label = "Previous Unread", msg = { action = "seek_unread", value = "up" }, shortcut = "secondary-alt-up" },
			{ label = "Next Thread", msg = { action = "seek_thread", value = "down" }, shortcut = "secondary-shift-down" },
			{ label = "Previous Thread", msg = { action = "seek_thread", value = "up" }, shortcut = "secondary-shift-up" },
		} },
		{ title = "Window", items = {
			{ label = "Minimize", command = "minimize", shortcut = "secondary-m" },
			{ label = "Zoom", command = "maximize" },
		} },
		{ title = "Help", items = {
			{ label = "Moonmail Guide", msg = "help-guide" },
			{ label = "Keyboard Shortcuts", msg = "help-shortcuts" },
			{ label = "Report an Issue…", msg = "help-issue" },
		} },
	},
	init = function(previous) return { query = "", email = "", pane = "mail", rich = true, thread = false, focus = false, sidebar_hidden = false, closed = if previous then previous.closed or {} else {}, related_sort = "date", related_ascending = false, related_date_width = if previous and type(previous.related_date_width) == "number" then previous.related_date_width else RELATED_DATE_DEFAULT, agent_open = if previous then previous.agent_open == true else false, optimistic = new_optimistic() } end,
	update = function(state, msg)
		local old_pane, old_event, old_agent = state.pane, state.calendar_event, state.agent_open
		local function apply(state, msg)
			if type(msg) == "table" and msg.unread_badges then
			local badges = msg.unread_badges
			return state, { { to = "app:dock", msg = { badge = badges.dock } }, { to = "app:status-item", msg = badges.status } }
		end
		if state.pane == "outbox" then
			if type(msg) == "table" and msg.action then
				local mapped = ({ move = "outbox_move", first = "outbox_first", previous = "outbox_previous", next = "outbox_next" })[msg.action]
				if mapped then return state, { { to = "provider:mail", msg = { action = mapped, value = msg.value } } } end
				if ({ archive_messages = true, trash_messages = true, star = true, unread = true, seek_unread = true, seek_thread = true, thread_read = true, thread_unread = true, junk_messages = true, not_junk_messages = true, mute_thread = true, unmute_thread = true })[msg.action] then return state end
			elseif COMPOSE_FROM_MESSAGE[msg] or msg == "move-chooser" or msg == "copy-chooser" or msg == "export-selected" then return state end
		end
		if msg == "compose" or COMPOSE_FROM_MESSAGE[msg] then
			return state, { { to = "provider:mail", msg = { action = msg } } }
		elseif HELP_LINKS[msg] then return state, { { to = "app:open", msg = HELP_LINKS[msg] } }
		elseif msg == "settings" then return state, { { to = "settings", msg = "open" } }
		elseif msg == "connect-first-account" then return state, { { to = "settings", msg = "connect-first-account" } }
		elseif msg == "toggle-sidebar" then state.sidebar_hidden = not state.sidebar_hidden
		elseif msg == "toggle-agent" then state.agent_open = not state.agent_open
		elseif msg == "calendars" then
			state.pane = "calendars"
			return state, { { to = "provider:calendar", msg = { action = "calendar_open" } } }
		elseif msg == "calendar-sources" then state.calendar_sources = not state.calendar_sources
		elseif msg == "calendar-folder-picker" then
			return state, { { to = "app:pick", msg = { kind = "folder", prompt = "Choose a folder of iCalendar files", reply = { action = "calendar_attach" } } } }
		elseif msg == "calendar-details-close" then state.calendar_event = nil
		elseif msg == "calendar-compose" then state.calendar_compose = nil
		elseif msg == "outbox" then
			state.pane = "outbox"
			return state, { { to = "provider:mail", msg = { action = "outbox_open" } } }
		elseif msg == "mail" or msg == "organize" or msg == "operations" or msg == "drafts" or msg == "links" or msg == "identities" or msg == "searches" or msg == "folders" then
			state.pane = msg
			return state, { { to = "provider:mail", msg = { action = "partition_close" } } }
		elseif msg == "lists" then
			state.pane = msg
			return state, { { to = "provider:mail", msg = { action = "partition_close" } }, { to = "provider:mail", msg = { action = "mailing_lists" } } }
		elseif msg == "mailbox-style" then state.pane = msg
		elseif msg == "save-search" then
			state.pane = "searches"; state.search_name = state.query or ""; state.search_sources = {}
		elseif msg == "people" then
			state.pane = msg
			return state, { { to = "provider:mail", msg = { action = "partition_close" } }, { to = "provider:mail", msg = { action = "people" } } }
		elseif msg == "rich" then state.rich = not state.rich
		elseif msg == "focus-search" then state.focus = not state.focus
		elseif msg == "mailbox-chooser" or msg == "move-chooser" or msg == "copy-chooser" then
			if state.pane ~= "mailbox-chooser" and state.pane ~= "move-chooser" and state.pane ~= "copy-chooser" then
				state.chooser_return = state.pane
			end
			state.pane = msg; state.chooser_query = ""; state.chooser_index = 1; state.chooser_generation = (state.chooser_generation or 0) + 1
		elseif msg == "chooser-cancel" then state.pane = state.chooser_return or "mail"
		elseif msg == "connect-maildir" then
			return state, { { to = "app:pick", msg = { kind = "folder", prompt = "Connect a shared Maildir", reply = { action = "maildir_attach" } } } }
		elseif msg == "import-file" or msg == "import-folder" then
			return state, { { to = "app:pick", msg = { kind = if msg == "import-folder" then "folder" else "open", prompt = if msg == "import-folder" then "Import Maildir or message folder" else "Import mbox or EML file", reply = { action = "mail_import" } } } }
		elseif msg == "export-selected" then state.pane = "export"
		elseif msg == "tags" then state.pane = "tags"
		elseif msg == "customize-toolbar" then state.pane = "toolbar"
		elseif msg == "rules" then state.pane = "rules"
		elseif type(msg) == "table" then
			if msg.cancelled then return state
			elseif msg.list_range then
				list_viewport.last = msg.last or 0
				list_viewport.at_bottom = list_viewport.count == 0 or list_viewport.last >= list_viewport.count - 2
				return state
			elseif msg.col_resize then
				local phase = msg.phase
				if phase == "down" then
					if msg.button and msg.button ~= "left" then return state end
					local is_related = msg.related == true
					local other_fixed = msg.other_fixed or 0
					local max_w = if is_related then 360 else math.max(MIN_COL_WIDTH, math.min(MAX_COL_WIDTH, MAX_FIXED_TOTAL - other_fixed))
					if (msg.clicks or 1) >= 2 then
						state.col_drag = nil
						if is_related then
							state.related_date_width = RELATED_DATE_DEFAULT
							return state
						end
						local target_w = math.clamp(COLUMN_DEFAULTS[msg.col_resize] or 156, MIN_COL_WIDTH, max_w)
						state.col_pending = { field = msg.col_resize, width = target_w, base = msg.base or "" }
						return state, { { to = "provider:mail", msg = { action = "columns_edit", base = msg.base or "", operation = "width", field = msg.col_resize, width = target_w } } }
					end
					local start_w = math.clamp(math.floor((msg.start or 156) + 0.5), MIN_COL_WIDTH, max_w)
					state.col_drag = {
						field = msg.col_resize,
						start = start_w,
						width = start_w,
						sign = if msg.sign == -1 then -1 else 1,
						related = is_related,
						min = MIN_COL_WIDTH,
						max = max_w,
						base = msg.base or "",
					}
					return state
				elseif phase == "move" then
					local drag = state.col_drag
					if drag then
						drag.width = math.clamp(math.floor(drag.start + drag.sign * (msg.dx or 0) + 0.5), drag.min, drag.max)
					end
					return state
				elseif phase == "up" then
					local drag = state.col_drag
					state.col_drag = nil
					if drag then
						local final_w = math.clamp(math.floor(drag.start + drag.sign * (msg.dx or 0) + 0.5), drag.min, drag.max)
						if drag.related then
							state.related_date_width = final_w
							return state
						elseif final_w ~= drag.start then
							state.col_pending = { field = drag.field, width = final_w, base = drag.base }
							return state, { { to = "provider:mail", msg = { action = "columns_edit", base = drag.base, operation = "width", field = drag.field, width = final_w } } }
						end
					end
					return state
				end
				return state
			elseif msg.expunge_prompt then
				state.expunge = table.clone(msg.expunge_prompt)
				state.expunge.message = msg.message
				state.expunge.subject = msg.subject
				state.pane = "confirm-expunge"
			elseif msg.empty_prompt then
				state.empty = table.clone(msg.empty_prompt); state.empty_confirm = ""; state.pane = "confirm-empty"
			elseif msg.msg == "empty-confirm" then state.empty_confirm = msg.value
			elseif msg.confirm_empty_mailbox and state.empty then
				local request = state.empty
				request.action = "confirm_empty_mailbox"; request.confirmed = true; request.confirm = state.empty_confirm or ""
				state.empty = nil; state.empty_confirm = nil; state.pane = "operations"
				return state, { { to = "provider:mail", msg = request } }
			elseif msg.confirm_expunge and state.expunge then
				local request = state.expunge
				state.expunge = nil
				state.pane = "operations"
				request.confirmed = true
				request.action = if request.message then "confirm_delete_message" else "confirm_empty_folder"
				return state, { { to = "provider:mail", msg = request } }
			elseif msg.calendar_measure then
				local w, h = math.floor(msg.width or 0), math.floor(msg.height or 0)
				if state.calendar_width ~= w or state.calendar_height ~= h then
					state.calendar_width = w; state.calendar_height = h
				end
			elseif msg.calendar_mode then
				state.calendar_pending = { mode = msg.calendar_mode, revision = msg.revision or "" }
				return state, { { to = "provider:calendar", msg = { action = "calendar_jump", mode = msg.calendar_mode } } }
			elseif msg.calendar_compose then state.calendar_compose = { id = msg.calendar_compose, start = msg.day .. " 09:00", ["end"] = msg.day .. " 10:00" }
			elseif msg.calendar_day then
				state.calendar_pending = { mode = "day", revision = msg.revision or "" }
				return state, { { to = "provider:calendar", msg = { action = "calendar_jump", mode = "day", anchor = msg.calendar_day } } }
			elseif msg.calendar_event then state.calendar_event = msg.calendar_event
			elseif msg.calendar_field and state.calendar_compose then state.calendar_compose[msg.calendar_field] = msg.value
			elseif msg.rule_edit then state.rule_edit = table.clone(msg.rule_edit)
			elseif msg.rule_folder and state.rule_edit then state.rule_edit.mailbox = msg.rule_folder; state.rule_edit.destination = nil
			elseif msg.rule_destination and state.rule_edit then state.rule_edit.destination = if msg.rule_destination > 0 then msg.rule_destination else nil
			elseif msg.rule_field and state.rule_edit then state.rule_edit[msg.rule_field] = msg.value
			elseif msg.rule_toggle and state.rule_edit then state.rule_edit[msg.rule_toggle] = not state.rule_edit[msg.rule_toggle]
			elseif msg.msg == "tag-keyword" then state.tag_keyword = msg.value
			elseif msg.msg == "tag-label" then state.tag_label = msg.value
			elseif msg.tag_edit then state.tag_keyword = msg.tag_edit.keyword; state.tag_label = msg.tag_edit.label
			elseif msg.folder_account then state.folder_account = msg.folder_account; state.folder_edit = nil
			elseif msg.folder_edit then state.folder_edit = table.clone(msg.folder_edit); state.folder_edit.mode = msg.mode; state.folder_value = if msg.mode == "rename" then msg.folder_edit.name else ""
			elseif msg.folder_edit_cancel then state.folder_edit = nil
			elseif msg.msg == "folder-name" then state.folder_name = msg.value
			elseif msg.msg == "folder-value" then state.folder_value = msg.value
			elseif msg.msg == "chooser-query" then state.chooser_query = msg.value; state.chooser_index = 1
			elseif msg.chooser_step then state.chooser_index = math.clamp((state.chooser_index or 1) + msg.chooser_step, 1, math.max(msg.count or 0, 1))
			elseif msg.msg == "search-name" then state.search_name = msg.value
			elseif msg.search_source then
				state.search_sources = state.search_sources or {}
				local found = table.find(state.search_sources, msg.search_source)
				if found then table.remove(state.search_sources, found) else table.insert(state.search_sources, msg.search_source) end
			elseif msg.clear_search_sources then state.search_sources = {}
			elseif msg.edit_identity then state.identity_edit = table.clone(msg.edit_identity)
			elseif msg.identity_field and state.identity_edit then state.identity_edit[msg.identity_field] = msg.value
			elseif msg.attach_draft then
				return state, { { to = "app:pick", msg = { kind = "open", multiple = true, prompt = "Attach files", reply = { action = "draft_attach", id = msg.attach_draft } } } }
			elseif msg.save_attachment then
				return state, { { to = "app:pick", msg = { kind = "save", name = msg.name, reply = { action = "attachment_save", message = msg.message, part = msg.save_attachment } } } }
			elseif msg.unsubscribe_prompt then state.unsubscribe_open = msg.unsubscribe_prompt
			elseif msg.unsubscribe_cancel then state.unsubscribe_open = nil
			elseif msg.save_message then
				return state, { { to = "app:pick", msg = { kind = "save", name = "message-" .. tostring(msg.save_message) .. ".eml", reply = { action = "message_save", message = msg.save_message } } } }
			elseif msg.export_messages then
				return state, { { to = "app:pick", msg = { kind = "folder", prompt = "Export original messages", reply = { action = "messages_save", messages = msg.export_messages, scope = msg.scope } } } }
			elseif msg.folder_toggle then state.closed[msg.folder_toggle] = not state.closed[msg.folder_toggle]
			elseif msg.action then
				if msg.action == "identity_account" then state.identity_edit = nil end
				if msg.action == "partition_open" then state.pane = "partitions" end
				if msg.action == "partition_choose" then state.pane = "mail" end
				if msg.action == "choose_move" or msg.action == "choose_copy" then state.pane = "mail" end
				if msg.action == "search_open" then
					state.pane = if msg.edit then "searches" else "mail"
					state.query = msg.source or ""; state.search_name = msg.name or ""; state.search_sources = table.clone(msg.sources or {})
				end
				if msg.action == "outbox_sent" then state.pane = "mail" end
				if msg.action == "reader_images" or msg.action == "reader_remote_images" then state.rich = true end
				if msg.action == "attachments" then state.pane = "attachments" end
				if msg.action == "reader_unsubscribe" and msg.method ~= "one_click" then state.unsubscribe_open = nil end
				if msg.action == "draft_discard" then state.pane = "drafts" end
				if msg.action == "inbox" or msg.action == "folder" or msg.action == "account" then state.query = "" end
				if msg.action == "search" and (msg.person or msg.scope) then state.query = msg.value end
				-- Outbox, Drafts and the other non-list views have no mail
				-- scope of their own: a search from one searches All Messages.
				if msg.action == "search" and state.pane ~= "mail" and not msg.scope then msg.scope = "all" end
				if msg.action == "history_back" or msg.action == "history_forward" then state.pane = "mail"; state.query = "" end
				if msg.action == "inbox" or msg.action == "folder" or msg.action == "account" or msg.action == "filter" or msg.action == "select" or msg.action == "related" or msg.action == "search" then state.pane = "mail" end
				local target = if msg.action == "calendar_open" or msg.action == "calendar_attach" or msg.action == "calendar_folder" or msg.action == "calendar_load" or msg.action == "calendar_connect" or msg.action == "calendar_invite" or msg.action == "calendar_accept" or msg.action == "calendar_jump" then "provider:calendar" else "provider:mail"
				if target == "provider:mail" then
					apply_optimistic_action(state, msg)
				end
				return state, { { to = target, msg = msg } }
			elseif msg.msg == "query" then state.query = msg.value
			elseif msg.msg == "email" then state.email = msg.value end
		end
		end
		local next_state, cmds = apply(state, msg)
		next_state = next_state or state
		local out = nil
		if old_pane == "calendars" and next_state.pane ~= "calendars" then
			out = if cmds then table.clone(cmds) else {}
			table.insert(out, { to = "provider:calendar", msg = { action = "calendar_leave" } })
		end
		if next_state.pane ~= old_pane or next_state.calendar_event ~= old_event or (next_state.agent_open and not old_agent) then
			out = out or (if cmds then table.clone(cmds) else {})
			table.insert(out, { to = "mail-agent", msg = { shell_context = { pane = next_state.pane, calendar_event = next_state.calendar_event } } })
		end
		if out then return next_state, out end
		return next_state, cmds
	end,
	view = function(state, app)
		local mail = app.mail or {}
		local sync = app.sync or mail
		local cal_state = app.calendar or {}
		local cal = cal_state.view or mail.calendar
		local mail_seq = mail.snapshot_seq or 0
		local mail_write_gen = mail.write_generation or 0
		local opt = state.optimistic or new_optimistic()
		local nav_active = mail_seq <= (opt.nav_seq or -1)
		local mut_active = mail_write_gen <= (opt.mut_write_gen or -1) and mail_seq <= (opt.mut_seq or -1)

		local in_trash = false
		for _, folder in mail.mailboxes or {} do
			if mail.mailbox == folder.id and folder.role == "trash" then in_trash = true end
		end
		observed.seq = mail_seq
		observed.write_gen = mail_write_gen
		observed.selected_id = if mail.selected and mail.selected.summary then mail.selected.summary.id else nil
		observed.selected_starred = if mail.selected and mail.selected.summary then mail.selected.summary.starred == true else false
		observed.selected_unread = if mail.selected and mail.selected.summary then mail.selected.summary.unread == true else false
		observed.move_selection = mail.move_selection or {}
		observed.mark_read = (mail.preferences or {}).mark_read ~= false
		observed.in_folder_or_inbox = mail.unified_inbox == true or mail.mailbox ~= nil
		observed.in_trash = in_trash
		observed.sort = mail.sort or "date"
		observed.ascending = mail.ascending == true
		observed.related_sort = mail.related_sort or "date"
		observed.related_ascending = mail.related_ascending == true

		local nav_mail = mail
		if nav_active and opt.scope then
			nav_mail = table.clone(mail)
			local s = opt.scope
			if s.kind == "inbox" then
				nav_mail.unified_inbox = true; nav_mail.mailbox = nil; nav_mail.account = nil; nav_mail.filter = "all"
			elseif s.kind == "folder" then
				nav_mail.unified_inbox = false; nav_mail.mailbox = if s.id and s.id ~= 0 then s.id else nil; nav_mail.account = nil; nav_mail.filter = "all"
			elseif s.kind == "account" then
				nav_mail.unified_inbox = false; nav_mail.mailbox = nil; nav_mail.account = s.account; nav_mail.filter = "all"
			end
		end
		account_names = {}
		for _, account in mail.account_details or {} do if account.label and account.label ~= "" then account_names[account.email] = account.label end end
		ROW = math.max(22, ((mail.preferences or {}).font_size or 12) + 10)
		local outgoing = state.pane == "outbox"
		local selected = if outgoing then nil else mail.selected
		local title = "All Messages"
		local total_unread = 0
		for _, folder in mail.mailboxes or {} do
			total_unread += folder.unread
			if nav_mail.mailbox == folder.id then title = if folder.name == "INBOX" then "Inbox" else folder.name end
		end
		if nav_mail.unified_inbox then title = "Inbox" end
		if nav_mail.account and not nav_mail.mailbox then title = account_label(nav_mail.account) end
		for _, saved in mail.saved_searches or {} do
			if saved.id == mail.active_saved_search then title = saved.name .. (if mail.partition_value then " · " .. mail.partition_value else "") end
		end
		if outgoing then title = "Outbox" end
		local layout = (mail.preferences or {}).layout or "mail"
		local row_height = (mail.preferences or {}).folder_row_height or 20
		local label_class = if layout == "mailmate" then "sidebar-label" else "sidebar-label-mail"
		local showing_calendar = state.pane == "calendars"
		local sidebar = {}
		if not showing_calendar or layout == "moonmail" then
			sidebar = {
				ui.text { if layout == "mail" then "Favorites" else "Mailboxes", class = label_class },
				mailbox_row(layout, row_height, "All Messages", "mails", "accent", "#5856d6", if mail.all_count then mail.all_count.unread else total_unread, not nav_mail.unified_inbox and not nav_mail.mailbox and not nav_mail.account and state.pane == "mail" and nav_mail.filter == "all", { action = "folder", id = 0 }),
			}
			for _, name in { "INBOX", "Archive", "Sent", "Junk", "Trash" } do
				local children = {}
				local unread = 0
				for _, folder in mail.mailboxes or {} do
					if folder.role == string.lower(name) and folder.selectable then
						table.insert(children, { key = "shortcut:" .. tostring(folder.id), name = account_label(folder.account), id = folder.id, unread = folder.unread, icon = account_icon(folder.account) })
						unread += folder.unread
					end
				end
				local inbox = name == "INBOX"
				if inbox or #children > 0 then
					folder_nodes(layout, row_height, sidebar, { { key = "role:" .. name, name = name, unified_inbox = inbox, id = if not inbox and #children == 1 then children[1].id else nil, unread = if inbox then mail.inbox_unread or 0 else unread, children = children } }, state, nav_mail, 0, layout == "moonmail")
				end
			end
			if layout == "moonmail" then table.insert(sidebar, mailbox_row(layout, row_height, "Calendars", "calendar", "muted-foreground", nil, nil, state.pane == "calendars", "calendars")) end
			table.insert(sidebar, mailbox_row(layout, row_height, "Drafts", "file-text", "muted-foreground", "#8b929b", mail.draft_count or 0, state.pane == "drafts", "drafts"))
			table.insert(sidebar, mailbox_row(layout, row_height, "Outbox", "upload", "muted-foreground", "#8b929b", mail.outbox_pending_count or 0, state.pane == "outbox", "outbox"))
			if layout == "moonmail" then
				table.insert(sidebar, mailbox_row(layout, row_height, "People", "users", "muted-foreground", "#8b5cf6", nil, state.pane == "people", "people"))
			end
			table.insert(sidebar, ui.text { "Views", class = label_class })
			table.insert(sidebar, mailbox_row(layout, row_height, "Unread", "mail", "accent", nil, nil, state.pane == "mail" and nav_mail.filter == "unread", { action = "filter", value = "unread" }))
			table.insert(sidebar, mailbox_row(layout, row_height, "Flagged", "flag", "#f59e0b", "#f28b35", nil, state.pane == "mail" and nav_mail.filter == "starred", { action = "filter", value = "starred" }))
			table.insert(sidebar, mailbox_row(layout, row_height, "Mailing Lists", "list", "muted-foreground", nil, nil, state.pane == "lists", "lists"))
			table.insert(sidebar, mailbox_row(layout, row_height, "Saved Searches", "search", "muted-foreground", nil, #(mail.saved_searches or {}), state.pane == "searches", "searches"))
			if #(mail.smart_mailboxes or {}) > 0 then
				table.insert(sidebar, ui.text { "Smart Mailboxes", class = label_class })
				for _, smart in mail.smart_mailboxes do
					local unread = if smart.count then smart.count.unread else nil
					table.insert(sidebar, mailbox_row(layout, row_height, smart.name, "search", "accent", "#8b5cf6", unread, state.pane == "mail" and mail.active_saved_search == smart.id,
						{ action = "search_open", id = smart.id, source = smart.source, name = smart.name, sources = smart.sources }))
				end
			end
			table.insert(sidebar, mailbox_row(layout, row_height, "Mail Operations", "list-checks", "muted-foreground", nil, mail.unresolved_operations or 0, state.pane == "operations", "operations"))
			table.insert(sidebar, mailbox_row(layout, row_height, "Move & Folders", "folder-open", "muted-foreground", nil, nil, state.pane == "organize", "organize"))
			table.insert(sidebar, ui.text { if layout == "mailmate" then "Sources" else "Accounts", class = label_class })
			local sources = table.clone(mail.folder_tree or {})
			for _, source in sources do source.icon = account_icon(source.name) end
			folder_nodes(layout, row_height, sidebar, sources, state, nav_mail, 0, false)
			if #sources == 0 then table.insert(sidebar, mailbox_row(layout, row_height, "Connect an account…", "at-sign", "muted-foreground", nil, nil, state.pane == "settings", "connect-first-account")) end
		end
		local reader
		if state.pane == "settings" then
			-- The capture harness can mount the same window body for layout checks.
			reader = ui.mount "settings"
		elseif state.pane == "mailbox-chooser" or state.pane == "move-chooser" or state.pane == "copy-chooser" then
			reader = mailbox_chooser { state = state, mail = mail }
		elseif state.pane == "calendars" then
			reader = calendars { mail = mail, calendar = cal_state, state = state }
		elseif state.pane == "folders" then
			reader = folder_manager { state = state, mail = mail }
		elseif state.pane == "tags" then
			reader = tags { state = state, mail = mail }
		elseif state.pane == "toolbar" then
			reader = toolbar_editor { state = state, mail = mail }
		elseif state.pane == "rules" then
			reader = entry_rules { state = state, mail = mail }
		elseif state.pane == "partitions" then
			reader = search_partitions { mail = mail }
		elseif state.pane == "lists" then
			reader = mailbox_views { view = "lists", mail = mail, state = state, row_height = ROW }
		elseif state.pane == "mailbox-style" then
			reader = mailbox_views { view = "style", mail = mail, state = state }
		elseif state.pane == "confirm-empty" and state.empty then
			reader = mailbox_views { view = "empty", mail = mail, state = state }
		elseif state.pane == "export" then
			reader = ui.column { class = "form", grow = true,
				ui.text { "Export original messages", class = "title" },
				ui.text { tostring(#(mail.move_selection or {})) .. " selected messages", weight = "semibold" },
				ui.text { "Choose a destination folder. Moonmail creates a new private subfolder containing exact, hash-verified .eml files and a completion manifest. Existing files are preserved.", tone = "muted" },
				ui.text { "Exports include the selected message on each checked row, not hidden replies. Import the resulting folder to recover message contents. Folder membership, flags, drafts, settings and credentials are not part of this export.", tone = "muted" },
				ui.row { ui.button { label = "Choose destination…", disabled = #(mail.move_selection or {}) == 0, msg = { export_messages = mail.move_selection, scope = mail.action_scope } }, ui.button { label = "Back to mail", msg = "mail" } },
			}
		elseif state.pane == "confirm-expunge" and state.expunge then
			local item = state.expunge
			reader = ui.column { class = "form", grow = true,
				ui.text { "Confirm permanent deletion", class = "title" },
				ui.text { if item.message then "Permanently delete “" .. item.subject .. "” from " .. item.name .. "?" else "Permanently delete all messages from the last synced inventory of " .. item.name .. "?" },
				ui.text { item.account .. " · This removes the server copies and cannot be undone." },
				ui.row { ui.button { label = "Cancel", msg = "organize" }, ui.button { label = "Confirm permanent deletion", msg = { confirm_expunge = true } } },
			}
		elseif state.pane == "organize" then
			local items = { ui.text { "Move & folders", class = "title" },
				ui.text { "Move the selected message or checked rows. Remote moves upload while sync is active.", class = "muted" },
				ui.text { "Archive and Trash use server folder roles. Assign an override below if a role is missing or ambiguous.", class = "muted" },
				ui.row { action("Archive", "archive_messages"), action("Trash", "trash_messages"), ui.button { label = "Manage folders…", msg = "folders", small = true }, ui.button { label = "Mail operations", msg = "operations", small = true }, ui.button { label = "Back to mail", msg = "mail", small = true } },
				ui.row {
					action("Mark selected read", "selection_flag", { messages = mail.move_selection, scope = mail.action_scope, kind = "seen", value = true }),
					action("Mark selected unread", "selection_flag", { messages = mail.move_selection, scope = mail.action_scope, kind = "seen", value = false }),
					action("Flag selected", "selection_flag", { messages = mail.move_selection, scope = mail.action_scope, kind = "flagged", value = true }),
					action("Unflag selected", "selection_flag", { messages = mail.move_selection, scope = mail.action_scope, kind = "flagged", value = false }),
				},
				ui.button { label = "Tags & keywords…", small = true, msg = "tags" },
				ui.row {
					action("Mark All as Read", "mark_mailbox_read"),
					ui.button { label = "Color & symbol…", small = true, disabled = not mail.mailbox, msg = "mailbox-style" },
					if mail.empty_folder then ui.button { label = "Empty “" .. mail.empty_folder.name .. "”…", small = true, msg = { empty_prompt = mail.empty_folder } } else nil,
				},
			}
			for _, folder in mail.deletion_folders or {} do
				table.insert(items, ui.row { ui.text { folder.account .. " · " .. folder.name },
					ui.button { label = if folder.role == "trash" then "Empty Trash…" else "Empty Junk…", msg = { expunge_prompt = folder } },
					if selected and folder.id == mail.mailbox and folder.selected_uid then ui.button { label = "Delete Permanently…", msg = { expunge_prompt = folder, message = selected.summary.id, subject = selected.summary.subject } } else nil,
				})
			end
			for _, folder in mail.mailboxes or {} do
				if folder.selectable then table.insert(items, ui.row { padding = "small", align = "center",
					ui.column { grow = true, ui.text { folder.name, weight = "semibold" }, ui.text { folder.account .. (if folder.role then " · " .. folder.role else ""), tone = "muted", size = "small" } },
					action("Move here", "move_messages", { id = folder.id }),
					action("Copy here", "copy_messages", { id = folder.id }),
					action("Use as Archive", "folder_role", { id = folder.id, role = "archive" }),
					action("Use as Trash", "folder_role", { id = folder.id, role = "trash" }),
					action("Use as Drafts", "folder_role", { id = folder.id, role = "drafts" }),
					action("Use as Sent", "folder_role", { id = folder.id, role = "sent" }),
					action("Use as Junk", "folder_role", { id = folder.id, role = "junk" }),
					action("Server default", "folder_role", { id = folder.id, role = "default" }),
				}) end
			end
			reader = ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
		elseif state.pane == "operations" then
			local items = { ui.text { "Mail operations", class = "title" },
				ui.text { "Queued moves survive restart. Sync processes up to 100 per run. Uncertain moves are never automatically repeated.", class = "muted" },
				ui.text { tostring(mail.unresolved_operations or 0) .. " unresolved · showing up to 100 records per group, unresolved first", class = "muted" },
				ui.row { ui.button { label = "Sync now", small = true, disabled = mail.busy or mail.demo, msg = { action = "sync" }, to = "provider:mail" }, ui.button { label = "Tags & keyword recovery", small = true, msg = "tags" }, ui.button { label = "Back to mail", small = true, msg = "mail" } },
			}
			for _, item in mail.remote_operations or {} do
				table.insert(items, ui.row { ui.text { item.kind .. (if item.subject and item.subject ~= "" then " · " .. item.subject else "") .. " · " .. item.account .. " · " .. item.mailbox .. (if item.uid > 0 then " · UID " .. tostring(item.uid) else "") .. " · " .. item.state },
					if item.kind == "Draft upload" then ui.button { label = "I checked Drafts for this copy — retry", disabled = mail.busy, msg = { action = "retry_draft_upload", message_id = item.message_id }, to = "provider:mail" } else nil,
					if item.kind == "Delete" and item.state == "stale" then action("Dismiss changed UIDVALIDITY", "expunge_dismiss", { id = item.id }) else nil,
					if item.kind == "Delete" and (item.state == "unknown" or item.state == "unsupported") then action("Retry verified UID", "expunge_retry", { id = item.id }) else nil,
				})
			end
			for _, item in mail.move_operations or {} do
				table.insert(items, ui.column { padding = "normal", gap = "small",
					ui.text { item.subject, weight = "semibold" },
					ui.text { (if item.kind == "copy" then "Copy · " else "Move · ") .. item.account .. " · " .. item.source .. " → " .. item.destination },
					ui.text { item.state .. (if item.detail ~= "" then " · " .. item.detail else " · Waiting for Sync"), tone = if item.state == "unknown" or item.state == "failed" then "accent" else "muted" },
					if item.state == "queued" or item.state == "failed" then action("Cancel", "cancel_move", { id = item.id }) else nil,
					if item.state == "unknown" then action("I checked both folders — dismiss", "dismiss_move", { id = item.id }) else nil,
				})
			end
			for _, item in mail.folder_operations or {} do
				local change = item.change
				table.insert(items, ui.column { padding = "normal", gap = "small",
					ui.text { "Folder " .. change.kind .. " · " .. item.account, weight = "semibold" },
					ui.text { if change.kind == "rename" then change.source .. " → " .. change.destination else change.name },
					ui.text { item.state .. " · " .. (if item.detail ~= "" then item.detail else "Waiting for Sync"), tone = if item.state == "unknown" or item.state == "failed" then "accent" else "muted" },
					if item.state == "queued" or item.state == "failed" then action("Cancel folder change", "folder_cancel", { id = item.id }) else nil,
					if item.state == "unknown" then action("I inspected the folder outcome — dismiss", "folder_dismiss", { id = item.id }) else nil,
				})
			end
			if #(mail.remote_operations or {}) == 0 and #(mail.move_operations or {}) == 0 and #(mail.folder_operations or {}) == 0 then table.insert(items, ui.text { "No transfer or folder operations yet. Keyword edits are shown in Tags.", tone = "muted" }) end
			reader = ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
		elseif outgoing then
			local preview = mail.outbox_reader or {}
			local item
			for _, row in mail.outbox or {} do if row.id == preview.id then item = row; break end end
			if item then
				reader = ui.column { grow = true, gap = "none",
					ui.column { class = "reader-head", gap = "none", shrink = false,
						header_field("From", item.sender, 68),
						header_field("Subject", if item.subject == "" then "(No subject)" else item.subject, 68),
						header_field("Queued", item.date_label, 68),
						header_field("Recipients", table.concat(item.recipients, ", "), 68),
					},
					ui.column { class = "reader-notice", padding = "small", gap = "small", shrink = false,
						ui.text { delivery_label(item) .. (if item.detail ~= "" then " · " .. item.detail else ""), weight = "medium" },
						if item.state == "unknown" and item.detail == "" then ui.text { "Check Sent before composing a replacement.", tone = "muted" } else nil,
						if item.sent_copy_state == "verified" or item.sent_status == "visible" then ui.text { "Copy verified in Sent", tone = "muted" }
						elseif item.state == "sent" or item.state == "unknown" then ui.text {
							if item.sent_copy_state == "unknown" then "Sent filing outcome unknown. Check for an existing copy."
							elseif item.sent_copy_state == "confirm" or item.sent_copy_state == "saved" then "Sent copy filed. Awaiting verification."
							elseif item.sent_status == "ambiguous" then "Multiple matching messages in Sent."
							elseif item.sent_status == "untracked" then "This older message has no tracked Message-ID."
							else "Sent copy unverified.", tone = "muted" } else nil,
						if (item.state == "queued" or item.state == "failed") and not item.editable then ui.text { "Older entry: no saved draft snapshot available for editing.", tone = "muted" } else nil,
						ui.row {
							if item.can_verify and item.sent_copy_state ~= "verified" and item.sent_status ~= "visible" then ui.button { label = if item.sent_copy_state == "unknown" or item.sent_copy_state == "confirm" or item.sent_copy_state == "saved" then "Check Sent copy" else "Check and file Sent copy", small = true, disabled = mail.demo or mail.busy, msg = { action = "outbox_verify", id = item.id } } else nil,
							if item.sent_message then ui.button { label = "Show Sent copy", small = true, msg = { action = "outbox_sent", id = item.id } } else nil,
							if item.state == "queued" then ui.button { label = "Send queued message", small = true, disabled = mail.demo or mail.busy, msg = { action = "send", id = item.id }, to = "provider:mail" } else nil,
							if item.state == "failed" then ui.button { label = "Retry submission", small = true, disabled = mail.demo or mail.busy, msg = { action = "outbox_retry", id = item.id }, to = "provider:mail" } else nil,
							if item.editable then ui.button { label = "Return to drafts", small = true, msg = { action = "outbox_edit", id = item.id } } else nil,
							if item.state == "queued" or item.state == "failed" then action("Cancel", "outbox_cancel", { id = item.id }) else nil,
						},
					},
					if preview.unavailable then ui.column { grow = true, padding = "normal", ui.text { "Message content unavailable", tone = "muted" } }
					elseif (mail.preferences or {}).reader_renderer == "native" then
						ui.column { grow = true, ui.view { name = "outbox-reader", id = "outbox-native", props = { revision = preview.revision } } }
					else ui.column { grow = true, ui.browser { id = "outbox-body", url = preview.url } },
				}
			else
				reader = ui.column { grow = true, justify = "center", align = "center", ui.text { if #(mail.outbox or {}) > 0 then "Select a message" elseif mail.outbox_show_history then "Outbox is empty" else "Outbox is empty. Verified messages are in sent history.", tone = "muted" } }
			end
		elseif state.pane == "links" then
			local links = mail.reader_links or { items = {} }
			local items = { ui.text { "Message links", class = "title" }, ui.text { "Open an HTTP(S) link in your system browser. The email reader stays local.", tone = "muted" }, ui.row { ui.button { label = "Back to mail", small = true, msg = "mail" } } }
			for index, url in links.items or {} do
				table.insert(items, ui.row { align = "center", shrink = false, padding = "normal", ui.column { grow = true, ui.text { url, truncate = true, copy = url, tooltip = url } }, ui.button { label = "Open in browser", small = true, msg = { action = "reader_link", message = if selected then selected.summary.id else 0, index = index - 1 }, to = "provider:mail" } })
			end
			if links.truncated then table.insert(items, ui.text { "Showing up to 100 links from the first 512 KiB of each message alternative.", tone = "muted" }) end
			if #(links.items or {}) == 0 then table.insert(items, ui.text { "No supported links found.", tone = "muted" }) end
			reader = ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
		elseif state.pane == "attachments" then
			local items = { ui.text { "Attachments", class = "title" },
				ui.text { if selected then selected.summary.subject else "Select a message", tone = "muted" },
				ui.text { "Save decoded files locally. Choose a new filename; existing files are not replaced.", tone = "muted" },
				ui.button { label = "Back to mail", msg = "mail", small = true },
			}
			for _, item in mail.attachments or {} do
				table.insert(items, ui.row { padding = "normal", align = "center", shrink = false,
					ui.column { grow = true, gap = "small", ui.text { item.name, weight = "semibold", truncate = true }, ui.text { item.media_type .. " · " .. file_size(item.bytes) .. (if item.inline then " · inline" else ""), tone = "muted", truncate = true } },
					ui.button { label = "Quick Look", small = true, msg = { action = "attachment_preview", message = mail.attachment_message, part = item.id }, to = "provider:mail" },
					ui.button { label = "Save As…", small = true, msg = { save_attachment = item.id, message = mail.attachment_message, name = item.name } },
				})
			end
			if mail.attachment_message and #(mail.attachments or {}) == 0 then table.insert(items, ui.text { "This message has no attachments.", tone = "muted" }) end
			reader = ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
		elseif state.pane == "drafts" then
			local page = mail.drafts or { rows = {} }
			local items = page.rows or {}
			reader = ui.column { grow = true, gap = "none",
				ui.row { class = "drafts-heading", height = 48, shrink = false, align = "center",
					ui.text { "Drafts", class = "title" }, ui.text { tostring(mail.draft_count or 0) .. " saved", tone = "muted", size = "small" }, ui.spacer {},
					ui.button { label = "New message", icon = "square-pen", msg = "compose", small = true },
				},
				ui.row { height = 25, shrink = false, gap = "none", class = "mail-table-heading", cell("To", 240, true), cell("Subject", nil, true), cell("Account", 200, true), cell("Modified · UTC ↓", 180, true, nil, true) },
				if #items > 0 then ui.list { id = "drafts-list", count = #items, row_height = ROW, grow = true,
					row = function(i)
						local draft = items[i]
						return ui.row { height = ROW, shrink = false, align = "center", gap = "none", class = if i % 2 == 0 then "mail-table-row mail-table-row-even" else "mail-table-row",
							selected = mail.draft ~= nil and mail.draft.id == draft.id, tooltip = "Open in the composer window", msg = { action = "draft_open", id = draft.id },
							cell(if draft.recipients ~= "" then draft.recipients else "No recipients", 240, false), cell(if draft.subject ~= "" then draft.subject else "(No subject)", nil, false), cell(draft.account, 200, false, "muted"), cell(string.sub(draft.updated_label or "", 6, 22), 180, false, "muted"),
						}
					end,
				} else ui.column { grow = true, padding = "large", align = "center", justify = "center", ui.text { "No drafts on this page", tone = "muted" } },
				ui.row { class = "mail-table-footer", height = 30, shrink = false, align = "center", ui.text { "Newest edits first · click a draft to continue writing", size = "small", tone = "muted" }, ui.spacer {}, action("First", "drafts_first"), ui.button { label = "Next", small = true, disabled = not page.next, msg = { action = "drafts_next" }, to = "provider:mail" } },
			}
		elseif state.pane == "people" then
			local people = mail.people or {}
			reader = ui.column { grow = true, gap = "none",
				ui.row { class = "drafts-heading", height = 48, shrink = false, align = "center",
					ui.text { "People", class = "title" }, ui.text { tostring(#people) .. " you write to most", tone = "muted", size = "small" }, ui.row { grow = true },
					ui.button { label = "Refresh", icon = "refresh-cw", small = true, msg = { action = "people" }, to = "provider:mail" },
				},
				ui.row { height = 25, shrink = false, gap = "none", class = "mail-table-heading", cell("Name", 220, true), cell("Address", nil, true), cell("Sent", 70, true), cell("Received", 80, true), cell("Total ↓", 80, true, nil, true) },
				if #people > 0 then ui.list { id = "people-list", count = #people, row_height = ROW, grow = true,
					row = function(i)
						local person = people[i]
						local query = "sender-address:" .. person.address .. " OR recipient-address:" .. person.address
						return ui.row { height = ROW, shrink = false, align = "center", gap = "none", class = if i % 2 == 0 then "mail-table-row mail-table-row-even" else "mail-table-row",
							tooltip = "Show all mail with " .. person.name, msg = { action = "search", value = query, person = true },
							cell(person.name, 220, false), cell(person.address, nil, false, "muted"), cell(tostring(person.sent), 70, false), cell(tostring(person.received), 80, false), cell(tostring(person.sent + person.received), 80, false),
						}
					end,
				} else ui.column { grow = true, padding = "large", align = "center", justify = "center", ui.text { "No one yet: people appear once you have written to them and they have written back", tone = "muted" } },
				ui.row { class = "mail-table-footer", height = 30, shrink = false, align = "center", ui.text { "Ranked by messages exchanged both ways · Junk and Trash ignored · click a person to see your mail with them", size = "small", tone = "muted" } },
			}
		elseif state.pane == "searches" then
			local items = { ui.text { "Saved searches", class = "title" },
				ui.text { "Search fields: subject:, body:, from:, to:, cc:, account:, in:, keyword:, tag:, sender-address:, recipient-address:, is:unread/read/starred, after:YYYY-MM-DD, before:YYYY-MM-DD.", tone = "muted" },
				ui.text { 'Use uppercase AND, OR, NOT and parentheses. Adjacent terms mean AND. Double quotes keep phrases together. Dates use UTC midnight; after is inclusive, before exclusive.', tone = "muted" },
				ui.text { "Current query: " .. (mail.search or ""), weight = "semibold" },
				ui.input { id = "saved-search-name", value = state.search_name or "", placeholder = "Name this query", change = "search-name" },
				ui.row { action("Save query", "search_save", { name = state.search_name or "", sources = state.search_sources or {} }), ui.button { label = "Back to mail", small = true, msg = "mail" } },
				ui.text { "Saving the same name replaces its query and sources. Selected sources are combined with OR, then filtered by this query. No sources means all mail.", tone = "muted" },
				ui.row { ui.text { tostring(#(state.search_sources or {})) .. " sources selected for saving", tone = "muted" }, ui.button { label = "Clear sources", small = true, msg = { clear_search_sources = true } } },
			}
			for _, saved in mail.saved_searches or {} do
				local source_names = {}
				for _, id in saved.sources or {} do
					for _, source in mail.saved_searches or {} do if source.id == id then table.insert(source_names, source.name) end end
				end
				table.insert(items, ui.row { padding = "normal", shrink = false, align = "center",
					ui.column { grow = true, ui.text { saved.name, weight = "semibold", truncate = true }, ui.text { saved.source, tone = "muted", truncate = true }, ui.text { "Sources: " .. (if #source_names == 0 then "All mail" else table.concat(source_names, " OR ")), tone = "muted", truncate = true } },
					ui.button { label = if table.find(state.search_sources or {}, saved.id) then "Source ✓" else "Use source", small = true, msg = { search_source = saved.id } },
					ui.button { label = "Open", small = true, msg = { action = "search_open", id = saved.id, source = saved.source, name = saved.name, sources = saved.sources } },
					ui.button { label = "Partitions", small = true, msg = { action = "partition_open", id = saved.id } },
					ui.button { label = "Edit", small = true, msg = { action = "search_open", id = saved.id, source = saved.source, name = saved.name, sources = saved.sources, edit = true } },
					action("Remove", "search_delete", { id = saved.id }),
				})
			end
			reader = ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
		elseif state.pane == "identities" then
			reader = identities_view(state, mail)
		else
			reader = if selected then ui.column { grow = true, gap = "none",
				ui.column { class = "reader-head", gap = "none", shrink = false,
					header_field("From", selected.summary.sender .. " <" .. selected.summary.address .. ">"),
					header_field("Subject", selected.summary.subject),
					header_field(if mail.date_header then "Date" else "Sort date", selected.summary.date_label),
					if mail.received_date and mail.received_date ~= "" then header_field("Received", mail.received_date) else nil,
					table.unpack(reader_fields(mail, selected)),
				},
				reader_strip(mail),
				ui.row { class = "reader-notice", height = 27, shrink = false, align = "center",
					ui.icon { name = "shield", size = "small" },
					ui.text { if mail.reader_source == "raw" then "Raw message · read-only" elseif mail.reader_source == "html" then "HTML source · read-only" elseif selected.html and state.rich then "HTML" else "Plain text", size = "small" },
					if mail.selected_muted then ui.icon { name = "bell-off", size = "small" } else nil,
					if mail.selected_muted then ui.text { "Muted thread", size = "small", tone = "muted" } else nil,
					if mail.selected_muted and mail.mute_account then ui.button { label = if mail.mute_archive then "New replies: read + archived" else "New replies: read", small = true, variant = "ghost",
						tooltip = "Toggle whether this account's muted replies that reach the Inbox also move to its Archive folder",
						msg = { action = "mute_archive", account = mail.mute_account, value = not mail.mute_archive }, to = "provider:mail" } else nil,
					ui.spacer {},
					if (mail.unsubscribe or {}).available then ui.button { label = "Unsubscribe…", small = true, variant = "ghost", msg = { unsubscribe_prompt = selected.summary.id } } else nil,
					ui.button { label = "Save .eml…", small = true, variant = "ghost", msg = { save_message = selected.summary.id } }, ui.button { label = "Links…", small = true, variant = "ghost", msg = "links" }, ui.button { label = "Attachments…", small = true, variant = "ghost", msg = { action = "attachments", message = selected.summary.id } },
					ui.button { label = "Raw", small = true, variant = if mail.reader_source == "raw" then "outline" else "ghost", tooltip = "Show Raw Message (verified original, read-only)", msg = { action = "reader_source", value = "raw", message = selected.summary.id }, to = "provider:mail" },
					ui.button { label = "Source", small = true, variant = if mail.reader_source == "html" then "outline" else "ghost", tooltip = "Show HTML Source (read-only)", msg = { action = "reader_source", value = "html", message = selected.summary.id }, to = "provider:mail", disabled = not selected.html },
					ui.button { icon = "zoom-out", small = true, variant = "ghost", tooltip = "Zoom Out", msg = { action = "reader_zoom", value = "out" }, to = "provider:mail" },
					ui.button { label = tostring(mail.reader_zoom or 100) .. "%", small = true, variant = "ghost", tooltip = "Actual Size", msg = { action = "reader_zoom", value = "actual" }, to = "provider:mail" },
					ui.button { icon = "zoom-in", small = true, variant = "ghost", tooltip = "Zoom In", msg = { action = "reader_zoom", value = "in" }, to = "provider:mail" },
					ui.button { label = if state.rich and selected.html then "Plain text" else "HTML", small = true, variant = "ghost", msg = "rich", disabled = not selected.html or mail.reader_source ~= nil },
				},
				unsubscribe_row(state, mail, selected),
				if mail.invitation_organizer then ui.button { label = "Email acceptance to " .. mail.invitation_organizer, small = true, icon = "calendar", disabled = mail.demo or mail.busy, msg = { action = "calendar_mail_accept", message = selected.summary.id }, to = "provider:mail" } else nil,
				if mail.reader_notice and mail.reader_notice ~= "" then ui.text { mail.reader_notice, size = "small", tone = "muted" } else nil,
				if state.rich and selected.html and mail.remote_images and mail.remote_images.present then
					ui.row { class = "reader-notice", height = 30, shrink = false, align = "center",
						ui.text { mail.remote_images.status, size = "small" }, ui.spacer {},
						if mail.remote_images.can_load then ui.button { label = "Load images", small = true,
							msg = { action = "reader_remote_images", message = selected.summary.id } } else nil,
					} else nil,
				if security_notice_visible(mail, selected) then security_notice { mail = mail, selected = selected } else nil,
				if mail.reader_images and mail.reader_images ~= "" then ui.text { mail.reader_images, size = "small", tone = "muted" } else nil,
				if #(mail.thread_warnings or {}) > 0 then ui.text { table.concat(mail.thread_warnings, "\n"), size = "small", tone = "muted" } else nil,
				ui.column { grow = true, if mail.preferences and mail.preferences.reader_renderer == "native" or (mail.security or {}).in_memory then
					ui.view { name = "mail-reader", id = "message-reader-native", props = { revision = mail.reader_revision, rich = state.rich and selected.html } }
				else ui.browser { id = "message-reader", url = if state.rich and mail.html_url ~= "" then mail.html_url else mail.plain_url } },
			} else ui.column { class = "form", ui.text { "No message selected", tone = "muted" } }
		end
		local no_action = not selected or mail.selected_moving
		local no_bulk = outgoing or not selected and (mail.checked_count or 0) == 0
		local count = if outgoing then (if mail.outbox_show_history then mail.outbox_count else mail.outbox_pending_count) or 0 else mail.page_count or 0
		-- True totals for every page of this list (scope_count), never the loaded page.
		local scope = mail.scope_count or { total = mail.page_count or 0, unread = 0 }
		local scope_unread = scope.unread or 0
		if not outgoing then count = scope.total or 0 end
		local count_label = if outgoing then tostring(count) else scope_number(scope.total, scope.total_more)
		local count_summary = if outgoing then count_label .. (if count == 1 then " message" else " messages") else count_label .. (if mail.threaded then (if count == 1 then " thread" else " threads") elseif count == 1 then " message" else " messages") .. (if scope_unread > 0 then " · " .. scope_number(scope_unread, scope.unread_more) .. " unread" else "")
		-- Panes own one inset border each. Split handles still resize, but
		-- their overlay hairlines would double borders and disappear behind WebKit.
		local position = (mail.preferences or {}).list_position or "automatic"
		local effective_position = if position == "left" or (position == "automatic" and layout == "mail") then "left" else "top"
		local mail_body
		if state.pane ~= "mail" and not outgoing then
			mail_body = reader
		else
			local related_asc = (mail.related_sort == "date" or mail.related_sort == nil) and mail.related_ascending == true
			local related = table.clone((mail.related or {}).rows or {})
			if mail.related and mail.related.anchor then
				if related_asc then table.insert(related, mail.related.anchor) else table.insert(related, 1, mail.related.anchor) end
			end
			local use_native_list = mail.native_list == true and not outgoing and not mail.scrambled
			local items = if use_native_list then {} else mail.rows
			local anchor = mail.anchor
			local key = mail.list_key or "initial"
			local threaded = mail.threaded
			local date_asc = (mail.sort == "date" or mail.sort == nil) and mail.ascending == true
			if not outgoing and nav_active and opt.selected_id then
				anchor = opt.selected_id
			end
			if not outgoing and not use_native_list and mut_active and items then
				local projected = {}
				for _, row in items do
					local row_key = tostring(row.id)
					if not opt.hidden[row_key] then
						local next_unread = opt.unread[row_key]
						local next_starred = opt.starred[row_key]
						if next_unread ~= nil or next_starred ~= nil then
							local copy = table.clone(row)
							if next_unread ~= nil then copy.unread = next_unread end
							if next_starred ~= nil then copy.starred = next_starred end
							table.insert(projected, copy)
						else
							table.insert(projected, row)
						end
					end
				end
				items = projected
			end
			local item_count = #(items or {})
			local p_row = mail.scroll_to_row
			local p_seq = mail.scroll_seq or 0
			local list_scroll_to = nil
			if not outgoing and not use_native_list then
				if key ~= list_viewport.key then
					list_viewport.key = key
					list_viewport.count = item_count
					list_viewport.at_bottom = date_asc
					list_viewport.last_provider_seq = p_seq
					if p_row and item_count > 0 then
						list_scroll_to = { row = math.clamp(p_row, 1, item_count), seq = p_seq * 10000 + list_viewport.auto_seq }
					elseif date_asc and item_count > 0 then
						list_scroll_to = { row = item_count, seq = p_seq * 10000 + list_viewport.auto_seq + 1 }
					end
				else
					local auto_row = nil
					if date_asc and item_count > list_viewport.count and list_viewport.at_bottom then
						list_viewport.auto_seq += 1
						auto_row = item_count
					end
					list_viewport.count = item_count
					if p_seq ~= list_viewport.last_provider_seq then
						list_viewport.last_provider_seq = p_seq
						if p_row then
							list_viewport.at_bottom = date_asc and p_row >= math.max(1, item_count - 2)
						end
					end
					if auto_row then
						list_scroll_to = { row = auto_row, seq = p_seq * 10000 + list_viewport.auto_seq }
					elseif p_row and p_seq > 0 and item_count > 0 then
						list_scroll_to = { row = math.clamp(p_row, 1, item_count), seq = p_seq * 10000 + list_viewport.auto_seq }
					elseif date_asc and item_count > 0 and list_viewport.auto_seq == 0 then
						list_scroll_to = { row = item_count, seq = 1 }
					end
				end
			end
			local list_font_size = (mail.preferences or {}).font_size or 12
			local list_font_family = (mail.preferences or {}).list_family or "JetBrains Mono"
			local list_columns = columns(mail, false, state)
			local list_header = table_header(false, state, mail)
			if outgoing then
				items = {}
				for _, entry in mail.outbox or {} do
					table.insert(items, { id = entry.id, sender = table.concat(entry.recipients, ", "), subject = if entry.subject == "" then "(No subject)" else entry.subject,
						date_label = entry.date_label, date_fmt = entry.date_fmt, delivery = delivery_label(entry) })
				end
				anchor = (mail.outbox_reader or {}).id
				key = "outbox-" .. tostring(if items[1] then items[1].id else 0)
				threaded = false
				list_columns = { { field = "sender", width = 200 }, { field = "subject", width = 0 }, { field = "delivery", width = 145 }, { field = "date", width = 156 } }
				list_header = ui.row { height = 25, shrink = false, gap = "none", class = "mail-table-heading",
					cell("Recipients", 200, true), cell("Subject", nil, true), cell("Delivery", 145, true), cell("Queued", 156, true, nil, true) }
			end
			local function native_list_view(mode)
				return ui.view {
					name = "mail-list",
					id = "message-list-native",
					props = {
						revision = mail.list_version or 0,
						selected = anchor or 0,
						mode = mode,
						font_family = list_font_family,
						font_size = list_font_size,
						columns = list_columns,
						opt_unread = if mut_active then opt.unread else {},
						opt_starred = if mut_active then opt.starred else {},
						opt_hidden = if mut_active then opt.hidden else {},
					},
				}
			end
			local shown = if outgoing then #items else mail.page_count or item_count
			local has_pages = outgoing or mail.previous or mail.more
			local list_footer = ui.row { height = 26, class = "mail-table-footer", shrink = false, align = "center",
				-- The Outbox footer trades the shown count for its history toggle.
				if outgoing then action(if mail.outbox_show_history then "Hide sent history" else "Show sent history", "outbox_history")
				else ui.text { tostring(shown) .. (if threaded then " threads" elseif shown == 1 then " message" else " messages") .. " shown", class = "muted" },
				ui.spacer {},
				if has_pages then action(if not outgoing and date_asc then "Latest" else "First", if outgoing then "outbox_first" else "first") else nil,
				if has_pages then ui.button { label = if not outgoing and date_asc then "Older" else "Previous", small = true, disabled = not (if outgoing then mail.outbox_previous else mail.previous), msg = { action = if outgoing then "outbox_previous" else "previous" }, to = "provider:mail" } else nil,
				if has_pages then ui.button { label = if not outgoing and date_asc then "Newer" else "Next", small = true, disabled = not (if outgoing then mail.outbox_more else mail.more), msg = { action = if outgoing then "outbox_more" else "next" }, to = "provider:mail" } else nil,
			}
			local use_native_related = mail.native_related == true and not outgoing and not mail.scrambled
			local related_count = if mail.related_count ~= nil then mail.related_count else #related
			local related_loading = if mail.related_loading ~= nil then mail.related_loading == true else (mail.related == nil and mail.anchor ~= nil)
			local related_more = if mail.related_more ~= nil then mail.related_more == true else (mail.related ~= nil and mail.related.next ~= nil)
			local related_scroll = if related_asc and #related > 0 then { row = #related, seq = 1 } else nil
			local correspondence_pane = if outgoing then nil else ui.column { grow = true, gap = "none",
				ui.row { height = 27, class = "correspondence-title", shrink = false, align = "center",
					ui.text { if mail.related_thread then "Reply Thread" else "Correspondence", weight = "medium" },
					ui.spacer {}, ui.text { tostring(related_count) .. " · anchor pinned", class = "muted" },
					ui.button { icon = "list", small = true, variant = "ghost", tooltip = if mail.related_thread then "Show Correspondence" else "Show reply thread", msg = { action = "related_mode", anchor = mail.anchor }, to = "provider:mail" },
				},
				table_header(true, state, mail),
				if use_native_related then ui.view {
					name = "mail-related-list",
					id = "correspondence-list-native",
					props = {
						revision = mail.related_version or 0,
						selected = (selected and selected.summary.id) or 0,
						related = true,
						loading = related_loading,
						font_family = list_font_family,
						font_size = list_font_size,
						columns = columns(mail, true, state),
					},
				} else rows(related, selected and selected.summary.id, true, (mail.related_key or "") .. (if mail.related_thread then "-thread" else "-pairs"), false, columns(mail, true, state), false, list_font_size, related_scroll, false, related_loading),
				if related_more or mail.related_previous then ui.row { height = 26, class = "mail-table-footer", shrink = false, align = "center", action("First", "related_first", { anchor = mail.anchor }), ui.button { label = "Next", small = true, disabled = not related_more, msg = { action = "related_next", anchor = mail.anchor }, to = "provider:mail" } } else nil,
			}
			if effective_position == "left" then
				local mail_app_list_pane = ui.column { grow = true, gap = "none",
					left_list_header(state, mail, outgoing),
					(not outgoing and first_sync_prompt(mail, sync)) or (if use_native_list then native_list_view("cards") else mail_app_rows(items, anchor, key, threaded, outgoing, list_font_size, list_scroll_to, not outgoing)),
					list_footer,
				}
				mail_body = ui.hsplit { id = "mail-app-columns-v1", divider = false,
					ui.pane { size = 390, min = 280, max = 640, fixed = true, class = "mail-pane-right",
						if outgoing then mail_app_list_pane else ui.vsplit { id = "mail-app-list-and-correspondence", divider = false,
							ui.pane { size = 500, min = 200, fixed = true, class = "mail-pane-bottom", mail_app_list_pane },
							ui.pane { min = 180, correspondence_pane },
						},
					},
					ui.pane { min = 360, reader },
				}
			else
				local message_list_pane = ui.column { grow = true, gap = "none",
					list_header,
					(not outgoing and first_sync_prompt(mail, sync)) or (if use_native_list then native_list_view("table") else rows(items, anchor, false, key, threaded, list_columns, outgoing, list_font_size, list_scroll_to, not outgoing, false)),
					list_footer,
				}
				mail_body = ui.vsplit { id = "message-table-and-preview", divider = false,
					ui.pane { size = 380, min = 160, fixed = true, class = "mail-pane-bottom", message_list_pane },
					ui.pane { min = 220,
						if outgoing then reader else ui.hsplit { id = "correspondence-and-reader", divider = false,
							ui.pane { size = 390, min = 260, max = 650, fixed = true, class = "mail-pane-right", correspondence_pane },
							ui.pane { min = 320, reader },
						},
					},
				}
			end
		end
		-- The assistant (mods/mail-agent) beside the mail, ⌘J; it opens by
		-- itself while a send the agent asked for waits for the user.
		local waiting = mail.agent and mail.agent.approvals and #mail.agent.approvals > 0
		if state.agent_open or waiting then
			mail_body = ui.hsplit { id = "mail-agent-split-v1", divider = false,
				ui.pane { min = 480, class = "mail-pane-right", mail_body },
				ui.pane { size = 380, min = 300, max = 640, fixed = true, ui.mount "mail-agent" },
			}
		end
		local alerts = ui.column { gap = "none", shrink = false,
			if showing_calendar and cal_state.error and cal_state.error ~= "" then ui.text { cal_state.error, class = "error" } elseif mail.error and mail.error ~= "" then ui.text { mail.error, class = "error" } else nil,
			if state.pane ~= "calendars" and not outgoing and (mail.checked_count or 0) > 0 then ui.row { height = 30, shrink = false, padding = "small", align = "center",
				ui.text { tostring(mail.checked_count) .. " message(s) checked · thread rows select only their representative", tone = "accent" },
				ui.spacer {}, action("Clear selection", "clear_selection"),
			} else nil,
		}
		local sync_status = sync.status or mail.status or "Opening local archive…"
		local sync_schedule = sync.sync_schedule or mail.sync_schedule or ""
		local syncing = if sync.syncing ~= nil then sync.syncing else mail.syncing
		local status_bar = ui.row { class = "status", height = 22, shrink = false, align = "center", ui.text { sync_status }, ui.spacer {}, ui.text { sync_schedule, tone = "muted" } }

		local cal_rev = if cal then (cal.revision or "") else ""
		local pending_mode = if state.calendar_pending and state.calendar_pending.revision == cal_rev then state.calendar_pending.mode else nil
		local active_cal_mode = pending_mode or (if cal then cal.mode else "month")
		local calendar_toolbar = if showing_calendar then
			ui.row { height = if layout == "mailmate" then 46 else 52, shrink = false, align = "center", drag = true, class = "toolbar-mail",
				if layout ~= "moonmail" or state.sidebar_hidden then ui.row { width = 76, shrink = false } else nil,
				if state.sidebar_hidden and layout ~= "mailmate" then circle_btn("panel-left", "Show sidebar · ⌥⌘S", "toggle-sidebar") else nil,
				circle_btn("panel-left", "Calendar sources", "calendar-sources", nil, false, state.calendar_sources),
				if cal and cal.selected and not cal.folder then circle_btn("plus", "New invitation", { calendar_compose = cal.invitation_id, day = cal.anchor }) else nil,
				ui.spacer {},
				calendar_switch { selected = active_cal_mode,
					options = {
						{ id = "day", label = "Day", msg = { calendar_mode = "day", revision = cal_rev } },
						{ id = "week", label = "Week", msg = { calendar_mode = "week", revision = cal_rev } },
						{ id = "month", label = "Month", msg = { calendar_mode = "month", revision = cal_rev } },
						{ id = "year", label = "Year", msg = { calendar_mode = "year", revision = cal_rev } },
					} },
				ui.spacer {}, ui.text { "Local time", tone = "muted" }, circle_btn("bot", "Assistant · ⌘J", "toggle-agent", nil, false, state.agent_open),
			} else nil
		local window
		if showing_calendar and layout == "mail" then
			window = ui.column { grow = true, gap = "none",
				calendar_toolbar,
				ui.row { grow = true, gap = "none",
					if not state.sidebar_hidden then mail_activity_bar(state.pane, mail, total_unread) else nil,
					ui.column { grow = true, gap = "none", alerts, mail_body },
				}, status_bar,
			}
		elseif layout == "mailmate" then
			window = ui.column { grow = true, gap = "none",
				calendar_toolbar or ui.row { class = "toolbar-mailmate", height = 46, shrink = false, align = "center", drag = true,
					ui.row { width = 76, shrink = false },
					flat_tool("panel-left", "Toggle sidebar · ⌥⌘S", "toggle-sidebar", nil, false, not state.sidebar_hidden, "muted-foreground"),
					mail_toolbar { mail = mail, sync = sync, layout = "mailmate", selected = selected, no_action = no_action, no_bulk = no_bulk, outgoing = outgoing },
					ui.spacer {},
					ui.row { align = "center", shrink = false, style = { gap = 6 }, msg = if outgoing then "outbox" else "mail",
						ui.text { title, style = { font_size = 13, weight = "semibold" } },
						ui.text { "· " .. count_summary, style = { font_size = 12, color = "muted-foreground" } },
						if mail.demo then ui.text { "Demo", class = "muted" } else nil,
					},
					ui.spacer {},
					if syncing then action("Stop Sync", "cancel_sync") else nil,
					list_layout_switch("mailmate", effective_position),
					search_field("mail-search-box", 210, 28, "Search messages", state), search_save(mail),
					flat_tool("bot", "Assistant · ⌘J", "toggle-agent", nil, false, state.agent_open, "muted-foreground"),
					ui.mount "feedback",
				},
				alerts,
				ui.row { grow = true, gap = "none",
					ui.column { width = 44, shrink = false, align = "center", class = "rail-compact",
						rail_btn("mails", "Mail", state.pane == "mail" or state.pane == "drafts" or state.pane == "outbox" or state.pane == "searches" or state.pane == "organize", "mail"),
						rail_btn("calendar", "Calendars", state.pane == "calendars", "calendars"),
						rail_btn("users", "People you write to most", state.pane == "people", "people"),
						rail_btn("list-checks", "Mail operations", state.pane == "operations", "operations"),
						ui.spacer {},
						rail_btn("settings", "Settings · ⌘,", state.pane == "settings", "settings"),
					},
					if showing_calendar then mail_body else ui.hsplit { id = "mailmate-layout-v1", divider = false,
						ui.pane { size = 220, min = 170, max = 340, fixed = true, visible = not state.sidebar_hidden, class = "sidebar mail-pane-right",
							ui.column { grow = true, scroll = true, style = { gap = 1 }, table.unpack(sidebar) },
						},
						ui.pane { min = 600, mail_body },
					},
				},
				status_bar,
			}
		elseif layout == "moonmail" then
			window = ui.column { grow = true, gap = "none",
				ui.hsplit { id = "moonmail-layout-v1", divider = false,
					ui.pane { size = 232, min = 190, max = 340, fixed = true, visible = not state.sidebar_hidden, class = "sidebar-moonmail mail-pane-right",
						ui.column { grow = true, gap = "none",
							ui.row { height = 48, shrink = false, align = "center", drag = true, style = { padding = { 0, 2, 0, 74 } },
								ui.spacer {},
								sq_btn("panel-left", "Toggle sidebar · ⌥⌘S", "toggle-sidebar", nil, false, false, "muted-foreground"),
							},
							ui.column { grow = true, scroll = true, style = { gap = 1 }, table.unpack(sidebar) },
							ui.row { height = 34, shrink = false, align = "center", class = "sidebar-footer", msg = "settings", tooltip = "Settings · ⌘,",
								ui.icon { name = "settings", style = { font_size = 15, color = "muted-foreground" } },
								ui.text { "Settings", style = { font_size = 13, color = "muted-foreground" } },
							},
						},
					},
					ui.pane { min = 600,
						ui.column { grow = true, gap = "none",
							calendar_toolbar or ui.row { class = "toolbar-moonmail", height = 52, shrink = false, align = "center", drag = true,
								if state.sidebar_hidden then ui.row { width = 72, shrink = false } else nil,
								if state.sidebar_hidden then sq_btn("panel-left", "Show sidebar · ⌥⌘S", "toggle-sidebar", nil, false, false, "muted-foreground") else nil,
								ui.row { shrink = false, align = "center", msg = if outgoing then "outbox" else "mail", ui.text { title, style = { font_size = 15, weight = "bold" } } },
								ui.text { count_summary, class = "mailbox-pill-badge" },
								if mail.demo then ui.text { "Demo", class = "muted" } else nil,
								ui.spacer {},
								if syncing then action("Stop Sync", "cancel_sync") else nil,
								mail_toolbar { mail = mail, sync = sync, layout = "moonmail", selected = selected, no_action = no_action, no_bulk = no_bulk, outgoing = outgoing },
								list_layout_switch("moonmail", effective_position),
								search_field("mail-search-sq", 185, 30, "Search", state), search_save(mail),
								sq_btn("bot", "Assistant · ⌘J", "toggle-agent", nil, false, state.agent_open, "muted-foreground"),
								ui.mount "feedback",
							},
							alerts,
							mail_body,
						},
					},
				},
				status_bar,
			}
		else
			-- Mail.app layout (Variant B with activity bar)
			window = ui.column { grow = true, gap = "none",
				ui.hsplit { id = "mail-app-sidebar-v1", divider = false,
					ui.pane { size = 272, min = 220, max = 380, fixed = true, visible = not state.sidebar_hidden, class = "mail-pane-right",
						ui.column { grow = true, style = { background = "settings-sidebar" }, gap = "none",
							ui.row { height = 52, shrink = false, align = "center", drag = true, class = "sidebar-mail-head",
								ui.row { width = 76, shrink = false },
								ui.spacer {},
								circle_btn("panel-left", "Hide sidebar · ⌥⌘S", "toggle-sidebar"),
							},
							ui.row { grow = true, gap = "none",
								mail_activity_bar(state.pane, mail, total_unread),
								ui.column { grow = true, scroll = true, class = "sidebar-mail", table.unpack(sidebar) },
							},
						},
					},
					ui.pane { min = 600,
						ui.column { grow = true, gap = "none",
							ui.row { class = "toolbar-mail", height = 52, shrink = false, align = "center", drag = true,
								if state.sidebar_hidden then ui.row { width = 76, shrink = false } else nil,
								if state.sidebar_hidden then circle_btn("panel-left", "Show sidebar · ⌥⌘S", "toggle-sidebar") else nil,
								ui.column { gap = "none", shrink = false, msg = if outgoing then "outbox" else "mail",
									ui.text { title, style = { font_size = 14, weight = "semibold" } },
									ui.text { count_summary .. (if mail.demo then " · Demo" else ""), style = { font_size = 11, color = "muted-foreground" } },
								},
								ui.spacer {},
								if syncing then action("Stop Sync", "cancel_sync") else nil,
								mail_toolbar { mail = mail, sync = sync, layout = "mail", selected = selected, no_action = no_action, no_bulk = no_bulk, outgoing = outgoing },
								list_layout_switch("mail", effective_position),
								search_field("mail-search-pill", 190, 32, "Search", state), search_save(mail),
								circle_btn("bot", "Assistant · ⌘J", "toggle-agent", nil, false, state.agent_open),
								ui.mount "feedback",
							},
							alerts,
							mail_body,
						},
					},
				},
				status_bar,
			}
		end
		return scramble_view { tree = window, enabled = mail.scrambled }
	end,
}
