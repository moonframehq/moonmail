-- The capabilities of a default build, for the app folder run from source
-- (live reload). Bundles and other builds embed the copy build.rs writes for
-- their Cargo features instead; src/features.rs tests that the two agree.
local BUILD = { assistant = true, customize = true, helper_tools = true, live_maildir = true, msgvault = true, openpgp = true, app_store = false }
-- `build()` without props is the table; the component gallery passes props and sees a line of text.
local function names(build) local list = {} for name, on in build do if on then table.insert(list, name) end end table.sort(list) return list end
return component { title = "Build capabilities", example = {}, build = function(props) if props == nil then return BUILD end return ui.text { "Built with: " .. table.concat(names(BUILD), ", ") } end }
