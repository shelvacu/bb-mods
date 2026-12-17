local function L(...)
	local t = {}
	for i = 1, select("#", ...) do t[#t + 1] = tostring((select(i, ...))) end
	print("[BOT] " .. table.concat(t, " "))
	io.stdout:flush()
end
local function playedHash()
	local d = love.filesystem.read("savedata/playedlevels.json") or ""
	return love.data.encode("string", "hex", love.data.hash("string", "md5", d))
end

local LEVEL = os.getenv("BOT_LEVEL") or "Mods/aaa-bot/level/"
local VARIANT = os.getenv("BOT_VARIANT") or "test"
local phase, frame, phaseFrame = "boot", 0, 0
local function setPhase(p) phase = p; phaseFrame = 0; L("phase", p) end
local lastClick = 0
-- pause at this beat, resume 150 frames later
local PAUSE = tonumber(os.getenv("BOT_PAUSE") or "")
local paused, pressNext
-- "quit" (pause, then Quit in the menu) or "restart" (restart key, then quit the new play) at this beat
local END, END_BEAT = os.getenv("BOT_END"), tonumber(os.getenv("BOT_END_BEAT") or "20")
local ended, watchPath

-- fades the song to 0 over 40 beats from this beat, like Damoclism's death
local SONGFADE = tonumber(os.getenv("BOT_SONGFADE") or "")
if SONGFADE then
	local baseGsUpdate = Gamestate.update
	function Gamestate:update(dt)
		baseGsUpdate(self, dt)
		if self == cs and cs.name == "Game" and cs.source and cs.cBeat and cs.cBeat >= SONGFADE then
			cs.source:setVolume(math.max(0, 0.7 * (1 - (cs.cBeat - SONGFADE) / 40)))
		end
	end
end
local rng = love.math.newRandomGenerator(1234)

-- LadybugManager.gamerMode is `isLevelPassed(...) or cs.isEditor`; nil makes setBoolean events on it error
local bsLoad = bs.load
function bs.load(name, ...)
	local st = bsLoad(name, ...)
	if name == "Game" and st.isEditor == nil then
		st.isEditor = false
	end
	return st
end
local KEYS = os.getenv("BOT_KEYS") == "1"
local VISIT = os.getenv("BOT_VISIT") == "1"
local WATCHFRAMES = tonumber(os.getenv("BOT_WATCHFRAMES") or "300")
local MENU_KEYS = { "menu_left", "menu_right", "menu_up", "menu_down" }


-- plays every variant of every level under levels/ for BOT_ALLFRAMES frames each;
-- bot-all-next in the save dir is the index to resume from after a crash
local ALL = os.getenv("BOT_ALL") == "1"
local ALLFRAMES = tonumber(os.getenv("BOT_ALLFRAMES") or "300")
local allList, allIdx = {}, nil
if ALL then
	local function scan(dir)
		for _, f in ipairs(love.filesystem.getDirectoryItems(dir)) do
			local d = dir .. f .. "/"
			if love.filesystem.getInfo(d .. "manifest.json") then
				for _, v in ipairs(dpf.loadJson(d .. "manifest.json").variants or {}) do
					allList[#allList + 1] = { dir = d, variant = v }
				end
			elseif love.filesystem.getInfo(d, "directory") then
				scan(d)
			end
		end
	end
	scan("levels/")
	local function crash(msg)
		L("CRASH", allIdx, allList[allIdx] and allList[allIdx].dir, allList[allIdx] and allList[allIdx].variant.name, msg)
		print(debug.traceback())
		io.stdout:flush()
		os.exit(3)
	end
	-- re-set every frame: BBP and the game install their own
	ALL_crash = crash
end

-- logs a hash of this level canvas after each draw with a new cBeat
local HASHCANVAS = os.getenv("BOT_HASHCANVAS")
if HASHCANVAS then
	local bucket
	local baseDraw = love.draw
	function love.draw()
		baseDraw()
		local c = cs.name == "Game" and cs.vfx and cs.vfx.canvas and cs.vfx.canvas[HASHCANVAS]
		local b = c and cs.cBeat
		if b and b ~= bucket then
			bucket = b
			local d = c.c:newImageData():getString()
			local ds = os.getenv("BOT_DECOSHADER") and cs.vfx.decoShaders[os.getenv("BOT_DECOSHADER")]
			L("canvas", phase, string.format("%.6f", cs.cBeat), ds and string.format("t=%.17g em.paused=%s", ds.time, tostring(em.paused)) or "",
				#d <= 256 and love.data.encode("string", "hex", d)
				or love.data.encode("string", "hex", love.data.hash("string", "md5", d)))
		end
	end
end

local function aim()
	local best
	for _, v in ipairs(entities) do
		if v.hb and v.endAngle and v.hb >= cs.cBeat - 0.1 and (not best or v.hb < best.hb) then best = v end
	end
	local a = best and (best.endAngle + (cs.objectRotation or 0)) or (cs.cBeat * 40)
	a = a + (rng:random() - 0.5) * 50
	local gx = project.res.cx + 80 * math.sin(math.rad(a))
	local gy = project.res.cy - 80 * math.cos(math.rad(a))
	love.mouse.setPosition(shuv.xoffset + gx * shuv.scale, shuv.yoffset + gy * shuv.scale)
	for _, t in ipairs(cs.taps or {}) do
		if not t.hit and math.abs(t.beat - cs.cBeat) < 0.08 and love.timer.getTime() - lastClick > 0.12 then
			lastClick = love.timer.getTime()
			if rng:random() < 0.8 then os.execute("xdotool click 1 &") end
			break
		end
	end
end

local function result(tag)
	local p = ShellyReplay.player
	local g = p.state
	local r = p.header.result or {}
	L(tag, "replay misses", g.misses, "barelies", g.barelies, "hits", g.hits, "maxCombo", g.maxCombo,
		"| orig", r.misses, r.barelies, r.hits, r.maxCombo, "| desync", p.desync, "pos", p.pos, "total", p.total, "| env", tostring(p.envDiff))
end


local base = love.update
function love.update(d)
	frame = frame + 1
	phaseFrame = phaseFrame + 1
	-- keys don't reach the window without a WM
	local press = pressNext
	pressNext = nil
	if press then
		maininput.pressed = function(_, name) return name == press end
	end
	base(d)
	if press then maininput.pressed = nil end
	local R = ShellyReplay
	local p = R.player
	if ALL and love.errorhandler ~= ALL_crash then love.errorhandler = ALL_crash end
	if ALL and phase == "all" and cs.name == "Error" then
		local it = allList[allIdx]
		L("ERROR", allIdx, it.dir, it.variant.name, cs.errorMessage)
		setPhase("allNext")
	elseif cs.name == "Error" then
		L("game hit an error, quitting")
		love.event.quit()
		return
	end
	if phase == "boot" and frame == 120 then
		-- "key=value ...": ShellyMod.config overrides
		for k, v in (os.getenv("BOT_CONFIG") or ""):gmatch("(%w+)=(%w+)") do
			ShellyMod.config[k] = v == "true" or (v ~= "false" and (tonumber(v) or v))
			L("config", k, tostring(ShellyMod.config[k]))
		end
		local w, h, flags = love.window.getMode()
		L("window", w, h, "dpiscale", love.graphics.getDPIScale(), "usedpiscale", tostring(flags.usedpiscale),
			"pixels", love.graphics.getPixelDimensions())
	end
	if phase == "boot" and frame > 120 and VISIT then
		savedata.seenIntroPopups = true
		savedata.seenEditorWarning = true
		love.filesystem.createDirectory("Custom Levels/bot")
		for _, f in ipairs(love.filesystem.getDirectoryItems(LEVEL)) do
			love.filesystem.write("Custom Levels/bot/" .. f, love.filesystem.read(LEVEL .. f))
		end
		local mm = cs.menuMusicManager or em.init("MenuMusicManager")
		mm:clearOnBeatHooks()
		if cs.leave then cs:leave() end
		cs = bs.load("SongSelect")
		cs.menuMusicManager = mm
		cs.topDirectory = "Custom Levels/"
		cs.allowEditor = true
		cs:init()
		for _, it in ipairs(cs.menuItems) do
			if it.isLevel then
				ShellyMod.mapNotes.set(it, "bot note")
				L("noted", it.filename)
			end
		end
		setPhase("visitSongSelect")
	elseif phase == "visitSongSelect" then
		if phaseFrame % 40 == 0 then pressNext = MENU_KEYS[rng:random(#MENU_KEYS)] end
		if phaseFrame == 400 then
			for _, it in ipairs(cs.menuItems) do
				if it.isLevel then
					cs:editLevel(it.filename)
					break
				end
			end
			setPhase("visitEditor")
		end
	elseif phase == "visitEditor" and phaseFrame == 400 then
		L("visited", cs.name, "level", cs.level ~= nil)
		love.event.quit()
	elseif (phase == "boot" and frame > 120 and ALL) or phase == "allNext" then
		savedata.seenIntroPopups = true
		if allIdx then
			allIdx = allIdx + 1
		else
			allIdx = tonumber(love.filesystem.read("bot-all-next") or "") or 1
			L("levels", #allList, "starting at", allIdx)
		end
		if allIdx > #allList then
			love.filesystem.write("bot-all-next", "done")
			L("ALL DONE")
			love.event.quit()
			return
		end
		love.filesystem.write("bot-all-next", tostring(allIdx + 1))
		local it = allList[allIdx]
		local lf = it.dir .. (it.variant.levelFile or "level.json")
		local cf = it.dir .. "chart-" .. it.variant.name .. ".json"
		local fv = (dpf.loadJson(lf) or {}).properties
		if not love.filesystem.getInfo(lf) or (fv and (fv.formatversion or 0) >= 1 and not love.filesystem.getInfo(cf)) then
			L("SKIP", allIdx, it.dir, it.variant.name, "no", lf, "or", cf)
			return
		end
		L("LOAD", allIdx, it.dir, it.variant.name)
		cLevel = it.dir
		returnData = { state = "Menu", vars = {} }
		if cs.leave then cs:leave() end
		if cs.menuMusicManager then cs.menuMusicManager:stop() end
		cs = bs.load("Game")
		cs:init(it.dir, it.variant)
		setPhase("all")
	elseif phase == "all" then
		if cs.name == "Game" and not cs.startPending then
			cs.botStarted = cs.botStarted or phaseFrame
			aim()
			if phaseFrame - cs.botStarted >= ALLFRAMES then
				L("OK", allIdx, "beat", cs.cBeat, "window", love.window.getPosition())
				setPhase("allNext")
			end
		elseif cs.name ~= "Game" then
			L("OK", allIdx, "left to", cs.name)
			setPhase("allNext")
		end
	elseif phase == "boot" and frame > 120 then
		-- the menu's first-launch popup would otherwise sit over everything after a quit
		savedata.seenIntroPopups = true
		if os.getenv("BOT_CURSORMODE") then
			savedata.options.game.cursorMode = os.getenv("BOT_CURSORMODE")
		end
		if os.getenv("BOT_COSTUME") then
			savedata.costumes.currentCostume = os.getenv("BOT_COSTUME")
		end
		cLevel = LEVEL
		returnData = { state = "Menu", vars = {} }
		if cs.leave then cs:leave() end
		if cs.menuMusicManager then cs.menuMusicManager:stop() end
		cs = bs.load("Game")
		local variant
		for _, v in ipairs(dpf.loadJson(LEVEL .. "manifest.json").variants) do
			if v.name == VARIANT then variant = v end
		end
		local fjOk, fj = pcall(require, "shelly-mod.fastjson")
		L("fastjson", fjOk and fj.available)
		cs:init(LEVEL, variant)
		setPhase("play")
	elseif phase == "play" then
		if cs.name == "Game" and not cs.startPending then
			aim()
			if KEYS and not pressNext and frame % 7 == 0 then
				pressNext = MENU_KEYS[rng:random(#MENU_KEYS)]
			end
		end
		if PAUSE and cs.name == "Game" and cs.cBeat and cs.cBeat >= PAUSE and not paused then
			paused = frame
			L("pausing at beat", cs.cBeat)
			pressNext = "pause"
		elseif paused and frame == paused + 150 then
			L("resuming; paused", cs.paused)
			pressNext = "back"
		end
		if END and not ended and cs.name == "Game" and cs.cBeat and cs.cBeat >= END_BEAT then
			ended = frame
			L(END, "at beat", cs.cBeat)
			pressNext = END == "quit" and "pause" or "restart"
		elseif END == "quit" and ended and frame == ended + 60 then
			-- up from Resume wraps to Quit
			pressNext = "menu_up"
		elseif END == "quit" and ended and frame == ended + 90 then
			pressNext = "accept"
		elseif END == "restart" and ended and not watchPath and R.lastSaved then
			watchPath = R.lastSaved
		elseif END == "restart" and watchPath and cs.name == "Game" and not cs.startPending then
			cs:quitLevel()
		end
		if phaseFrame % 600 == 0 and cs.name == "Game" then L("playing beat", cs.cBeat, "misses", cs.misses, "hits", cs.hits) end
		if cs.name == "Results" or (END and ended and cs.name ~= "Game" and R.lastSaved) then
			L(cs.name, "saved", watchPath, R.lastSaved)
			setPhase("toWatch")
		end
	elseif phase == "toWatch" and phaseFrame > 60 then
		if os.getenv("BOT_TAMPER") == "1" then
			love.filesystem.write(LEVEL .. "tamper.txt", "not in the recording")
		end
		-- a finished play is saved after the Results state starts
		local path = os.getenv("BOT_WATCH") or watchPath or R.lastSaved
		R.queue = function() R.watchFile(path) end
		setPhase("watch")
	elseif phase == "watch" and p and p.started then
		if not p.loggedFrames then
			p.loggedFrames = true
			local x0, x1, y0, y1 = math.huge, -math.huge, math.huge, -math.huge
			for _, f in ipairs(p.frames) do
				if f.mx then
					x0, x1, y0, y1 = math.min(x0, f.mx), math.max(x1, f.mx), math.min(y0, f.my), math.max(y1, f.my)
				end
			end
			L("frames", #p.frames, "cursor x", x0, x1, "y", y0, y1)
		end
		if phaseFrame == WATCHFRAMES then
			L("realtime pos", p.pos, "clock", p.clock, "beat", cs.cBeat, "src", cs.source and cs.source:getBeat())
			p:seek(40)
		elseif phaseFrame > WATCHFRAMES and not p.seekTarget and not p.sought40 then
			p.sought40 = true
			L("ff to 40 done pos", p.pos, "beat", cs.cBeat)
			p:seek(10)
		elseif p.sought40 and not p.seekTarget and not p.sought10 and p.started then
			p.sought10 = true
			L("back to 10 done pos", p.pos, "beat", cs.cBeat)
			p:seek(p.total)
		elseif p.sought10 and p.finished and not p.seekTarget then
			result("watch-end")
			local o = R.exportOpts
			o.fps = tonumber(os.getenv("BOT_FPS") or "30")
			o.scale = tonumber(os.getenv("BOT_SCALE") or "1")
			o.interpolate = os.getenv("BOT_INTERP") == "1"
			o.exact = os.getenv("BOT_EXACT") == "1"
			o.resultsLength = tonumber(os.getenv("BOT_RESULTS") or "3")
			L("playedlevels", playedHash())
			-- without imgui, F7 exports straight away
			love.keypressed("f7")
			L("export dialog", tostring(p.exportDialog))
			if p.exportDialog then
				p:startExport(o)
			end
			setPhase("export")
		end
	elseif phase == "export" and p then
		if phaseFrame % 300 == 0 then L("export frame", p.export and p.export.sent, "pos", p.pos) end
		if p.export and p.export.resultsEnd and not p.loggedResults then
			p.loggedResults = true
			L("score screen export from", p.export.resultsStart, "state", cs.name)
		end
		if not p.export then
			L("export done:", R.message, "state", cs.name, "seeking", tostring(p.seekTarget), "playedlevels", playedHash())
			result("export-end")
			love.keypressed("escape")
			setPhase("exit")
		end
	elseif phase == "exit" and phaseFrame > 30 then
		L("after exit state", cs.name, "player", tostring(R.player))
		love.event.quit()
	end
end
