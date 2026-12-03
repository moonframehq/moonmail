local scramble_view = use "scramble-view"
local fonts = use "settings-fonts"
local accounts = use "settings-accounts"
local columns = use "settings-columns"
local dropdown = use "dropdown"
local layout_button = use "layout-button"
local layout_segmented = use "layout-segmented"

local function microsoft_smtp(email)
	local domain = string.lower(string.match(email or "", "@(.+)$") or "")
	return if table.find({ "outlook.com", "hotmail.com", "live.com", "msn.com" }, domain) then "smtp-mail.outlook.com" else "smtp.office365.com"
end

local function choose_provider(state, provider, account)
	local editing = account ~= nil
	state.selected_provider = provider
	if not account then
		for _, preset in state.account_presets or {} do if preset.provider == provider then account = preset; break end end
	end
	account = account or {}
	state.server_config = {
		imap_host = account.imap_host or "", imap_port = tostring(account.imap_port or 993), imap_tls = account.imap_tls or "implicit", imap_username = account.imap_username or "",
		smtp_host = account.smtp_host or "", smtp_port = tostring(account.smtp_port or 587), smtp_tls = account.smtp_tls or "starttls", smtp_username = account.smtp_username or "",
		transport = account.transport or "imap",
		sent_copy = account.sent_copy or "server",
		jmap_url = account.jmap_url or "", jmap_auth = account.jmap_auth or "bearer", jmap_username = account.jmap_username or "",
		name = if editing then account.name or "" else "", label = if editing then account.label or "" else "",
		address_pattern = if editing then account.address_pattern or "" else "",
	}
	state.server_settings = provider == "other"
	if provider == "microsoft" and not editing then state.server_config.smtp_host = microsoft_smtp(state.email) end
end

local function start_add_account(state)
	state.add_account = true; state.provider_list = false; state.selected_provider = nil; state.manual_provider = false; state.email = ""; state.lookup_pending = false; state.lookup_note = nil; state.signing_in = false
	state.server_settings = false; state.server_config = nil; state.editing_account = false
end

-- A mode change moves the port only while it is still the old mode's
-- default (or empty); a port the user typed is never overwritten.
local DEFAULT_PORTS = { imap = { implicit = "993", starttls = "143" }, smtp = { implicit = "465", starttls = "587" } }
local function port_for_mode(kind, old_mode, new_mode, port)
	local defaults = DEFAULT_PORTS[kind]
	if not defaults or not defaults[new_mode] then return port end
	if port == nil or port == "" or port == defaults[old_mode] then return defaults[new_mode] end
	return port
end

local DEFAULTS = { interface_family = ".AppleSystemUIFont", list_family = "JetBrains Mono", font_size = "12", reader_family = "Helvetica", reader_size = "12", reader_renderer = "webkit", verified_rendering = true, lookup_keys = false, collect_certificates = false, load_remote_images = false, trusted_remote_images = false, threaded = false, mark_read = true, sync_minutes = "15", app_icon = "wax-seal", layout = "mail" }
local PAGES = { { "appearance", "Appearance", "palette", "#8b5cf6" }, { "fonts", "Fonts", "case-sensitive", "#f28b35" }, { "reading", "Reading & Lists", "list-tree", "#3894ef" }, { "junk", "Junk Mail", "shield", "#3894ef" }, { "sync", "Synchronization", "refresh-cw", "#3894ef" }, { "account", "Internet Accounts", "at-sign", "#3478f6" }, { "storage", "Storage", "archive", "#8b929b" } }
local function values(p)
	p = p or {}
	return { interface_family = p.interface_family or DEFAULTS.interface_family, list_family = p.list_family or DEFAULTS.list_family,
		font_size = tostring(p.font_size or 12), reader_family = (p.reader or {}).family or "Helvetica", reader_size = tostring((p.reader or {}).size or 12), reader_renderer = p.reader_renderer or DEFAULTS.reader_renderer, verified_rendering = (p.security or {}).verified_rendering ~= false, lookup_keys = (p.security or {}).lookup_keys == true, collect_certificates = (p.security or {}).collect_certificates == true, load_remote_images = p.load_remote_images == true, trusted_remote_images = p.trusted_remote_images == true, threaded = p.threaded == true, mark_read = p.mark_read ~= false, sync_minutes = tostring(p.sync_minutes or 15), app_icon = p.app_icon or DEFAULTS.app_icon, layout = p.layout or DEFAULTS.layout }
end
local function preview(state)
	local size = if state.font_target == "reader_family" then state.values.reader_size else state.values.font_size
	return { to = "provider:mail", msg = { action = "font_preview", family = state.values[state.font_target], size = size } }
end
local function open_fonts(state)
	state.page = "fonts"
	return state, { { to = "provider:mail", msg = { action = "fonts_load" } }, preview(state) }
end
local function row(title, description, control)
	return ui.row { class = "mm-setting-row", align = "center", shrink = false,
		ui.column { grow = true, gap = "none", ui.text { title }, if description then ui.text { description, tone = "muted", size = "small" } else nil }, control,
	}
end
-- A row that opens something: the current value and a chevron, no button.
local function link_row(title, value, msg)
	return ui.row { class = "mm-link-row", align = "center", shrink = false, msg = msg,
		ui.text { title }, ui.spacer {}, ui.text { value, tone = "muted" }, ui.icon { name = "chevron-right", size = "small", tone = "muted" },
	}
end
local function switch(on, msg, to)
	return ui.row { class = "mm-switch", selected = on, width = 38, height = 22, shrink = false, align = "center", justify = if on then "end" else "start", msg = msg, to = to,
		ui.row { class = "mm-switch-knob", width = 18, height = 18, shrink = false } }
end
local function segmented(ui_layout, options, current, to, width, field)
	local items = {}
	for _, option in options do
		table.insert(items, { id = option[1], label = option[2], msg = if to then option[1] else { [field or "layout"] = option[1] } })
	end
	return layout_segmented { layout = ui_layout, compact = true, selected = current, item_width = width or 62, to = to, options = items }
end
local function hairline() return ui.row { class = "mm-hairline", height = 1, shrink = false } end
local function group(...) return ui.column { class = "mm-group", shrink = false, ... } end
local function caption(text) return ui.text { text, class = "mm-caption" } end
local function page(...)
	return ui.column { class = "mm-settings-content", grow = true, scroll = true, ... }
end
local ICONS = { { "wax-seal", "Wax Seal" }, { "moon-at", "Moon @" }, { "orbit", "Orbit" } }
local LAYOUT_LABELS = { mailmate = "MailMate", mail = "Mail.app", moonmail = "Moonmail" }
local function list_position_preview(kind, active)
	local bar_color = if active then "accent/45" else "foreground/16"
	local row_color = if active then "accent/25" else "foreground/10"
	local frame_border = if active then "accent" else "foreground/14"
	local sidebar = ui.column { width = 18, shrink = false, style = { background = "foreground/6", border = "right", border_color = "foreground/10", padding = 4, gap = 3 },
		ui.row { height = 3, shrink = false, style = { background = "foreground/18", radius = 2 } },
		ui.row { height = 3, shrink = false, style = { background = "foreground/12", radius = 2 } },
		ui.row { height = 3, shrink = false, style = { background = "foreground/12", radius = 2 } },
	}
	local body
	if kind == "left" then
		body = ui.row { grow = true, gap = "none",
			ui.column { width = 46, shrink = false, style = { border = "right", border_color = "foreground/10" }, gap = "none",
				ui.column { grow = true, style = { padding = 4, gap = 3, border = "bottom", border_color = "foreground/10", background = if active then "accent/10" else "foreground/3" },
					ui.row { height = 4, shrink = false, style = { background = bar_color, radius = 2 } },
					ui.row { height = 3, shrink = false, style = { background = row_color, radius = 2 } },
					ui.row { height = 3, shrink = false, style = { background = row_color, radius = 2 } },
					ui.row { height = 3, shrink = false, style = { background = row_color, radius = 2 } },
				},
				ui.column { height = 16, shrink = false, style = { padding = 4, gap = 2 },
					ui.row { height = 2, shrink = false, style = { background = "foreground/12", radius = 1 } },
					ui.row { height = 2, shrink = false, style = { background = "foreground/10", radius = 1 } },
				},
			},
			ui.column { grow = true, style = { padding = 6, gap = 4 },
				ui.row { height = 4, width = 40, shrink = false, style = { background = "foreground/18", radius = 2 } },
				ui.row { height = 3, shrink = false, style = { background = "foreground/10", radius = 2 } },
				ui.row { height = 3, shrink = false, style = { background = "foreground/10", radius = 2 } },
				ui.row { height = 3, width = 36, shrink = false, style = { background = "foreground/10", radius = 2 } },
			},
		}
	else
		body = ui.column { grow = true, gap = "none",
			ui.column { height = 28, shrink = false, style = { padding = 4, gap = 3, border = "bottom", border_color = "foreground/10", background = if active then "accent/10" else "foreground/3" },
				ui.row { height = 4, shrink = false, style = { background = bar_color, radius = 2 } },
				ui.row { height = 3, shrink = false, style = { background = row_color, radius = 2 } },
				ui.row { height = 3, shrink = false, style = { background = row_color, radius = 2 } },
			},
			ui.row { grow = true, gap = "none",
				ui.column { width = 36, shrink = false, style = { padding = 4, gap = 3, border = "right", border_color = "foreground/10" },
					ui.row { height = 3, shrink = false, style = { background = "foreground/14", radius = 2 } },
					ui.row { height = 3, shrink = false, style = { background = "foreground/10", radius = 2 } },
					ui.row { height = 3, shrink = false, style = { background = "foreground/10", radius = 2 } },
				},
				ui.column { grow = true, style = { padding = 5, gap = 3 },
					ui.row { height = 4, width = 36, shrink = false, style = { background = "foreground/18", radius = 2 } },
					ui.row { height = 3, shrink = false, style = { background = "foreground/10", radius = 2 } },
					ui.row { height = 3, width = 30, shrink = false, style = { background = "foreground/10", radius = 2 } },
				},
			},
		}
	end
	return ui.row {
		width = 136, height = 74, shrink = false, gap = "none",
		style = { background = "settings-window", border = "all", border_color = frame_border, radius = 7, clip = true },
		sidebar, body,
	}
end
local function list_layout_picker(position, layout)
	local effective = if position == "left" or (position == "automatic" and layout == "mail") then "left" else "top"
	local preset_name = LAYOUT_LABELS[layout] or "Mail.app"
	local preset_pos = if layout == "mail" then "Left" else "Top"
	local function card(kind, title, subtitle)
		local active = effective == kind
		return ui.column { class = "mm-layout-choice", align = "center", gap = "none", shrink = false, selected = active, msg = { list_position = kind },
			list_position_preview(kind, active),
			ui.text { title, weight = if active then "semibold" else "medium", class = "mm-layout-label" },
			ui.text { subtitle, size = "small", tone = "muted" },
		}
	end
	return ui.column { class = "mm-icon-picker", shrink = false,
		ui.row { align = "center", shrink = false,
			ui.column { grow = true, gap = "none",
				ui.text { "Message list layout" },
				ui.text { "Switch anytime from the toolbar or View menu (⇧⌘L).", tone = "muted", size = "small" },
			},
			if position == "automatic" then ui.text { "Following " .. preset_name .. " (" .. preset_pos .. ")", size = "small", tone = "muted" }
			else layout_button { layout = layout, compact = true, label = "Use " .. preset_name .. " default (" .. preset_pos .. ")", msg = { list_position = "automatic" } },
		},
		ui.row { class = "mm-layout-tiles", justify = "center", shrink = false,
			card("left", "Left", "Beside reader · Mail.app style"),
			card("top", "Top", "Above reader · MailMate style"),
		},
	}
end
local function icon_picker(current)
	local tiles = {}
	for _, icon in ICONS do
		table.insert(tiles, ui.column { class = "mm-icon-choice", align = "center", gap = "none", shrink = false, selected = current == icon[1], msg = { app_icon = icon[1] },
			ui.image { src = "icons/" .. icon[1] .. ".png", width = 76, height = 76 }, ui.text { icon[2], size = "small", class = "mm-icon-label" } })
	end
	return ui.column { class = "mm-icon-picker", shrink = false,
		ui.column { gap = "none", ui.text { "App icon" }, ui.text { "Shows in the Dock the next time Moonmail opens.", tone = "muted", size = "small" } },
		ui.row { class = "mm-icon-tiles", justify = "center", shrink = false, table.unpack(tiles) } }
end
-- Everything but fonts applies at once, as System Settings does. Fonts keep
-- their own Apply, so browsing them doesn't restyle the app under the user.
local function save(state, also, reset)
	local request = table.clone(state.values); request.action = "settings_save"
	if reset then request.folder_row_height = 20; request.list_position = "automatic" end
	state.dirty = true; state.saved = true
	local effects = { { to = "provider:mail", msg = request } }
	if also then table.insert(effects, also) end
	return state, effects
end
local function family(name) return if name == ".AppleSystemUIFont" then "System" else name end
local function action(ui_layout, label, name, opts)
	return layout_button {
		layout = ui_layout,
		label = label,
		compact = if opts and opts.compact ~= nil then opts.compact else false,
		variant = opts and opts.variant,
		icon = opts and opts.icon,
		msg = { action = name },
		to = "provider:mail",
	}
end

return mod {
	title = "Moonmail Settings",
	window = { size = { width = 980, height = 740 }, min_size = { width = 860, height = 640 }, titlebar = "hidden", traffic_lights = { x = 20, y = 20 } },
	subscribe = { "provider/mail" },
	init = function() return { page = "appearance", values = table.clone(DEFAULTS), dirty = false, saved = false, email = "", font_target = "list_family", font_search = "", add_account = false, provider_list = false, selected_provider = nil, lookup_pending = false, signing_in = false } end,
	update = function(state, msg)
		if msg == "open" then return state, { { to = "app:window", msg = { open = "settings" } } }
		elseif msg == "open-accounts" then state.page = "account"; return state, { { to = "app:window", msg = { open = "settings" } } }
		elseif msg == "close" then return state, { { to = "app:window", msg = { close = "settings" } } }
		elseif msg == "defaults" then
			state.values = table.clone(DEFAULTS)
			return save(state, if state.page == "fonts" then preview(state) else nil, true)
		elseif msg == "reset-font" then
			state.values[state.font_target] = DEFAULTS[state.font_target]
			local size = if state.font_target == "reader_family" then "reader_size" else "font_size"
			state.values[size] = DEFAULTS[size]; state.dirty = true
			return state, { preview(state) }
		elseif msg == "toggle-sieve-folders" then state.sieve_folders = not state.sieve_folders
		elseif msg == "close-sieve-folders" then state.sieve_folders = false
		elseif msg == "apply" then
			return save(state)
		elseif msg == "add-account" then start_add_account(state)
		elseif msg == "connect-first-account" then
			-- The sidebar's "Connect an account…": Internet Accounts with Add Account open.
			state.page = "account"; start_add_account(state)
			return state, { { to = "app:window", msg = { open = "settings" } } }
		elseif msg == "cancel-account" then
			state.add_account = false; state.lookup_pending = false
			-- Forget certificates fetched or trusted for the abandoned setup.
			if state.selected_provider == "other" then return state, { { to = "provider:mail", msg = { action = "certificate_cancel" } } } end
		elseif msg == "provider-list" then state.provider_list = not state.provider_list
		elseif msg == "discover-account" then
			if not string.match(state.email, "^[^%s@]+@[^%s@]+%.[^%s@]+$") then state.lookup_note = "Enter a valid email address."; return end
			state.lookup_pending = true; state.lookup_note = nil; state.selected_provider = nil; state.manual_provider = false
			return state, { { to = "provider:mail", msg = { action = "account_discover", email = state.email } } }
		elseif msg == "server-settings" then state.server_settings = not state.server_settings
		elseif msg == "import-oauth-client" then
			return state, { { to = "app:pick", msg = { kind = "open", multiple = false, prompt = "Import desktop OAuth client JSON", reply = { action = "oauth_client_import", provider = state.selected_provider } } } }
		elseif msg == "connect-account" or msg == "connect-password" then
			if not state.selected_provider or state.signing_in or not string.match(state.email, "^[^%s@]+@[^%s@]+%.[^%s@]+$") then return end
			if msg == "connect-account" and not table.find({ "fastmail", "google", "microsoft" }, state.selected_provider) then return end
			state.signing_in = true
			return state, { { to = "provider:mail", msg = { action = if msg == "connect-password" then "account_password" else "login", email = state.email, provider = state.selected_provider, config = state.server_config } } }
		elseif type(msg) == "table" then
			if msg.topic == "provider/mail" then
				local mail = msg.value or {}
				state.account_presets = mail.account_presets or {}
				state.stored = values(mail.preferences)
				if state.saved and mail.status == "Settings saved" and mail.error == "" then state.dirty = false; state.saved = false
				elseif state.saved and mail.error and mail.error ~= "" then state.saved = false
				elseif not state.dirty then state.values = values(mail.preferences) end
				if state.lookup_pending and not mail.discovering then
					local found = mail.discovery
					if found and found.email == state.email then
						choose_provider(state, if found.provider ~= "unknown" then found.provider else nil)
						state.provider_list = found.provider == "unknown"
						state.lookup_note = if found.provider == "unknown" then "We couldn’t identify this provider. Choose one below." else "Identified from " .. found.source .. "."
					elseif mail.discovery_error and mail.discovery_error ~= "" then state.lookup_note = mail.discovery_error
					elseif mail.error and mail.error ~= "" then state.lookup_note = mail.error end
					state.lookup_pending = false
				end
				if state.signing_in and not mail.busy then
					state.signing_in = false
					if table.find(mail.accounts or {}, state.email) and mail.error == "" then state.add_account = false end
				end
			elseif msg.action == "oauth_client_import" and not msg.cancelled then
				return state, { { to = "provider:mail", msg = msg } }
			elseif msg.report_picker then
				state.report_picker = if state.report_picker == msg.report_picker then nil else msg.report_picker
			elseif msg.dismiss_report then state.report_picker = nil
			elseif msg.report_folder and state.report_picker then
				local account = state.report_picker
				state.report_picker = nil
				return state, { { to = "provider:mail", msg = { action = "junk_report_folder", account = account, mailbox = tonumber(msg.report_folder) } } }
			elseif msg.sieve_folder then
				state.sieve_folders = false
				return state, { { to = "provider:mail", msg = { action = "spamsieve_settings", mailbox = tonumber(msg.sieve_folder), smart_mailbox = tonumber(string.match(msg.sieve_folder, "^smart:(%d+)$")) } } }
			elseif msg.edit_account then
				state.add_account = true; state.editing_account = true; state.email = msg.edit_account.email; state.provider_list = false; state.lookup_pending = false; state.lookup_note = nil
				choose_provider(state, msg.edit_account.provider, msg.edit_account)
			elseif msg.confirm_allow ~= nil then
				state.confirm_allow = if msg.confirm_allow == "" then nil else msg.confirm_allow
			elseif msg.account_details then
				local account = msg.account_details
				if state.details_account == account.email then state.details_account = nil
				else state.details_account = account.email; state.details_name = account.name or ""; state.details_label = account.label or ""; state.details_address_pattern = account.address_pattern or "" end
			elseif msg.calendar_endpoint then
				state.calendar_endpoints = state.calendar_endpoints or {}
				state.calendar_endpoints[msg.calendar_endpoint] = msg.value
			elseif msg.details_field then
				if msg.details_field == "name" then state.details_name = msg.value elseif msg.details_field == "label" then state.details_label = msg.value elseif msg.details_field == "address_pattern" then state.details_address_pattern = msg.value end
			elseif msg.account_field and state.server_config then
				if state.server_config[msg.account_field] ~= nil then state.server_config[msg.account_field] = msg.value end
			elseif msg.account_tls and state.server_config then
				local key, port = msg.account_tls .. "_tls", msg.account_tls .. "_port"
				local previous = state.server_config[key]
				state.server_config[key] = msg.value
				state.server_config[port] = port_for_mode(msg.account_tls, previous, msg.value, state.server_config[port])
			elseif msg.page then
				-- Leaving Fonts drops a selection that was only being previewed.
				if state.page == "fonts" and msg.page ~= "fonts" and state.dirty and not state.saved and state.stored then state.values = table.clone(state.stored); state.dirty = false end
				state.page = msg.page
				if msg.page == "fonts" then return open_fonts(state) end
			elseif msg.font_target then state.font_target = msg.font_target; state.font_search = ""; return open_fonts(state)
			elseif msg.font_family then state.values[state.font_target] = msg.font_family; state.dirty = true; return state, { preview(state) }
			elseif msg.font_step then
				local reader = state.font_target == "reader_family"
				local field = if reader then "reader_size" else "font_size"
				state.values[field] = tostring(math.clamp((tonumber(state.values[field]) or 12) + msg.font_step, if reader then 8 else 10, if reader then 32 else 16))
				state.dirty = true; return state, { preview(state) }
			elseif msg.provider then choose_provider(state, msg.provider); state.manual_provider = true; state.provider_list = false; state.lookup_note = nil; state.lookup_pending = false
			elseif msg.field then state.values[msg.field] = msg.value; return save(state)
			elseif msg.app_icon then state.values.app_icon = msg.app_icon; return save(state)
			elseif msg.list_position then return state, { { to = "provider:mail", msg = { action = "list_position", value = msg.list_position } } }
			elseif msg.layout then state.values.layout = msg.layout; return save(state)
			elseif msg.sync_minutes then state.values.sync_minutes = msg.sync_minutes; return save(state)
			elseif msg.toggle then state.values[msg.toggle] = not state.values[msg.toggle]; return save(state)
			elseif msg.msg == "font-search" then state.font_search = msg.value
			elseif msg.msg == "email" then
				-- The field repeats its value when it is enabled again after a failed
				-- sign-in; only a real edit forgets the provider it identified.
				local email = string.gsub(msg.value, "^%s*(.-)%s*$", "%1")
				if email ~= state.email then
					state.email = email
					if state.selected_provider == "microsoft" and state.server_config then state.server_config.smtp_host = microsoft_smtp(state.email) end
					if not state.manual_provider then state.selected_provider = nil end
					state.lookup_note = nil; state.lookup_pending = false
				end
			end
		end
	end,
	view = function(state, app)
		local mail = app.mail or {}
		local sync = app.sync or mail
		local v = state.values
		local badges = (mail.preferences or {}).badges or {}
		local mode = (app.appearance or {}).mode or "system"
		-- The sidebar runs to the window's top edge: its first row is the title
		-- bar the traffic lights sit in.
		local nav = { ui.row { height = 44, shrink = false, drag = true }, ui.row { class = "mm-identity", align = "center", shrink = false,
			ui.image { src = "icons/" .. v.app_icon .. ".png", width = 40, height = 40 },
			ui.column { gap = "none", ui.text { "Moonmail", weight = "semibold" }, ui.text { "Settings", tone = "muted", size = "small" } } } }
		for _, entry in PAGES do
			table.insert(nav, ui.row { class = "mm-settings-nav", height = 32, align = "center", shrink = false, selected = state.page == entry[1], msg = { page = entry[1] },
				ui.row { width = 20, height = 20, shrink = false, justify = "center", align = "center", style = { background = entry[4], radius = 5 }, ui.icon { name = entry[3], size = "small", style = { color = "#ffffff" } } }, ui.text { entry[2] } })
		end
		local title = "Settings"
		for _, entry in PAGES do if entry[1] == state.page then title = entry[2] end end
		local ui_layout = v.layout or (mail.preferences or {}).layout or "mail"
		local content
		if state.page == "fonts" then content = fonts { state = state, mail = mail, layout = ui_layout }
		elseif state.page == "account" then content = accounts { state = state, mail = mail, sync = sync, calendar = app.calendar, layout = ui_layout }
		elseif state.page == "appearance" then
			local height = (mail.preferences or {}).folder_row_height or 20
			local list_position = (mail.preferences or {}).list_position or "automatic"
			local function font_row(field, title, size)
				return link_row(title, family(v[field]) .. " · " .. size .. " pt", { font_target = field })
			end
			content = page(
				group(
					row("Color scheme", nil, segmented(ui_layout, { { "system", "Auto" }, { "light", "Light" }, { "dark", "Dark" } }, mode, "app:appearance")),
					hairline(),
					row("Window layout", "Toolbar and sidebar style. Also in the View menu (⌘1, ⌘2, ⌘3).", segmented(ui_layout, { { "mailmate", "MailMate" }, { "mail", "Mail.app" }, { "moonmail", "Moonmail" } }, v.layout, nil, 76)),
					hairline(),
					list_layout_picker(list_position, v.layout),
					hairline(),
					row("Folder row height", nil, ui.row { align = "center", gap = "small",
						layout_button { layout = ui_layout, compact = true, label = "−", tooltip = "Decrease folder row height", disabled = height <= 20, msg = { action = "folder_spacing", step = -2 }, to = "provider:mail" },
						ui.text { tostring(height) .. " pt" },
						layout_button { layout = ui_layout, compact = true, label = "+", tooltip = "Increase folder row height", disabled = height >= 32, msg = { action = "folder_spacing", step = 2 }, to = "provider:mail" },
					}),
					hairline(),
					icon_picker(v.app_icon)
				),
				ui.text { "Fonts", class = "mm-section-title" },
				group(font_row("interface_family", "Interface & mailboxes", v.font_size), hairline(), font_row("list_family", "Messages & Correspondence", v.font_size), hairline(), font_row("reader_family", "Message reader", v.reader_size)),
				ui.row { align = "center", shrink = false, ui.spacer {}, layout_button { layout = ui_layout, label = "Restore Defaults", msg = "defaults" } }
			)
		elseif state.page == "reading" then
			local list_position = (mail.preferences or {}).list_position or "automatic"
			content = page(
				group(
					row("Message list layout", "Left shows cards beside the reader; Top shows a MailMate-style table above the reader.", segmented(ui_layout, { { "left", "Left" }, { "top", "Top" }, { "automatic", "Preset" } }, list_position, nil, 62, "list_position")),
					hairline(),
					row("Message renderer", "Native uses GPUI. WebKit preserves more of the sender’s layout.", layout_segmented {
						layout = ui_layout, compact = true, selected = v.reader_renderer, item_width = 68,
						options = {
							{ id = "native", label = "Native", msg = { field = "reader_renderer", value = "native" } },
							{ id = "webkit", label = "WebKit", msg = { field = "reader_renderer", value = "webkit" } },
						},
					}),
					hairline(),
					row("Automatically load remote images", "Senders can see when you read mail. Junk and Trash always block remote images.", switch(v.load_remote_images, { toggle = "load_remote_images" })),
					hairline(),
					row("Load images for Not Junk messages", "Includes mail marked Not Junk by the SpamSieve score threshold.", switch(v.trusted_remote_images, { toggle = "trusted_remote_images" })),
					hairline(),
					row("Show signed messages as signed", "Display a signed message from exactly the text its signature covers, in the native reader. Turn off to use your reader style; unsigned text could then appear beside a valid signature.", switch(v.verified_rendering, { toggle = "verified_rendering" })),
					hairline(),
					row("Collect S/MIME certificates", "Save a signer’s public certificate to Keychain after its signature, trust and sender address verify.", switch(v.collect_certificates, { toggle = "collect_certificates" })),
					hairline(),
					row("Look up OpenPGP keys", "Allow GnuPG to fetch missing recipient keys when sending. A signer’s key is fetched only when you choose Look up key, since the lookup can tell the sender you opened the message.", switch(v.lookup_keys, { toggle = "lookup_keys" })),
					hairline(),
					row("Encrypted message search", "Unlock the messages you included in search. Their decrypted text stays in memory until you quit.", ui.row { gap = "small", action(ui_layout, "Unlock search", "security_unlock_search", { compact = true }), action(ui_layout, "Clear list", "security_clear_search", { compact = true, variant = "ghost" }) }),
					hairline(),
					row("Group messages into threads", "Expand a conversation using its disclosure arrow.", switch(v.threaded, { toggle = "threaded" })),
					hairline(),
					row("Mark messages as read", "When you open a message in the reader.", switch(v.mark_read, { toggle = "mark_read" }))
				),
				ui.text { "Unread counts", class = "mm-section-title" },
				group(
					row("Dock badge", "Unread messages in the Inbox of every account, on the Moonmail icon.", switch(badges.dock ~= false, { action = "unread_badges", dock = badges.dock == false }, "provider:mail")),
					hairline(),
					row("Menu bar counts", "Unread Inbox and flagged messages beside the clock, with Sync in its menu.", switch(badges.menu_bar == true, { action = "unread_badges", menu_bar = badges.menu_bar ~= true }, "provider:mail"))
				),
				caption("Click From, Subject or Date to sort; click again to reverse. Expanded threads page through all matching messages with First / Next 100."),
				columns { mail = mail, layout = ui_layout }
			)
		elseif state.page == "junk" then
			local sieve = mail.spamsieve
			local controls = if sieve then { row("Use SpamSieve", "Filter newly synchronized messages on this Mac.", switch(sieve.enabled, { action = "spamsieve_settings", enabled = not sieve.enabled }, "provider:mail")) } else {}
			if sieve and sieve.enabled then
				local folders = { { id = "0", label = "Inbox · all accounts" } }
				for _, folder in mail.mailboxes or {} do
					if folder.selectable then table.insert(folders, { id = tostring(folder.id), label = folder.name, detail = folder.account }) end
				end
				table.insert(controls, hairline())
				for _, search in mail.saved_searches or {} do
					table.insert(folders, { id = "smart:" .. tostring(search.id), label = search.name, detail = "Smart mailbox" })
				end
				table.insert(controls, row("Filter new mail in", nil, dropdown { open = state.sieve_folders, toggle = "toggle-sieve-folders", dismiss = "close-sieve-folders", event = "sieve_folder", options = folders, selected = if sieve.smart_mailbox then "smart:" .. tostring(sieve.smart_mailbox) else tostring(sieve.mailbox or 0), placeholder = "Choose mailbox", align = "end", width = 320 }))
				table.insert(controls, hairline())
				table.insert(controls, row("Train on corrections", "Learn from Junk and Not Junk commands and moves into or out of Junk.", switch(sieve.train, { action = "spamsieve_settings", train = not sieve.train }, "provider:mail")))
				table.insert(controls, hairline())
				local choices = {}
				for _, value in { 0, 10, 25, 50 } do
					table.insert(choices, { id = value, label = if value == 0 then "Off" else tostring(value), msg = { action = "spamsieve_settings", good_below = value } })
				end
				table.insert(controls, row("Mark as Not Junk below", "Apply the Not Junk keyword to scores below this value.", layout_segmented { layout = ui_layout, compact = true, selected = sieve.good_below or 0, item_width = 48, to = "provider:mail", options = choices }))
			end
			local sections = {}
			if sieve then
				table.insert(sections, group(table.unpack(controls)))
				table.insert(sections, caption("Requires SpamSieve for macOS and permission to control it. Scores of 50 or higher are marked as Junk."))
				if mail.spamsieve_error and sieve.enabled then table.insert(sections, row("Filtering paused", mail.spamsieve_error, action(ui_layout, "Retry", "spamsieve_settings", { compact = true }))) end
			end
			local reporting = {}
			for _, account in mail.accounts or {} do
				local options = { { id = "0", label = "Account Junk mailbox" } }
				for _, folder in mail.mailboxes or {} do
					if folder.selectable and folder.account == account then table.insert(options, { id = tostring(folder.id), label = folder.name }) end
				end
				if #reporting > 0 then table.insert(reporting, hairline()) end
				table.insert(reporting, row(account, nil, dropdown { open = state.report_picker == account, toggle = { report_picker = account }, dismiss = { dismiss_report = true }, event = "report_folder", options = options, selected = tostring((mail.junk_report_folders or {})[account] or 0), placeholder = "Choose mailbox", align = "end", width = 320 }))
			end
			if #reporting == 0 then
				table.insert(sections, caption("Add a mail account in Internet Accounts to choose where Report Junk sends messages."))
			else
				table.insert(sections, ui.text { "Report Junk destination", class = "mm-section-title" })
				table.insert(sections, group(table.unpack(reporting)))
				table.insert(sections, caption("Report Junk moves selected mail here. For Fastmail training, choose a folder with spam learning enabled in Fastmail."))
			end
			content = page(table.unpack(sections))
		elseif state.page == "sync" then
			local choices = {}
			local accounts = {}
			for _, status in sync.account_sync_status or mail.account_sync_status or {} do table.insert(accounts, caption(status)) end
			for _, option in { { "0", "Manual" }, { "1", "1 min" }, { "5", "5 min" }, { "15", "15 min" }, { "30", "30 min" } } do
				table.insert(choices, { id = option[1], label = option[2], msg = { sync_minutes = option[1] } })
			end
			content = page(
				group(row("Refresh all folders", "INBOX receives live updates when the server supports IDLE.", nil), ui.row { padding = "normal", shrink = false, layout_segmented { layout = ui_layout, compact = true, selected = v.sync_minutes, options = choices } }),
				ui.column { gap = "small", table.unpack(accounts) },
				caption("Transient connection failures reconnect after 30 seconds, doubling up to 15 minutes. Authentication, storage and incomplete-sync errors pause automatic sync until you use Sync."),
				caption("Stop Sync waits for the current command and pauses automatic sync. Queued messages require an explicit Send."),
				ui.row { gap = "small", action(ui_layout, "Sync now", "sync", { variant = "primary", icon = "refresh-cw" }), action(ui_layout, "Stop Sync", "cancel_sync", { variant = "danger" }) }
			)
		else
			content = page(
				group(row("Local archive", mail.root or "", action(ui_layout, "Rebuild Index", "reindex", { compact = true })), hairline(), row("Font overrides", mail.font_config or "", nil)),
				caption("Your original messages stay on this Mac. Font changes preserve your other stylesheet customizations.")
			)
		end
		local window = ui.row { class = "mm-settings-window", grow = true, gap = "none",
			ui.hsplit { id = "settings-sidebar", divider = false,
				ui.pane { size = 224, min = 200, max = 340, fixed = true,
					ui.column { grow = true, class = "mm-settings-sidebar", table.unpack(nav) },
				},
				ui.pane { min = 540,
					ui.column { grow = true, gap = "none",
						ui.row { class = "mm-toolbar", height = 52, shrink = false, align = "center", drag = true, ui.text { title, class = "mm-page-title" } },
						content, if mail.error and mail.error ~= "" and not state.add_account then ui.text { mail.error, class = "error" } else nil },
				},
			},
		}
		return scramble_view { tree = window, enabled = mail.scrambled }
	end,
	styles = {
		[".mm-settings-window"] = { background = "settings-window" },
		[".mm-settings-sidebar"] = { padding = { 0, 12, 12, 12 }, gap = 6, background = "settings-sidebar", border = "right", border_color = "foreground/10" },
		[".mm-identity"] = { padding = { 0, 6, 14, 6 }, gap = 10 },
		[".mm-settings-nav"] = { padding = { 0, 10 }, gap = 9, radius = 8 },
		[".mm-settings-nav:hover"] = { background = "foreground/6" },
		[".mm-settings-nav:selected"] = { background = "foreground/10", weight = "semibold" },
		[".mm-settings-content"] = { padding = { 16, 24, 24, 24 }, gap = 10 },
		[".mm-toolbar"] = { padding = { 0, 24 }, border = "bottom", border_color = "foreground/8" },
		[".mm-page-title"] = { size = "large", weight = "bold" },
		[".mm-section-title"] = { weight = "semibold", padding = { 12, 4, 0, 4 } },
		[".mm-caption"] = { size = "small", color = "muted-foreground", padding = { 0, 4 } },
		[".mm-group"] = { background = "settings-card", radius = 12, gap = 0, clip = true },
		[".mm-hairline"] = { background = "foreground/8", margin = { 0, 0, 0, 14 } },
		[".mm-setting-row"] = { padding = { 10, 14 }, gap = 16 },
		[".mm-link-row"] = { padding = { 12, 14 }, gap = 6 },
		[".mm-link-row:hover"] = { background = "foreground/4" },
		[".mm-switch"] = { padding = 2, radius = 11, background = "foreground/16", transition = "fade 120ms" },
		[".mm-switch:selected"] = { background = "accent" },
		[".mm-switch-knob"] = { background = "#ffffff", radius = 9, shadow = "small" },
		[".mm-icon-picker"] = { padding = { 12, 14, 14, 14 }, gap = 10 },
		[".mm-icon-tiles"] = { gap = 26 },
		[".mm-icon-choice"] = { padding = { 6, 12, 8, 12 }, radius = 14 },
		[".mm-icon-choice:hover"] = { background = "foreground/4" },
		[".mm-icon-choice:selected"] = { background = "accent/12", color = "accent" },
		[".mm-icon-label"] = { padding = { 2, 0, 0, 0 } },
		[".mm-layout-tiles"] = { gap = 20 },
		[".mm-layout-choice"] = { padding = { 8, 12, 8, 12 }, radius = 12, gap = 2 },
		[".mm-layout-choice:hover"] = { background = "foreground/4" },
		[".mm-layout-choice:selected"] = { background = "accent/12", color = "accent" },
		[".mm-layout-label"] = { padding = { 6, 0, 0, 0 } },
	},
}
