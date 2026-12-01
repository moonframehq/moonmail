local layout_button = use "layout-button"

local LABELS = {
	back = "Back", forward = "Forward", previous = "Previous message", next = "Next message",
	compose = "Compose", reply = "Reply", reply_all = "Reply All", forward_message = "Forward message",
	archive = "Archive", trash = "Trash", move = "Move to folder", junk = "Report Junk", not_junk = "Not Junk",
	mute = "Mute / Unmute thread", flag = "Flag", unread = "Mark unread", threaded = "Threads", sync = "Sync",
	separator = "Separator",
}

return component { title = "Customize Toolbar", example = { mail = { toolbar_items = { "compose", "separator", "junk" }, toolbar_choices = { "compose", "junk", "mute", "separator" } }, layout = "mail" }, build = function(props)
	local mail, layout = props.mail, props.layout or "mail"
	local current = mail.toolbar_items or {}
	local function edit(label, operation, extra, disabled, variant)
		local msg = extra or {}
		msg.action, msg.base, msg.operation = "toolbar_edit", mail.toolbar_key, operation
		return layout_button { layout = layout, compact = true, variant = variant, label = label, disabled = disabled, msg = msg, to = "provider:mail" }
	end
	local items = {
		ui.text { "Customize Toolbar", class = "title" },
		ui.text { "Choose the main window's toolbar buttons and their order. Separators group buttons. The sidebar toggle, title, list layout switcher, search and Assistant always stay. Every layout uses this list once you change it.", tone = "muted" },
		ui.row { layout_button { layout = layout, compact = true, label = "Back to mail", msg = "mail" }, edit("Restore layout default", "reset", nil, not mail.toolbar_custom) },
		ui.text { "In the toolbar", weight = "semibold" },
	}
	for index, id in current do
		table.insert(items, ui.row { shrink = false, align = "center", padding = "small",
			ui.column { grow = true, ui.text { LABELS[id] or id, tone = if id == "separator" then "muted" else nil } },
			edit("←", "left", { index = index - 1 }, index == 1),
			edit("→", "right", { index = index - 1 }, index == #current),
			edit("Remove", "remove", { index = index - 1 }, false, "danger"),
		})
	end
	if #current == 0 then table.insert(items, ui.text { "No buttons: add some below.", tone = "muted" }) end
	table.insert(items, ui.text { "Available", weight = "semibold" })
	local available = {}
	for _, id in mail.toolbar_choices or {} do
		if id == "separator" or not table.find(current, id) then
			table.insert(available, edit("Add " .. (LABELS[id] or id), "add", { item = id }))
		end
	end
	table.insert(items, ui.row { wrap = true, shrink = false, table.unpack(available) })
	return ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
end }
