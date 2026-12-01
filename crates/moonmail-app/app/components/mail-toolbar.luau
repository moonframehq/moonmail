-- The customizable part of the main toolbar: `mail.toolbar_items` (saved by
-- Customize Toolbar, else the layout's default) drawn in the layout's style.
-- "separator" splits the items into groups: a divider in MailMate, a capsule
-- in Mail.app, a square group in Moonmail.

local function items(mail, ctx)
	local selected, muted = mail.selected, mail.selected_muted == true
	local sync = ctx.sync or mail
	local syncing = if sync.syncing ~= nil then sync.syncing else mail.syncing == true
	local sync_active = if sync.sync_active ~= nil then sync.sync_active else mail.sync_active == true
	local busy = if sync.busy ~= nil then sync.busy else mail.busy
	local sync_tip = if syncing and sync_active then "Syncing… · Click to Stop Sync"
		elseif syncing then "Live sync active · Click to Stop Sync"
		else "Sync · ⌘R"
	return {
		back = { icon = "chevron-left", tip = "Back · ⌘[", msg = { action = "history_back" }, disabled = not mail.history_back, quiet = true },
		forward = { icon = "chevron-right", tip = "Forward · ⌘]", msg = { action = "history_forward" }, disabled = not mail.history_forward, quiet = true },
		previous = { icon = "chevron-up", tip = "Previous message · ⌘↑", msg = { action = "move", value = "up" }, local_msg = true, quiet = true },
		next = { icon = "chevron-down", tip = "Next message · ⌘↓", msg = { action = "move", value = "down" }, local_msg = true, quiet = true },
		compose = { icon = "square-pen", tip = "Compose · ⌘N", msg = "compose", local_msg = true },
		reply = { icon = "reply", tip = "Reply", msg = "reply", local_msg = true, disabled = not ctx.selected },
		reply_all = { icon = "app-reply-all", tip = "Reply All", msg = "reply_all", local_msg = true, disabled = not ctx.selected },
		forward_message = { icon = "app-forward", tip = "Forward · ⇧⌘F", msg = "forward", local_msg = true, disabled = not ctx.selected },
		archive = { icon = "archive", tip = "Archive selected or checked messages", msg = { action = "archive_messages" }, local_msg = true, disabled = ctx.no_bulk },
		trash = { icon = "trash-2", tip = "Move selected or checked messages to Trash", msg = { action = "trash_messages" }, local_msg = true, disabled = ctx.no_bulk },
		move = { icon = "folder-open", tip = "Move to folder / configure folder roles", msg = "organize", local_msg = true, disabled = ctx.outgoing },
		junk = { icon = "octagon-alert", tip = "Mark as Junk and move to Junk · ⇧⌘J", msg = { action = "junk_messages" }, disabled = ctx.no_bulk },
		not_junk = { icon = "thumbs-up", tip = "Mark as Not Junk; move out of Junk · ⌥⇧⌘J", msg = { action = "not_junk_messages" }, disabled = ctx.no_bulk },
		mute = { icon = if muted then "bell" else "bell-off", tip = if muted then "Unmute thread" else "Mute thread: new replies arrive read · ⌃⌘M",
			msg = { action = if muted then "unmute_thread" else "mute_thread", id = selected and selected.summary.id }, disabled = ctx.no_action, on = muted },
		flag = { icon = "flag", tip = "Toggle flag", msg = { action = "star" }, local_msg = true, disabled = ctx.no_action, color = "#f59e0b" },
		unread = { icon = "mail-open", tip = "Mark unread", msg = { action = "unread" }, local_msg = true, disabled = ctx.no_action },
		threaded = { icon = "list-tree", tip = if mail.threaded then "Show individual messages" else "Group messages into expandable threads", msg = { action = "threaded" },
			disabled = ctx.outgoing, on = not ctx.outgoing and mail.threaded },
		sync = {
			icon = "refresh-cw",
			tip = sync_tip,
			msg = if syncing then "stop-sync" else { action = "sync" },
			local_msg = syncing,
			disabled = if syncing then false else (busy or mail.demo),
			quiet = not syncing,
			spin = sync_active == true,
			syncing = syncing,
			sync_active = sync_active,
			sync_hovered = syncing and ctx.sync_hovered == true,
		},
	}
end

local SIZES = {
	mailmate = { width = 30, height = 28, class = "mail-tool-flat", font = 15, stop_font = 18 },
	mail = { width = 32, height = 30, class = "mail-capsule-btn", font = 15, stop_font = 18 },
	moonmail = { width = 28, height = 26, class = "mail-sq-btn", font = 14, stop_font = 16 },
}

local function sync_button(layout, item)
	local size = SIZES[layout] or SIZES.mail
	local show_stop = item.sync_hovered == true
	local icon_name = if show_stop then "app-stop" else "refresh-cw"
	local icon_size = if show_stop then size.stop_font else size.font
	local icon_color = if show_stop then "stop" else "accent"
	local live_dot = if not item.sync_active and not show_stop then
		ui.row {
			width = 6,
			height = 6,
			shrink = false,
			float = { bottom = 3, right = 3 },
			class = if layout == "moonmail" then "mail-sync-live-dot-moonmail" else "mail-sync-live-dot",
		}
	else nil
	-- Outer row tracks hover so the spinner swaps cleanly to the large stop
	-- square without interfering with the inner click handler.
	return ui.row {
		shrink = false,
		align = "center",
		justify = "center",
		pointer = { sync_hover = true },
		hover = true,
		ui.row {
			width = size.width,
			height = size.height,
			shrink = false,
			align = "center",
			justify = "center",
			class = size.class .. " mail-sync-active",
			state = if show_stop then "stop" else nil,
			tooltip = item.tip,
			msg = item.msg,
			ui.icon { name = icon_name, spin = item.sync_active == true and not show_stop, style = { font_size = icon_size, color = icon_color } },
			live_dot,
		},
	}
end

local function button(layout, item)
	if item.syncing then return sync_button(layout, item) end
	local size = SIZES[layout] or SIZES.mail
	local to = if item.local_msg then nil else "provider:mail"
	local color = item.color or (if layout == "mailmate" and item.quiet then "muted-foreground" else nil)
	return ui.row { width = size.width, height = size.height, shrink = false, align = "center", justify = "center", class = size.class,
		state = if item.disabled then "disabled" elseif item.on then "on" else nil,
		tooltip = item.tip, msg = if item.disabled then nil else item.msg, to = if item.disabled then nil else to,
		ui.icon { name = item.icon, spin = item.spin == true, style = { font_size = size.font, color = if item.on then "accent" else color } },
	}
end

-- Compose alone in a group keeps each layout's prominent compose button.
local function compose_button(layout)
	if layout == "moonmail" then
		return ui.row { height = 30, shrink = false, align = "center", class = "mail-compose-accent", tooltip = "Compose · ⌘N", msg = "compose",
			ui.icon { name = "square-pen", style = { font_size = 14, color = "#ffffff" } },
			ui.text { "Compose", style = { font_size = 12, weight = "semibold", color = "#ffffff" } },
		}
	end
	return ui.row { width = 32, height = 32, shrink = false, align = "center", justify = "center", class = "mail-circle-btn", tooltip = "Compose · ⌘N", msg = "compose",
		ui.icon { name = "square-pen", style = { font_size = 15 } },
	}
end

local function group(layout, ids, catalog)
	if #ids == 1 and ids[1] == "compose" and layout ~= "mailmate" then return compose_button(layout) end
	local children = {}
	for index, id in ids do
		if layout == "mail" and index > 1 then table.insert(children, ui.row { width = 1, height = 14, shrink = false, class = "mail-capsule-sep" }) end
		table.insert(children, button(layout, catalog[id]))
	end
	if layout == "mail" then
		return ui.row { height = 32, shrink = false, align = "center", class = "mail-capsule", table.unpack(children) }
	end
	return ui.row { height = 30, shrink = false, align = "center", class = "mail-sq-group", table.unpack(children) }
end

local function build(props)
	local mail, layout = props.mail or {}, props.layout or "mail"
	local catalog = items(mail, props)
	local children, current = {}, {}
	local function flush()
		if #current > 0 then table.insert(children, group(layout, current, catalog)) end
		current = {}
	end
	for _, id in mail.toolbar_items or {} do
		if id == "separator" then
			if layout == "mailmate" then table.insert(children, ui.row { width = 1, height = 16, shrink = false, class = "mail-tool-divider" }) else flush() end
		elseif catalog[id] then
			if layout == "mailmate" then table.insert(children, button(layout, catalog[id])) else table.insert(current, id) end
		end
	end
	flush()
	return ui.row { shrink = false, align = "center", table.unpack(children) }
end

return component { title = "Mail toolbar", example = { mail = { toolbar_items = { "back", "forward", "separator", "compose", "separator", "junk", "mute" } }, layout = "mail" }, build = build }
