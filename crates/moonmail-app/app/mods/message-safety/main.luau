-- Message Safety Inspector Sheet (01 — Inspector Sheet): shows DMARC, DKIM,
-- SPF, ARC, BIMI, end-to-end S/MIME / OpenPGP, header identity checks,
-- hop-by-hop routing gates & per-hop TLS status, and highlighted raw headers.

local scramble_view = use "scramble-view"

local function status_color(status)
	if status == "pass" then return "safety-pass"
	elseif status == "warn" then return "safety-warn"
	elseif status == "fail" then return "safety-fail"
	else return "safety-neutral" end
end

local function status_glyph(status)
	if status == "pass" then return "✓"
	elseif status == "warn" then return "!"
	elseif status == "fail" then return "✕"
	else return "–" end
end

local function status_mark(status)
	local tone = status_color(status)
	return ui.row {
		width = 20, height = 20, shrink = false, align = "center", justify = "center",
		style = {
			radius = 999,
			background = tone .. "/16",
			border = "all",
			border_color = tone .. "/40",
		},
		ui.text { status_glyph(status), style = { font_size = 11, weight = "bold", color = tone } },
	}
end

local function dot(status)
	return ui.row {
		width = 7, height = 7, shrink = false,
		style = { radius = 999, background = status_color(status) },
	}
end

local function pill(label, status)
	local tone = status_color(status)
	return ui.row {
		shrink = false, align = "center",
		style = {
			padding = { 3, 8 }, gap = 5, radius = 6,
			background = tone .. "/14",
			border = "all",
			border_color = tone .. "/38",
		},
		dot(status),
		ui.text { label, style = { font_size = 11, weight = "semibold", color = tone } },
	}
end

local function hairline()
	return ui.row { class = "ms-hairline", height = 1, shrink = false }
end

local function section_label(left, right)
	return ui.row { class = "ms-section-head", shrink = false, align = "center",
		ui.text { left, style = { font_size = 10, weight = "semibold", color = "muted-foreground" } },
		ui.spacer {},
		if right then ui.text { right, style = { font_size = 10, color = "muted-foreground" } } else nil,
	}
end

local function check_group(title, checks, expanded_id)
	if #checks == 0 then return nil end
	local rows = {}
	for index, check in checks do
		if index > 1 then table.insert(rows, hairline()) end
		local open = expanded_id == check.id
		table.insert(rows, ui.row {
			class = "ms-check-row", shrink = false, align = "start",
			msg = { toggle_check = check.id },
			status_mark(check.status),
			ui.column { grow = true, gap = "none",
				ui.row { align = "center", gap = "small",
					ui.text { check.name, weight = "semibold", truncate = true },
					ui.spacer {},
					ui.text { check.tag or "", class = "ms-mono", size = "small", tone = "muted" },
				},
				ui.text { check.detail or "", size = "small", tone = "muted", wrap = true, style = { padding = { 2, 0, 0, 0 } } },
				if open and check.evidence and check.evidence ~= "" then
					ui.column { class = "ms-evidence", shrink = false,
						ui.text { check.evidence, class = "ms-mono", size = "small", tone = "muted", wrap = true },
					}
				else nil,
			},
			ui.icon { name = if open then "chevron-down" else "chevron-right", size = "small", tone = "muted" },
		})
	end
	return ui.column { gap = "none", shrink = false,
		section_label(title),
		ui.column { class = "ms-card", shrink = false, table.unpack(rows) },
	}
end

local function hop_pipe_color(transport)
	if transport == "plaintext" or transport == "tls_legacy" then return "safety-fail"
	elseif transport == "tls12" then return "safety-warn"
	elseif transport == "tls13" or transport == "encrypted_unknown" then return "safety-pass"
	else return "safety-neutral" end
end

local function hop_card(hop, is_last)
	local tone = status_color(hop.status)
	local chips = {}
	for _, chip in hop.chips or {} do
		local ctone = status_color(chip.status)
		table.insert(chips, ui.row {
			shrink = false, align = "center",
			style = {
				padding = { 2, 7 }, radius = 5,
				background = ctone .. "/14",
				border = "all",
				border_color = ctone .. "/38",
			},
			ui.text { chip.label, style = { font = "mono", font_size = 10, color = ctone, weight = "medium" } },
		})
	end

	local time_parts = {}
	if hop.delta and hop.delta ~= "" then table.insert(time_parts, hop.delta) end
	if hop.timestamp and hop.timestamp ~= "" then table.insert(time_parts, hop.timestamp) end
	local time_label = table.concat(time_parts, " · ")

	local card_style = {
		padding = { 9, 12 }, gap = 5, radius = 10,
		background = if hop.status == "fail" then "safety-fail/10" else "settings-card",
		border = "all",
		border_color = if hop.boundary then "accent"
			elseif hop.status == "fail" then "safety-fail/45"
			elseif hop.status == "warn" then "safety-warn/40"
			else "foreground/10",
	}

	local host_text = hop.host or "Unknown receiving server"
	local sender_line = nil
	if hop.from_host and hop.from_host ~= "" and hop.ip and hop.ip ~= "" then
		sender_line = "From: " .. hop.from_host .. "  [" .. hop.ip .. "]"
	elseif hop.from_host and hop.from_host ~= "" then
		sender_line = "From: " .. hop.from_host
	elseif hop.ip and hop.ip ~= "" then
		sender_line = "From: [" .. hop.ip .. "]"
	end

	return ui.row { align = "stretch", gap = "normal", shrink = false,
		ui.column { width = 24, shrink = false, align = "center", gap = "none",
			ui.row {
				width = 24, height = 24, shrink = false, align = "center", justify = "center",
				style = {
					radius = 999,
					background = tone .. "/16",
					border = "all",
					border_color = tone,
				},
				ui.text { tostring(hop.step or ""), style = { font_size = 11, weight = "bold", color = tone } },
			},
			if not is_last then
				ui.column { grow = true, width = 2, style = { background = hop_pipe_color(hop.transport) .. "/65", margin = { 3, 0 } } }
			else nil,
		},
		ui.column { grow = true, shrink = false, style = { padding = { 0, 0, if is_last then 0 else 10, 0 } },
			ui.column { style = card_style, shrink = false,
				ui.row { align = "center", gap = "small",
					ui.text {
						string.upper(hop.role or "HOP"),
						style = {
							font_size = 10,
							weight = "semibold",
							color = if hop.boundary then "accent" else "muted-foreground",
						},
						truncate = true,
					},
					ui.spacer {},
					if time_label ~= "" then ui.text { time_label, style = { font = "mono", font_size = 10, color = "muted-foreground" }, truncate = true } else nil,
				},
				ui.text { host_text, class = "ms-mono", weight = "semibold", wrap = true },
				if sender_line then ui.text { sender_line, class = "ms-mono", size = "small", tone = "muted", wrap = true } else nil,
				if #chips > 0 then ui.row { wrap = true, gap = "small", table.unpack(chips) } else nil,
				if hop.note and hop.note ~= "" then
					ui.text {
						hop.note, size = "small", wrap = true,
						style = { color = if hop.status == "fail" then "safety-fail" else "muted-foreground" },
					}
				else nil,
			},
		},
	}
end

local function route_view(safety)
	local hops = safety.hops or {}
	local route_summary = if safety.route_summary and safety.route_summary ~= "" then safety.route_summary else "No Received routing headers recorded"
	local items = {
		ui.row {
			class = "ms-route-banner", shrink = false, align = "center",
			status_mark(safety.route_verdict or "neutral"),
			ui.text { route_summary, size = "small", wrap = true },
		},
	}
	if #hops == 0 then
		table.insert(items, ui.column { class = "ms-card", padding = "large", align = "center",
			ui.text { "No Received routing headers were recorded on this message.", tone = "muted", wrap = true },
		})
	else
		table.insert(items, section_label("DELIVERY PATH & HOST GATES", "Origin → Receiving MX"))
		for index, hop in hops do
			table.insert(items, hop_card(hop, index == #hops))
		end
	end
	return ui.column { gap = "normal", shrink = false, table.unpack(items) }
end

local function headers_view(safety)
	local raw = safety.raw_headers or {}
	local items = {
		section_label("AUTHENTICATED & ROUTING HEADERS (READ-ONLY)", "Highlighted by trust boundary"),
	}
	if #raw == 0 then
		table.insert(items, ui.column { class = "ms-card", padding = "large", align = "center",
			ui.text { "No authentication or routing headers present on this message.", tone = "muted" },
		})
	else
		local rows = {}
		for _, hdr in raw do
			local tone = status_color(hdr.status)
			local row_bg = if hdr.status == "neutral" then "settings-card" else tone .. "/12"
			table.insert(rows, ui.column {
				shrink = false,
				style = {
					padding = { 7, 10 }, gap = 2, radius = 8,
					background = row_bg,
					border = "all",
					border_color = if hdr.untrusted then "safety-fail/55"
						elseif hdr.status == "neutral" then "foreground/8"
						else tone .. "/35",
				},
				ui.row { align = "center", gap = "small",
					ui.text { (hdr.name or "") .. ":", size = "small", style = { font = "mono", weight = "semibold", color = if hdr.untrusted then "safety-fail" else "accent" } },
					if hdr.untrusted then
						ui.text { "UNTRUSTED UPSTREAM", style = { font_size = 9, weight = "bold", color = "safety-fail" } }
					else nil,
				},
				ui.text { hdr.value or "", class = "ms-mono", size = "small", wrap = true },
			})
		end
		table.insert(items, ui.column { gap = "small", shrink = false, table.unpack(rows) })
	end
	return ui.column { gap = "small", shrink = false, table.unpack(items) }
end

return mod {
	title = "Message Safety",
	window = { size = { width = 640, height = 680 }, min_size = { width = 520, height = 480 }, titlebar = "hidden", traffic_lights = { x = 16, y = 16 } },
	subscribe = { "provider/mail" },
	init = function()
		return { tab = "overview", expanded = "dmarc", last_message = nil }
	end,
	update = function(state, msg)
		if msg == "open" then
			return state, { { to = "app:window", msg = { open = "message-safety" } } }
		elseif msg == "close" then
			return state, { { to = "app:window", msg = { close = "message-safety" } } }
		elseif msg == "copy-report" then
			return state, { { to = "provider:mail", msg = { action = "copy_safety_report" } } }
		elseif type(msg) == "table" then
			if msg.topic == "provider/mail" then
				local mail = msg.value or {}
				local id = mail.safety and mail.safety.message
				if id ~= state.last_message then
					state.last_message = id
					state.expanded = "dmarc"
				end
			elseif msg.tab then
				state.tab = msg.tab
			elseif msg.toggle_check then
				state.expanded = if state.expanded == msg.toggle_check then nil else msg.toggle_check
			end
		end
		return state
	end,
	view = function(state, app)
		local mail = app.mail or {}
		local safety = mail.safety
		if not safety then
			local empty = ui.column { class = "ms-window", grow = true, gap = "none",
				ui.row { height = 44, shrink = false, align = "center", drag = true, style = { padding = { 0, 16, 0, 76 }, border = "bottom", border_color = "foreground/8" },
					ui.text { "Message Safety", weight = "semibold" },
				},
				ui.column { grow = true, padding = "large", align = "center", justify = "center",
					ui.text { "Select a message to inspect DMARC, DKIM, SPF, and routing gates.", tone = "muted", wrap = true },
				},
				ui.row { class = "ms-footer", shrink = false, align = "center",
					ui.spacer {},
					ui.button { label = "Done", small = true, variant = "primary", msg = "close" },
				},
			}
			return scramble_view { tree = empty, enabled = mail.scrambled }
		end

		local verdict = safety.verdict or "neutral"
		local vtone = status_color(verdict)
		local pills = {}
		for _, item in safety.pills or {} do
			table.insert(pills, pill(item.label, item.status))
		end

		local checks = safety.checks or {}
		local auth_checks, content_checks = {}, {}
		for _, c in checks do
			if c.group == "auth_and_policy" then table.insert(auth_checks, c)
			else table.insert(content_checks, c) end
		end

		local hops_count = #(safety.hops or {})
		local raw_count = #(safety.raw_headers or {})
		local tab = state.tab or "overview"

		local tab_items = {
			{ "overview", "Safety Checks · " .. tostring(#checks) },
			{ "route", "Route & Gates · " .. tostring(hops_count) .. (if hops_count == 1 then " hop" else " hops") },
			{ "headers", "Raw Headers · " .. tostring(raw_count) },
		}
		local tabs = {}
		for _, item in tab_items do
			table.insert(tabs, ui.row {
				class = "ms-tab", selected = tab == item[1], height = 26, align = "center", justify = "center", shrink = false,
				msg = { tab = item[1] },
				ui.text { item[2], size = "small", weight = if tab == item[1] then "semibold" else "normal" },
			})
		end

		local body
		if tab == "overview" then
			body = ui.column { gap = "normal", shrink = false,
				check_group("SENDER AUTHENTICATION & POLICY GATES", auth_checks, state.expanded),
				check_group("IDENTITY, ENCRYPTION & CONTENT SAFETY", content_checks, state.expanded),
			}
		elseif tab == "route" then
			body = route_view(safety)
		else
			body = headers_view(safety)
		end

		local context_line = (safety.from or "")
		if safety.subject and safety.subject ~= "" then
			context_line = if context_line ~= "" then context_line .. " · " .. safety.subject else safety.subject
		end

		local window = ui.column { class = "ms-window", grow = true, gap = "none",
			-- Verdict Header (draggable macOS sheet header)
			ui.column {
				shrink = false, drag = true,
				style = {
					padding = { 14, 18, 13, 18 }, gap = 10,
					background = vtone .. "/10",
					border = "bottom",
					border_color = "foreground/10",
				},
				ui.row { align = "center", gap = "small", shrink = false,
					ui.row { width = 58, shrink = false },
					ui.text { "Message Safety", size = "small", tone = "muted", weight = "medium" },
					ui.spacer {},
					ui.text { safety.badge or "", style = { font_size = 11, weight = "semibold", color = vtone } },
				},
				ui.row { align = "start", gap = "normal", shrink = false,
					ui.row {
						width = 36, height = 36, shrink = false, align = "center", justify = "center",
						style = {
							radius = 10,
							background = vtone .. "/16",
							border = "all",
							border_color = vtone .. "/40",
						},
						ui.icon { name = "shield", style = { color = vtone, font_size = 18 } },
					},
					ui.column { grow = true, gap = "none",
						ui.text { safety.title or "Message Safety", style = { font_size = 15, weight = "semibold" } },
						ui.text { safety.summary or "", size = "small", tone = "muted", wrap = true, style = { padding = { 2, 0, 0, 0 } } },
					},
				},
				if context_line ~= "" then
					ui.text { context_line, size = "small", tone = "muted", truncate = true }
				else nil,
				if #pills > 0 then ui.row { wrap = true, gap = "small", shrink = false, table.unpack(pills) } else nil,
			},

			-- Tab Bar
			ui.row { class = "ms-tabbar", shrink = false, align = "center", gap = "small",
				table.unpack(tabs),
			},

			-- Scrollable Inspector Body
			ui.column { class = "ms-scroll", grow = true, scroll = true,
				body,
			},

			-- Footer
			ui.row { class = "ms-footer", shrink = false, align = "center", gap = "small",
				ui.button { label = if safety.copied then "Copied ✓" else "Copy safety report", small = true, variant = "outline", msg = "copy-report" },
				if tab ~= "headers" then
					ui.button { label = "Inspect raw headers", small = true, variant = "ghost", msg = { tab = "headers" } }
				else nil,
				if safety.copy_error and safety.copy_error ~= "" then
					ui.text { safety.copy_error, size = "small", tone = "danger", truncate = true }
				else nil,
				ui.spacer {},
				ui.button { label = "Done", small = true, variant = "primary", msg = "close" },
			},
		}

		return scramble_view { tree = window, enabled = mail.scrambled }
	end,
	styles = {
		[".ms-window"] = { background = "settings-window" },
		[".ms-mono"] = { font = "mono" },
		[".ms-tabbar"] = { padding = { 8, 16 }, background = "chrome", border = "bottom", border_color = "foreground/10" },
		[".ms-tab"] = { padding = { 0, 11 }, radius = 7, color = "muted-foreground" },
		[".ms-tab:hover"] = { background = "foreground/6", color = "foreground" },
		[".ms-tab:selected"] = { background = "settings-control", color = "foreground", shadow = "small" },
		[".ms-scroll"] = { padding = { 14, 18, 18, 18 }, gap = 12 },
		[".ms-section-head"] = { padding = { 2, 2, 6, 2 } },
		[".ms-card"] = { background = "settings-card", radius = 10, border = "all", border_color = "foreground/10", clip = true, gap = 0 },
		[".ms-hairline"] = { background = "foreground/8" },
		[".ms-check-row"] = { padding = { 9, 12 }, gap = 10 },
		[".ms-check-row:hover"] = { background = "foreground/4" },
		[".ms-evidence"] = { padding = { 7, 9 }, margin = { 6, 0, 0, 0 }, radius = 7, background = "background", border = "all", border_color = "foreground/10" },
		[".ms-route-banner"] = { padding = { 9, 12 }, gap = 9, radius = 9, background = "settings-card", border = "all", border_color = "foreground/10" },
		[".ms-footer"] = { padding = { 10, 16 }, background = "chrome", border = "top", border_color = "foreground/10" },
	},
}
