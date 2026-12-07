-- Mail Operations: mail-listing-style table (one row = one operation) paired
-- with a right-hand inspector pane for failure details and safe recovery.

local layout_button = use "layout-button"
local layout_segmented = use "layout-segmented"
local layout_search = use "layout-search"

local SEVERITY = {
	failed = 0,
	unknown = 1,
	stale = 2,
	unsupported = 2,
	blocked = 3,
	running = 4,
	queued = 5,
	done = 6,
	dismissed = 7,
	cancelled = 8,
}

local STATUS_LABELS = {
	failed = "Failed",
	unknown = "Uncertain",
	stale = "Stale UID",
	unsupported = "Unsupported",
	blocked = "Blocked",
	running = "Running",
	queued = "Queued",
	done = "Done",
	dismissed = "Dismissed",
	cancelled = "Cancelled",
}

local DOT_COLORS = {
	danger = "#e5484d",
	warn = "#f5a623",
	accent = "accent",
	ok = "#30a46c",
	muted = "muted-foreground",
}

local function state_tone(st)
	if st == "failed" then return "danger"
	elseif st == "unknown" or st == "stale" or st == "unsupported" or st == "blocked" then return "warn"
	elseif st == "queued" or st == "running" then return "accent"
	elseif st == "done" then return "ok"
	else return "muted" end
end

local function is_attention(st)
	return st == "failed" or st == "unknown" or st == "stale" or st == "unsupported" or st == "blocked"
end

local function is_queued(st)
	return st == "queued" or st == "running"
end

local function is_done(st)
	return st == "done" or st == "dismissed" or st == "cancelled"
end

local function header_field(label, value)
	return ui.row { height = 19, shrink = false, gap = "small",
		ui.row { width = 66, shrink = false, justify = "end", ui.text { label .. ":", tone = "muted" } },
		ui.column { grow = true, shrink = true, ui.text { value, truncate = true, copy = value } },
	}
end

-- A real checkbox glyph from the icon set, not a text character.
local function check_box(checked, enabled)
	if not enabled then return nil end
	return ui.icon { name = if checked then "square-check" else "square", size = "small", tone = if checked then "accent" else "muted" }
end

-- When an operation settled, or was queued while it is still pending.
local function when_label(op)
	if not op.time then return "" end
	return ui.date(op.time, { style = "short", time = true })
end

local function cell(text, width, is_heading, tone, last)
	local cls = if is_heading then (if last then "mail-table-heading-cell mail-table-heading-last" else "mail-table-heading-cell") else "mail-table-cell"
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

local function sort_heading(label, width, field, sort_key, sort_asc, last)
	local cls = if last then "mail-table-heading-cell mail-table-heading-last" else "mail-table-heading-cell"
	return ui.row {
		width = width,
		grow = width == nil,
		shrink = width == nil,
		align = "center",
		gap = "none",
		class = cls,
		msg = { ops_sort = field },
		ui.column { grow = true, shrink = true, ui.text { label, truncate = true, weight = "semibold" } },
		if sort_key == field then ui.icon { name = if sort_asc then "chevron-down" else "chevron-up", size = "small" } else nil,
	}
end

local function collect_operations(mail)
	local rows = {}

	for _, item in mail.move_operations or {} do
		local is_copy = item.kind == "copy"
		local st = item.state or "queued"
		local detail = if item.detail and item.detail ~= "" then item.detail else (if st == "queued" then "Waiting for next Sync." else "No server detail recorded.")
		local guidance
		if st == "failed" and (string.find(detail, "^No longer in") or string.find(detail, "^Source UIDVALIDITY")) then
			-- The server no longer has it where it was queued from.
			guidance = "Moonmail sent nothing. The next Sync shows where the message is now. Cancel this failed transfer to clear it."
		elseif st == "failed" then
			guidance = "The original message remains safely in " .. (item.source or "its source folder") .. ". Cancel this failed transfer to clear it."
		elseif st == "unknown" then
			guidance = "Uncertain transfers are never automatically repeated. Run Sync and check both " .. (item.source or "source") .. " and " .. (item.destination or "destination") .. " before dismissing."
		elseif st == "queued" then
			guidance = if is_copy then "Queued copies keep the original message intact and upload on the next Sync (up to 100 per run). Undo cancels it before anything reaches the server." else "Queued moves survive app restart and upload on the next Sync (up to 100 per run). Undo cancels it before anything reaches the server."
		elseif st == "running" then
			guidance = "Sync is sending this transfer now. Undo is available once it finishes."
		elseif item.undone_by then
			guidance = "Undone: operation #" .. tostring(item.undone_by) .. " moves it back to " .. (item.source or "its source folder") .. "."
		elseif st == "done" and not is_copy then
			guidance = "Transfer completed and recorded in the durable local journal. Undo moves it back to " .. (item.source or "its source folder") .. " on the next Sync."
		else
			guidance = "Transfer completed and recorded in the durable local journal."
		end
		if item.undo_of then
			guidance = "Undo of operation #" .. tostring(item.undo_of) .. ". " .. guidance
		end
		-- Undo: a queued transfer is cancelled; a finished move is reversed.
		local undo_msg = if st == "queued" or (st == "done" and not is_copy and not item.undone_by) then { action = "undo_move", id = item.id } else nil
		local cancel_msg = if st == "failed" then { action = "cancel_move", id = item.id } else nil
		local actions = {}
		if undo_msg then
			table.insert(actions, { label = "Undo", icon = "undo-2", msg = undo_msg, to = "provider:mail", primary = true })
		end
		if cancel_msg then
			table.insert(actions, { label = "Cancel failed operation", msg = cancel_msg, to = "provider:mail", danger = true })
		end
		if st == "unknown" then
			table.insert(actions, { label = "I checked both folders — dismiss", msg = { action = "dismiss_move", id = item.id }, to = "provider:mail", warn = true })
		end
		if item.message_id then
			table.insert(actions, { label = "Show message", msg = { action = "select", id = item.message_id } })
		end
		local status_label = STATUS_LABELS[st] or st
		if item.undone_by then status_label = "Undone" end
		table.insert(rows, {
			key = "move:" .. tostring(item.id),
			id = item.id,
			kind_label = if is_copy then "Copy" elseif item.undo_of then "Undo move" else "Move",
			-- Unix seconds: queued, and settled once it is no longer pending.
			created = item.created,
			finished = item.finished,
			time = item.finished or item.created,
			icon = if is_copy then "file-text" else "folder-open",
			subject = if item.subject and item.subject ~= "" then item.subject else "(No subject)",
			route = (item.source or "") .. " → " .. (item.destination or ""),
			account = item.account or "",
			uid = item.uid or 0,
			epoch = item.epoch or 0,
			state = st,
			status_label = status_label,
			severity = SEVERITY[st] or 9,
			tone = if item.undone_by then "muted" else state_tone(st),
			detail = detail,
			guidance = guidance,
			cancel_msg = cancel_msg,
			undo_msg = undo_msg,
			actions = actions,
		})
	end

	for _, item in mail.folder_operations or {} do
		local change = item.change or {}
		local ckind = change.kind or "change"
		local st = item.state or "queued"
		local subject = if ckind == "rename" then (change.source or "") else (change.name or "")
		local route = if ckind == "rename" then (change.source or "") .. " → " .. (change.destination or "") else (change.name or "")
		local detail = if item.detail and item.detail ~= "" then item.detail else (if st == "queued" then "Waiting for next Sync." else "No server detail recorded.")
		local guidance
		if st == "failed" then
			guidance = "The server rejected this folder change. Cancel it to clear the queue."
		elseif st == "unknown" then
			guidance = "Uncertain folder changes are never automatically repeated. Inspect your folders after Sync before dismissing."
		elseif st == "queued" or st == "running" then
			guidance = "Queued folder changes survive restart and run during the next Sync."
		else
			guidance = "Folder change completed and recorded in the durable local journal."
		end
		local cancel_msg = if st == "queued" or st == "failed" then { action = "folder_cancel", id = item.id } else nil
		local actions = {}
		if cancel_msg then
			table.insert(actions, { label = "Cancel folder change", msg = cancel_msg, to = "provider:mail", danger = st == "failed" })
		end
		if st == "unknown" then
			table.insert(actions, { label = "I inspected the folder outcome — dismiss", msg = { action = "folder_dismiss", id = item.id }, to = "provider:mail", warn = true })
		end
		table.insert(rows, {
			key = "folder:" .. tostring(item.id),
			id = item.id,
			kind_label = "Folder " .. ckind,
			icon = "folder",
			subject = if subject ~= "" then subject else "Folder " .. ckind,
			route = route,
			account = item.account or "",
			uid = 0,
			epoch = 0,
			state = st,
			status_label = STATUS_LABELS[st] or st,
			severity = SEVERITY[st] or 9,
			tone = state_tone(st),
			detail = detail,
			guidance = guidance,
			cancel_msg = cancel_msg,
			actions = actions,
		})
	end

	for _, item in mail.remote_operations or {} do
		local st = item.state or "queued"
		local is_draft = item.kind == "Draft upload"
		local subject = if item.subject and item.subject ~= "" then item.subject elseif (item.uid or 0) > 0 then "Message UID " .. tostring(item.uid) else (item.mailbox or item.kind or "Remote operation")
		local route = (item.mailbox or "") .. (if (item.uid or 0) > 0 then " · UID " .. tostring(item.uid) else "")
		local detail
		local guidance
		if is_draft then
			detail = if st == "unknown" then "Upload outcome not confirmed; a copy may already exist in Drafts." else ("Draft upload · " .. st)
			guidance = "Check Drafts on the server to avoid duplicates before retrying this upload."
		elseif st == "stale" then
			detail = "Server UIDVALIDITY changed before UID EXPUNGE ran."
			guidance = "Moonmail refused to expunge a different UID epoch. Dismiss this stale deletion record."
		elseif st == "unknown" or st == "unsupported" then
			detail = if st == "unsupported" then "Server did not support UID EXPUNGE for this deletion." else "Connection ended before server confirmed deletion."
			guidance = "Verify the message in " .. (item.mailbox or "the folder") .. " before retrying this verified UID."
		elseif st == "queued" then
			detail = "Waiting for next Sync."
			guidance = "Queued permanent deletions execute with UID EXPUNGE on the verified UID during Sync."
		else
			detail = "Remote operation state: " .. st
			guidance = "Completed and recorded in the durable local journal."
		end
		local actions = {}
		if is_draft and st ~= "done" and st ~= "dismissed" then
			table.insert(actions, { label = "I checked Drafts for this copy — retry", msg = { action = "retry_draft_upload", message_id = item.message_id }, to = "provider:mail", warn = true, disabled = mail.busy })
		elseif item.kind == "Delete" and st == "stale" then
			table.insert(actions, { label = if (item.epoch or 0) == 0 then "Dismiss changed target" else "Dismiss changed UIDVALIDITY", msg = { action = "expunge_dismiss", id = item.id }, to = "provider:mail", warn = true })
		elseif item.kind == "Delete" and (st == "unknown" or st == "unsupported") then
			table.insert(actions, { label = if (item.epoch or 0) == 0 then "Retry deletion" else "Retry verified UID", msg = { action = "expunge_retry", id = item.id }, to = "provider:mail", warn = true })
		end
		table.insert(rows, {
			key = "remote:" .. (item.kind or "") .. ":" .. tostring(item.id),
			id = item.id,
			kind_label = item.kind or "Remote",
			icon = if is_draft then "upload" else "trash-2",
			subject = subject,
			route = route,
			account = item.account or "",
			uid = item.uid or 0,
			epoch = item.epoch or 0,
			state = st,
			status_label = STATUS_LABELS[st] or st,
			severity = SEVERITY[st] or 9,
			tone = state_tone(st),
			detail = detail,
			guidance = guidance,
			cancel_msg = nil,
			actions = actions,
		})
	end

	for _, item in mail.all_keyword_operations or {} do
		local st = item.state or "queued"
		local sign = if item.value then "+" else "-"
		local kind_label = (if item.gmail then "Gmail " else "Tag ") .. sign
		local detail = if item.detail and item.detail ~= "" then item.detail else (if st == "queued" then "Waiting for next Sync." else "Keyword edit blocked by server.")
		local guidance = if st == "blocked" then "Retry after checking server keyword support, or discard local intent to match server flags after Sync." else "Queued tag edits upload during Sync."
		local actions = {}
		if st == "blocked" then
			table.insert(actions, { label = "Retry keyword edit", msg = { action = "keyword_retry", account = item.account, id = item.id }, to = "provider:mail", primary = true, disabled = mail.busy })
			table.insert(actions, { label = "Discard local intent", msg = { action = "keyword_discard", account = item.account, id = item.id }, to = "provider:mail", danger = true, disabled = mail.busy })
		end
		table.insert(rows, {
			key = "keyword:" .. tostring(item.id),
			id = item.id,
			kind_label = kind_label,
			icon = "flag",
			subject = sign .. (item.keyword or ""),
			route = (item.mailbox or "") .. (if (item.uid or 0) > 0 then " · UID " .. tostring(item.uid) else ""),
			account = item.account or "",
			uid = item.uid or 0,
			epoch = item.epoch or 0,
			state = st,
			status_label = STATUS_LABELS[st] or st,
			severity = SEVERITY[st] or 9,
			tone = state_tone(st),
			detail = detail,
			guidance = guidance,
			cancel_msg = nil,
			actions = actions,
		})
	end

	return rows
end

local function build(props)
	local mail = props.mail or {}
	local state = props.state or {}
	local layout = props.layout or (mail.preferences or {}).layout or "mail"
	local row_height = props.row_height or 24
	local all_rows = collect_operations(mail)

	local attention_count, queued_count, done_count = 0, 0, 0
	for _, op in all_rows do
		if is_attention(op.state) then attention_count += 1
		elseif is_queued(op.state) then queued_count += 1
		elseif is_done(op.state) then done_count += 1 end
	end

	local filter = state.ops_filter or "all"
	local query = string.lower(state.ops_query or "")
	local filtered = {}
	for _, op in all_rows do
		local matches_filter = filter == "all"
			or (filter == "attention" and is_attention(op.state))
			or (filter == "queued" and is_queued(op.state))
			or (filter == "done" and is_done(op.state))
		if matches_filter then
			if query == "" then
				table.insert(filtered, op)
			else
				local hay = string.lower(op.kind_label .. " " .. op.subject .. " " .. op.route .. " " .. op.account .. " " .. op.status_label .. " " .. op.detail)
				if string.find(hay, query, 1, true) then
					table.insert(filtered, op)
				end
			end
		end
	end

	local sort_key = state.ops_sort or "severity"
	local sort_asc = state.ops_asc ~= false
	table.sort(filtered, function(a, b)
		local cmp = 0
		if sort_key == "severity" then
			cmp = a.severity - b.severity
			if cmp == 0 then cmp = b.id - a.id end
		elseif sort_key == "kind" then
			cmp = if a.kind_label < b.kind_label then -1 elseif a.kind_label > b.kind_label then 1 else b.id - a.id
		elseif sort_key == "subject" then
			local sa, sb = string.lower(a.subject), string.lower(b.subject)
			cmp = if sa < sb then -1 elseif sa > sb then 1 else b.id - a.id
		elseif sort_key == "account" then
			cmp = if a.account < b.account then -1 elseif a.account > b.account then 1 else b.id - a.id
		elseif sort_key == "time" then
			cmp = (a.time or 0) - (b.time or 0)
			if cmp == 0 then cmp = a.id - b.id end
		end
		if cmp == 0 then cmp = if a.key < b.key then -1 else 1 end
		return if sort_asc then cmp < 0 else cmp > 0
	end)

	local checked = state.ops_checked or {}
	local cancelable_keys = {}
	local checked_msgs = {}
	local checked_undo = {}
	local all_cancelable_checked = true
	for _, op in filtered do
		local bulk_msg = op.undo_msg or op.cancel_msg
		if bulk_msg then
			table.insert(cancelable_keys, op.key)
			if not checked[op.key] then
				all_cancelable_checked = false
			elseif op.undo_msg then
				table.insert(checked_undo, op.undo_msg)
			else
				table.insert(checked_msgs, op.cancel_msg)
			end
		end
	end
	if #cancelable_keys == 0 then all_cancelable_checked = false end
	local checked_count = #checked_msgs + #checked_undo

	local selected_op = nil
	if state.ops_selected then
		for _, op in filtered do
			if op.key == state.ops_selected then
				selected_op = op
				break
			end
		end
	end
	if not selected_op and #filtered > 0 then
		selected_op = filtered[1]
	end

	local table_w = state.ops_table_width or 820
	local show_route = table_w >= 580
	local show_account = table_w >= 740
	local action_w = if table_w >= 720 then 124 else 104
	local route_w = if table_w >= 760 then 168 else 132
	local account_w = if table_w >= 860 then 148 else 124
	local status_w = if table_w >= 720 then 100 else 88
	local show_when = table_w >= 640
	local when_w = 132

	local top_bar = ui.row { height = if layout == "mailmate" then 40 else 44, shrink = false, align = "center", class = if layout == "moonmail" then "ops-bar-moonmail" else "ops-bar",
		layout_segmented {
			layout = layout,
			selected = filter,
			options = {
				{ id = "all", label = "All", count = #all_rows, msg = { ops_filter = "all" } },
				{ id = "attention", label = "Needs attention", count = attention_count, msg = { ops_filter = "attention" } },
				{ id = "queued", label = "Queued", count = queued_count, msg = { ops_filter = "queued" } },
				{ id = "done", label = "Done", count = done_count, msg = { ops_filter = "done" } },
			},
		},
		if show_account then ui.text { tostring(attention_count) .. " need attention · " .. tostring(queued_count) .. " queued", size = "small", tone = "muted" } else nil,
		ui.spacer {},
		layout_button {
			layout = layout,
			label = if queued_count > 0 then "Sync now (" .. tostring(queued_count) .. ")" else "Sync now",
			icon = "refresh-cw",
			variant = if queued_count > 0 then "primary" else "default",
			disabled = mail.busy or mail.demo,
			msg = { action = "sync" },
			to = "provider:mail",
		},
		layout_button { layout = layout, label = "Tags…", variant = "ghost", msg = "tags" },
		layout_search {
			layout = layout,
			id = "ops-filter-input",
			width = if show_account then 185 else 140,
			value = state.ops_query or "",
			placeholder = "Filter operations…",
			change = "ops-query",
		},
	}

	local bulk_bar = if checked_count > 0 then
		ui.row { height = 34, shrink = false, align = "center", class = "ops-bulk-bar",
			ui.text { tostring(checked_count) .. (if checked_count == 1 then " operation checked" else " operations checked"), size = "small", tone = "accent", weight = "semibold" },
			ui.spacer {},
			if #checked_undo > 0 then layout_button { layout = layout, compact = true, variant = "primary", icon = "undo-2", label = "Undo selected (" .. tostring(#checked_undo) .. ")", msg = { ops_bulk_cancel = checked_undo } } else nil,
			if #checked_msgs > 0 then layout_button { layout = layout, compact = true, variant = "danger", label = "Cancel selected (" .. tostring(#checked_msgs) .. ")", msg = { ops_bulk_cancel = checked_msgs } } else nil,
			layout_button { layout = layout, compact = true, variant = "ghost", label = "Clear selection", msg = "ops-clear-checked" },
		}
	else nil

	local table_header = ui.row { height = 25, shrink = false, gap = "none", class = "mail-table-heading",
		ui.row { width = 26, shrink = false, align = "center", justify = "center", class = "mail-table-heading-cell",
			tooltip = "Select all operations you can undo or cancel",
			msg = if #cancelable_keys > 0 then { ops_toggle_all = cancelable_keys, value = not all_cancelable_checked } else nil,
			check_box(all_cancelable_checked, true),
		},
		ui.row { width = 22, shrink = false, align = "center", justify = "center", class = "mail-table-heading-cell",
			ui.text { "●", size = "small", tone = "muted" },
		},
		sort_heading("Action", action_w, "kind", sort_key, sort_asc, false),
		sort_heading("Subject / Item", nil, "subject", sort_key, sort_asc, false),
		if show_route then cell("Folder / Route", route_w, true, nil, false) else nil,
		if show_account then sort_heading("Account", account_w, "account", sort_key, sort_asc, false) else nil,
		if show_when then sort_heading("When", when_w, "time", sort_key, sort_asc, false) else nil,
		sort_heading("Status", status_w, "severity", sort_key, sort_asc, true),
	}

	local cols_key = (if show_route then "r" else "") .. (if show_account then "a" else "") .. (if show_when then "w" else "") .. tostring(action_w) .. "-" .. tostring(route_w) .. "-" .. tostring(account_w)
	local list_key = filter .. "-" .. sort_key .. "-" .. (if sort_asc then "a" else "d") .. "-" .. cols_key .. "-" .. tostring(#filtered)
	local table_body = if #filtered > 0 then
		ui.list {
			id = "operations-list-" .. list_key,
			count = #filtered,
			row_height = row_height,
			grow = true,
			row = function(i)
				local op = filtered[i]
				local is_sel = selected_op ~= nil and selected_op.key == op.key
				local is_checked = checked[op.key] == true
				return ui.row {
					height = row_height, shrink = false, gap = "none", padding = "none", align = "center",
					class = if i % 2 == 0 then "mail-table-row mail-table-row-even" else "mail-table-row",
					selected = is_sel,
					msg = { ops_select = op.key },
					ui.row { width = 26, shrink = false, align = "center", justify = "center",
						msg = if op.undo_msg or op.cancel_msg then { ops_toggle = op.key } else nil,
						tooltip = if op.undo_msg then "Select to undo" elseif op.cancel_msg then "Select to cancel" else nil,
						check_box(is_checked, op.undo_msg ~= nil or op.cancel_msg ~= nil),
					},
					ui.row { width = 22, shrink = false, align = "center", justify = "center",
						ui.row { width = 7, height = 7, shrink = false, style = { background = DOT_COLORS[op.tone] or "muted-foreground", radius = 999 } },
					},
					ui.row { width = action_w, shrink = false, align = "center", gap = "small", class = "mail-table-cell",
						ui.icon { name = op.icon, size = "small", tone = "muted" },
						ui.column { grow = true, shrink = true, ui.text { op.kind_label, truncate = true } },
					},
					cell(op.subject, nil, false),
					if show_route then cell(op.route, route_w, false, "muted") else nil,
					if show_account then cell(op.account, account_w, false, "muted") else nil,
					if show_when then ui.row { width = when_w, shrink = false, align = "center", class = "mail-table-cell",
						ui.text { when_label(op), truncate = true, tone = "muted" },
					} else nil,
					ui.row { width = status_w, shrink = false, align = "center", class = "mail-table-cell",
						ui.row { shrink = false, align = "center", class = "ops-pill ops-pill-" .. op.tone,
							ui.text { op.status_label, size = "small", weight = "medium" },
						},
					},
				}
			end,
		}
	else
		ui.column { grow = true, padding = "large", justify = "center", align = "center", gap = "small",
			ui.text { if #all_rows == 0 then "No mail operations yet" else "No operations match this filter", tone = "muted" },
			ui.text { "Queued moves, copies, folder edits, tag changes, and deletions appear here.", size = "small", tone = "muted" },
		}

	local table_footer = ui.row { height = 26, shrink = false, align = "center", class = "mail-table-footer",
		ui.text { tostring(#filtered) .. (if #filtered == 1 then " operation" else " operations") .. " shown · unresolved first · up to 100 per group", class = "muted", truncate = true },
		ui.spacer {},
		if show_route then ui.text { "Queued changes survive restart", class = "muted" } else nil,
	}

	local left_table_pane = ui.column { grow = true, gap = "none",
		ui.row { height = 0, shrink = false, scroll = "x", measure = { ops_measure = true } },
		table_header,
		table_body,
		table_footer,
	}

	local inspector_pane
	if selected_op then
		local server_id = ""
		if selected_op.uid > 0 then server_id = "UID " .. tostring(selected_op.uid) end
		if selected_op.epoch > 0 then
			server_id ..= (if server_id ~= "" then " · " else "") .. "UIDVALIDITY " .. tostring(selected_op.epoch)
		end
		local action_buttons = {}
		for _, act in selected_op.actions do
			local variant = if act.primary then "primary"
				elseif act.danger then "danger"
				elseif act.warn then "warn"
				else "default"
			table.insert(action_buttons, layout_button {
				layout = layout,
				compact = true,
				icon = act.icon,
				label = act.label,
				variant = variant,
				disabled = act.disabled == true,
				msg = act.msg,
				to = act.to,
			})
		end
		inspector_pane = ui.column { grow = true, gap = "none",
			ui.column { class = "reader-head", gap = "none", shrink = false,
				header_field("Action", selected_op.kind_label .. " · " .. selected_op.status_label),
				header_field("Target", selected_op.subject),
				if selected_op.route ~= "" then header_field("Route", selected_op.route) else nil,
				if selected_op.account ~= "" then header_field("Account", selected_op.account) else nil,
				if server_id ~= "" then header_field("Server ID", server_id) else nil,
				if selected_op.created then header_field("Queued", ui.date(selected_op.created, { style = "medium", time = true })) else nil,
				if selected_op.finished then header_field("Finished", ui.date(selected_op.finished, { style = "medium", time = true })) else nil,
			},
			ui.row { shrink = false, align = "center", gap = "small", class = "ops-notice ops-notice-" .. selected_op.tone,
				ui.icon { name = if selected_op.tone == "ok" then "check" else "octagon-alert", size = "small" },
				ui.column { grow = true, shrink = true, ui.text { selected_op.status_label .. ": " .. selected_op.detail, size = "small" } },
			},
			ui.column { grow = true, scroll = true, class = "ops-inspector-body",
				ui.text { selected_op.guidance },
				if #action_buttons > 0 then ui.row { wrap = true, gap = "small", table.unpack(action_buttons) }
				else ui.text { "No recovery action needed.", size = "small", tone = "muted" },
				ui.column { gap = "none", class = "ops-inspector-meta",
					ui.text { "Record #" .. tostring(selected_op.id) .. " · Durable SQLite journal", size = "small", tone = "muted" },
					ui.text { "Uncertain remote mutations are never automatically repeated.", size = "small", tone = "muted" },
				},
			},
		}
	else
		inspector_pane = ui.column { grow = true, padding = "large", justify = "center", align = "center",
			ui.text { "Select an operation to inspect details and recovery actions.", tone = "muted" },
		}
	end

	return ui.column { grow = true, gap = "none",
		top_bar,
		bulk_bar,
		ui.hsplit { id = "operations-split-v1", divider = false,
			ui.pane { min = 360, class = "mail-pane-right", left_table_pane },
			ui.pane { size = 330, min = 260, max = 460, fixed = true, inspector_pane },
		},
	}
end

return component { title = "Mail operations", example = { mail = {}, state = {} }, build = build }
