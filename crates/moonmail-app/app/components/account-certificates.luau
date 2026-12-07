-- Certificate exceptions for an Other Mail Account: fetch the servers'
-- certificates, show them, and trust one only on an explicit choice.
local layout_button = use "layout-button"

local function field(label, value)
	return ui.row { gap = "small", ui.row { width = 84, shrink = false, ui.text { label, tone = "muted", size = "small" } }, ui.text { value, size = "small", wrap = true } }
end

local function build(props)
	local mail, email, busy = props.mail or {}, props.email or "", props.busy
	local layout = props.layout or (mail.preferences or {}).layout or "mail"
	local found = if mail.certificates_for == email then mail.certificates or {} else {}
	if not mail.certificate_refused and #found == 0 then return ui.column {} end
	local approved = {}
	for _, pin in mail.certificates_approved or {} do
		if pin.email == email then approved[pin.host .. " " .. pin.sha256] = true end
	end
	local items = {
		ui.text { "Server certificate", weight = "semibold", size = "small" },
		ui.text { "The secure connection failed, possibly because macOS does not trust the server’s certificate. Moonmail sent no password. You can look at the certificate before deciding.", tone = "muted", size = "small" },
		ui.row { justify = "end", layout_button { layout = layout, compact = true, label = if #found > 0 then "Fetch Again" else "Show Certificate…", msg = { action = "certificate_probe", email = email, provider = "other", config = props.config }, to = "provider:mail", disabled = busy } },
	}
	for _, certificate in found do
		local trusted = approved[string.lower(certificate.host) .. " " .. certificate.sha256]
		table.insert(items, ui.column { class = "mm-certificate", gap = "small",
			ui.text { certificate.service .. " · " .. certificate.host .. ":" .. tostring(certificate.port), weight = "semibold", size = "small" },
			field("Subject", certificate.subject),
			field("Issuer", if certificate.self_signed then certificate.issuer .. " (self-signed)" else certificate.issuer),
			field("Names", if #certificate.names > 0 then table.concat(certificate.names, ", ") else "none"),
			field("Valid", certificate.not_before .. " – " .. certificate.not_after .. (if certificate.current then "" else " · not valid now")),
			field("SHA-256", certificate.sha256),
			if certificate.system_trusted then ui.text { "macOS trusts this certificate; no exception is needed.", tone = "muted", size = "small" }
			elseif trusted then ui.text { "Trusted for " .. email .. " on " .. certificate.host .. ". Connect again to finish.", tone = "accent", size = "small" }
			else ui.column { gap = "small",
				ui.text { "macOS does not trust it: " .. (if certificate.system_error ~= "" then certificate.system_error else "unknown reason") .. ". Trust it only if you know this server uses this exact certificate, such as a self-signed one on your own server. Moonmail will then refuse any other certificate from " .. certificate.host .. ", and still never connects without TLS.", tone = "danger", size = "small" },
				ui.row { justify = "end", layout_button { layout = layout, compact = true, variant = "warn", label = "Trust This Certificate for This Account", msg = { action = "certificate_trust", email = email, host = certificate.host, sha256 = certificate.sha256 }, to = "provider:mail", disabled = busy } },
			},
		})
	end
	return ui.column { gap = "small", shrink = false, table.unpack(items) }
end

return component { title = "Server certificates", example = { mail = {}, email = "you@example.com" }, build = build, styles = { [".mm-certificate"] = { padding = 10, radius = 8, background = "foreground/4" } } }
