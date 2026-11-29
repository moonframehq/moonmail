local function build(props)
	local config, email = props.config or {}, props.email or ""
	local rows = {}
	if props.provider == "fastmail" or props.provider == "other" then
		local transports = {}
		for _, transport in { "imap", "jmap" } do
			table.insert(transports, ui.button { label = string.upper(transport), small = true, variant = if config.transport == transport then "primary" else "ghost", msg = { account_field = "transport", value = transport }, to = "settings" })
		end
		if config.transport == "jmap" and props.provider == "fastmail" then return ui.row { gap = "small", table.unpack(transports) } end
		table.insert(rows, ui.row { gap = "small", table.unpack(transports) })
		-- Any JMAP server: a session URL (or a host for /.well-known/jmap) and
		-- password (Basic) or bearer-token authentication.
		if config.transport == "jmap" then
			local auth = config.jmap_auth or "bearer"
			table.insert(rows, ui.column { gap = "small", shrink = false,
				ui.text { "JMAP server", weight = "semibold", size = "small" },
				ui.input { id = "server-jmap_url", value = config.jmap_url or "", placeholder = "mail.example.com or https://mail.example.com/.well-known/jmap", change = { account_field = "jmap_url" }, to = "settings" },
				ui.row { align = "center", gap = "small",
					ui.button { label = "Password", small = true, variant = if auth == "basic" then "primary" else "ghost", msg = { account_field = "jmap_auth", value = "basic" }, to = "settings" },
					ui.button { label = "API token", small = true, variant = if auth == "bearer" then "primary" else "ghost", msg = { account_field = "jmap_auth", value = "bearer" }, to = "settings" },
				},
				if auth == "basic" then ui.input { id = "server-jmap_username", value = config.jmap_username or "", placeholder = "Username · " .. email, change = { account_field = "jmap_username" }, to = "settings" } else nil,
				ui.text { "The server files sent mail in Sent itself. Moonmail needs its JMAP Mail and Submission capabilities.", tone = "muted", size = "small" },
			})
			return ui.column { gap = "normal", shrink = false, table.unpack(rows) }
		end
	end
	for _, kind in { "imap", "smtp" } do
		local host, port, username, tls = kind .. "_host", kind .. "_port", kind .. "_username", kind .. "_tls"
		table.insert(rows, ui.column { gap = "small", shrink = false,
			ui.text { if kind == "imap" then "Incoming · IMAP" else "Outgoing · SMTP", weight = "semibold", size = "small" },
			ui.row { align = "center", gap = "small",
				ui.input { id = "server-" .. host, value = config[host] or "", placeholder = if kind == "imap" then "imap.example.com" else "smtp.example.com", grow = true, change = { account_field = host }, to = "settings" },
				ui.input { id = "server-" .. port, value = config[port] or "", placeholder = "Port", width = 66, change = { account_field = port }, to = "settings" },
				ui.button { label = "TLS", small = true, variant = if config[tls] == "implicit" then "primary" else "ghost", msg = { account_tls = kind, value = "implicit" }, to = "settings" },
				ui.button { label = "STARTTLS", small = true, variant = if config[tls] == "starttls" then "primary" else "ghost", msg = { account_tls = kind, value = "starttls" }, to = "settings" },
			},
			ui.input { id = "server-" .. username, value = config[username] or "", placeholder = "Username · " .. email, change = { account_field = username }, to = "settings" },
		})
	end
	table.insert(rows, ui.column { gap = "small", shrink = false,
		ui.text { "Sent messages", weight = "semibold", size = "small" },
		if props.provider == "fastmail" then ui.text { "Check Sent after submission and file a copy if missing.", tone = "muted", wrap = true } else ui.row {
			ui.button { label = "Provider saves a copy", small = true, variant = if config.sent_copy == "server" then "primary" else "ghost", msg = { account_field = "sent_copy", value = "server" }, to = "settings" },
			ui.button { label = "Save through IMAP", small = true, variant = if config.sent_copy == "append" then "primary" else "ghost", msg = { account_field = "sent_copy", value = "append" }, to = "settings" },
		},
	})
	return ui.column { gap = "normal", shrink = false, table.unpack(rows) }
end

return component { title = "Mail server settings", example = {}, build = build }
