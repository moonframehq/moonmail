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
	local folders = {}
	for _, folder in mail.mailboxes or {} do folders[folder.id] = folder end
	local items = {
		ui.text { "Folder-entry rules", class = "title" },
		ui.text { "Run once when a message enters a physical folder. Saving or enabling a rule leaves existing messages alone. Rules run in creation order; later rules see earlier changes.", tone = "muted" },
		ui.text { "Conditions support subject:, account:, in:, is:, keyword:, tag:, sender-address:, recipient-address:, after:, before: and Boolean operators. Use subject:invoice to match invoices.", tone = "muted" },
		ui.row { btn { label = "Back to mail", msg = "mail" }, btn { label = "Tags & recovery", msg = "tags" }, btn { label = "New rule", variant = "primary", msg = { rule_edit = { id = 0, revision = 0, name = "", source = "", keyword = "", value = true, enabled = false, mailbox = mail.mailbox } } } },
	}
	local edit = state.rule_edit
	if edit then
		table.insert(items, ui.text { if edit.id == 0 then "New rule · choose a source folder" else "Edit " .. edit.name, weight = "semibold" })
		local choices = {}
		for _, folder in mail.mailboxes or {} do
			if folder.selectable then table.insert(choices, btn { label = folder.account .. " · " .. folder.name, variant = if edit.mailbox == folder.id then "primary" else "ghost", msg = { rule_folder = folder.id } }) end
		end
		table.insert(items, ui.column { height = 96, scroll = true, gap = "small", table.unpack(choices) })
		for _, field in { { "name", "Rule name" }, { "source", "Condition (empty matches every entry)" }, { "keyword", "Wire keyword to add or remove" } } do
			if field[1] ~= "keyword" or not edit.destination then table.insert(items, ui.input { id = "rule-" .. tostring(edit.id) .. "-" .. field[1], value = edit[field[1]] or "", placeholder = field[2], change = { rule_field = field[1] } }) end
		end
		table.insert(items, ui.row {
			btn { label = if edit.enabled then "Automatic: Enabled" else "Automatic: Disabled", variant = if edit.enabled then "accent" else "default", msg = { rule_toggle = "enabled" } },
			if not edit.destination then btn { label = if edit.value then "Action: Add keyword" else "Action: Remove keyword", msg = { rule_toggle = "value" } } else nil,
		})
		local folder = folders[edit.mailbox]
		if folder then
			local targets = { btn { label = "Edit keywords", variant = if not edit.destination then "primary" else "ghost", msg = { rule_destination = 0 } } }
			for _, target in mail.mailboxes or {} do
				if target.selectable and target.account == folder.account and target.id ~= folder.id then
					table.insert(targets, btn { label = "Move to " .. target.name, variant = if edit.destination == target.id then "primary" else "ghost", msg = { rule_destination = target.id } })
				end
			end
			table.insert(items, ui.column { height = 90, scroll = true, gap = "small", table.unpack(targets) })
			table.insert(items, ui.row {
				btn { label = "Preview matches", msg = { action = "rule_preview", mailbox = folder.id, source = edit.source } },
				btn { label = "Save rule", variant = "primary", msg = { action = "rule_save", id = edit.id, revision = edit.revision, mailbox = folder.id, account = folder.account, folder = folder.name, epoch = folder.epoch, name = edit.name, source = edit.source, destination = edit.destination, keyword = edit.keyword, value = edit.value, enabled = edit.enabled } },
			})
			local preview = mail.rule_preview
			if preview and preview.mailbox == folder.id and preview.source == edit.source then
				table.insert(items, ui.text { tostring(#preview.subjects) .. (if preview.more then "+ matches" else " matches"), weight = "semibold" })
				for _, subject in preview.subjects do table.insert(items, ui.text { subject, truncate = true }) end
			end
		end
	end
	for _, rule in mail.keyword_rules or {} do
		local folder = folders[rule.mailbox]
		table.insert(items, ui.column { gap = "small", padding = "small", shrink = false,
			ui.text { rule.name .. " · " .. (if rule.enabled then "enabled" else "disabled"), weight = "semibold" },
			ui.text { (if folder then folder.account .. " · " .. folder.name else "Unavailable source folder") .. " · " .. (if rule.destination then "move to " .. (if folders[rule.destination] then folders[rule.destination].name else "unavailable folder") else (if rule.value then "add " else "remove ") .. rule.keyword), tone = "muted" },
			ui.text { if rule.source ~= "" then rule.source else "All new folder entries", tone = "muted" },
			ui.row {
				btn { label = "Edit", msg = { rule_edit = rule } },
				btn { label = "Apply to selected", disabled = #(mail.move_selection or {}) == 0 or not folder, msg = { action = "rule_apply", id = rule.id, revision = rule.revision, messages = mail.move_selection, scope = mail.action_scope } },
				btn { label = "Delete rule", variant = "danger", msg = { action = "rule_delete", id = rule.id, revision = rule.revision } },
			},
		})
	end
	table.insert(items, ui.text { "Matching rule history · newest first · 100 per page", weight = "semibold" })
	table.insert(items, ui.text { "Blocked actions are not retried automatically. Resolve pending transfers or keyword limits, then explicitly apply the current rule to selected messages.", tone = "muted" })
	for _, run in mail.rule_runs or {} do
		table.insert(items, ui.column { gap = "small", shrink = false,
			ui.text { run.name .. " · revision " .. tostring(run.revision) .. " · message " .. tostring(run.message) .. " · " .. run.mode .. " · " .. run.state },
			ui.text { (if run.keyword == "" then "" else (if run.value then "Add " else "Remove ") .. run.keyword .. " · ") .. run.detail, tone = "muted" },
		})
	end
	table.insert(items, ui.row { btn { label = "First page", variant = "ghost", disabled = not mail.rule_before, msg = { action = "rule_first" } }, btn { label = "Next page", variant = "ghost", disabled = not mail.rule_next, msg = { action = "rule_next", id = mail.rule_next } } })
	return ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
end

return component { title = "Entry rules", example = { state = {}, mail = {} }, build = build }
