local calendar = use "week-calendar"
local calendar_month = use "calendar-month"
local calendar_year = use "calendar-year"
local layout_button = use "layout-button"
local weekdays = { "Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun" }

return component {
	title = "Calendars",
	example = { mail = {}, calendar = {}, state = {} },
	build = function(props)
		local mail, state = props.mail, props.state
		local layout = props.layout or (mail.preferences or {}).layout or "mail"
		local cal_state = props.calendar or {}
		local view = cal_state.view or mail.calendar
		local cal_writing = if cal_state.writing ~= nil then cal_state.writing else mail.calendar_writing
		local cal_sync = cal_state.sync_status or mail.calendar_sync_status
		local function button(label, msg, icon, variant)
			return layout_button { layout = layout, compact = true, label = label, msg = msg, icon = icon, variant = variant, disabled = cal_writing, to = "provider:calendar" }
		end
		local function jump(anchor, mode)
			return { action = "calendar_jump", anchor = anchor, mode = mode or view.mode }
		end
		local sources = { ui.text { "Calendar sources", weight = "semibold" },
			button("Calendar folder", { action = "calendar_folder" }, "folder"),
			layout_button { layout = layout, compact = true, label = "Choose .ics folder…", msg = "calendar-folder-picker" } }
		if view and view.folder then table.insert(sources, ui.text { view.folder, tone = "muted" }) end
		local catalog = cal_state.catalog or {}
		for _, account in mail.account_details or {} do
			local collections = catalog[account.email]
			-- Also show the currently loaded source from an older snapshot.
			if not collections and view and view.account == account.email then collections = view.calendars end
			if collections and #collections > 0 then
				table.insert(sources, ui.text { account.email, tone = "muted", size = "small" })
				for _, c in collections do
					local selected = view and view.account == account.email and view.selected and view.selected.id == c.id
					table.insert(sources, layout_button { layout = layout, compact = true, label = c.name, icon = if selected then "check" else "calendar",
						variant = if selected then "accent" else "ghost", on = selected,
						disabled = cal_writing or account.offline, to = "provider:calendar",
						msg = { action = "calendar_load", account = account.email, calendar = c.id, anchor = if view then view.anchor else nil, mode = if view then view.mode else nil } })
				end
			end
		end
		table.insert(sources, layout_button { layout = layout, compact = true, variant = "ghost", label = "Account Settings…", msg = "open-accounts", to = "settings" })
		local body = {}
		local width = math.max(280, state.calendar_width or 1200)
		local colors = {}
		local function color(block)
			local source = if view.folder then string.match(view.events[tonumber(block.id)].id, "^(.*)#%d+$") else view.selected.id
			if colors[source] then return colors[source] end
			local palette = { "#d99751", "#739bdb", "#b479c7", "#62ae95", "#cf7984", "#92ab65" }
			local hash = 0
			for i = 1, #(source or "") do hash = (hash * 31 + string.byte(source, i)) % 997 end
			colors[source] = palette[1 + hash % #palette]
			return colors[source]
		end
		if view then
			table.insert(body, ui.row { align = "center", padding = "small", shrink = false,
				ui.text { view.title, style = { font_size = 26, weight = "semibold" } }, ui.spacer {},
				if cal_sync then ui.text { cal_sync, tone = "muted" } else nil,
				if view.selected then ui.text { if view.folder then "Local folder · " .. view.selected.name else view.selected.name, tone = "muted" } else nil,
				layout_button { layout = layout, compact = true, label = "Sources", on = state.calendar_sources == true, msg = "calendar-sources" },
				button("", { action = "calendar_jump", anchor = view.anchor, mode = view.mode, refresh = true }, "refresh-cw"), button("", jump(view.previous), "chevron-left"),
				button("Today", jump(view.today)), button("", jump(view.next), "chevron-right"),
			})
			local selected = if state.calendar_event and string.sub(state.calendar_event, 1, #view.revision + 1) == view.revision .. "/" then string.sub(state.calendar_event, #view.revision + 2) else nil
			local event = if selected then view.events[tonumber(selected)] else nil
			if state.calendar_compose and state.calendar_compose.id == view.invitation_id and not view.folder then
				local fields = {}
				for _, field in { { "title", "Event title" }, { "guest", "Guest email" }, { "start", "Start UTC (YYYY-MM-DD HH:MM)" }, { "end", "End UTC (YYYY-MM-DD HH:MM)" } } do
					table.insert(fields, ui.input { id = "calendar-" .. field[1], placeholder = field[2], change = { calendar_field = field[1] }, value = state.calendar_compose[field[1]] or "" })
				end
				table.insert(fields, ui.row {
					button("Send invitation", { action = "calendar_invite", invitation_id = view.invitation_id, account = view.account, calendar = view.selected.id, anchor = view.anchor, mode = view.mode, title = state.calendar_compose.title, guest = state.calendar_compose.guest, start = state.calendar_compose.start, ["end"] = state.calendar_compose["end"] }, nil, "primary"),
					layout_button { layout = layout, compact = true, variant = "ghost", label = "Close", msg = "calendar-compose" },
				})
				table.insert(body, ui.column { padding = "small", table.unpack(fields) })
			elseif event then
				table.insert(body, ui.row { align = "center", padding = "small",
					ui.column { grow = true, ui.text { event.title, weight = "semibold" }, ui.text { event.start .. (if event["end"] ~= "" then " – " .. event["end"] else ""), tone = "muted" },
						if #event.accepted_guests > 0 then ui.text { "Accepted · " .. table.concat(event.accepted_guests, ", ") } else nil },
					if event.pending and not view.folder then button("Accept invitation", { action = "calendar_accept", account = view.account, calendar = view.selected.id, anchor = view.anchor, mode = view.mode, event = event.id, etag = event.etag }, "check", "primary") else nil,
					layout_button { layout = layout, compact = true, variant = "ghost", label = "Close", msg = "calendar-details-close" },
				})
			end
			if view.mode == "year" then
				table.insert(body, calendar_year { months = view.months, width = width, to = "provider:calendar" })
			elseif view.mode == "month" then
				local blocks = {}
				for _, b in view.blocks do local copy = table.clone(b); copy.color = color(b); table.insert(blocks, copy) end
				local cell_height = ((state.calendar_height or 740) - 80) / #view.weeks
				table.insert(body, calendar_month { weeks = view.weeks, weekdays = weekdays, blocks = blocks,
					revision = view.revision, width = width, limit = math.clamp(math.floor((cell_height - 39) / 18), 1, 8) })
			else
				local blocks, all_day = {}, {}
				local day_width = if view.mode == "day" then width - 67 else math.max(82, math.floor((width - 67) / 7))
				local from_hour, to_hour = 8, 18
				for _, b in view.blocks do
					local id = view.revision .. "/" .. b.id
					if b.all_day then
						all_day[b.day] = all_day[b.day] or {}
						table.insert(all_day[b.day], ui.row { height = 19, align = "center",
							style = { background = color(b) .. "38", radius = 4, padding = { 0, 4 } },
							msg = { calendar_event = id }, tooltip = b.title,
							ui.text { b.title, truncate = true, style = { font_size = 12, color = color(b) } },
						})
					else
						from_hour = math.min(from_hour, math.floor(b.start))
						to_hour = math.max(to_hour, math.ceil(b.finish))
						table.insert(blocks, { id = id, day = b.day, start = b.start, finish = b.finish,
							title = b.title,
							time = b.time, tooltip = b.title,
							mark = ui.row { width = 3, height = 12, style = { radius = 2, background = color(b) } },
						})
					end
				end
				if next(all_day) then
					local strip = { ui.column { width = 64, shrink = false, align = "center", ui.text { "All day", tone = "muted" } } }
					for _, day in view.days do
						table.insert(strip, ui.column { width = day_width, shrink = false, gap = "none", table.unpack(all_day[day.id] or {}) })
					end
					table.insert(body, ui.row { scroll = "x", gap = "none", table.unpack(strip) })
				end
				table.insert(body, calendar { header = false, grow = true, view = view.mode, days = view.days, weeks = view.weeks,
					weekdays = weekdays, events = blocks, pick_day = "calendar_day", event = "calendar_event",
					hours = { from = from_hour, to = to_hour }, hour_height = 64, column_width = day_width, day_width = day_width })
			end
		else
			table.insert(body, ui.text { "Opening calendar…", tone = "muted" })
		end
		return ui.row { grow = true, gap = "none",
			if state.calendar_sources or not view then ui.column { width = 252, shrink = false, scroll = true, padding = "small", gap = "small", class = "mail-pane-right", table.unpack(sources) } else nil,
			ui.column { grow = true, width = 1, gap = "none", scroll = "y", measure = { calendar_measure = true }, table.unpack(body) },
		}
	end,
}
