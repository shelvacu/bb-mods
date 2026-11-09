-- Loaded from conf.lua, before BBP has read any config. main.lua swaps in
-- BBP's live config table once mods load.
local json = require("lib.json")

local function readJson(path)
	local f = io.open(path, "rb")
	if not f then
		return nil
	end
	local s = f:read("*a")
	f:close()
	local ok, res = pcall(json.decode, s)
	return ok and res or nil
end

-- json.decode reads ShellyMods.config, so set it before decoding; otherwise a
-- thread's first require of this module loops.
local config = {}
ShellyMods = { config = config }

local dir = require("lovely").mod_dir .. "/shelly-mods"
local modJson = readJson(dir .. "/mod.json")
if not modJson then
	print("shelly-mods: couldn't read " .. dir .. "/mod.json; is the mod's folder named something else?")
end
for k, v in pairs(modJson and modJson.config or {}) do
	config[k] = v
end
for k, v in pairs(readJson(dir .. "/config.json") or {}) do
	config[k] = v
end

return ShellyMods
