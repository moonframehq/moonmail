-- One reader row for S/MIME and OpenPGP status. main.luau shows it only for
-- protected mail (see security_notice_visible).
local tones = { valid = "accent", invalid = "danger", signer_mismatch = "danger", unknown_key = "warning", untrusted = "warning" }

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
	return ui.row { class = "reader-notice", height = 30, shrink = false, align = "center",
		ui.icon { name = icon, size = "small", tone = tone },
		ui.text { label, size = "small", tone = tone, truncate = true, tooltip = label }, ui.spacer {},
		ui.button { label = "Safety…", small = true, variant = "ghost", tooltip = "Inspect DMARC, DKIM, SPF, route gates & signature details",
			msg = "open", to = "message-safety" },
		if security.can_decrypt then ui.button { label = "Decrypt", small = true, tooltip = "Decrypt in memory only; nothing is saved or indexed",
			msg = { action = "reader_decrypt", message = selected.summary.id } } else nil,
	}
end

return component { title = "Message security notice", example = { mail = { security = { message = 1, label = "Valid S/MIME signature by Alice", verdict = "valid" } }, selected = { summary = { id = 1 } } }, build = build }
