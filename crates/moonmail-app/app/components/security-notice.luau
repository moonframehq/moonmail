-- One reader row for S/MIME and OpenPGP status. main.luau shows it only for
-- protected mail (see security_notice_visible).
local tones = { valid = "accent", partial = "warning", invalid = "danger", signer_mismatch = "danger", unknown_key = "warning", untrusted = "warning" }

local function build(props)
	local security, selected = props.mail.security or {}, props.selected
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
	local row = ui.row { class = "reader-notice", height = 30, shrink = false, align = "center",
		ui.icon { name = icon, size = "small", tone = tone },
		ui.text { label, size = "small", tone = tone, truncate = true, tooltip = label }, ui.spacer {},
		if security.details and security.details ~= "" then ui.button { label = if security.show_details then "Hide details" else "Show details", small = true, msg = { action = "security_details", message = selected.summary.id } } else nil,
		if security.can_lookup then ui.button { label = "Look up key", small = true, msg = { action = "security_lookup", message = selected.summary.id } } else nil,
		if security.can_remember then ui.button { label = "Save certificate", small = true, msg = { action = "security_remember", message = selected.summary.id } } else nil,
		if security.decrypted then ui.button { label = "Include in search", small = true, tooltip = "Include this message when unlocking encrypted search", msg = { action = "security_index", message = selected.summary.id } } else nil,
		if security.can_decrypt then ui.button { label = "Decrypt", small = true, tooltip = "Open the encrypted body in memory",
			msg = { action = "reader_decrypt", message = selected.summary.id } } else nil,
	}
	return ui.column { shrink = false, row, if security.show_details then ui.column { padding = "small", ui.text { security.details or "", size = "small", wrap = true } } else nil }
end

return component { title = "Message security notice", example = { mail = { security = { message = 1, label = "Valid S/MIME signature by Alice", verdict = "valid" } }, selected = { summary = { id = 1 } } }, build = build }
