-- Compact 12-month year grid: keeps GPUI element counts low by skipping
-- outside-month placeholders and empty dot containers.
local SHORT_DAYS = { "M", "T", "W", "T", "F", "S", "S" }

local function month_card(month, jump, to)
	local header = {}
	for _, name in SHORT_DAYS do
		table.insert(header, ui.row { grow = true, width = 1, justify = "center",
			ui.text { name, style = { font_size = 11, color = "muted-foreground", weight = "medium" } } })
	end
	local rows = {
		ui.row { height = 28, align = "center", msg = jump(month.anchor, "month"), to = to,
			ui.text { month.name, style = { font_size = 16, weight = "semibold" } } },
		ui.row { height = 18, align = "center", gap = "none", table.unpack(header) },
	}
	for _, week in month.weeks do
		local cells = {}
		for _, day in week do
			if day.outside then
				table.insert(cells, ui.row { grow = true, width = 1, height = 26 })
			else
				local has_events = (day.count or 0) > 0
				table.insert(cells, ui.column {
					grow = true,
					width = 1,
					height = 26,
					gap = "none",
					align = "center",
					justify = "center",
					msg = { calendar_day = day.id },
					ui.text {
						day.day,
						style = {
							font_size = 12,
							weight = if day.today then "bold" else "medium",
							color = if day.today then "#ed5354" else "foreground",
						},
					},
					if has_events then ui.row { width = 4, height = 4, style = { background = "accent", radius = 2 } } else nil,
				})
			end
		end
		table.insert(rows, ui.row { height = 26, gap = "none", table.unpack(cells) })
	end
	return ui.column { grow = true, width = 1, gap = "none", table.unpack(rows) }
end

return component {
	title = "Calendar year",
	example = { months = {}, width = 1200, to = "provider:calendar" },
	build = function(props)
		local months = props.months or {}
		local width = props.width or 1200
		local to = props.to or "provider:calendar"
		local columns = if width < 620 then 2 elseif width < 1100 then 3 else 4
		local function jump(anchor, mode)
			return { action = "calendar_jump", anchor = anchor, mode = mode }
		end
		local rows = {}
		for i = 1, #months, columns do
			local group = {}
			for j = i, math.min(i + columns - 1, #months) do
				table.insert(group, month_card(months[j], jump, to))
			end
			table.insert(rows, ui.row { align = "start", gap = "large", table.unpack(group) })
		end
		return ui.column { grow = true, scroll = "y", padding = "large", gap = "large", table.unpack(rows) }
	end,
}
