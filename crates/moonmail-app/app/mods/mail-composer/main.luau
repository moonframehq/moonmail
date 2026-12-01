local scramble_view = use "scramble-view"
local composer = use "mail-compose-view"

-- Draft text stays in memory. Moonframe persists the table returned by update.
local bound_draft
-- The decrypted quote of an encrypted reply; never part of persisted state.
local bound_quote

local function same_choices(before, after)
	if #before ~= #after then return false end
	for index, choice in before do
		local other = after[index]
		if choice.account ~= other.account or choice.identity ~= other.identity or choice.label ~= other.label or choice.current ~= other.current then return false end
	end
	return true
end

return mod {
	title = "Message · Moonmail",
	window = { size = { width = 760, height = 680 }, min_size = { width = 620, height = 520 }, titlebar = "hidden", traffic_lights = { x = 20, y = 23 } },
	subscribe = { "provider/mail" },
	init = function() return { cc = false, from_open = false, from_choices = {}, send_options = false } end,
	update = function(state, msg)
		if type(msg) == "table" and msg.bound_draft then
			if not state.window_name then state.cc = msg.bound_draft.cc ~= "" or msg.bound_draft.bcc ~= "" end
			state.window_name = msg.window_name
			state.can_send = msg.can_send
			bound_draft = msg.bound_draft
			bound_quote = msg.quote
			state.draft_id = msg.bound_draft.id
			state.from_choices = msg.choices or {}
			state.draft_protection = msg.protection
			if msg.raise then
				return state, { { to = "app:window", msg = { open = state.window_name } } }
			end
			return state
		elseif type(msg) == "table" and msg.close_window then
			return state, { { to = "app:window", msg = { close = msg.close_window } } }
		elseif msg == "open" then
			state.from_open = false; state.send_options = false
			return state, { { to = "app:window", msg = { open = "mail-composer" } } }
		elseif msg == "close" then return state, { { to = "app:window", msg = { close = state.window_name or "mail-composer" } } }
		elseif msg == "toggle-cc" then state.cc = not state.cc
		elseif msg == "toggle-from" then
			state.from_open = not state.from_open; state.from_index = 1
			for index, choice in state.from_choices do if choice.current then state.from_index = index end end
		elseif msg == "close-from" then state.from_open = false
		elseif msg == "manage-accounts" then
			state.from_open = false
			return state, { { to = "settings", msg = "open-accounts" } }
		elseif msg == "toggle-send" then state.send_options = not state.send_options
		elseif type(msg) == "table" and msg.suggest then
			if msg.suggest == "choose" then
				state.suggest_index = 1
				return state, { { to = "app:edit", msg = msg.edit } }
			elseif msg.suggest == "dismiss" then state.suggest_dismissed = msg.key
			else
				local index = if state.suggest_key == msg.key then state.suggest_index or 1 else 1
				state.suggest_key = msg.key
				state.suggest_index = ((index - 1 + (if msg.suggest == "up" then -1 else 1)) % math.max(msg.count or 1, 1)) + 1
			end
		elseif msg == "save-close" and state.draft_id then
			return state, { { to = "provider:mail", msg = { action = "draft_close", id = state.draft_id } } }
		elseif msg == "send" and state.draft_id and state.can_send then
			return state, { { to = "provider:mail", msg = { action = "queue", id = state.draft_id } } }
		elseif type(msg) == "table" then
			if msg.topic == "provider/mail" then
				local mail = msg.value or {}
				local draft = mail.draft
				if state.window_name then
					state.can_send = not mail.busy and not mail.demo
					if not draft or draft.id ~= state.draft_id then return state end
					state.draft_protection = mail.draft_protection
					bound_draft = draft
					bound_quote = mail.draft_quote
				end
				if not draft or draft.id ~= state.draft_id then
					state.cc = draft ~= nil and (draft.cc ~= "" or draft.bcc ~= ""); state.from_open = false; state.send_options = false
				end
				state.draft_id = if draft then draft.id else nil
				if not same_choices(state.from_choices, mail.from_accounts or {}) then state.from_open = false; state.from_index = nil end
				state.from_choices = mail.from_accounts or {}
				state.can_send = not mail.busy and not mail.demo
			elseif msg.from_step and state.from_open and msg.id == state.draft_id then
				state.from_index = ((state.from_index or 1) - 1 + msg.from_step) % (#state.from_choices + 1) + 1
			elseif msg.from_choose and state.from_open and msg.id == state.draft_id then
				state.from_open = false
				local choice = state.from_choices[state.from_index or 1]
				if choice then return state, { { to = "provider:mail", msg = { action = "draft_account", id = state.draft_id, account = choice.account, identity = choice.identity } } } end
				return state, { { to = "settings", msg = "open-accounts" } }
			elseif msg.attach_draft then
				return state, { { to = "app:pick", msg = { kind = "open", multiple = true, prompt = "Attach files", reply = { action = "draft_attach", id = msg.attach_draft } } } }
			elseif msg.action and not msg.cancelled then
				if msg.action == "draft_identity" or msg.action == "draft_account" then state.from_open = false end
				return state, { { to = "provider:mail", msg = msg } }
			end
		end
	end,
	view = function(state, app)
		local mail = app.mail or {}
		if state.window_name then
			mail = table.clone(mail)
			mail.draft = bound_draft
			mail.draft_quote = bound_quote
			mail.from_accounts = state.from_choices
			local per_draft = bound_draft and bound_draft.protection
			local busy = (mail.draft_protection and mail.draft_protection.busy) or false
			if per_draft then
				mail.draft_protection = table.clone(per_draft)
				mail.draft_protection.busy = busy
			elseif state.draft_protection then
				local copy = table.clone(state.draft_protection)
				copy.busy = busy
				mail.draft_protection = copy
			else
				mail.draft_protection = { sign = false, encrypt = false, busy = busy }
			end
		end
		local window = composer { state = state, mail = mail }
		local content = scramble_view { tree = window, enabled = mail.scrambled }
		if state.window_name then
			return ui.column { grow = true, gap = "none", content,
				ui.row { height = 0, shrink = false, ui.view { name = "composer-lifetime", id = "lifetime" } } }
		end
		return content
	end,
}
