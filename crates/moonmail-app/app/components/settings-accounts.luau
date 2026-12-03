local dialog = use "dialog"
local servers = use "account-server-fields"
local layout_button = use "layout-button"
local PROVIDERS = {
	{ id = "fastmail", name = "Fastmail", icon = "mail", color = "#df643c", detail = "Browser sign-in or app password", oauth = true },
	{ id = "google", name = "Google · Gmail", icon = "mail", color = "#4285f4", detail = "Gmail and Google Workspace", oauth = true, client = true },
	{ id = "icloud", name = "iCloud", icon = "cloud", color = "#369bf4", detail = "Connect with an app-specific password" },
	{ id = "microsoft", name = "Microsoft 365 / Outlook", icon = "building-2", color = "#0078d4", detail = "OAuth · requires enabled IMAP and SMTP AUTH", oauth = true, client = true },
	{ id = "yahoo", name = "Yahoo", icon = "mail", color = "#6001d2", detail = "Connect with an app password" },
	{ id = "aol", name = "AOL", icon = "mail", color = "#555555", detail = "Connect with an app password" },
	{ id = "other", name = "Other Mail Account", icon = "at-sign", color = "#868d98", detail = "Your IMAP and SMTP or JMAP server" },
}
local function find_provider(id)
	for _, provider in PROVIDERS do if provider.id == id then return provider end end
	return PROVIDERS[#PROVIDERS]
end
local certificates = use "account-certificates"
local function badge(icon, color)
	return ui.row { width = 34, height = 34, shrink = false, align = "center", justify = "center", style = { background = color, radius = 8 }, ui.icon { name = icon, style = { color = "#ffffff" } } }
end

return component {
	title = "Internet Accounts",
	example = { state = { email = "", add_account = false }, mail = {} },
	build = function(props)
		local state, mail = props.state, props.mail
		local layout = props.layout or (mail.preferences or {}).layout or "mail"
		local function btn(opts)
			local p = table.clone(opts)
			p.layout = layout
			if p.compact == nil then p.compact = true end
			return layout_button(p)
		end
		local calendar = props.calendar or {}
		local valid = string.match(state.email, "^[^%s@]+@[^%s@]+%.[^%s@]+$") ~= nil
		local selected
		local providers, other_row = {}, nil
		for _, provider in PROVIDERS do
			if state.selected_provider == provider.id then selected = provider end
			local row = ui.row { class = "mm-provider-row", height = 52, align = "center", selected = state.selected_provider == provider.id, msg = { provider = provider.id }, to = "settings",
				badge(provider.icon, provider.color),
				ui.column { grow = true, gap = "none", ui.text { provider.name, weight = "medium" }, ui.text { provider.detail, size = "small", tone = "muted" } },
				ui.icon { name = if state.selected_provider == provider.id then "check" else "chevron-right", size = "small", tone = "muted" },
			}
			-- Other Mail Account stays pinned below the list, never scrolled away.
			if provider.id == "other" then other_row = row else table.insert(providers, row) end
		end
		local busy = mail.busy or state.signing_in
		local can_connect = selected and valid and not busy and not mail.demo
		local accounts = {}
		for account_index, account in mail.account_details or {} do
			local provider = find_provider(account.provider)
			local title = if account.label and account.label ~= "" then account.label else provider.name
			local sender = if account.name and account.name ~= "" then account.name .. " <" .. account.email .. ">" else account.email
			local held = (mail.held_back or {})[account.email] or 0
			local waiting = (mail.held_messages or {})[account.email] or 0
			local usage = if account.offline then "Offline · no sync or sending" elseif account.email == mail.account then "Default for new messages" else "Available in the From menu"
			if (account.read_only or mail.read_only_build) and not account.offline then usage = "Read-only · syncs, never sends or changes the server · " .. usage end
			if account.address_pattern and account.address_pattern ~= "" then usage = usage .. " · Pattern " .. account.address_pattern end
			table.insert(accounts, ui.row { class = "mm-account-row", align = "center",
				badge(provider.icon, if account.offline then "#8b929b" else provider.color), ui.column { grow = true, gap = "small", ui.text { title, weight = "semibold" }, ui.text { sender, tone = "muted" }, ui.text { usage, tone = "muted", size = "small" } },
				ui.column { gap = "small", align = "end",
					ui.row { btn { label = "Check", msg = { action = "account_check", account = account.email }, to = "provider:mail", disabled = busy or mail.demo or account.offline }, btn { label = "Details…", msg = { account_details = account }, to = "settings", disabled = mail.demo }, btn { label = "Reconnect…", msg = { edit_account = account }, to = "settings", disabled = busy or mail.demo } },
					btn { label = "Disconnect", variant = "danger", msg = { action = "disconnect", account = account.email }, to = "provider:mail", disabled = busy or mail.demo },
				},
			})
			if account.provider == "fastmail" or account.provider == "google" or account.provider == "icloud" or account.provider == "other" then
				local custom = account.provider == "other"
				local endpoint = (state.calendar_endpoints or {})[account.email] or ""
				local connected = (calendar.catalog or {})[account.email] ~= nil
				table.insert(accounts, ui.row { class = "mm-account-details", align = "center", gap = "small",
					ui.icon { name = "calendar", size = "small" },
					ui.row { grow = true, ui.text { if connected then "Calendar connected" else "Calendar" } },
					if custom then ui.input { id = "caldav-url-" .. account_index, grow = true, placeholder = "CalDAV discovery URL", value = endpoint, change = { calendar_endpoint = account.email }, to = "settings" } else nil,
					btn { label = if connected then "Reconnect Calendar…" else "Connect Calendar…",
						disabled = mail.demo or account.offline or calendar.writing or (custom and endpoint == ""),
						msg = { action = "calendar_connect", account = account.email, endpoint = if custom then endpoint else nil }, to = "provider:calendar" },
				})
			end
			if state.details_account == account.email then
				local pins = {}
				for _, pin in account.certificate_pins or {} do
					table.insert(pins, ui.row { align = "center", gap = "small",
						ui.column { grow = true, gap = "none", ui.text { "Trusted certificate · " .. pin.host, size = "small" }, ui.text { "SHA-256 " .. pin.sha256, tone = "muted", size = "small" } },
						btn { label = "Remove", variant = "danger", msg = { action = "certificate_forget", account = account.email, host = pin.host }, to = "provider:mail", disabled = busy },
					})
				end
				table.insert(accounts, ui.column { class = "mm-account-details", gap = "small",
					ui.row { align = "center", gap = "small", ui.row { width = 110, shrink = false, ui.text { "Your name" } }, ui.input { id = "account-details-name", value = state.details_name or "", placeholder = "Shown in From, e.g. Alice Example", grow = true, change = { details_field = "name" }, to = "settings" } },
					ui.row { align = "center", gap = "small", ui.row { width = 110, shrink = false, ui.text { "Description" } }, ui.input { id = "account-details-label", value = state.details_label or "", placeholder = provider.name, grow = true, change = { details_field = "label" }, to = "settings" } },
					ui.row { align = "center", gap = "small", ui.row { width = 110, shrink = false, ui.text { "Address pattern" } }, ui.input { id = "account-details-address-pattern", value = state.details_address_pattern or "", placeholder = "e.g. *@example.com or .*@example\\.com", grow = true, change = { details_field = "address_pattern" }, to = "settings" } },
					ui.text { "Replies to matching addresses use the recipient address in From.", tone = "muted", size = "small" },
					ui.row { justify = "end", gap = "small",
						btn { label = if account.offline then "Take Online" else "Take Offline", msg = { action = "account_offline", account = account.email, offline = not account.offline }, to = "provider:mail", disabled = busy },
						if account.read_only and held > 0 then
							btn { label = "Allow Changes…", msg = { confirm_allow = account.email }, to = "settings", disabled = busy or mail.read_only_build }
						else
							btn { label = if account.read_only then "Allow Changes" else "Make Read-Only", msg = { action = "account_read_only", account = account.email, read_only = not account.read_only }, to = "provider:mail", disabled = busy or mail.read_only_build, tooltip = if mail.read_only_build then "This read-only build never changes a server" else nil },
						btn { label = "Save", variant = "primary", msg = { action = "account_update", account = account.email, name = state.details_name or "", label = state.details_label or "", address_pattern = state.details_address_pattern or "" }, to = "provider:mail", disabled = busy },
					},
					ui.text { "Offline keeps this account’s local mail and drafts but stops its sync, IDLE and sending until you take it online.", tone = "muted", size = "small" },
					if account.read_only and held > 0 and state.confirm_allow == account.email then
						ui.column { gap = "small", class = "mm-account-details",
							ui.text { tostring(held) .. (if held == 1 then " change" else " changes") .. " held back while read-only will go to the server on the next Sync: flags, tags, moves, deletions, folder edits, drafts and Sent copies. The Dry Run screen lists them.", weight = "medium" },
							if waiting > 0 then ui.text { tostring(waiting) .. (if waiting == 1 then " message stays" else " messages stay") .. " in the Outbox; nothing is sent until you send it from there.", size = "small", tone = "muted" } else nil,
							ui.row { justify = "end", gap = "small",
								btn { label = "Cancel", variant = "ghost", msg = { confirm_allow = "" }, to = "settings" },
								btn { label = "Allow and Send " .. tostring(held), variant = "danger", msg = { action = "account_read_only", account = account.email, read_only = false, confirmed = true }, to = "provider:mail", disabled = busy },
							},
						}
					else nil,
					ui.text { "Read-only keeps syncing new mail but never sends, flags, moves, deletes or uploads anything on the server. Your changes stay queued in Mail Operations and go out when you allow changes.", tone = "muted", size = "small" },
					if #pins > 0 then ui.column { gap = "small", table.unpack(pins) } else nil,
				})
			end
		end
		for _, vault in mail.msgvault_accounts or {} do
			table.insert(accounts, ui.row { class = "mm-account-row", align = "center",
				badge("database", "#8b929b"), ui.column { grow = true, gap = "small", ui.text { "msgvault", weight = "semibold" }, ui.text { string.match(vault.account, "^msgvault (.+)$") or vault.account, tone = "muted" }, ui.text { if vault.importing then "Read-only mirror · importing, newest first" else "Read-only mirror of your msgvault archive", tone = "muted", size = "small" } },
				btn { label = "Remove", variant = "danger", msg = { action = "msgvault_remove", account = vault.account }, to = "provider:mail", disabled = busy or mail.demo },
			})
		end
		local status = (props.sync and props.sync.status) or mail.status
		return ui.column { class = "mm-settings-content", grow = true, scroll = true,
			ui.column { class = "mm-group", shrink = false,
				if #accounts > 0 then ui.column { gap = "none", table.unpack(accounts) } else ui.column { class = "mm-account-empty", align = "center", badge("at-sign", "#3478f6"), ui.text { "Add your first account", weight = "semibold", size = "large" }, ui.text { "Keep your mail close. Your messages are stored locally.", tone = "muted" } },
			},
			ui.row { justify = "end", align = "center", btn { label = "Find msgvault Accounts", variant = "ghost", msg = { action = "msgvault_restore" }, to = "provider:mail", disabled = busy or mail.demo }, btn { label = "Add Account…", compact = false, msg = "add-account", to = "settings", disabled = busy or mail.demo } },
			ui.text { "Choose a sending account in the composer’s From menu. Passwords and OAuth tokens stay in macOS Keychain.", class = "mm-caption" },
			if calendar.writing then ui.text { "Updating calendar…", tone = "muted", size = "small" } elseif calendar.error and calendar.error ~= "" then ui.text { calendar.error, class = "error" } else nil,
			if status and status ~= "" then ui.text { status, tone = "muted", size = "small" } else nil,
			dialog { open = state.add_account, dismiss = "cancel-account", to = "settings", width = 620, height = if state.server_settings then 740 elseif state.provider_list then 640 elseif selected then 580 else 280, title = if state.editing_account then "Reconnect account" else "Add Account", hint = false, close = false,
				buttons = { { label = if busy then "Close" else "Cancel", msg = "cancel-account" } },
				ui.column { class = "mm-add-account", gap = "small",
					ui.text { "Enter your email address", weight = "semibold" },
					ui.input { id = "account-email", value = state.email, placeholder = "user@example.com", change = "email", focus = state.add_account, submit = "discover-account", to = "settings", disabled = state.editing_account or busy },
					ui.row { align = "center",
						ui.column { grow = true, gap = "none", ui.text { "Sign in to your mail account provider", tone = "muted", size = "small" }, ui.row { msg = "provider-list", to = "settings", ui.text { if state.provider_list then "Hide provider list" else "or choose from a list…", tone = "accent", size = "small" } } },
						btn { label = if state.lookup_pending or mail.discovering then "Looking up…" else "Continue", compact = false, variant = "primary", msg = "discover-account", to = "settings", disabled = not valid or mail.discovering or busy },
					},
					if state.lookup_note then ui.text { state.lookup_note, tone = "muted", size = "small" } else nil,
					if selected then ui.column { class = "mm-account-result",
						ui.row { align = "center", badge(selected.icon, selected.color), ui.text { selected.name, weight = "semibold", size = "large" } },
						ui.text { if selected.id == "fastmail" and (state.server_config or {}).transport == "jmap" then "Sync and send through Fastmail JMAP. Sign in with Fastmail or enter an API token with mail and submission access." elseif selected.id == "google" then "Read and reply through Gmail’s IMAP and SMTP services. Labels appear as mailboxes; All Mail is your archive." elseif selected.id == "microsoft" then "For accounts with IMAP and SMTP AUTH enabled. Uses delegated browser sign-in, not Exchange/EWS." elseif selected.id == "other" and (state.server_config or {}).transport == "jmap" then "Sync and send through your JMAP server. Moonmail checks its session, Mail and Submission capabilities, and your sending identity before connecting." elseif selected.id == "other" then "Enter your server settings below. Moonmail verifies IMAP and SMTP before connecting." else "Use browser sign-in where available, or enter an app password in a native secure dialog. Both mail services are checked before connecting.", tone = "muted", size = "small" },
						ui.row { align = "center", gap = "small", ui.row { width = 110, shrink = false, ui.text { "Your name" } }, ui.input { id = "account-name", value = (state.server_config or {}).name or "", placeholder = "Shown in From, e.g. Alice Example", grow = true, change = { account_field = "name" }, to = "settings", disabled = busy } },
						ui.row { align = "center", gap = "small", ui.row { width = 110, shrink = false, ui.text { "Description" } }, ui.input { id = "account-label", value = (state.server_config or {}).label or "", placeholder = selected.name, grow = true, change = { account_field = "label" }, to = "settings", disabled = busy } },
						ui.row { align = "center", gap = "small", ui.row { width = 110, shrink = false, ui.text { "Address pattern" } }, ui.input { id = "account-address-pattern", value = (state.server_config or {}).address_pattern or "", placeholder = "e.g. *@example.com or .*@example\\.com", grow = true, change = { account_field = "address_pattern" }, to = "settings", disabled = busy } },
						if selected.client and not (selected.id == "google" and mail.google_oauth_packaged) then ui.column { gap = "small",
							ui.text { if selected.id == "google" then "Use Sign in with Google if your build includes a desktop client, or import your own." else "Import a registered desktop OAuth client once for this Mac.", tone = "muted", size = "small" },
							ui.row { btn { label = "Import OAuth client…", msg = "import-oauth-client", to = "settings", disabled = busy or mail.demo } },
						} else nil,
						ui.row { gap = "small", justify = "end",
							if selected.id ~= "microsoft" then btn { label = if (state.server_config or {}).transport == "jmap" and not (selected.id == "other" and state.server_config.jmap_auth == "basic") then "Use API token…" elseif selected.id == "other" then "Connect with password…" else "Use app password…", compact = false, variant = if selected.oauth then "ghost" else "primary", msg = "connect-password", to = "settings", disabled = not can_connect } else nil,
							if selected.oauth then btn { label = "Sign in with " .. (if selected.id == "google" then "Google" elseif selected.id == "microsoft" then "Microsoft" else "Fastmail"), compact = false, variant = "primary", msg = "connect-account", to = "settings", disabled = not can_connect } else nil,
						},
						ui.row { btn { label = if state.server_settings then "Hide server settings" else "Server settings…", variant = "ghost", msg = "server-settings", to = "settings", disabled = busy } },
						if state.server_settings and selected.id == "google" and mail.google_oauth_packaged then ui.row { align = "center", gap = "small",
							ui.text { "Google desktop OAuth client is bundled with this app.", tone = "muted", size = "small" },
							btn { label = "Import custom OAuth client…", variant = "ghost", msg = "import-oauth-client", to = "settings", disabled = busy or mail.demo },
						} else nil,
						if state.server_settings then servers { provider = selected.id, config = state.server_config, email = state.email, layout = layout } else nil,
						if selected.id == "other" then certificates { mail = mail, email = state.email, config = state.server_config, busy = busy, layout = layout } else nil,
					} else nil,
					if state.provider_list then ui.column { gap = "small",
						ui.text { "Choose your provider", weight = "semibold" },
						ui.column { class = "mm-group", height = 260, scroll = true, table.unpack(providers) },
						-- Moonframe's scrollbar shows only while scrolling, so say that the list scrolls.
						if #providers * 52 > 260 then ui.row { class = "mm-scroll-hint", align = "center", gap = "small", ui.icon { name = "chevron-down", size = "small", tone = "muted" }, ui.text { "Scroll for more providers", tone = "muted", size = "small" } } else nil,
						ui.column { class = "mm-group", shrink = false, other_row },
					} else nil,
					if mail.demo then ui.text { "You’re in the offline demo. Run Moonmail with just run to connect an account.", tone = "muted", size = "small" } else nil,
					if not mail.demo and status and status ~= "" then ui.text { status, tone = "muted", size = "small" } else nil,
					if mail.error and mail.error ~= "" then ui.text { mail.error, tone = "danger", size = "small" } else nil,
				},
			},
		}
	end,
	styles = {
		[".mm-account-row"] = { padding = { 12, 14 }, gap = 12 },
		[".mm-account-empty"] = { padding = { 36, 20 }, gap = 14 },
		[".mm-add-account"] = { padding = { 8, 10, 14, 10 }, gap = 16 },
		[".mm-account-details"] = { padding = { 4, 14, 14, 60 } },
		[".mm-provider-row"] = { padding = { 8, 12 }, gap = 12, border = "bottom", border_color = "foreground/8" },
		[".mm-provider-row:hover"] = { background = "foreground/5" },
		[".mm-provider-row:selected"] = { background = "accent/10" },
		[".mm-account-result"] = { padding = 16, gap = 12, background = "accent/6", radius = 9 },
	},
}
