local scramble_view = use "scramble-view"
local layout_button = use "layout-button"

local function lbtn(layout, opts)
	local props = table.clone(opts)
	props.layout = layout
	if props.compact == nil then props.compact = true end
	return layout_button(props)
end

local function action(layout, label, name, extra, opts)
	local msg = extra or {}
	msg.action = name
	return layout_button {
		layout = layout,
		label = label,
		compact = if opts and opts.compact ~= nil then opts.compact else true,
		variant = opts and opts.variant,
		icon = opts and opts.icon,
		disabled = opts and opts.disabled,
		tooltip = opts and opts.tooltip,
		msg = msg,
		to = "provider:mail",
	}
end

local ROW = 22
local calendars = use "calendars"
local layout_segmented = use "layout-segmented"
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
local mail_operations = use "mail-operations"
local dry_run = use "dry-run"
local DEFAULT_COLUMNS = { { field = "sender", width = 220, visible = true }, { field = "subject", width = 0, visible = true }, { field = "date", width = 156, visible = true } }
local COLUMN_LABELS = { sender = "From", subject = "Subject", date = "Date", recipients = "To", spamsieve_score = "SpamSieve Score" }
local COLUMN_DEFAULTS = { sender = 220, date = 156, recipients = 220, spamsieve_score = 115 }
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

local function cell(text, width, is_heading, tone, last, extra_class, color)
	local cls = if is_heading then (if last then "mail-table-heading-cell mail-table-heading-last" else "mail-table-heading-cell") else "mail-table-cell"
	if extra_class then cls ..= " " .. extra_class end
	return ui.column {
		width = width,
		gap = "none",
		grow = width == nil,
		shrink = width == nil,
		justify = "center",
		class = cls,
		ui.text { text, truncate = true, tone = if color then nil else tone, style = if color then { color = color } else nil, weight = if is_heading then "semibold" else "normal" },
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

local function date_cell(mail, width, font_size, related, color)
	local left, right = adaptive_date_parts(mail, width, font_size, related)
	if not right then
		return cell(left, width, false, nil, nil, nil, color)
	end
	local text_style = if color then { color = color } else nil
	return ui.row {
		width = width,
		shrink = false,
		align = "center",
		gap = "small",
		class = "mail-table-cell",
		ui.column { grow = true, shrink = true, ui.text { left, truncate = true, style = text_style } },
		ui.text { right, style = text_style },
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
		local node = if column.field == "recipients" or column.field == "spamsieve_score" then cell(COLUMN_LABELS[column.field], inner_width, true, nil, false, extra_class)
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
		if not related then ui.row { width = 24, shrink = false, align = "center", justify = "center", class = "mail-table-heading-cell", style = { padding = 0 }, tooltip = "Checked for bulk actions", ui.icon { name = "square-check", size = "small" } } else nil,
		if not related then cell("●", 24, true) else nil,
		if not related then ui.row { width = 24, shrink = false, align = "center", justify = "center", class = "mail-table-heading-cell", style = { padding = 0 }, tooltip = "Flagged", ui.icon { name = "app-flag", size = "small" } } else nil,
		if not related then ui.row { width = 22, shrink = false, align = "center", justify = "center", class = "mail-table-heading-cell", tooltip = "Attachments", ui.icon { name = "paperclip", size = "small" } } else nil,
		table.unpack(headings),
	}
end

local function first_sync_prompt(mail, sync, layout)
	if not mail.account or #(mail.mailboxes or {}) > 0 then return nil end
	local paused = (mail.preferences or {}).sync_paused
	local schedule = (sync and sync.sync_schedule) or mail.sync_schedule
	if not paused and schedule ~= "Manual" then return nil end
	return ui.column { grow = true, padding = "large", justify = "center", align = "center",
		ui.text { if paused then "Sync is paused" else "Ready for your first sync", tone = "muted" },
		action(layout, if paused then "Resume sync" else "Sync now", "sync", nil, { variant = "primary", icon = "refresh-cw", compact = false }),
	}
end

local function thread_disclosure(mail, on_bright)
	if not mail.branch and (mail.thread_count or 1) <= 1 then return nil end
	return ui.row { width = 20, height = ROW, align = "center", justify = "center", tooltip = if mail.expanded then "Collapse replies" else "Expand replies",
		cursor = "pointer",
		pointer = { row_disclosure = { action = if mail.branch then "thread_branch" else "expand", group = mail.group, id = mail.id } },
		ui.icon { name = if mail.expanded then "chevron-down" else "chevron-right", size = "small", style = if on_bright then { color = "#ffffffc8" } else nil } }
end

local function rows(messages, selected_id, multi_selected, related, key, threaded, layout, outgoing, font_size, scroll_to, follow_bottom, loading, opt_mut)
	local items = messages or {}
	if #items == 0 then
		return ui.column { grow = true, padding = "large", justify = "center", align = "center",
			ui.text { if loading then "Loading…" elseif related then "No related messages" else "No messages", tone = "muted" },
		}
	end
	local disclosure = "subject"
	for _, column in layout do if column.field == "sender" then disclosure = "sender" end end
	return ui.list {
		id = (if related then "related-" else "messages-") .. key,
		count = #items, row_height = ROW, grow = true,
		follow = follow_bottom,
		scrollbar = "always",
		scroll_to = scroll_to,
		row = function(i)
			local mail = items[i]
			if mail.thread_pager then
				return ui.row { key = "pager-" .. tostring(mail.id), height = ROW, shrink = false, gap = "normal", align = "center", padding = "none", class = "mail-table-row",
					ui.column { width = 74 }, ui.text { "Replies", tone = "muted" },
					ui.row { height = ROW, msg = { action = "thread_first", id = mail.id, cursor = mail.thread_cursor }, to = "provider:mail", ui.text { "First", tone = "accent" } },
					if mail.thread_more then ui.row { height = ROW, msg = { action = "thread_next", id = mail.id, cursor = mail.thread_cursor }, to = "provider:mail", ui.text { "Next 100", tone = "accent" } } else ui.text { "End of thread", tone = "muted" },
				}
			end
			local row_key = tostring(mail.id)
			local unread = mail.unread
			local starred = mail.starred
			local hidden = false
			if opt_mut then
				if opt_mut.unread[row_key] ~= nil then unread = opt_mut.unread[row_key] end
				if opt_mut.starred[row_key] ~= nil then starred = opt_mut.starred[row_key] end
				hidden = opt_mut.hidden[row_key] == true
			end
			local is_selected = if multi_selected then mail.checked == true else selected_id == mail.id
			local bright = is_selected and not related
			local text_color = if bright then (if hidden then "#ffffffa8" else "#ffffff") else nil
			local cells = {}
			for _, column in layout do
				local width = if column.width == 0 then nil else column.width
				if column.field == "date" then
					table.insert(cells, date_cell(mail, width, font_size, related, text_color))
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
								thread_disclosure(mail, bright),
							},
							cell(value, nil, false, if hidden then "muted" else nil, nil, nil, text_color),
						})
					else
						table.insert(cells, cell(value, width, false, if hidden then "muted" else nil, nil, nil, text_color))
					end
				end
			end
			local row_class = if bright then "mail-table-row-primary-selected" elseif i % 2 == 0 then "mail-table-row mail-table-row-even" else "mail-table-row"
			return ui.row {
				key = row_key,
				height = ROW, shrink = false, gap = "none", padding = "none",
				class = row_class,
				selected = is_selected,
				cursor = if outgoing then nil else "pointer",
				msg = if outgoing then { action = "outbox_select", id = mail.id } else nil,
				pointer = if outgoing then nil else { row_click = mail.id, related = related },
				if not related and not outgoing then ui.row { width = 24, shrink = false, align = "center", justify = "center", cursor = "pointer", pointer = { row_checkbox = mail.id }, tooltip = "Select this message for a bulk move (a thread row selects only its representative)", ui.icon { name = if mail.checked then "square-check" else "square", size = "small", tone = if bright then nil elseif mail.checked then "accent" else "muted", style = if bright then { color = if mail.checked then "#ffffff" else "#ffffffc8" } else nil } } else nil,
				if not related and not outgoing then cell(if unread then "●" else "", 24, false, if bright then nil else "accent", nil, nil, if bright then "#ffffff" else nil) else nil,
				if not related and not outgoing then ui.row { width = 24, shrink = false, align = "center", justify = "center", if starred then ui.icon { name = "app-flag", style = { font_size = 13, color = if bright then "flag-selected" else "flag" } } else nil } else nil,
				if not related and not outgoing then ui.row { width = 22, shrink = false, align = "center", justify = "center", if mail.attachments then ui.icon { name = "paperclip", size = "small", tone = if bright then nil else "muted", style = if bright then { color = "#ffffffc8" } else nil } else nil } else nil,
				table.unpack(cells),
			}
		end,
	}
end

local function mail_app_rows(messages, selected_id, multi_selected, key, threaded, outgoing, list_font_size, scroll_to, follow_bottom, opt_mut)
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
		follow = follow_bottom,
		scrollbar = "always",
		scroll_to = scroll_to,
		row = function(i)
			local mail = items[i]
			if mail.thread_pager then
				return ui.row { key = "pager-" .. tostring(mail.id), height = card_height, shrink = false, gap = "normal", align = "center", class = "mail-card-row",
					ui.text { "Replies", tone = "muted" },
					ui.row { msg = { action = "thread_first", id = mail.id, cursor = mail.thread_cursor }, to = "provider:mail", ui.text { "First", tone = "accent" } },
					if mail.thread_more then ui.row { msg = { action = "thread_next", id = mail.id, cursor = mail.thread_cursor }, to = "provider:mail", ui.text { "Next 100", tone = "accent" } } else ui.text { "End of thread", tone = "muted" },
				}
			end
			local row_key = tostring(mail.id)
			local unread = mail.unread
			local starred = mail.starred
			if opt_mut then
				if opt_mut.unread[row_key] ~= nil then unread = opt_mut.unread[row_key] end
				if opt_mut.starred[row_key] ~= nil then starred = opt_mut.starred[row_key] end
			end
			local subject = mail.subject or ""
			if threaded and (mail.thread_count or 1) > 1 then subject ..= "  (" .. tostring(mail.thread_count) .. ")" end
			local date = if mail.date_fmt then mail.date_fmt.compact else string.sub(mail.date_label or "", 6, 16)
			local thread_width = if threaded then 20 + math.min(mail.depth or 0, 5) * 12 else 0
			local marker_width = if mail.checked then 14 else 7
			local subject_pad = marker_width + 6 + (if threaded then thread_width + 6 else 0)
			local is_selected = if multi_selected then mail.checked == true else selected_id == mail.id
			return ui.column { key = row_key, height = card_height, shrink = false, justify = "center", class = if is_selected then "mail-card-row-selected" else "mail-card-row", selected = is_selected,
				cursor = if outgoing then nil else "pointer",
				msg = if outgoing then { action = "outbox_select", id = mail.id } else nil,
				pointer = if outgoing then nil else { row_click = mail.id, related = false },
				ui.row { align = "center", shrink = false, style = { gap = 6 },
					if threaded then ui.row { width = thread_width, shrink = false, justify = "end", align = "center", thread_disclosure(mail, is_selected) } else nil,
					if mail.checked then ui.row { width = marker_width, shrink = false, align = "center", justify = "center", cursor = "pointer", pointer = { row_checkbox = mail.id }, tooltip = "Uncheck message", ui.icon { name = "square-check", tone = if is_selected then nil else "accent", style = { font_size = meta_size, color = if is_selected then "#ffffff" else nil } } }
					elseif unread then ui.row { width = marker_width, height = 7, shrink = false, style = { background = if is_selected then "#ffffff" else "accent", radius = 999 } }
					else ui.row { width = marker_width, shrink = false },
					ui.column { grow = true, ui.text { mail.sender or "", truncate = true, style = { font_size = sender_size, weight = if unread then "bold" else "semibold", color = if is_selected then "#ffffff" else nil } } },
					if mail.attachments then ui.icon { name = "paperclip", style = { font_size = meta_size, color = if is_selected then "#ffffffd8" else "muted-foreground" } } else nil,
					if starred then ui.icon { name = "app-flag", style = { font_size = meta_size, color = if is_selected then "flag-selected" else "flag" } } else nil,
					if outgoing then ui.text { mail.delivery, size = "small", tone = if is_selected then nil else "muted", style = if is_selected then { color = "#ffffffd8" } else nil } else nil,
					ui.text { date, style = { font_size = meta_size, color = if is_selected then "#ffffffd8" else "muted-foreground" } },
				},
				ui.row { align = "center", shrink = false, style = { gap = 6, padding = { 0, 0, 0, subject_pad } },
					ui.column { grow = true, ui.text { subject, truncate = true, style = { font_size = font_size, color = if is_selected then "#ffffffe6" elseif unread then "foreground" else "muted-foreground" } } },
					if mail.spamsieve_score then ui.text { "Score " .. mail.spamsieve_score, size = "small", tone = if is_selected then nil else "muted", style = if is_selected then { color = "#ffffffd8" } else nil } else nil,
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

-- The Dry Run screen appears while an account is read-only or its log has entries.
local function dry_run_visible(mail)
	if mail.read_only_build or #(mail.dry_runs or {}) > 0 then return true end
	for _, account in mail.account_details or {} do
		if account.read_only then return true end
	end
	return false
end

local function mail_activity_bar(pane, mail, total_unread)
	local active = if pane == "calendars" or pane == "people" or pane == "operations" or pane == "dry-run" or pane == "settings" then pane else "mail"
	local items = {
		{ id = "mail", icon = "mails", tooltip = "Mail", count = total_unread, msg = "mail" },
		{ id = "calendars", icon = "calendar", tooltip = "Calendars", msg = "calendars" },
		{ id = "people", icon = "users", tooltip = "Contacts", msg = "people" },
		{ id = "operations", icon = "list-checks", tooltip = "Mail operations", count = mail.unresolved_operations or 0, msg = "operations" },
	}
	if dry_run_visible(mail) then
		table.insert(items, { id = "dry-run", icon = "bug", tooltip = "Dry run · what read-only accounts held back", count = #(mail.dry_runs or {}), msg = "dry-run" })
	end
	return activity_bar {
		selected = active,
		items = items,
		bottom = {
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

local function new_optimistic()
	return {
		nav_seq = -1,
		clear_checked_seq = -1,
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
		if msg.shift or msg.secondary then
			opt.clear_checked_seq = -1
			return
		end
		opt.selected_id = msg.id
		opt.nav_seq = observed.seq
		opt.clear_checked_seq = observed.seq
		if observed.mark_read then
			reset_stale_mutations(opt)
			opt.unread[tostring(msg.id)] = false
			opt.mut_seq = observed.seq
			opt.mut_write_gen = observed.write_gen
		end
	elseif act == "related" then
		if msg.shift or msg.secondary then
			opt.clear_checked_seq = -1
		else
			opt.clear_checked_seq = observed.seq
		end
	elseif act == "select_all" or act == "toggle_selection" then
		opt.clear_checked_seq = -1
	elseif act == "clear_selection" then
		opt.clear_checked_seq = observed.seq
	elseif act == "inbox" or act == "folder" or act == "account" then
		opt.scope = { kind = act, id = msg.id, account = msg.account }
		opt.selected_id = nil
		opt.nav_seq = observed.seq
		opt.clear_checked_seq = observed.seq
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

local function reader_strip(mail, layout)
	local files = mail.reader_attachments or {}
	if #files == 0 then return nil end
	local chips = {}
	for index, item in files do
		if index > 12 then
			table.insert(chips, lbtn(layout, { label = tostring(#files - 12) .. " more…", variant = "ghost", msg = { action = "attachments", message = mail.attachment_message } }))
			break
		end
		table.insert(chips, ui.row { class = "reader-attachment", align = "center", shrink = false, gap = "small", tooltip = item.media_type,
			ui.icon { name = "paperclip", size = "small" },
			ui.text { item.name, truncate = true, size = "small", weight = "semibold" },
			ui.text { file_size(item.bytes), size = "small", tone = "muted" },
			lbtn(layout, { label = "Quick Look", variant = "ghost", msg = { action = "attachment_preview", message = mail.attachment_message, part = item.id }, to = "provider:mail" }),
			lbtn(layout, { label = "Save…", variant = "ghost", msg = { save_attachment = item.id, message = mail.attachment_message, name = item.name } }),
		})
	end
	return ui.row { class = "reader-attachments", wrap = true, shrink = false, align = "center", gap = "small", padding = "small", table.unpack(chips) }
end

local function unsubscribe_row(state, mail, selected, layout)
	local unsubscribe = mail.unsubscribe or {}
	if not unsubscribe.available then return nil end
	local id = selected.summary.id
	if state.unsubscribe_open ~= id then
		if unsubscribe.status and unsubscribe.status ~= "" then
			return ui.row { class = "reader-notice", height = 27, shrink = false, align = "center", ui.text { unsubscribe.status, size = "small" } }
		end
		return nil
	end
	return ui.row { class = "reader-notice", height = 32, shrink = false, align = "center", gap = "small",
		ui.text { if unsubscribe.one_click then "Send a one-click unsubscribe request to " .. unsubscribe.host .. "? Moonmail cannot verify that the sender signed this header." else "Unsubscribe from this list:", size = "small", truncate = true },
		ui.spacer {},
		if unsubscribe.one_click then lbtn(layout, { label = if unsubscribe.running then "Sending…" else "Unsubscribe", variant = "primary", disabled = unsubscribe.running, msg = { action = "reader_unsubscribe", method = "one_click", confirmed = true, message = id }, to = "provider:mail" }) else nil,
		if unsubscribe.mail then lbtn(layout, { label = "Write unsubscribe email…", variant = "ghost", tooltip = "Opens a draft; nothing is sent until you send it", msg = { action = "reader_unsubscribe", method = "mail", message = id }, to = "provider:mail" }) else nil,
		if unsubscribe.web then lbtn(layout, { label = "Open page", variant = "ghost", tooltip = "Open the list's unsubscribe page in your browser", msg = { action = "reader_unsubscribe", method = "web", message = id }, to = "provider:mail" }) else nil,
		lbtn(layout, { label = "Cancel", variant = "ghost", msg = { unsubscribe_cancel = true } }),
	}
end

local function identities_view(state, mail, layout)
	local items = { ui.text { "Sending identities & signatures", class = "title" },
		ui.text { "Configure addresses authorized by your mail provider. Credentials stay with the account. Existing drafts retain their saved sender and signature text.", tone = "muted" },
		ui.text { "Account: " .. (mail.identity_account or ""), tone = "muted" },
		ui.row { lbtn(layout, { label = "New identity", variant = "primary", disabled = not mail.identity_new_id or mail.identity_account == "", msg = { edit_identity = { id = mail.identity_new_id, account = mail.identity_account, name = "", address = "", reply_to = "", signature = "" } } }), lbtn(layout, { label = "Back to mail", msg = "mail" }), if mail.draft then lbtn(layout, { label = "Back to draft", msg = { action = "draft_open", id = mail.draft.id } }) else nil },
	}
	for _, account in mail.accounts or {} do
		table.insert(items, lbtn(layout, { label = account, variant = if account == mail.identity_account then "primary" else "ghost", msg = { action = "identity_account", account = account } }))
	end
	if mail.draft and mail.draft.account == mail.identity_account then
		table.insert(items, lbtn(layout, { label = "Use account address for this draft", msg = { action = "draft_identity", id = mail.draft.id, identity = "" } }))
	end
	for _, identity in mail.identities or {} do
		table.insert(items, ui.row { shrink = false, align = "center", padding = "small",
			ui.column { grow = true, ui.text { identity.name .. " <" .. identity.address .. ">" .. (if identity.is_default then " · default" else ""), truncate = true }, ui.text { if identity.reply_to ~= "" then "Reply-To: " .. identity.reply_to else "Replies go to the sending address", tone = "muted" } },
			lbtn(layout, { label = "Edit", msg = { edit_identity = identity } }),
			action(layout, "Make default", "identity_default", { account = identity.account, id = identity.id }),
			action(layout, "Remove", "identity_delete", { account = identity.account, id = identity.id }, { variant = "danger" }),
			if mail.draft and mail.draft.account == identity.account then lbtn(layout, { label = "Use for draft", msg = { action = "draft_identity", id = mail.draft.id, identity = identity.id } }) else nil,
		})
	end
	local edit = state.identity_edit
	if edit then
		table.insert(items, ui.text { "Edit identity", weight = "bold" })
		for _, field in { { "Display name", "name" }, { "Sending address", "address" }, { "Reply-To (optional)", "reply_to" }, { "Signature", "signature" } } do
			table.insert(items, ui.text { field[1], tone = "muted" })
			table.insert(items, ui.input { id = "identity-" .. edit.id .. "-" .. field[2], value = edit[field[2]] or "", multiline = field[2] == "signature", rows = if field[2] == "signature" then 4 else nil, change = { identity_field = field[2] } })
		end
		table.insert(items, action(layout, "Save identity", "identity_save", { id = edit.id, account = edit.account, name = edit.name, address = edit.address, reply_to = edit.reply_to, signature = edit.signature }, { variant = "primary" }))
	end
	return ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
end

-- Menu commands that start a draft (or a redirect) from the selected message.
local COMPOSE_FROM_MESSAGE = { reply = true, reply_all = true, reply_list = true, forward = true, forward_text = true, forward_attachment = true, redirect = true }
local GUIDE = "https://github.com/moonframehq/moonmail/blob/main/docs/guide.md"
local HELP_LINKS = { ["help-guide"] = GUIDE, ["help-shortcuts"] = GUIDE .. "#keyboard-shortcuts", ["help-issue"] = "https://github.com/moonframehq/moonmail/issues" }

-- Moonframe binds shell shortcuts separately from click actions. Give the
-- Linux bar their labels from the same declarations, without binding again.
local shortcuts = {}
local function app_menus(menus)
	for _, menu in menus do
		local keys = {}
		for _, item in menu.items do
			if type(item) == "table" and item.shortcut then keys[item.label] = item.shortcut end
		end
		if next(keys) then shortcuts[menu.title] = keys end
	end
	return menus
end

local function linux_menu_bar(window)
	local function control(icon, label, command)
		return ui.row { class = "menu-window-control", width = 28, height = 28,
			align = "center", justify = "center", tooltip = label, command = command,
			ui.icon { name = icon },
		}
	end
	return ui.row { class = "application-bar", height = 34, shrink = false, align = "center", drag = true,
		ui.row { grow = true, height = 32,
			ui.view { name = "application-menu", id = "application-menu", props = shortcuts },
		},
		if window.titlebar == "hidden" then ui.row { style = { gap = 4 }, shrink = false,
			control("window-minimize", "Minimize", "minimize"),
			if window.maximized then control("window-restore", "Restore", "maximize")
			else control("window-maximize", "Maximize", "maximize"),
			control("window-close", "Close", "close-window"),
		} else nil,
	}
end

return mod {
	window = { size = { width = 1500, height = 940 }, titlebar = "hidden", traffic_lights = { x = 20, y = 20 } },
	about = { version = "0.1", description = "Local-first mail, with Correspondence." },
	-- MailMate's order: File, Edit, View, Mailbox, Message, Window, Help.
	-- Moonframe adds the standard Edit items and its View items; macOS lists
	-- the open windows in Window.
	menus = app_menus {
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
			"-",
			-- Text fields keep ⌘A for their own text: only an unfocused list takes it.
			{ label = "Select All Messages", msg = { action = "select_all" }, shortcut = "secondary-a" },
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
			{ label = "Message Safety…", msg = "open", to = "message-safety", shortcut = "secondary-shift-i" },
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
			{ label = "Move to Trash", msg = { action = "trash_messages" }, shortcut = "backspace" },
			"-",
			{ label = "Mark as Unread", msg = { action = "unread" }, shortcut = "secondary-shift-u" },
			{ label = "Mark Entire Thread Read", msg = { action = "thread_read" } },
			{ label = "Mark Entire Thread Unread", msg = { action = "thread_unread" } },
			"-",
			{ label = "Report Junk", msg = { action = "junk_messages" }, shortcut = "secondary-shift-j" },
			{ label = "Mark as Not Junk (Move Out of Junk)", msg = { action = "not_junk_messages" }, shortcut = "secondary-alt-shift-j" },
			{ label = "Evaluate with SpamSieve", msg = { action = "spamsieve_evaluate" } },
			{ label = "Recompute SpamSieve Score", msg = { action = "spamsieve_rescore" } },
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
				if ({ archive_messages = true, trash_messages = true, select_all = true, star = true, unread = true, seek_unread = true, seek_thread = true, thread_read = true, thread_unread = true, junk_messages = true, not_junk_messages = true, spamsieve_evaluate = true, spamsieve_rescore = true, mute_thread = true, unmute_thread = true })[msg.action] then return state end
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
		elseif msg == "mail" or msg == "organize" or msg == "operations" or msg == "dry-run" or msg == "drafts" or msg == "links" or msg == "identities" or msg == "folders" then
			state.pane = msg
			return state, { { to = "provider:mail", msg = { action = "partition_close" } } }
		elseif msg == "lists" then
			state.pane = msg
			return state, { { to = "provider:mail", msg = { action = "partition_close" } }, { to = "provider:mail", msg = { action = "mailing_lists" } } }
		elseif msg == "mailbox-style" then state.pane = msg
		elseif msg == "ops-clear-checked" then state.ops_checked = {}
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
		elseif msg == "stop-sync" then
			state.sync_hovered = false
			return state, { { to = "provider:mail", msg = { action = "cancel_sync" } } }
		elseif type(msg) == "table" then
			if msg.cancelled then return state
			elseif msg.row_click then
				if msg.phase == "down" and (msg.button == nil or msg.button == "left") then
					local action_msg = {
						action = if msg.related then "related" else "select",
						id = msg.row_click,
						shift = msg.shift == true,
						secondary = (msg.secondary == true) or (msg.cmd == true),
					}
					state.pane = "mail"
					apply_optimistic_action(state, action_msg)
					return state, { { to = "provider:mail", msg = action_msg } }
				end
				return state
			elseif msg.row_checkbox then
				if msg.phase == "down" and (msg.button == nil or msg.button == "left") then
					local action_msg = if msg.shift then
						{ action = "select", id = msg.row_checkbox, shift = true, secondary = (msg.secondary == true) or (msg.cmd == true) }
					else
						{ action = "toggle_selection", id = msg.row_checkbox }
					state.pane = "mail"
					apply_optimistic_action(state, action_msg)
					return state, { { to = "provider:mail", msg = action_msg } }
				end
				return state
			elseif msg.row_disclosure then
				if msg.phase == "down" and (msg.button == nil or msg.button == "left") then
					return state, { { to = "provider:mail", msg = msg.row_disclosure } }
				end
				return state
			elseif msg.sync_hover then
				if msg.phase == "hover" or msg.phase == "leave" then
					state.sync_hovered = msg.phase == "hover"
				end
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
			elseif msg.ops_measure then
				local w = math.floor(msg.width or 0)
				if w > 0 and state.ops_table_width ~= w then
					state.ops_table_width = w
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
			elseif msg.ops_select then state.ops_selected = msg.ops_select
			elseif msg.dry_run_select then state.dry_run_selected = msg.dry_run_select
			elseif msg.ops_filter then state.ops_filter = msg.ops_filter
			elseif msg.ops_sort then
				if (state.ops_sort or "severity") == msg.ops_sort then
					state.ops_asc = not (state.ops_asc ~= false)
				else
					state.ops_sort = msg.ops_sort; state.ops_asc = true
				end
			elseif msg.msg == "ops-query" then state.ops_query = msg.value
			elseif msg.ops_toggle then
				state.ops_checked = state.ops_checked or {}
				state.ops_checked[msg.ops_toggle] = if state.ops_checked[msg.ops_toggle] then nil else true
			elseif msg.ops_toggle_all then
				state.ops_checked = state.ops_checked or {}
				for _, key in msg.ops_toggle_all do
					state.ops_checked[key] = if msg.value then true else nil
				end
			elseif msg.ops_bulk_cancel then
				state.ops_checked = {}
				local cmds = {}
				for _, item in msg.ops_bulk_cancel do
					table.insert(cmds, { to = "provider:mail", msg = item })
				end
				return state, cmds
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
					state.pane = "mail"
					state.query = msg.source or ""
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
		if outgoing then title = "Outbox"
		elseif state.pane == "operations" then title = "Mail Operations"
		elseif state.pane == "dry-run" then title = "Dry Run"
		elseif state.pane == "drafts" then title = "Drafts"
		elseif state.pane == "people" then title = "Contacts" end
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
			if #(mail.smart_mailboxes or {}) > 0 then
				table.insert(sidebar, ui.text { "Smart Mailboxes", class = label_class })
				for _, smart in mail.smart_mailboxes do
					local unread = if smart.count then smart.count.unread else nil
					table.insert(sidebar, mailbox_row(layout, row_height, smart.name, "search", "accent", "#8b5cf6", unread, state.pane == "mail" and mail.active_saved_search == smart.id,
						{ action = "search_open", id = smart.id, source = smart.source, name = smart.name, sources = smart.sources }))
				end
			end
			table.insert(sidebar, mailbox_row(layout, row_height, "Mail Operations", "list-checks", "muted-foreground", nil, mail.unresolved_operations or 0, state.pane == "operations", "operations"))
			if dry_run_visible(mail) then
				table.insert(sidebar, mailbox_row(layout, row_height, "Dry Run", "bug", "muted-foreground", nil, #(mail.dry_runs or {}), state.pane == "dry-run", "dry-run"))
			end
			table.insert(sidebar, mailbox_row(layout, row_height, "Move & Folders", "folder-open", "muted-foreground", nil, nil, state.pane == "organize", "organize"))
			table.insert(sidebar, ui.text { if layout == "mailmate" then "Sources" else "Accounts", class = label_class })
			local sources = {}
			for _, source in mail.folder_tree or {} do
				local copy = table.clone(source)
				copy.icon = account_icon(source.name)
				table.insert(sources, copy)
			end
			folder_nodes(layout, row_height, sidebar, sources, state, nav_mail, 0, false)
			if #sources == 0 then table.insert(sidebar, mailbox_row(layout, row_height, "Connect an account…", "at-sign", "muted-foreground", nil, nil, state.pane == "settings", "connect-first-account")) end
		end
		local reader
		if state.pane == "settings" then
			-- The capture harness can mount the same window body for layout checks.
			reader = ui.mount "settings"
		elseif state.pane == "mailbox-chooser" or state.pane == "move-chooser" or state.pane == "copy-chooser" then
			reader = mailbox_chooser { state = state, mail = mail, layout = layout }
		elseif state.pane == "calendars" then
			reader = calendars { mail = mail, calendar = cal_state, state = state, layout = layout }
		elseif state.pane == "folders" then
			reader = folder_manager { state = state, mail = mail, layout = layout }
		elseif state.pane == "tags" then
			reader = tags { state = state, mail = mail, layout = layout }
		elseif state.pane == "toolbar" then
			reader = toolbar_editor { state = state, mail = mail, layout = layout }
		elseif state.pane == "rules" then
			reader = entry_rules { state = state, mail = mail, layout = layout }
		elseif state.pane == "partitions" then
			reader = search_partitions { mail = mail, layout = layout }
		elseif state.pane == "lists" then
			reader = mailbox_views { view = "lists", mail = mail, state = state, row_height = ROW, layout = layout }
		elseif state.pane == "mailbox-style" then
			reader = mailbox_views { view = "style", mail = mail, state = state, layout = layout }
		elseif state.pane == "confirm-empty" and state.empty then
			reader = mailbox_views { view = "empty", mail = mail, state = state, layout = layout }
		elseif state.pane == "export" then
			reader = ui.column { class = "form", grow = true,
				ui.text { "Export original messages", class = "title" },
				ui.text { tostring(#(mail.move_selection or {})) .. " selected messages", weight = "semibold" },
				ui.text { "Choose a destination folder. Moonmail creates a new private subfolder containing exact, hash-verified .eml files and a completion manifest. Existing files are preserved.", tone = "muted" },
				ui.text { "Exports include the selected message on each checked row, not hidden replies. Import the resulting folder to recover message contents. Folder membership, flags, drafts, settings and credentials are not part of this export.", tone = "muted" },
				ui.row { lbtn(layout, { label = "Choose destination…", variant = "primary", compact = false, disabled = #(mail.move_selection or {}) == 0, msg = { export_messages = mail.move_selection, scope = mail.action_scope } }), lbtn(layout, { label = "Back to mail", compact = false, msg = "mail" }) },
			}
		elseif state.pane == "confirm-expunge" and state.expunge then
			local item = state.expunge
			reader = ui.column { class = "form", grow = true,
				ui.text { "Confirm permanent deletion", class = "title" },
				ui.text { if item.message then "Permanently delete “" .. item.subject .. "” from " .. item.name .. "?" else "Permanently delete all messages from the last synced inventory of " .. item.name .. "?" },
				ui.text { item.account .. (if item.epoch == 0 then " · Messages filed elsewhere stay in those folders. Messages filed only here are deleted permanently." else " · This removes the server copies and cannot be undone.") },
				ui.row { lbtn(layout, { label = "Cancel", variant = "ghost", compact = false, msg = "organize" }), lbtn(layout, { label = "Confirm permanent deletion", variant = "danger", icon = "trash-2", compact = false, msg = { confirm_expunge = true } }) },
			}
		elseif state.pane == "organize" then
			local items = { ui.text { "Move & folders", class = "title" },
				ui.text { "Move the selected message or checked rows. Remote moves upload while sync is active.", class = "muted" },
				ui.text { "Archive and Trash use server folder roles. Assign an override below if a role is missing or ambiguous.", class = "muted" },
				ui.row { action(layout, "Archive", "archive_messages", nil, { icon = "archive" }), action(layout, "Trash", "trash_messages", nil, { variant = "danger", icon = "trash-2" }), lbtn(layout, { label = "Manage folders…", msg = "folders" }), lbtn(layout, { label = "Mail operations", msg = "operations" }), lbtn(layout, { label = "Back to mail", msg = "mail" }) },
				ui.row {
					action(layout, "Mark selected read", "selection_flag", { messages = mail.move_selection, scope = mail.action_scope, kind = "seen", value = true }),
					action(layout, "Mark selected unread", "selection_flag", { messages = mail.move_selection, scope = mail.action_scope, kind = "seen", value = false }),
					action(layout, "Flag selected", "selection_flag", { messages = mail.move_selection, scope = mail.action_scope, kind = "flagged", value = true }),
					action(layout, "Unflag selected", "selection_flag", { messages = mail.move_selection, scope = mail.action_scope, kind = "flagged", value = false }),
				},
				lbtn(layout, { label = "Tags & keywords…", msg = "tags" }),
				ui.row {
					action(layout, "Mark All as Read", "mark_mailbox_read"),
					lbtn(layout, { label = "Color & symbol…", disabled = not mail.mailbox, msg = "mailbox-style" }),
					if mail.empty_folder then lbtn(layout, { label = "Empty “" .. mail.empty_folder.name .. "”…", variant = "danger", msg = { empty_prompt = mail.empty_folder } }) else nil,
				},
			}
			for _, folder in mail.deletion_folders or {} do
				table.insert(items, ui.row { align = "center", ui.text { folder.account .. " · " .. folder.name },
					lbtn(layout, { label = if folder.role == "trash" then "Empty Trash…" else "Empty Junk…", variant = "danger", msg = { expunge_prompt = folder } }),
					if selected and folder.id == mail.mailbox and folder.selected_uid then lbtn(layout, { label = "Delete Permanently…", variant = "danger", msg = { expunge_prompt = folder, message = selected.summary.id, subject = selected.summary.subject } }) else nil,
				})
			end
			for _, folder in mail.mailboxes or {} do
				if folder.selectable then table.insert(items, ui.row { padding = "small", align = "center",
					ui.column { grow = true, ui.text { folder.name, weight = "semibold" }, ui.text { folder.account .. (if folder.role then " · " .. folder.role else ""), tone = "muted", size = "small" } },
					action(layout, "Move here", "move_messages", { id = folder.id }),
					action(layout, "Copy here", "copy_messages", { id = folder.id }),
					action(layout, "Use as Archive", "folder_role", { id = folder.id, role = "archive" }),
					action(layout, "Use as Trash", "folder_role", { id = folder.id, role = "trash" }),
					action(layout, "Use as Drafts", "folder_role", { id = folder.id, role = "drafts" }),
					action(layout, "Use as Sent", "folder_role", { id = folder.id, role = "sent" }),
					action(layout, "Use as Junk", "folder_role", { id = folder.id, role = "junk" }),
					action(layout, "Server default", "folder_role", { id = folder.id, role = "default" }, { variant = "ghost" }),
				}) end
			end
			reader = ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
		elseif state.pane == "operations" then
			reader = mail_operations { mail = mail, state = state, row_height = math.max(24, ROW), layout = layout }
		elseif state.pane == "dry-run" then
			reader = dry_run { mail = mail, state = state, row_height = math.max(24, ROW), layout = layout }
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
							if item.can_verify and item.sent_copy_state ~= "verified" and item.sent_status ~= "visible" then lbtn(layout, { label = if item.sent_copy_state == "unknown" or item.sent_copy_state == "confirm" or item.sent_copy_state == "saved" then "Check Sent copy" else "Check and file Sent copy", disabled = mail.demo or mail.busy, msg = { action = "outbox_verify", id = item.id } }) else nil,
							if item.sent_message then lbtn(layout, { label = "Show Sent copy", msg = { action = "outbox_sent", id = item.id } }) else nil,
							if item.state == "queued" then lbtn(layout, { label = "Send queued message", variant = "primary", disabled = mail.demo or mail.busy, msg = { action = "send", id = item.id }, to = "provider:mail" }) else nil,
							if item.state == "failed" then lbtn(layout, { label = "Retry submission", variant = "primary", disabled = mail.demo or mail.busy, msg = { action = "outbox_retry", id = item.id }, to = "provider:mail" }) else nil,
							if item.editable then lbtn(layout, { label = "Return to drafts", msg = { action = "outbox_edit", id = item.id } }) else nil,
							if item.state == "queued" or item.state == "failed" then action(layout, "Cancel", "outbox_cancel", { id = item.id }, { variant = "ghost" }) else nil,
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
			local items = { ui.text { "Message links", class = "title" }, ui.text { "Open an HTTP(S) link in your system browser. The email reader stays local.", tone = "muted" }, ui.row { lbtn(layout, { label = "Back to mail", msg = "mail" }) } }
			for index, url in links.items or {} do
				table.insert(items, ui.row { align = "center", shrink = false, padding = "normal", ui.column { grow = true, ui.text { url, truncate = true, copy = url, tooltip = url } }, lbtn(layout, { label = "Open in browser", msg = { action = "reader_link", message = if selected then selected.summary.id else 0, index = index - 1 }, to = "provider:mail" }) })
			end
			if links.truncated then table.insert(items, ui.text { "Showing up to 100 links from the first 512 KiB of each message alternative.", tone = "muted" }) end
			if #(links.items or {}) == 0 then table.insert(items, ui.text { "No supported links found.", tone = "muted" }) end
			reader = ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
		elseif state.pane == "attachments" then
			local items = { ui.text { "Attachments", class = "title" },
				ui.text { if selected then selected.summary.subject else "Select a message", tone = "muted" },
				ui.text { "Save decoded files locally. Choose a new filename; existing files are not replaced.", tone = "muted" },
				lbtn(layout, { label = "Back to mail", msg = "mail" }),
			}
			for _, item in mail.attachments or {} do
				table.insert(items, ui.row { padding = "normal", align = "center", shrink = false,
					ui.column { grow = true, gap = "small", ui.text { item.name, weight = "semibold", truncate = true }, ui.text { item.media_type .. " · " .. file_size(item.bytes) .. (if item.inline then " · inline" else ""), tone = "muted", truncate = true } },
					lbtn(layout, { label = "Quick Look", msg = { action = "attachment_preview", message = mail.attachment_message, part = item.id }, to = "provider:mail" }),
					lbtn(layout, { label = "Save As…", msg = { save_attachment = item.id, message = mail.attachment_message, name = item.name } }),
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
					lbtn(layout, { label = "New message", icon = "square-pen", variant = "primary", compact = false, msg = "compose" }),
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
				ui.row { class = "mail-table-footer", height = 30, shrink = false, align = "center", ui.text { "Newest edits first · click a draft to continue writing", size = "small", tone = "muted" }, ui.spacer {}, action(layout, "First", "drafts_first"), lbtn(layout, { label = "Next", disabled = not page.next, msg = { action = "drafts_next" }, to = "provider:mail" }) },
			}
		elseif state.pane == "people" then
			local people = mail.people or {}
			reader = ui.column { grow = true, gap = "none",
				ui.row { class = "drafts-heading", height = 48, shrink = false, align = "center",
					ui.text { "People", class = "title" }, ui.text { tostring(#people) .. " you write to most", tone = "muted", size = "small" }, ui.row { grow = true },
					lbtn(layout, { label = "Refresh", icon = "refresh-cw", compact = false, msg = { action = "people" }, to = "provider:mail" }),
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
		elseif state.pane == "identities" then
			reader = identities_view(state, mail, layout)
		else
			local reader_msg = mail.reader_selected or selected
			reader = if reader_msg then ui.column { grow = true, gap = "none",
				ui.column { class = "reader-head", gap = "none", shrink = false,
					header_field("From", reader_msg.summary.sender .. " <" .. reader_msg.summary.address .. ">"),
					header_field("Subject", reader_msg.summary.subject),
					if mail.spamsieve_score ~= nil then header_field("SpamSieve score", tostring(mail.spamsieve_score)) else nil,
					header_field(if mail.date_header then "Date" else "Sort date", reader_msg.summary.date_label),
					if mail.received_date and mail.received_date ~= "" then header_field("Received", mail.received_date) else nil,
					table.unpack(reader_fields(mail, reader_msg)),
				},
				reader_strip(mail, layout),
				ui.row { class = "reader-notice", height = 32, shrink = false, align = "center",
					if mail.safety and mail.safety.message == reader_msg.summary.id then
						ui.row {
							class = "safety-pill safety-pill-" .. (mail.safety.verdict or "neutral"),
							shrink = false, align = "center",
							tooltip = (mail.safety.title or "Message Safety") .. " — Click to inspect DMARC, DKIM, SPF & route gates (⇧⌘I)",
							msg = "open", to = "message-safety",
							ui.icon { name = "shield", size = "small", style = { color = "safety-" .. (mail.safety.verdict or "neutral") } },
							ui.text { mail.safety.badge or "Safety", size = "small", style = { color = "safety-" .. (mail.safety.verdict or "neutral"), weight = "semibold" } },
						}
					else ui.icon { name = "shield", size = "small" },
					ui.text { if mail.reader_source == "raw" then "Raw message · read-only" elseif mail.reader_source == "html" then "HTML source · read-only" elseif reader_msg.html and state.rich then "HTML" else "Plain text", size = "small" },
					if mail.selected_muted then ui.icon { name = "bell-off", size = "small" } else nil,
					if mail.selected_muted then ui.text { "Muted thread", size = "small", tone = "muted" } else nil,
					if mail.selected_muted and mail.mute_account then lbtn(layout, { label = if mail.mute_archive then "New replies: read + archived" else "New replies: read", variant = "ghost",
						tooltip = "Toggle whether this account's muted replies that reach the Inbox also move to its Archive folder",
						msg = { action = "mute_archive", account = mail.mute_account, value = not mail.mute_archive }, to = "provider:mail" }) else nil,
					ui.spacer {},
					if (mail.unsubscribe or {}).available then lbtn(layout, { label = "Unsubscribe…", variant = "ghost", msg = { unsubscribe_prompt = reader_msg.summary.id } }) else nil,
					lbtn(layout, { label = "Save .eml…", variant = "ghost", msg = { save_message = reader_msg.summary.id } }), lbtn(layout, { label = "Links…", variant = "ghost", msg = "links" }), lbtn(layout, { label = "Attachments…", variant = "ghost", msg = { action = "attachments", message = reader_msg.summary.id } }),
					lbtn(layout, { label = "Raw", variant = "ghost", on = mail.reader_source == "raw", tooltip = "Show Raw Message (verified original, read-only)", msg = { action = "reader_source", value = "raw", message = reader_msg.summary.id }, to = "provider:mail" }),
					lbtn(layout, { label = "Source", variant = "ghost", on = mail.reader_source == "html", tooltip = "Show HTML Source (read-only)", msg = { action = "reader_source", value = "html", message = reader_msg.summary.id }, to = "provider:mail", disabled = not reader_msg.html }),
					lbtn(layout, { icon = "zoom-out", variant = "ghost", tooltip = "Zoom Out", msg = { action = "reader_zoom", value = "out" }, to = "provider:mail" }),
					lbtn(layout, { label = tostring(mail.reader_zoom or 100) .. "%", variant = "ghost", tooltip = "Actual Size", msg = { action = "reader_zoom", value = "actual" }, to = "provider:mail" }),
					lbtn(layout, { icon = "zoom-in", variant = "ghost", tooltip = "Zoom In", msg = { action = "reader_zoom", value = "in" }, to = "provider:mail" }),
					lbtn(layout, { label = if state.rich and reader_msg.html then "Plain text" else "HTML", variant = "ghost", msg = "rich", disabled = not reader_msg.html or mail.reader_source ~= nil }),
				},
				unsubscribe_row(state, mail, reader_msg, layout),
				if mail.invitation_organizer then ui.row { class = "reader-notice", height = 32, shrink = false, align = "center",
					lbtn(layout, { label = "Email acceptance to " .. mail.invitation_organizer, icon = "calendar", disabled = mail.demo or mail.busy, msg = { action = "calendar_mail_accept", message = reader_msg.summary.id }, to = "provider:mail" }),
				} else nil,
				if mail.reader_notice and mail.reader_notice ~= "" then ui.text { mail.reader_notice, size = "small", tone = "muted" } else nil,
				if state.rich and reader_msg.html and mail.remote_images and mail.remote_images.present then
					ui.row { class = "reader-notice", height = 32, shrink = false, align = "center",
						ui.text { mail.remote_images.status, size = "small" }, ui.spacer {},
						if mail.remote_images.can_load then lbtn(layout, { label = "Load images", variant = "accent",
							msg = { action = "reader_remote_images", message = reader_msg.summary.id } }) else nil,
					} else nil,
				if security_notice_visible(mail, reader_msg) then security_notice { mail = mail, selected = reader_msg, layout = layout } else nil,
				if mail.reader_images and mail.reader_images ~= "" then ui.text { mail.reader_images, size = "small", tone = "muted" } else nil,
				if #(mail.thread_warnings or {}) > 0 then ui.text { table.concat(mail.thread_warnings, "\n"), size = "small", tone = "muted" } else nil,
				ui.column { grow = true, if mail.preferences and mail.preferences.reader_renderer == "native" or (mail.security or {}).in_memory then
					ui.view { name = "mail-reader", id = "message-reader-native", props = { revision = mail.reader_revision, rich = state.rich and reader_msg.html } }
				else ui.browser { id = "message-reader", url = if state.rich and mail.html_url ~= "" then mail.html_url else mail.plain_url } },
			} else ui.column { class = "form", ui.text { "No message selected", tone = "muted" } }
		end
		local checked_cleared = mail_seq <= (opt.clear_checked_seq or -1)
		local effective_checked_count = if checked_cleared then 0 else (mail.checked_count or 0)
		local no_action = not selected or mail.selected_moving
		local no_bulk = outgoing or not selected and effective_checked_count == 0
		local count = if outgoing then (if mail.outbox_show_history then mail.outbox_count else mail.outbox_pending_count) or 0 else mail.page_count or 0
		-- True totals for every page of this list (scope_count), never the loaded page.
		local scope = mail.scope_count or { total = mail.page_count or 0, unread = 0 }
		local scope_unread = scope.unread or 0
		if not outgoing then count = scope.total or 0 end
		local count_label = if outgoing then tostring(count) else scope_number(scope.total, scope.total_more)
		local count_summary = if state.pane == "operations" then tostring(mail.unresolved_operations or 0) .. " unresolved"
			elseif state.pane == "dry-run" then tostring(#(mail.dry_runs or {})) .. " held back"
			elseif outgoing then count_label .. (if count == 1 then " message" else " messages")
			else count_label .. (if mail.threaded then (if count == 1 then " thread" else " threads") elseif count == 1 then " message" else " messages") .. (if scope_unread > 0 then " · " .. scope_number(scope_unread, scope.unread_more) .. " unread" else "")
		-- Panes own one inset border each. Split handles still resize, but
		-- their overlay hairlines would double borders and disappear behind WebKit.
		local position = (mail.preferences or {}).list_position or "automatic"
		local effective_position = if position == "left" or (position == "automatic" and layout == "mail") then "left" else "top"
		local mail_body
		if state.pane ~= "mail" and not outgoing then
			mail_body = reader
		else
			local related_asc = (mail.related_sort == "date" or mail.related_sort == nil) and mail.related_ascending == true
			local related = mail.related_rows
			if not related then
				related = table.clone((mail.related or {}).rows or {})
				if mail.related and mail.related.anchor then
					if related_asc then table.insert(related, mail.related.anchor) else table.insert(related, 1, mail.related.anchor) end
				end
			end
			local items = mail.rows
			local anchor = if selected then mail.anchor else nil
			local key = mail.list_key or "initial"
			local threaded = mail.threaded
			local date_asc = (mail.sort == "date" or mail.sort == nil) and mail.ascending == true
			if not outgoing and nav_active and opt.selected_id then
				anchor = opt.selected_id
			end
			local opt_mut = if not outgoing and mut_active then opt else nil
			local item_count = #(items or {})
			local p_row = mail.scroll_to_row
			local p_seq = mail.scroll_seq or 0
			local list_scroll_to = nil
			if not outgoing and item_count > 0 then
				if p_row and p_seq > 0 then
					list_scroll_to = { row = math.clamp(p_row, 1, item_count), seq = p_seq }
				elseif date_asc then
					list_scroll_to = { row = item_count, seq = 1 }
				end
			end
			local list_font_size = (mail.preferences or {}).font_size or 12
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
			local shown = if outgoing then #items else mail.page_count or item_count
			local has_pages = outgoing or mail.previous or mail.more
			local list_footer = ui.row { height = 30, class = "mail-table-footer", shrink = false, align = "center",
				-- The Outbox footer trades the shown count for its history toggle.
				if outgoing then action(layout, if mail.outbox_show_history then "Hide sent history" else "Show sent history", "outbox_history")
				else ui.text { tostring(shown) .. (if threaded then " threads" elseif shown == 1 then " message" else " messages") .. " shown", class = "muted" },
				ui.spacer {},
				if has_pages then action(layout, if not outgoing and date_asc then "Latest" else "First", if outgoing then "outbox_first" else "first", nil, { variant = "ghost" }) else nil,
				if has_pages then lbtn(layout, { label = if not outgoing and date_asc then "Older" else "Previous", variant = "ghost", disabled = not (if outgoing then mail.outbox_previous else mail.previous), msg = { action = if outgoing then "outbox_previous" else "previous" }, to = "provider:mail" }) else nil,
				if has_pages then lbtn(layout, { label = if not outgoing and date_asc then "Newer" else "Next", variant = "ghost", disabled = not (if outgoing then mail.outbox_more else mail.more), msg = { action = if outgoing then "outbox_more" else "next" }, to = "provider:mail" }) else nil,
			}
			local related_count = if mail.related_count ~= nil then mail.related_count else #related
			local related_loading = if mail.related_loading ~= nil then mail.related_loading == true else (mail.related == nil and mail.anchor ~= nil)
			local related_more = if mail.related_more ~= nil then mail.related_more == true else (mail.related ~= nil and mail.related.next ~= nil)
			local related_ver = mail.related_version or 0
			local related_scroll = if #related > 0 then (if related_ver > 0 then { row = if related_asc then #related else 1, seq = related_ver } elseif related_asc then { row = #related, seq = 1 } else nil) else nil
			local related_list_key = (if mail.related_thread then "thread" else "pairs") .. "-" .. (mail.related_sort or "date") .. "-" .. tostring(mail.related_ascending == true)
			local related_selected = if nav_active and opt.selected_id then opt.selected_id elseif selected then selected.summary.id else nil
			local main_multi = not outgoing and not mail.related_focus and effective_checked_count > 0
			local related_multi = mail.related_focus == true and effective_checked_count > 0
			local correspondence_pane = if outgoing then nil else ui.column { grow = true, gap = "none",
				ui.row { height = 30, class = "correspondence-title", shrink = false, align = "center",
					ui.text { if mail.related_thread then "Reply Thread" else "Correspondence", weight = "medium" },
					ui.spacer {}, ui.text { tostring(related_count) .. " · anchor pinned", class = "muted" },
					lbtn(layout, { icon = "list", variant = "ghost", on = mail.related_thread == true, tooltip = if mail.related_thread then "Show Correspondence" else "Show reply thread", msg = { action = "related_mode", anchor = mail.anchor }, to = "provider:mail" }),
				},
				table_header(true, state, mail),
				rows(related, related_selected, related_multi, true, related_list_key, false, columns(mail, true, state), false, list_font_size, related_scroll, related_asc, related_loading, opt_mut),
				if related_more or mail.related_previous then ui.row { height = 30, class = "mail-table-footer", shrink = false, align = "center", action(layout, "First", "related_first", { anchor = mail.anchor }, { variant = "ghost" }), lbtn(layout, { label = "Next", variant = "ghost", disabled = not related_more, msg = { action = "related_next", anchor = mail.anchor }, to = "provider:mail" }) } else nil,
			}
			if effective_position == "left" then
				local mail_app_list_pane = ui.column { grow = true, gap = "none",
					left_list_header(state, mail, outgoing),
					(not outgoing and first_sync_prompt(mail, sync, layout)) or mail_app_rows(items, anchor, main_multi, key, threaded, outgoing, list_font_size, list_scroll_to, not outgoing and date_asc, opt_mut),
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
					(not outgoing and first_sync_prompt(mail, sync, layout)) or rows(items, anchor, main_multi, false, key, threaded, list_columns, outgoing, list_font_size, list_scroll_to, not outgoing and date_asc, false, opt_mut),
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
			if showing_calendar and cal_state.error and cal_state.error ~= "" then ui.text { cal_state.error, class = "error" } elseif mail.error and mail.error ~= "" then ui.text { mail.error, class = "error" } elseif mail.spamsieve_error and (mail.spamsieve or {}).enabled then ui.text { "SpamSieve paused · see Settings → Junk Mail", class = "error" } else nil,
			if state.pane ~= "calendars" and not outgoing and effective_checked_count > 0 then ui.row { height = 34, shrink = false, padding = "small", align = "center", class = "reader-notice",
				ui.text { tostring(effective_checked_count) .. (if effective_checked_count == 1 then " message selected" else " messages selected") .. (if mail.threaded and not mail.related_focus then " · thread rows select only their representative" else ""), tone = "accent" },
				ui.spacer {}, action(layout, "Clear selection", "clear_selection", nil, { variant = "ghost" }),
			} else nil,
		}
		local sync_status = sync.status or mail.status or "Opening local archive…"
		local sync_schedule = sync.sync_schedule or mail.sync_schedule or ""
		local status_bar = ui.row { class = "status", height = 22, shrink = false, align = "center", ui.text { sync_status }, ui.spacer {}, ui.text { sync_schedule, tone = "muted" } }

		local cal_rev = if cal then (cal.revision or "") else ""
		local pending_mode = if state.calendar_pending and state.calendar_pending.revision == cal_rev then state.calendar_pending.mode else nil
		local active_cal_mode = pending_mode or (if cal then cal.mode else "month")
		local function cal_tool_btn(icon, tip, msg, on)
			if layout == "mailmate" then
				return flat_tool(icon, tip, msg, nil, false, on, "muted-foreground")
			elseif layout == "moonmail" then
				return sq_btn(icon, tip, msg, nil, false, on, "muted-foreground")
			end
			return circle_btn(icon, tip, msg, nil, false, on)
		end
		local linux = app.window and app.window.platform == "linux"
		local cal_toolbar_class = if layout == "mailmate" then "toolbar-mailmate" elseif layout == "moonmail" then "toolbar-moonmail" else "toolbar-mail"
		local calendar_toolbar = if showing_calendar then
			ui.row { height = if layout == "mailmate" then 46 else 52, shrink = false, align = "center", drag = true, class = cal_toolbar_class,
				if not linux and (layout ~= "moonmail" or state.sidebar_hidden) then ui.row { width = 76, shrink = false } else nil,
				if state.sidebar_hidden and layout ~= "mailmate" then cal_tool_btn("panel-left", "Show sidebar · ⌥⌘S", "toggle-sidebar") else nil,
				cal_tool_btn("panel-left", "Calendar sources", "calendar-sources", state.calendar_sources),
				if cal and cal.selected and not cal.folder then cal_tool_btn("plus", "New invitation", { calendar_compose = cal.invitation_id, day = cal.anchor }) else nil,
				ui.spacer {},
				layout_segmented {
					layout = layout,
					selected = active_cal_mode,
					options = {
						{ id = "day", label = "Day", msg = { calendar_mode = "day", revision = cal_rev } },
						{ id = "week", label = "Week", msg = { calendar_mode = "week", revision = cal_rev } },
						{ id = "month", label = "Month", msg = { calendar_mode = "month", revision = cal_rev } },
						{ id = "year", label = "Year", msg = { calendar_mode = "year", revision = cal_rev } },
					},
				},
				ui.spacer {}, ui.text { "Local time", tone = "muted" }, cal_tool_btn("bot", "Assistant · ⌘J", "toggle-agent", state.agent_open),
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
					if not linux then ui.row { width = 76, shrink = false } else nil,
					flat_tool("panel-left", "Toggle sidebar · ⌥⌘S", "toggle-sidebar", nil, false, not state.sidebar_hidden, "muted-foreground"),
					mail_toolbar { mail = mail, sync = sync, layout = "mailmate", selected = selected, no_action = no_action, no_bulk = no_bulk, outgoing = outgoing, sync_hovered = state.sync_hovered == true },
					ui.spacer {},
					ui.row { align = "center", shrink = false, style = { gap = 6 }, msg = if outgoing then "outbox" else "mail",
						ui.text { title, style = { font_size = 13, weight = "semibold" } },
						ui.text { "· " .. count_summary, style = { font_size = 12, color = "muted-foreground" } },
						if mail.demo then ui.text { "Demo", class = "muted" } else nil,
					},
					ui.spacer {},
					list_layout_switch("mailmate", effective_position),
					search_field("mail-search-box", 210, 28, "Search messages", state),
					flat_tool("bot", "Assistant · ⌘J", "toggle-agent", nil, false, state.agent_open, "muted-foreground"),
					ui.mount "feedback",
				},
				alerts,
				ui.row { grow = true, gap = "none",
					ui.column { width = 44, shrink = false, align = "center", class = "rail-compact",
						rail_btn("mails", "Mail", state.pane ~= "calendars" and state.pane ~= "people" and state.pane ~= "operations" and state.pane ~= "dry-run" and state.pane ~= "settings", "mail"),
						rail_btn("calendar", "Calendars", state.pane == "calendars", "calendars"),
						rail_btn("users", "Contacts", state.pane == "people", "people"),
						rail_btn("list-checks", "Mail operations", state.pane == "operations", "operations"),
						if dry_run_visible(mail) then rail_btn("bug", "Dry run", state.pane == "dry-run", "dry-run") else nil,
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
							ui.row { height = 48, shrink = false, align = "center", drag = true, style = { padding = { 0, 2, 0, if linux then 2 else 74 } },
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
								if state.sidebar_hidden and not linux then ui.row { width = 72, shrink = false } else nil,
								if state.sidebar_hidden then sq_btn("panel-left", "Show sidebar · ⌥⌘S", "toggle-sidebar", nil, false, false, "muted-foreground") else nil,
								ui.row { shrink = false, align = "center", msg = if outgoing then "outbox" else "mail", ui.text { title, style = { font_size = 15, weight = "bold" } } },
								ui.text { count_summary, class = "mailbox-pill-badge" },
								if mail.demo then ui.text { "Demo", class = "muted" } else nil,
								ui.spacer {},
								mail_toolbar { mail = mail, sync = sync, layout = "moonmail", selected = selected, no_action = no_action, no_bulk = no_bulk, outgoing = outgoing, sync_hovered = state.sync_hovered == true },
								list_layout_switch("moonmail", effective_position),
								search_field("mail-search-sq", 185, 30, "Search", state),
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
								if not linux then ui.row { width = 76, shrink = false } else nil,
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
								if state.sidebar_hidden and not linux then ui.row { width = 76, shrink = false } else nil,
								if state.sidebar_hidden then circle_btn("panel-left", "Show sidebar · ⌥⌘S", "toggle-sidebar") else nil,
								ui.column { gap = "none", shrink = false, msg = if outgoing then "outbox" else "mail",
									ui.text { title, style = { font_size = 14, weight = "semibold" } },
									ui.text { count_summary .. (if mail.demo then " · Demo" else ""), style = { font_size = 11, color = "muted-foreground" } },
								},
								ui.spacer {},
								mail_toolbar { mail = mail, sync = sync, layout = "mail", selected = selected, no_action = no_action, no_bulk = no_bulk, outgoing = outgoing, sync_hovered = state.sync_hovered == true },
								list_layout_switch("mail", effective_position),
								search_field("mail-search-pill", 190, 32, "Search", state),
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
		local content = scramble_view { tree = window, enabled = mail.scrambled }
		if not linux then return content end
		return ui.column { grow = true, gap = "none", linux_menu_bar(app.window), content }
	end,
}
