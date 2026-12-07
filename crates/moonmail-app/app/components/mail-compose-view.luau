local from_menu = use "mail-from-menu"
local layout_button = use "layout-button"

local RECIPIENT_FIELDS = { recipients = true, cc = true, bcc = true }

-- The provider's suggestions for this field, unless they were dismissed.
local function suggestions_for(mail, state, draft, name)
	local found = mail.recipient_suggestions
	if not found or found.draft ~= draft.id or found.field ~= name or #(found.items or {}) == 0 then return nil end
	local key = name .. ":" .. tostring(found.caret) .. ":" .. found.token
	if state.suggest_dismissed == key then return nil end
	return found, key
end

local function field(label, name, draft, trailing, mail, state)
	local id = "compose-" .. name .. "-" .. draft.id
	local recipient = RECIPIENT_FIELDS[name] == true
	local found, key = nil, nil
	if recipient then found, key = suggestions_for(mail, state, draft, name) end
	local keys, rows = nil, {}
	if found then
		local highlighted = math.clamp(if state.suggest_key == key then state.suggest_index or 1 else 1, 1, #found.items)
		-- Picking one replaces the address being typed, through app:edit, so
		-- the caret, undo and focus stay right; the field then sends change.
		local function edit(item)
			return { field = id, insert = item.insert, back = #found.token, at = found.caret, expect = found.token }
		end
		for index, item in found.items do
			table.insert(rows, ui.row { class = "compose-suggestion", height = 26, shrink = false, align = "center", gap = "small",
				selected = index == highlighted, msg = edit(item), to = "app:edit",
				ui.icon { name = "user", size = "small", tone = "muted" },
				ui.column { grow = true, ui.text { item.label, truncate = true } },
			})
		end
		keys = {
			up = { suggest = "up", key = key, count = #found.items },
			down = { suggest = "down", key = key, count = #found.items },
			enter = { suggest = "choose", edit = edit(found.items[highlighted]) },
			tab = { suggest = "choose", edit = edit(found.items[highlighted]) },
			escape = { suggest = "dismiss", key = key },
		}
	end
	-- Recipient fields talk to the composer, which forwards their edits, so
	-- their suggestion keys reach it too.
	local input = ui.input { id = id, class = if name == "subject" then "compose-input compose-subject" else "compose-input", value = draft[name], grow = true, placeholder = if name == "subject" then "Subject" else "Add recipients", change = { action = "draft", id = draft.id, field = name }, to = if recipient then nil else "provider:mail", keys = keys }
	local row = ui.row { class = "compose-field", height = 40, shrink = false, grow = recipient, align = "center", gap = "small",
		ui.column { width = 48, shrink = false, ui.text { label, tone = "muted", size = "small" } },
		input,
		trailing,
	}
	if not recipient then return row end
	-- The popover wraps the whole line: the envelope column stretches it.
	return ui.popover { open = found ~= nil, dismiss = if key then { suggest = "dismiss", key = key } else nil, anchor_clicks = true, side = "bottom", align = "start", gap = 2, width = 380,
		content = ui.column { class = "compose-suggestions", gap = "none", table.unpack(rows) },
		row,
	}
end

local function tool(layout, icon, tip, msg, disabled)
	return layout_button { layout = layout, compact = true, icon = icon, tooltip = tip, variant = "ghost", msg = msg, disabled = disabled }
end

local protocols = { { value = "", label = "No security" }, { value = "smime", label = "S/MIME" }, { value = "openpgp", label = "OpenPGP" } }

-- Sign and encrypt before freezing into the Outbox; choices travel with the saved draft.
local function security_controls(mail, draft)
	local layout = (mail.preferences or {}).layout or "mail"
	local protection = mail.draft_protection or {}
	local current = protection.protocol or ""
	local nextp = protocols[1]
	for index, choice in protocols do
		if choice.value == current then nextp = protocols[index % #protocols + 1] end
	end
	local label = "No security"
	for _, choice in protocols do if choice.value == current then label = choice.label end end
	local function toggle(name, icon, on, tip)
		return layout_button { layout = layout, compact = true, icon = icon, label = name, on = on, variant = if on then "accent" else "ghost", tooltip = tip,
			disabled = protection.busy, msg = { action = "draft_protection", id = draft.id, field = string.lower(name) }, to = "provider:mail" }
	end
	return ui.row { align = "center", gap = "small", shrink = false,
		layout_button { layout = layout, compact = true, icon = "shield", label = label, variant = "default", disabled = protection.busy,
			tooltip = "Switch to " .. nextp.label .. ". S/MIME uses your keychain; OpenPGP uses your gpg keys",
			msg = { action = "draft_protection", id = draft.id, field = "protocol", value = nextp.value }, to = "provider:mail" },
		if draft.quote_blob then layout_button { layout = layout, compact = true, variant = "ghost", label = "Remove encrypted quote", tooltip = "The original text is quoted when this encrypted reply is queued", msg = { action = "draft_protection", id = draft.id, field = "remove_quote" }, to = "provider:mail" } else nil,
		if current ~= "" then toggle("Sign", "square-pen", protection.sign, "Sign with your " .. label .. " key") else nil,
		if current ~= "" then toggle("Encrypt", "lock", protection.encrypt, "Encrypt to every recipient and to you; fails if a key is missing") else nil,
	}
end

local function build(props)
	local mail, state = props.mail, props.state
	local layout = props.layout or (mail.preferences or {}).layout or "mail"
	local draft = mail.draft
	if not draft then
		return ui.column { grow = true, gap = "none",
			ui.row { height = 60, drag = true, shrink = false },
			ui.column { class = "form", grow = true, justify = "center", align = "center",
				ui.text { "This draft is no longer open.", tone = "muted" },
				if mail.error and mail.error ~= "" then ui.text { mail.error, class = "error" } else nil,
				layout_button { layout = layout, label = "Close", msg = "close" },
			},
		}
	end
	local send_disabled = mail.busy or mail.demo
	local redirect = draft.redirect
	local heading = if redirect then "Redirect" elseif draft.reply_id ~= "" then "Reply" else "New message"
	local attachments = {}
	for _, item in draft.attachments or {} do
		table.insert(attachments, ui.row { class = "compose-attachment", height = 38, shrink = false, align = "center",
			ui.icon { name = "file-text", tone = "accent" },
			ui.column { grow = true, ui.text { item.name, truncate = true } },
			ui.text { if item.bytes < 1024 then tostring(item.bytes) .. " B" elseif item.bytes < 1048576 then string.format("%.1f KiB", item.bytes / 1024) else string.format("%.1f MiB", item.bytes / 1048576), size = "small", tone = "muted" },
			tool(layout, "close", "Remove attachment", { action = "draft_detach", id = draft.id, part = item.id }),
		})
	end
	return ui.column { class = "compose-window", grow = true, gap = "none",
		ui.row { class = "compose-toolbar", height = 62, shrink = false, align = "center", drag = true,
			ui.row { width = 78, shrink = false },
			ui.column { grow = true, gap = "none", ui.text { heading, weight = "semibold" }, ui.text { "Saved locally as you type", size = "small", tone = "muted" } },
			if redirect then nil else tool(layout, "paperclip", "Attach files", { attach_draft = draft.id }),
			ui.row { class = "compose-send-group compose-send-group-" .. layout, height = 34, shrink = false, align = "center", gap = "none",
				ui.row { class = if send_disabled then "compose-send-action compose-send-disabled" else "compose-send-action", width = 84, height = 32, shrink = false, align = "center", justify = "center", gap = "small",
					state = if send_disabled then "disabled" else nil,
					tooltip = if mail.demo then "Sending is unavailable in demo mode" elseif mail.busy then "Wait for the current operation to finish" else "Send message",
					msg = if send_disabled then nil else { action = "queue", id = draft.id },
					ui.icon { name = "send", size = "large" }, ui.text { "Send", weight = "semibold" },
				},
				ui.row { class = "compose-send-divider", width = 1, height = 18, shrink = false },
				ui.row { class = "compose-send-options", width = 32, height = 32, shrink = false, align = "center", justify = "center", selected = state.send_options,
					tooltip = "Send options", msg = "toggle-send", ui.icon { name = "chevron-down", size = "small" },
				},
			},
		},
		if mail.error and mail.error ~= "" then ui.text { mail.error, class = "error" } else nil,
		if state.send_options then ui.row { class = "compose-options", justify = "end", shrink = false, layout_button { layout = layout, compact = true, label = "Queue only", msg = { action = "queue_only", id = draft.id } } } else nil,
		ui.column { class = "compose-envelope", shrink = false, gap = "none",
			ui.row { class = "compose-field", height = 40, shrink = false, align = "center", gap = "small",
				ui.column { width = 48, shrink = false, ui.text { "From", tone = "muted", size = "small" } },
				from_menu { mail = mail, state = state, draft = draft },
			},
			field("To", "recipients", draft, layout_button { layout = layout, compact = true, label = "Cc / Bcc", variant = "ghost", msg = "toggle-cc" }, mail, state),
			if state.cc or draft.cc ~= "" or draft.bcc ~= "" then field("Cc", "cc", draft, nil, mail, state) else nil,
			if state.cc or draft.cc ~= "" or draft.bcc ~= "" then field("Bcc", "bcc", draft, nil, mail, state) else nil,
			if redirect then nil else field("Subject", "subject", draft, nil, mail, state),
		},
		if redirect then ui.column { class = "compose-writing compose-redirect", grow = true, gap = "small",
			ui.text { "“" .. redirect.subject .. "” from " .. redirect.from, weight = "semibold" },
			ui.text { "Redirect resends this message unchanged, with Resent-From, Resent-To and Resent-Date headers. Its sender, subject, body and attachments stay as they are; replies go to its original sender.", tone = "muted" },
		} else ui.column { class = "compose-writing", grow = true,
			ui.input { id = "compose-body-" .. draft.id, class = "compose-body", value = draft.body, placeholder = if draft.markdown then "Write your message in Markdown…" else "Write your message…", multiline = true, rows = 6, grow = true, change = { action = "draft", id = draft.id, field = "body" }, to = "provider:mail" },
			-- The decrypted original is quoted only inside the encrypted reply, so
			-- show exactly what will be sent; it is never saved with the draft.
			if draft.quote_blob then ui.column { class = "compose-quote", height = 120, shrink = false, scroll = true, gap = "small",
				ui.text { "Quoted from the encrypted original; added only to the encrypted message", size = "small", tone = "muted" },
				ui.text { mail.draft_quote or "Decrypt the original message to preview the quoted text, or remove the quote.", size = "small", wrap = true, tone = if mail.draft_quote then nil else "warning" },
			} else nil,
		},
		if #attachments > 0 then ui.column { class = "compose-attachments", height = math.min(#attachments * 42 + 12, 96), shrink = false, scroll = true, gap = "small", table.unpack(attachments) } else nil,
		ui.row { class = "compose-footer", height = 45, shrink = false, align = "center",
			if redirect then nil else tool(layout, "paperclip", "Attach files", { attach_draft = draft.id }),
			if redirect then nil else tool(layout, "square-pen", "Insert signature", { action = "draft_signature", id = draft.id }, not draft.identity or draft.identity.signature == ""),
			if redirect then ui.text { "Resent unchanged", size = "small", tone = "muted" } else layout_button { layout = layout, compact = true, label = if draft.markdown then "Markdown" else "Plain text", variant = if draft.markdown then "primary" else "ghost", tooltip = if draft.markdown then "Sends your text as typed plus an HTML version rendered from its Markdown. Click for plain text only." else "Sends plain text only. Click to also send an HTML version rendered from Markdown.", msg = { action = "draft_markdown", id = draft.id } },
			if redirect then nil else security_controls(mail, draft),
			ui.spacer {},
			layout_button { layout = layout, compact = true, label = "Save & close", variant = "ghost", msg = { action = "draft_close", id = draft.id } },
			tool(layout, "trash-2", "Discard draft", { action = "draft_discard", id = draft.id }),
		},
	}
end

return component { title = "Mail composer", example = { mail = {}, state = {} }, build = build }
