-- Layout-matched standard button (pill in Mail.app, compact box in MailMate,
-- rounded square in Moonmail). Use `compact = true` inside banners, reader
-- bars, and list footers; leave false for toolbar-height actions.

local HEIGHTS = {
	mail = { normal = 32, compact = 26 },
	mailmate = { normal = 28, compact = 24 },
	moonmail = { normal = 30, compact = 26 },
}

local function build(props)
	local layout = props.layout or "mail"
	local variant = props.variant or "default"
	local compact = props.compact == true
	local disabled = props.disabled == true
	local label = props.label or props[1]
	local has_label = label ~= nil and label ~= ""
	local has_chip = props.chip ~= nil and props.chip ~= ""
	local icon_only = props.icon ~= nil and not has_label and not has_chip
	local heights = HEIGHTS[layout] or HEIGHTS.mail
	local height = if compact then heights.compact else heights.normal
	local shape
	if icon_only then
		shape = if layout == "mail" then "mm-btn-mail-icon"
			elseif compact then ("mm-btn-" .. layout .. "-icon-compact")
			else ("mm-btn-" .. layout .. "-icon")
	else
		shape = if compact then ("mm-btn-" .. layout .. "-compact") else ("mm-btn-" .. layout)
	end
	local surface = if variant == "default" and layout == "mailmate" then "mm-btn-default-mailmate"
		elseif variant == "default" and layout == "moonmail" then "mm-btn-default-moonmail"
		else ("mm-btn-" .. variant)
	local font_size = if compact then 11.5 else 12
	local icon_size = if compact then (if icon_only then 13 else 12) else (if icon_only then 14 else 13)
	local text_color = if variant == "primary" then "#ffffff"
		elseif variant == "danger" then "stop"
		elseif variant == "warn" then "safety-warn"
		elseif variant == "accent" then "accent"
		elseif variant == "ghost" and not props.on then "muted-foreground"
		else nil
	local chip_class = "mm-btn-chip"
		.. (if layout == "mailmate" then " mm-btn-chip-mailmate" elseif layout == "moonmail" then " mm-btn-chip-moonmail" else "")
		.. (if props.chip_danger then " mm-btn-chip-danger" else "")
	local children = {}
	if props.icon then
		table.insert(children, ui.icon { name = props.icon, style = { font_size = icon_size, color = text_color } })
	end
	if has_label then
		table.insert(children, ui.text { label, style = { font_size = font_size, weight = "medium", color = text_color } })
	end
	if has_chip then
		table.insert(children, ui.row { height = 18, shrink = false, align = "center", justify = "center", class = chip_class,
			ui.text { props.chip, style = { font_size = 11, weight = "semibold", color = if props.chip_danger then "stop" else "accent" } },
		})
	end
	return ui.row {
		width = if icon_only then height else nil,
		height = height,
		shrink = false,
		hug = not icon_only,
		align = "center",
		justify = "center",
		class = "mm-btn " .. shape .. " " .. surface,
		state = if disabled then "disabled" elseif props.on then "on" else nil,
		tooltip = props.tooltip,
		msg = if disabled then nil else props.msg,
		to = if disabled then nil else props.to,
		table.unpack(children),
	}
end

return component {
	title = "Layout button",
	example = { label = "Resume sync", icon = "refresh-cw", variant = "primary", layout = "mail" },
	build = build,
}
