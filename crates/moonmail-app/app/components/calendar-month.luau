-- A Monday-first month with one continuous bar per all-day event in each week.
local function week_row(week, events, props)
	local spans, by_id, timed = {}, {}, {}
	for col, day in week do
		timed[col] = {}
		for _, event in events[day.id] or {} do
			if event.all_day then
				local span = by_id[event.id]
				if span then span.last = col else
					span = { first = col, last = col, event = event }
					by_id[event.id] = span
					table.insert(spans, span)
				end
			else
				table.insert(timed[col], event)
			end
		end
	end
	table.sort(spans, function(a, b)
		if a.first ~= b.first then return a.first < b.first end
		if a.last ~= b.last then return a.last > b.last end
		return a.event.id < b.event.id
	end)
	local ends, lanes, hidden = {}, {}, {}
	for _, span in spans do
		local lane = 1
		while ends[lane] and ends[lane] >= span.first do lane += 1 end
		ends[lane] = span.last
		span.lane = lane
		for col = span.first, span.last do
			lanes[col] = math.max(lanes[col] or 0, lane)
			if lane > props.limit then hidden[col] = (hidden[col] or 0) + 1 end
		end
	end
	local cells = {}
	for col, day in week do
		table.sort(timed[col], function(a, b) return a.start < b.start or (a.start == b.start and a.title < b.title) end)
		local number = ui.row { width = 24, height = 22, align = "center", justify = "center",
			style = if day.today then { radius = 11, background = "#ed5354" } else nil,
			ui.text { day.day, style = { font_size = 14, color = if day.today then "#ffffff" elseif day.outside then "muted-foreground" else "foreground" } } }
		local items = { ui.row { height = 25, justify = "end", align = "center", number } }
		local reserved = math.min(lanes[col] or 0, props.limit)
		if reserved > 0 then table.insert(items, ui.row { height = reserved * 18, shrink = false }) end
		local shown = math.min(#timed[col], props.limit - reserved)
		for i = 1, shown do
			local e = timed[col][i]
			table.insert(items, ui.row { height = 18, align = "center", style = { padding = { 0, 3 }, gap = 3 },
				msg = { calendar_event = props.revision .. "/" .. e.id }, tooltip = e.time .. " · " .. e.title,
				ui.row { width = 3, height = 12, style = { background = e.color, radius = 2 } },
				ui.column { grow = true, width = 1, ui.text { e.title, truncate = true, style = { font_size = 12 } } },
				ui.text { e.time, tone = "muted", style = { font_size = 10 } },
			})
		end
		local more = (hidden[col] or 0) + #timed[col] - shown
		if more > 0 then table.insert(items, ui.text { "+" .. tostring(more) .. " more", tone = "muted", style = { font_size = 10 } }) end
		table.insert(cells, ui.column { grow = true, width = 1, gap = "none", msg = { calendar_day = day.id },
			style = { background = if col >= 6 then "foreground/4" else "background", border = "left", border_color = "border" },
			table.unpack(items) })
	end
	local width = props.width / 7
	for _, span in spans do
		if span.lane <= props.limit then
			local e = span.event
			local color = e.color
			table.insert(cells, ui.row {
				float = { left = width * (span.first - 1) + 1, top = 25 + (span.lane - 1) * 18 },
				width = math.max(10, width * (span.last - span.first + 1) - 3), height = 16,
				align = "center", style = { background = color .. "38", radius = 5, padding = { 0, 5 } },
				msg = { calendar_event = props.revision .. "/" .. e.id }, tooltip = e.title,
				ui.text { e.title, truncate = true, style = { color = color, font_size = 12, weight = "medium" } },
			})
		end
	end
	return ui.row { grow = true, height = 1, gap = "none", style = { border = "top", border_color = "border" }, table.unpack(cells) }
end

return component {
	title = "Calendar month",
	example = { blocks = {}, weeks = {}, weekdays = { "Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun" }, width = 840, limit = 4, revision = "example" },
	build = function(props)
		local days, headings = {}, {}
		for _, b in props.blocks do
			days[b.day] = days[b.day] or {}
			table.insert(days[b.day], b)
		end
		for _, name in props.weekdays do
			table.insert(headings, ui.row { grow = true, width = 1, justify = "end", padding = "small", ui.text { name, tone = "muted" } })
		end
		local rows = { ui.row { height = 30, gap = "none", shrink = false, table.unpack(headings) } }
		for _, week in props.weeks do table.insert(rows, week_row(week, days, props)) end
		return ui.column { grow = true, gap = "none", table.unpack(rows) }
	end,
}
