-- Dry Run: what read-only accounts would have sent to their servers. One row
-- per held-back change; the inspector shows the exact server command.

local layout_button = use "layout-button"

local KIND_ICONS = {
	flag = "flag",
	keyword = "tag",
	move = "archive",
	copy = "copy",
	folder = "folder",
	delete = "trash-2",
	draft = "square-pen",
	send = "send",
	["sent-copy"] = "mail",
}

local function header_field(label, value)
	return ui.row { height = 19, shrink = false, gap = "small",
		ui.row { width = 66, shrink = false, justify = "end", ui.text { label .. ":", tone = "muted" } },
		ui.column { grow = true, shrink = true, ui.text { value, truncate = true, copy = value } },
	}
end

local function cell(text, width, tone, heading)
	return ui.column {
		width = width, gap = "none", grow = width == nil, shrink = width == nil, justify = "center",
		class = if heading then "mail-table-heading-cell" else "mail-table-cell",
		ui.text { text, truncate = true, tone = tone, weight = if heading then "semibold" else "normal" },
	}
end

local function build(props)
	local mail, state = props.mail or {}, props.state or {}
	local layout = props.layout or "mail"
	local row_height = props.row_height or 24
	local rows = mail.dry_runs or {}

	local read_only = {}
	for _, account in mail.account_details or {} do
		if account.read_only then table.insert(read_only, account.email) end
	end

	local selected
	for _, row in rows do
		if row.id == state.dry_run_selected then selected = row; break end
	end
	selected = selected or rows[1]

	local summary = if mail.read_only_build then "Read-only build: no account changes its server"
		elseif #read_only == 0 then "No account is read-only"
		elseif #read_only == 1 then "Read-only: " .. read_only[1]
		else "Read-only: " .. tostring(#read_only) .. " accounts"
	local top_bar = ui.row { height = if layout == "mailmate" then 40 else 44, shrink = false, align = "center", gap = "small",
		class = if layout == "moonmail" then "ops-bar-moonmail" else "ops-bar",
		ui.icon { name = "bug", size = "small", tone = "muted" },
		ui.text { summary, size = "small", tone = "muted", truncate = true },
		ui.spacer {},
		layout_button { layout = layout, label = "Sync now", icon = "refresh-cw", disabled = mail.busy or mail.demo, msg = { action = "sync" }, to = "provider:mail" },
		layout_button { layout = layout, label = "Clear log", variant = "ghost", disabled = #rows == 0, msg = { action = "dry_run_clear" }, to = "provider:mail" },
	}

	local header = ui.row { height = 25, shrink = false, gap = "none", class = "mail-table-heading",
		cell("Would", 190, nil, true),
		cell("Message or folder", nil, nil, true),
		cell("Account", 170, nil, true),
		cell("Last seen", 120, nil, true),
	}

	local body = if #rows > 0 then
		ui.list {
			id = "dry-run-list-" .. tostring(#rows),
			count = #rows,
			row_height = row_height,
			grow = true,
			row = function(i)
				local row = rows[i]
				return ui.row {
					height = row_height, shrink = false, gap = "none", padding = "none", align = "center",
					class = if i % 2 == 0 then "mail-table-row mail-table-row-even" else "mail-table-row",
					selected = selected ~= nil and selected.id == row.id,
					msg = { dry_run_select = row.id },
					ui.row { width = 190, shrink = false, align = "center", gap = "small", class = "mail-table-cell",
						ui.icon { name = KIND_ICONS[row.kind] or "circle-dot", size = "small", tone = "muted" },
						ui.column { grow = true, shrink = true, ui.text { row.action, truncate = true } },
					},
					cell(row.target, nil, nil, false),
					cell(row.account, 170, "muted", false),
					ui.row { width = 120, shrink = false, align = "center", class = "mail-table-cell",
						ui.text { ui.date(row.last_at, { style = "short", time = true }), truncate = true, tone = "muted" },
					},
				}
			end,
		}
	else
		ui.column { grow = true, padding = "large", justify = "center", align = "center", gap = "small",
			ui.text { "Nothing held back", tone = "muted" },
			ui.text { if mail.read_only_build then "This build never changes a server. Changes you make appear here after the next Sync, with the command the server would have received."
				elseif #read_only == 0 then "Make an account read-only in Settings › Accounts › Details to try Moonmail without changing its server."
				else "Changes you make in a read-only account appear here after the next Sync, with the command the server would have received.", size = "small", tone = "muted" },
		}

	local footer = ui.row { height = 26, shrink = false, align = "center", class = "mail-table-footer",
		ui.text { tostring(#rows) .. (if #rows == 1 then " change" else " changes") .. " held back · newest first · up to 200 shown", class = "muted", truncate = true },
	}

	local inspector
	if selected then
		inspector = ui.column { grow = true, gap = "none",
			ui.column { class = "reader-head", gap = "none", shrink = false,
				header_field("Would", selected.action),
				header_field("Target", selected.target),
				header_field("Account", selected.account),
				header_field("First", ui.date(selected.first_at, { style = "medium", time = true })),
				header_field("Last", ui.date(selected.last_at, { style = "medium", time = true })),
			},
			ui.column { grow = true, scroll = true, gap = "small", class = "ops-inspector-body",
				ui.text { "Server command", weight = "semibold" },
				ui.text { selected.command, class = "dry-run-command", copy = selected.command },
				ui.text { if mail.read_only_build then "Nothing was sent. This read-only build never sends it, and keeps it in its own archive, apart from your normal one."
					else "Nothing was sent. The change stays queued locally and goes to the server once you allow changes for this account; until then it is also listed in Mail Operations or the Outbox.", size = "small", tone = "muted" },
			},
		}
	else
		inspector = ui.column { grow = true, padding = "large", justify = "center", align = "center",
			ui.text { "Select a change to see the command the server would have received.", tone = "muted" },
		}
	end

	return ui.column { grow = true, gap = "none",
		top_bar,
		ui.hsplit { id = "dry-run-split-v1", divider = false,
			ui.pane { min = 360, class = "mail-pane-right", ui.column { grow = true, gap = "none", header, body, footer } },
			ui.pane { size = 330, min = 260, max = 460, fixed = true, inspector },
		},
	}
end

return component { title = "Dry run", example = { mail = {}, state = {} }, build = build }
