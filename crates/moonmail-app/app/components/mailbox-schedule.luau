-- A mailbox's Synchronization Schedule (IMAP accounts). Each click moves to
-- the next choice; "Account" follows the interval in Settings › Synchronization.
local layout_button = use "layout-button"
local CHOICES = { { nil, "Account interval" }, { 1, "Every minute" }, { 5, "Every 5 min" }, { 15, "Every 15 min" }, { 60, "Every hour" }, { 0, "Manual only" } }

local function build(props)
	local config, folder = props.config or {}, props.folder or {}
	local layout = props.layout or "mail"
	local current = (config.mailbox_schedules or {})[folder.name]
	local index = 1
	for i, choice in CHOICES do if choice[1] == current then index = i end end
	local next_choice = CHOICES[index % #CHOICES + 1]
	return layout_button {
		layout = layout,
		compact = true,
		variant = "ghost",
		label = "Sync: " .. CHOICES[index][2],
		tooltip = "Synchronization schedule. Sync always refreshes every enabled mailbox. Click for: " .. next_choice[2],
		disabled = folder.sync_enabled == false,
		msg = { action = "mailbox_schedule", account = config.email, mailbox = folder.name, minutes = next_choice[1] },
	}
end

return component { title = "Mailbox synchronization schedule", example = { config = { email = "you@example.com" }, folder = { name = "INBOX" } }, build = build }
