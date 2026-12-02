local layout_button = use "layout-button"

local function build(props)
	local state, mail = props.state, props.mail
	local layout = props.layout or (mail.preferences or {}).layout or "mail"
	local function btn(opts)
		local p = table.clone(opts)
		p.layout = layout
		if p.compact == nil then p.compact = true end
		return layout_button(p)
	end
	local account = mail.keyword_account or "local"
	local keyword, label = state.tag_keyword or "", state.tag_label or ""
	local same = account == mail.move_account and #(mail.move_selection or {}) > 0
	local function edit(value, wire, gmail)
		return { action = if gmail then "gmail_label_set" else "keyword_set", account = account, messages = mail.move_selection, scope = mail.action_scope, keyword = wire or keyword, value = value }
	end
	local items = {
		ui.text { "Tags & IMAP keywords", class = "title" },
		ui.text { "Edits apply to the selected messages in every live folder. Remote edits upload while sync is active. Friendly labels stay local to this account.", tone = "muted" },
		ui.row {
			btn { label = "Back to mail", msg = "mail" },
			btn { label = "Folder-entry rules…", msg = "rules" },
			btn { label = "Sync", icon = "refresh-cw", disabled = mail.busy or mail.demo, msg = { action = "sync" } },
		},
	}
	local known, account_buttons = {}, {}
	for _, folder in mail.mailboxes or {} do
		if known[folder.account] then continue end
		known[folder.account] = true
		table.insert(account_buttons, btn { label = folder.account, variant = if account == folder.account then "primary" else "ghost", msg = { action = "keyword_account", account = folder.account } })
	end
	if #account_buttons > 0 then table.insert(items, ui.row { wrap = true, gap = "small", table.unpack(account_buttons) }) end
	table.insert(items, ui.text { "Selected message keywords: " .. (if #(mail.selected_keywords or {}) > 0 then table.concat(mail.selected_keywords, ", ") else "none"), tone = "muted" })
	table.insert(items, ui.text { tostring(#(mail.move_selection or {})) .. " selected · " .. account, weight = "semibold" })
	table.insert(items, ui.input { id = "tag-keyword", value = keyword, placeholder = "IMAP keyword or Gmail label", change = "tag-keyword" })
	table.insert(items, ui.row {
		btn { label = "Add to selected", variant = "primary", disabled = not same or keyword == "", msg = edit(true) },
		btn { label = "Remove from selected", disabled = not same or keyword == "", msg = edit(false) },
	})
	if mail.selected_gmail_labels and same then
		table.insert(items, ui.text { "Observed Gmail labels · " .. (if #mail.selected_gmail_labels > 0 then table.concat(mail.selected_gmail_labels, ", ") else "none") })
		table.insert(items, ui.row {
			btn { label = "Add Gmail label", disabled = keyword == "", msg = edit(true, keyword, true) },
			btn { label = "Remove Gmail label", disabled = keyword == "", msg = edit(false, keyword, true) },
		})
	end
	table.insert(items, ui.input { id = "tag-label", value = label, placeholder = "Friendly label (empty removes mapping)", change = "tag-label" })
	table.insert(items, ui.row { btn { label = "Save label", variant = "primary", disabled = keyword == "", msg = { action = "keyword_label", account = account, keyword = keyword, label = label } } })
	table.insert(items, ui.text { "Account labels · first 500 alphabetically", weight = "semibold" })
	for _, tag in mail.keyword_labels or {} do
		table.insert(items, ui.row { shrink = false, align = "center",
			ui.column { grow = true, ui.text { tag.label, truncate = true }, ui.text { tag.keyword, tone = "muted", truncate = true } },
			btn { label = "Edit", msg = { tag_edit = tag } },
			btn { label = "Add", disabled = not same, msg = edit(true, tag.keyword) },
			btn { label = "Remove", variant = "danger", disabled = not same, msg = edit(false, tag.keyword) },
		})
	end
	table.insert(items, ui.text { "Search with keyword:project-work or tag:\"Work projects\"", tone = "muted" })
	table.insert(items, ui.text { "Pending keyword edits · 100 per page", weight = "semibold" })
	for _, op in mail.keyword_operations or {} do
		table.insert(items, ui.column { gap = "small", shrink = false,
			ui.text { (if op.value then "Add " else "Remove ") .. (if op.gmail then "Gmail label " else "keyword ") .. op.keyword .. " · " .. op.mailbox .. " · UID " .. tostring(op.uid) .. " · " .. op.state },
			if op.detail ~= "" then ui.text { op.detail, tone = "muted" } else nil,
			if op.state == "blocked" then ui.row {
				btn { label = "Retry", variant = "primary", disabled = mail.busy, msg = { action = "keyword_retry", account = account, id = op.id } },
				btn { label = "Discard intent", variant = "danger", disabled = mail.busy, msg = { action = "keyword_discard", account = account, id = op.id } },
			} else nil,
		})
	end
	table.insert(items, ui.text { "Discarded edits return to server state after the next complete Sync.", tone = "muted" })
	table.insert(items, ui.row {
		btn { label = "First page", variant = "ghost", disabled = (mail.keyword_after or 0) == 0, msg = { action = "keyword_first", account = account } },
		btn { label = "Next page", variant = "ghost", disabled = not mail.keyword_next, msg = { action = "keyword_next", account = account, id = mail.keyword_next } },
	})
	return ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
end

return component { title = "Tags", example = { state = {}, mail = {} }, build = build }
