local layout_button = use "layout-button"
local LABELS = { sender = "From", subject = "Subject", date = "Date", recipients = "To", spamsieve_score = "SpamSieve Score" }

return component { title = "Message columns", example = { mail = {} }, build = function(props)
	local mail = props.mail
	local ui_layout = props.layout or (mail.preferences or {}).layout or "mail"
	local cols = (mail.preferences or {}).columns or {}
	local function button(label, operation, column, disabled, width)
		return layout_button { layout = ui_layout, compact = true, label = label, disabled = disabled, msg = { action = "columns_edit", base = mail.columns_key, operation = operation, field = column and column.field, width = width }, to = "provider:mail" }
	end
	local items = { ui.text { "Message columns", weight = "semibold" }, ui.text { "Applies to the Top (MailMate-style) message list layout. Subject fills the remaining space. From, Subject and Date support sorting.", tone = "muted", size = "small" } }
	for index, column in cols do
		table.insert(items, ui.column { padding = "normal", shrink = false,
			ui.row { align = "center", gap = "small", ui.column { grow = true, ui.text { LABELS[column.field], weight = "semibold" } },
				button(if column.visible then "Hide" else "Show", "toggle", column, column.field == "subject"),
				button("←", "left", column, index == 1), button("→", "right", column, index == #cols),
			},
			if column.field ~= "subject" then ui.row { align = "center", gap = "small", ui.text { tostring(column.width) .. " pt", tone = "muted" }, button("−", "width", column, column.width <= 64, math.max(64, column.width - 20)), button("+", "width", column, column.width >= 520, math.min(520, column.width + 20)) } else ui.text { "Always visible · flexible width", tone = "muted", size = "small" },
		})
	end
	table.insert(items, ui.row { button("Restore column defaults", "reset") })
	return ui.column { shrink = false, table.unpack(items) }
end }
