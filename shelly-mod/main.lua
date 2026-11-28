ShellyMod.config = mod.config

local function loadFile(name)
	local chunk = assert(love.filesystem.load(mod.path .. "/" .. name))
	return setfenv(chunk, getfenv(1))()
end

loadFile("features/crank-window.lua")
loadFile("features/editor-text-difficulty.lua")
loadFile("features/esc-selects-exit.lua")
loadFile("features/map-notes.lua")
loadFile("features/note-recorder.lua")
loadFile("features/remote-editor.lua")
if mod.config.replay then
	loadFile("replay/main.lua")
end
