-- Layout-matched segmented control (pill capsule in Mail.app, compact box in
-- MailMate, rounded square in Moonmail).

local METRICS = {
	mail = { normal = { track = 32, item = 24 }, compact = { track = 28, item = 20 } },
	mailmate = { normal = { track = 28, item = 22 }, compact = { track = 26, item = 20 } },
	moonmail = { normal = { track = 30, item = 24 }, compact = { track = 28, item = 22 } },
}

local function build(props)
	local layout = props.layout or "mail"
	local compact = props.compact == true
	local metrics = (METRICS[layout] or METRICS.mail)[if compact then "compact" else "normal"]
	local track_class = "mm-seg-" .. layout
	local btn_class = "mm-seg-btn-" .. layout
	local segments = {}
	for _, opt in props.options or {} do
		local active = opt.id == props.selected
		local disabled = opt.disabled == true
		table.insert(segments, ui.row {
			width = opt.width or props.item_width,
			height = metrics.item,
			grow = props.grow == true,
			shrink = false,
			align = "center",
			justify = "center",
			class = btn_class,
			selected = active,
			state = if disabled then "disabled" else nil,
			tooltip = opt.tooltip,
			msg = if disabled then nil else opt.msg,
			to = if disabled then nil else (opt.to or props.to),
			if opt.icon then ui.icon { name = opt.icon, style = { font_size = 12 } } else nil,
			ui.text { opt.label, size = "small", weight = if active then "semibold" else "normal" },
			if opt.count ~= nil then ui.text { tostring(opt.count), size = "small", tone = if active then "accent" else (opt.count_tone or "muted") } else nil,
		})
	end
	return ui.row {
		height = metrics.track,
		grow = props.grow == true,
		shrink = false,
		align = "center",
		class = track_class,
		table.unpack(segments),
	}
end

return component {
	title = "Layout segmented control",
	example = {
		layout = "mail",
		selected = "all",
		options = {
			{ id = "all", label = "All", count = 3 },
			{ id = "attention", label = "Needs attention", count = 2 },
		},
	},
	build = build,
}
