local layout_button = use "layout-button"
local layout_segmented = use "layout-segmented"

local function build(props)
	local mail = props.mail
	local layout = props.layout or (mail.preferences or {}).layout or "mail"
	local id, key = mail.active_saved_search, mail.partition_key
	local page = mail.partition_page or { rows = {} }
	local items = {
		ui.text { "Automatic partitions", class = "title" },
		ui.text { mail.partition_name or "Open partitions from a saved search", weight = "semibold" },
		ui.text { "Groups cover the entire saved query, including nested sources. Counts are distinct messages, not thread rows. A message can belong to multiple groups; empty values are omitted.", tone = "muted" },
		ui.row { layout_button { layout = layout, compact = true, label = "Back to mail", msg = "mail" } },
	}
	local options = {}
	for _, field in { { "sender", "Sender address" }, { "recipient", "To / Cc address" }, { "keyword", "Keyword" }, { "none", "No partitions" } } do
		table.insert(options, { id = field[1], label = field[2], disabled = not key, msg = { action = "partition_field", id = id, key = key, field = field[1] } })
	end
	table.insert(items, ui.row { layout_segmented { layout = layout, selected = mail.partition_field or "none", options = options } })
	table.insert(items, ui.text { "Exact addresses preserve local-part case and fold domain case. Keyword groups use wire names. Each page shows up to 100 values.", tone = "muted" })
	for _, bucket in page.rows or {} do
		table.insert(items, ui.row { shrink = false, padding = "small", align = "center",
			ui.column { grow = true, ui.text { bucket.value, weight = "semibold", truncate = true }, ui.text { tostring(bucket.total) .. " messages · " .. tostring(bucket.unread) .. " unread", tone = "muted" } },
			layout_button { layout = layout, compact = true, label = "Open group", msg = { action = "partition_choose", id = id, key = key, after = mail.partition_after, value = bucket.value } },
		})
	end
	table.insert(items, ui.row {
		layout_button { layout = layout, compact = true, variant = "ghost", label = "First page", disabled = not mail.partition_after, msg = { action = "partition_first", id = id, key = key } },
		layout_button { layout = layout, compact = true, variant = "ghost", label = "Next page", disabled = not page.next, msg = { action = "partition_next", id = id, key = key, after = mail.partition_after, value = page.next } },
	})
	return ui.column { class = "form", grow = true, scroll = true, table.unpack(items) }
end

return component { title = "Search partitions", example = { mail = {} }, build = build }
