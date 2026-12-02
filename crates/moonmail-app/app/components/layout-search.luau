-- Layout-matched search/filter field (pill in Mail.app, crisp bordered box in
-- MailMate, rounded square in Moonmail).

local STYLES = {
	mail = { class = "mail-search-pill", normal = 32, compact = 28 },
	mailmate = { class = "mail-search-box", normal = 28, compact = 26 },
	moonmail = { class = "mail-search-sq", normal = 30, compact = 28 },
}

local function build(props)
	local layout = props.layout or "mail"
	local spec = STYLES[layout] or STYLES.mail
	local height = if props.compact then spec.compact else spec.normal
	return ui.row {
		width = props.width,
		height = height,
		grow = props.width == nil,
		shrink = false,
		align = "center",
		class = spec.class,
		ui.icon { name = props.icon or "search", style = { font_size = 13, color = "muted-foreground" } },
		ui.input {
			id = props.id,
			class = "mail-search-input",
			grow = true,
			value = props.value or "",
			placeholder = props.placeholder or "Search",
			change = props.change,
			submit = props.submit,
			focus = props.focus,
			to = props.to,
		},
	}
end

return component {
	title = "Layout search field",
	example = { id = "search-example", layout = "mail", placeholder = "Filter operations…" },
	build = build,
}
