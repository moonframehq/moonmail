-- One reader row for S/MIME and OpenPGP status. main.luau shows it only for
-- protected mail (see security_notice_visible).
local layout_button = use "layout-button"
local tones = { valid = "accent", partial = "warning", invalid = "danger", signer_mismatch = "danger", unknown_key = "warning", untrusted = "warning" }

local function build(props)
	local security, selected, layout = props.mail.security or {}, props.selected, props.layout or "mail"
	local label = security.label or ""
	if security.decrypting then
		label = "Decrypting… gpg or the keychain may ask for your passphrase"
	elseif security.checking then
		label = "Checking signature…"
	elseif security.error and security.error ~= "" then
		label = "Could not check this message: " .. security.error
	end
	local tone = if security.error and security.error ~= "" then "danger" else tones[security.verdict or ""] or "muted"
	local icon = if security.encrypted then (if security.decrypted then "lock-open" else "lock") else "shield"
	local row = ui.row { class = "reader-notice", height = 32, shrink = false, align = "center",
		ui.icon { name = icon, size = "small", tone = tone },
		ui.text { label, size = "small", tone = tone, truncate = true, tooltip = label }, ui.spacer {},
		if security.details and security.details ~= "" then layout_button { layout = layout, compact = true, variant = "ghost", label = if security.show_details then "Hide details" else "Show details", msg = { action = "security_details", message = selected.summary.id } } else nil,
		if security.can_lookup then layout_button { layout = layout, compact = true, variant = "ghost", label = "Look up key", msg = { action = "security_lookup", message = selected.summary.id } } else nil,
		if security.can_remember then layout_button { layout = layout, compact = true, variant = "ghost", label = "Save certificate", msg = { action = "security_remember", message = selected.summary.id } } else nil,
		if security.decrypted then layout_button { layout = layout, compact = true, variant = "ghost", label = "Include in search", tooltip = "Include this message when unlocking encrypted search", msg = { action = "security_index", message = selected.summary.id } } else nil,
		layout_button { layout = layout, compact = true, variant = "ghost", label = "Safety…", tooltip = "Inspect DMARC, DKIM, SPF, route gates & signature details",
			msg = "open", to = "message-safety" },
		if security.can_decrypt then layout_button { layout = layout, compact = true, variant = "accent", label = "Decrypt", tooltip = "Open the encrypted body in memory",
			msg = { action = "reader_decrypt", message = selected.summary.id } } else nil,
	}
	return ui.column { shrink = false, row, if security.show_details then ui.column { padding = "small", ui.text { security.details or "", size = "small", wrap = true } } else nil }
end

return component { title = "Message security notice", example = { mail = { security = { message = 1, label = "Valid S/MIME signature by Alice", verdict = "valid" } }, selected = { summary = { id = 1 } }, layout = "mail" }, build = build }
