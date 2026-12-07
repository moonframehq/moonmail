-- The assistant panel: a conversation with an agent (Claude, Codex,
-- OpenCode, pi, Gemini...) over ACP, run by herdr-acp through the `chat`
-- provider and drawn by Moonframe's `agent-chat` component, as Sheprd runs
-- its chats. The agent works in the archive's agent folder
-- (`app.mail.agent.dir`), whose configuration gives it Moonmail's MCP tools
-- and whose guide lists them. It asks before every tool that writes; sends
-- also wait here for the user's Send on a card Moonmail draws, whatever the
-- agent does. Every tool call is in the activity log (the list button).

local agent_chat = use "agent-chat"
local layout_button = use "layout-button"

local MIN_TEXT_SIZE, DEFAULT_TEXT_SIZE, MAX_TEXT_SIZE = 10, 16, 32

local MAIL_SUGGESTIONS = {
	"Summarize my unread mail",
	"What needs a reply from me?",
	"Reply to this message",
	"Make a rule that tags mail like this",
}

local CALENDAR_SUGGESTIONS = {
	"What's on my schedule?",
	"When am I free?",
	"Prepare me for my upcoming meetings",
	"Find emails about my meetings",
}

-- Each field occupies one line in the hidden app-context frame.
local function field(label, value)
	return label .. ": " .. (string.gsub(value, "[\r\n]+", " "))
end

local function selected_calendar_event(cal, key)
	if not cal or not key or not cal.revision then return nil end
	local prefix = cal.revision .. "/"
	if string.sub(key, 1, #prefix) ~= prefix then return nil end
	local index = tonumber(string.sub(key, #prefix + 1))
	return if index then (cal.events or {})[index] else nil
end

local function format_event(event)
	local span = (event.start or "") .. (if event["end"] and event["end"] ~= "" then " – " .. event["end"] else "")
	local text = `{span} {event.title or "(Untitled event)"}`
	if event.pending then text ..= " [pending RSVP]" end
	if event.accepted_guests and #event.accepted_guests > 0 then
		text ..= " [accepted: " .. table.concat(event.accepted_guests, ", ") .. "]"
	end
	return text
end

local function calendar_view_summary(cal)
	if not cal then return "opening calendar" end
	local parts = { `{cal.mode or "month"} view for {cal.title or ""}` }
	if cal.today then table.insert(parts, `today {cal.today}`) end
	if cal.anchor then table.insert(parts, `anchor {cal.anchor}`) end
	if cal.folder then
		local name = if cal.selected and cal.selected.name then cal.selected.name else "Calendar folder"
		table.insert(parts, `source {name} (read-only folder)`)
	elseif cal.selected then
		table.insert(parts, `calendar {cal.selected.name} ({cal.account or ""})`)
	elseif cal.account and cal.account ~= "" then
		table.insert(parts, `account {cal.account}`)
	end
	local names = {}
	for _, c in cal.calendars or {} do
		if c.name then table.insert(names, c.name) end
	end
	if #names > 1 then table.insert(parts, "available calendars: " .. table.concat(names, ", ")) end
	return table.concat(parts, "; ")
end

local function calendar_events_summary(cal)
	if not cal then return "none" end
	if cal.mode == "year" then
		local busy = {}
		for _, month in cal.months or {} do
			local total = 0
			for _, week in month.weeks or {} do
				for _, day in week do
					if not day.outside then total += day.count or 0 end
				end
			end
			if total > 0 then table.insert(busy, `{month.name} ({total})`) end
		end
		if #busy == 0 then return `none in {cal.title or "this year"}` end
		return table.concat(busy, ", ") .. " (use app_state or app_action calendar_jump for event details)"
	end
	local events = cal.events or {}
	if #events == 0 then return "none in this period" end
	local items = {}
	local limit = math.min(#events, 40)
	for i = 1, limit do
		table.insert(items, format_event(events[i]))
	end
	local summary = table.concat(items, "; ")
	if #events > limit then
		summary ..= `; (+{#events - limit} more, use app_state for full list)`
	end
	return summary
end

local function mail_view(mail)
	local checked = {}
	for _, row in mail.rows or {} do
		if row.checked then table.insert(checked, tostring(row.id)) end
	end
	table.sort(checked)
	local parts = {}
	if mail.related and mail.related.anchor then
		local tool = if mail.related_thread then "thread" else "correspondence"
		table.insert(parts, `{tool} pane pinned to message {mail.related.anchor.id} (use {tool} with this ID for history, or app_state for the displayed page)`)
	end
	if #checked > 0 then table.insert(parts, "checked messages " .. table.concat(checked, ", ")) end
	if mail.unified_inbox then table.insert(parts, "Inbox across all accounts") end
	for _, mailbox in mail.mailboxes or {} do
		if mailbox.id == mail.mailbox then
			table.insert(parts, `folder {mailbox.name} (id {mailbox.id}, {mailbox.account})`)
		end
	end
	if mail.search and mail.search ~= "" then table.insert(parts, `search {mail.search}`) end
	return if #parts > 0 then table.concat(parts, "; ") else "none"
end

-- Read only Moonmail fields in the frame, never text from the visible prompt.
local function frame_field(text, label)
	local frame = string.match(text, "^<app%-context>\n(.-)\n</app%-context>\n\n")
	if frame then
		return string.match("\n" .. frame .. "\n", "\n(" .. label .. ": [^\n]*)\n")
	end
	return nil
end

local function needs_field(transcript, label, current)
	if not transcript then return true end
	-- A queued update can still be removed. Omit the field only if it is
	-- already established and no queued prompt could change it.
	for _, queued in transcript.queued or {} do
		local prior = frame_field(queued.text, label)
		if (prior and prior ~= current) or string.sub(queued.text, 1, 3) == "…" then return true end
	end
	local entries = transcript.entries or {}
	for index = #entries, 1, -1 do
		local entry = entries[index].kind
		if entry.type == "user" then
			local prior = frame_field(entry.text, label)
			if prior then return prior ~= current end
			-- Moonframe keeps the tail of long prompts, which may hide a frame.
			if string.sub(entry.text, 1, 3) == "…" then break end
		end
	end
	return true
end

local function current_transcript(chats, id)
	for _, chat in chats or {} do
		if chat.id == id then return chat.transcript end
	end
	return nil
end

local function needs_mail_active_view(transcript)
	if not transcript then return false end
	local current = field("Active view", "mail")
	for _, queued in transcript.queued or {} do
		local prior = frame_field(queued.text, "Active view")
		if prior and prior ~= current then return true end
	end
	local entries = transcript.entries or {}
	for index = #entries, 1, -1 do
		local entry = entries[index].kind
		if entry.type == "user" then
			local prior = frame_field(entry.text, "Active view")
			if prior then return prior ~= current end
			if string.sub(entry.text, 1, 3) == "…" then break end
		end
	end
	return false
end

local function context(state, mail, cal, transcript)
	local parts = {}
	if state.pane == "calendars" then
		local active = field("Active view", "calendar")
		local view = field("Calendar view", calendar_view_summary(cal))
		local event = selected_calendar_event(cal, state.calendar_event)
		local chosen = field("Selected event", if event then format_event(event) else "none")
		local events = field("Calendar events", calendar_events_summary(cal))
		if needs_field(transcript, "Active view", active) then table.insert(parts, active) end
		if needs_field(transcript, "Calendar view", view) then table.insert(parts, view) end
		if needs_field(transcript, "Selected event", chosen) then table.insert(parts, chosen) end
		if needs_field(transcript, "Calendar events", events) then table.insert(parts, events) end
		return if #parts > 0 then table.concat(parts, "\n") else nil
	end
	if needs_mail_active_view(transcript) then
		table.insert(parts, field("Active view", "mail"))
	end
	local selected = mail.selected and mail.selected.summary
	local message = field("Open email", if selected
		then `message {selected.id} “{selected.subject}” from {selected.sender} <{selected.address}>`
		else "none")
	local view = field("Mail view", mail_view(mail))
	if needs_field(transcript, "Open email", message) then table.insert(parts, message) end
	if needs_field(transcript, "Mail view", view) then table.insert(parts, view) end
	return if #parts > 0 then table.concat(parts, "\n") else nil
end

-- A send the agent asked for: Moonmail sends only when the user presses
-- Send, which names the digest of exactly what this card shows.
local function approval_view(ask, layout)
	local lines = {
		ui.row { gap = "small", align = "center",
			ui.icon { name = "send", size = "small", tone = "warning" },
			ui.text { "Send this message?", weight = "semibold" },
		},
		ui.text { "From: " .. (ask.from or ""), class = "agent-hint", truncate = true },
		ui.text { "To: " .. (ask.to or ""), class = "agent-hint", truncate = true },
	}
	if ask.cc and ask.cc ~= "" then table.insert(lines, ui.text { "Cc: " .. ask.cc, class = "agent-hint", truncate = true }) end
	if ask.bcc and ask.bcc ~= "" then table.insert(lines, ui.text { "Bcc: " .. ask.bcc, class = "agent-hint", truncate = true }) end
	table.insert(lines, ui.text { if ask.subject ~= "" then ask.subject else "(no subject)", weight = "medium", wrap = true })
	-- Every attached file, so nothing leaves unseen.
	for _, file in ask.files or {} do
		local size = if file.bytes >= 1048576 then string.format("%.1f MB", file.bytes / 1048576)
			else string.format("%d KB", math.ceil(file.bytes / 1024))
		table.insert(lines, ui.row { gap = "small", align = "center",
			ui.icon { name = "paperclip", size = "small", tone = "warning" },
			ui.text { file.name, weight = "medium", truncate = true },
			ui.text { size, class = "agent-hint" },
		})
	end
	table.insert(lines, ui.text { (ask.body or "") .. (if ask.truncated then "\n…" else ""), class = "agent-approval-body", wrap = true, lines = 10 })
	table.insert(lines, ui.row { gap = "small", align = "center",
		layout_button { layout = layout, compact = true, label = "Review", variant = "ghost", tooltip = "Open it in the composer", msg = { action = "draft_open", id = ask.draft }, to = "provider:mail" },
		ui.spacer {},
		layout_button { layout = layout, compact = true, label = "Deny", variant = "danger", msg = { action = "agent_request", id = ask.id, decision = "deny" }, to = "provider:mail" },
		layout_button { layout = layout, compact = true, label = "Send", variant = "primary", msg = { action = "agent_request", id = ask.id, decision = "approve", digest = ask.digest, key = ask.key }, to = "provider:mail" },
	})
	return ui.column { class = "agent-approval", table.unpack(lines) }
end

local function activity_view(activity)
	local rows = {}
	for index = #activity, 1, -1 do
		local entry = activity[index]
		local icon = if not entry.ok then "circle-x" elseif entry.writes then "pencil" else "eye"
		local tone = if not entry.ok then "danger" elseif entry.writes then "accent" else "muted"
		table.insert(rows, ui.row { gap = "small", align = "start", class = "agent-log-row",
			ui.icon { name = icon, size = "small", tone = tone },
			ui.column { gap = "none", grow = true,
				ui.text { entry.summary or "", size = "small", wrap = true, lines = 3 },
				ui.text { `{entry.tool} · {entry.source}`, class = "agent-hint" },
			},
		})
	end
	if #rows == 0 then
		return ui.text { "No agent has used Moonmail's tools yet.", class = "agent-hint", wrap = true }
	end
	return ui.column { gap = "small", table.unpack(rows) }
end

local function prompt_view(transcript, guide, chat_id)
	local rows = {}
	local entries = if transcript then transcript.entries or {} else {}
	for index = #entries, 1, -1 do
		local entry = entries[index].kind
		if entry.type == "user" then
			table.insert(rows, ui.text { if #rows == 0 then "Last sent prompt" else "Earlier sent prompt", weight = "semibold" })
			table.insert(rows, ui.text { entry.text, wrap = true })
			if (entry.files or 0) > 0 then
				table.insert(rows, ui.text { `Attached files: {entry.files}`, class = "agent-hint" })
			end
		end
	end
	if #rows == 0 then
		local hint = if chat_id and not transcript then "Waiting for the conversation transcript…"
			elseif transcript and (transcript.hidden or 0) > 0 then "No sent prompt in the recent transcript."
			else "No prompt sent yet."
		table.insert(rows, ui.text { hint, class = "agent-hint" })
	elseif (transcript.hidden or 0) > 0 then
		table.insert(rows, ui.text { "Older transcript entries are unavailable.", class = "agent-hint" })
	end
	table.insert(rows, ui.text { "Moonmail workspace instructions", weight = "semibold" })
	table.insert(rows, ui.markdown { text = guide or "Loading instructions…" })
	return ui.column { grow = true, scroll = true, padding = "large", gap = "small", table.unpack(rows) }
end

return mod {
	title = "Assistant",
	styles = {
		[".agent-panel"] = { background = "background" },
		[".agent-bar"] = { padding = { 0, 6, 0, 12 }, border = "bottom", border_color = "border" },
		[".agent-approval"] = { gap = 6, padding = 12, radius = 10, border = true, border_color = "warning/60", background = "warning/10" },
		[".agent-approval-body"] = { size = "small", padding = { 6, 8 }, radius = 6, background = "background" },
		[".agent-log-row"] = { padding = { 4, 0 }, border = "bottom", border_color = "border" },
		[".agent-hint"] = { size = "small", color = "muted-foreground" },
	},

	init = function(previous)
		local state = previous or {}
		if type(state.generation) ~= "number" then state.generation = 1 end
		state.text_size = math.clamp(tonumber(state.text_size) or DEFAULT_TEXT_SIZE, MIN_TEXT_SIZE, MAX_TEXT_SIZE)
		return state
	end,

	update = function(state, msg)
		if msg == "new" then
			-- A new component instance starts a new chat on its first prompt.
			state.chat = nil
			state.generation += 1
			state.page = nil
		elseif msg == "larger" then
			state.text_size = math.min(MAX_TEXT_SIZE, state.text_size + 1)
		elseif msg == "smaller" then
			state.text_size = math.max(MIN_TEXT_SIZE, state.text_size - 1)
		elseif msg == "log" or msg == "prompt" then
			state.page = if state.page == msg then nil else msg
			if state.page == "prompt" then
				return state, { { to = "provider:mail", msg = "agent_instructions" } }
			end
		elseif type(msg) == "table" and type(msg.shell_context) == "table" then
			state.pane = msg.shell_context.pane
			state.calendar_event = msg.shell_context.calendar_event
		elseif type(msg) == "table" and type(msg.instructions) == "string" then
			state.instructions = msg.instructions
		elseif type(msg) == "table" and msg.msg == "chat-started" and msg.generation == state.generation then
			state.chat = msg.chat
		elseif type(msg) == "table" and msg.msg == "link" and type(msg.url) == "string" then
			return state, { { to = "app:open", msg = msg.url } }
		end
		return state
	end,

	view = function(state, app)
		local mail = app.mail or {}
		local layout = (mail.preferences or {}).layout or "mail"
		local approvals = {}
		for _, ask in (mail.agent and mail.agent.approvals) or {} do
			table.insert(approvals, approval_view(ask, layout))
		end
		local transcript = current_transcript(app.chat and app.chat.chats, state.chat)
		local body
		if state.page == "prompt" then
			body = prompt_view(transcript, state.instructions, state.chat)
		elseif state.page == "log" then
			body = ui.column { grow = true, scroll = true, gap = "small", padding = "large",
				ui.text { "Every Moonmail tool an agent called, newest first.", class = "agent-hint" },
				activity_view((mail.agent and mail.agent.activity) or {}),
			}
		elseif not (mail.agent and mail.agent.dir) then
			body = ui.column { grow = true, padding = "large",
				ui.text { "The assistant's folder is not ready; see the status bar.", class = "agent-hint", wrap = true },
			}
		else
			local on_calendar = state.pane == "calendars"
			local cal = (app.calendar and app.calendar.view) or mail.calendar
			body = agent_chat {
				id = `mail-assistant-{state.generation}`,
				chat = state.chat,
				cwd = mail.agent.dir,
				context = context(state, mail, cal, transcript),
				title = if on_calendar then "Ask about your calendar" else "Ask about your mail",
				placeholder = if on_calendar then "Ask about your calendar…" else "Ask about your mail…",
				suggestions = if on_calendar then CALENDAR_SUGGESTIONS else MAIL_SUGGESTIONS,
				started = { msg = "chat-started", generation = state.generation },
				link = "link",
			}
		end
		return ui.column { grow = true, gap = "none", class = "agent-panel",
			ui.row { class = "agent-bar", height = 38, shrink = false, align = "center", gap = "small",
				ui.icon { name = "bot", size = "small" },
				ui.text { if state.page == "prompt" then "Sent prompts" elseif state.page == "log" then "Agent activity" else "Assistant", weight = "semibold" },
				ui.spacer {},
				layout_button { layout = layout, compact = true, label = "New chat", variant = "default", tooltip = "Start a new conversation", msg = "new" },
			},
			ui.row { class = "agent-bar", height = 34, shrink = false, align = "center", gap = "small",
				not state.page and layout_button { layout = layout, compact = true, label = "A−", variant = "ghost", tooltip = "Decrease conversation text size", disabled = state.text_size <= MIN_TEXT_SIZE, msg = "smaller" },
				not state.page and layout_button { layout = layout, compact = true, label = "A+", variant = "ghost", tooltip = "Increase conversation text size", disabled = state.text_size >= MAX_TEXT_SIZE, msg = "larger" },
				layout_button {
					layout = layout, compact = true,
					label = if state.page == "prompt" then "Back to chat" else "Prompt",
					variant = "ghost", on = state.page == "prompt",
					tooltip = if state.page == "prompt" then "Back to conversation" else "Show prompts sent in this conversation",
					msg = "prompt",
				},
				layout_button { layout = layout, compact = true, icon = "list", variant = "ghost", on = state.page == "log", tooltip = "Agent activity log", msg = "log" },
			},
			#approvals > 0 and ui.column { gap = "small", padding = "normal", shrink = false, table.unpack(approvals) },
			ui.column { grow = true, gap = "none", style = if state.page then nil else { font_size = state.text_size }, body },
		}
	end,
}
