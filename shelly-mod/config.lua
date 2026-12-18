local cfg = mod.config

local function toggle(key, label, tooltip, restart)
	local old = cfg[key]
	cfg[key] = helpers.InputBool(label .. (restart and " (requires restart)" or ""), old)
	if tooltip then
		imgui.SetItemTooltip(tooltip)
	end
	if restart and cfg[key] ~= old then
		bbp.utils.setRestartRequired()
	end
end

imgui.SeparatorText("Replay")
toggle("replay", "Replays", "Record plays, watch them (F6 on the results screen) and export them (F7 while watching).", true)
imgui.BeginDisabled(not cfg.replay)
toggle("replayRecord", "Record plays")
imgui.BeginDisabled(not cfg.replayRecord)
toggle("replaySaveUnfinished", "Also save quit and restarted plays", "Saved with -quit or -restart at the end of the file name.")
imgui.EndDisabled()
toggle("replayShowCursor", "Show cursor in replays and exports")
imgui.TextWrapped("Export options are chosen when exporting (F7 while watching).")
imgui.EndDisabled()

imgui.SeparatorText("Gameplay")
toggle("playHistory", "Play history", "Write a JSON file per finished play into savedata/shelly-play-history/.")
toggle("mapNotes", "Map notes", "Press N in the song select to write a note on the selected level, shown in the list and the song info.")
toggle("crankWindow", "Crank window", "Move the window every frame so Cranky stays put on the desktop. Windowed mode only.")
toggle("ingameFps", "In-game FPS", "Show the framerate under the accuracy/miss counter.")
toggle("escSelectsExit", "Esc selects exit", "On the main menu, back/escape moves the selection to \"exit game\".")
toggle("devLevelSelect", "Dev level select", "Always show the developer level select on the main menu.")

imgui.SeparatorText("Fixes")
toggle("linuxDpi", "Ignore display scaling on Linux", "Draw the game 1:1 in real pixels, as without scaling. Otherwise e.g. 150% scaling renders the game bigger than its window (XWayland) or upscales the whole window (native Wayland).", true)
toggle("costumeDrawStick", "Per-costume paddle handle", "costume.json can set shellyDrawStick to false to hide the paddle handle.")
toggle("decoIdMissing", "Fix decos without ids", "Give decos/textdecos saved with a blank id the id ID_MISSING (once per level), so they render.")
toggle("jsonErrorPaths", "JSON error paths", "json.encode errors say where in the structure the bad value was.")
toggle("caseInsensitivePaths", "Case-insensitive file names", "Find level files whose name differs only in case, like on Windows.", true)
toggle("fastJson", "Fast JSON loading", "Parse JSON (levels, charts, save data) with the native yyjson library.")

imgui.SeparatorText("Editor")
toggle("editorTextDifficulty", "Text variant difficulty", "A chart variant's difficulty can be free text (\"??\", \"EX\").")
toggle("remoteEditor", "Chart editor link", "Lets the separate chart editor app edit the level open in the editor (localhost port 47321).")
toggle("noteRecorder", "Note recorder", "A window in the editor that records notes as you play along with the song.")
