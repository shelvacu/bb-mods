-- Editor: place notes by playing along. Recording is the editor's own
-- playtest; bound keys drop notes at Cranky's angle. They stay pending,
-- snapped on display, until accepted (one undoable command) or discarded.
local ffi = require("ffi")

local PATH = "savedata/shelly-note-recorder.json"

local POINT_TYPES = { "block", "mine", "side", "inverse" }
local HOLD_TYPES = { "hold", "mineHold", "trace" }
local TYPES = {}
local IS_HOLD = {}
for _, t in ipairs(POINT_TYPES) do TYPES[#TYPES + 1] = t end
for _, t in ipairs(HOLD_TYPES) do
	TYPES[#TYPES + 1] = t
	IS_HOLD[t] = true
end
-- what a long press of a point bind becomes
local HOLD_OF = { block = "hold", mine = "mineHold" }

local BEAT_SNAPS = { 0, 1, 2, 3, 4, 6, 8, 12, 16 }
local ANGLE_SNAPS = { 0, 4, 8, 12, 16, 24, 32, 64 }
-- maininput's back/play; they'd stop the playtest
local RESERVED = { escape = true, p = true }

local M = {}
ShellyMod.noteRecorder = M

local settings
local function load()
	if not settings then
		local s = love.filesystem.read(PATH)
		local ok, res = pcall(json.decode, s or "")
		settings = ok and type(res) == "table" and res or {}
		if type(settings.binds) ~= "table" then
			settings.binds = {
				{ key = "a", type = "block" },
				{ key = "s", type = "block" },
				{ key = "d", type = "block" },
				{ key = "f", type = "block" },
				{ key = "r", type = "hold" },
			}
		end
		settings.speed = tonumber(settings.speed) or 0.5
		settings.longPress = settings.longPress ~= false
		settings.holdThreshold = tonumber(settings.holdThreshold) or 0.5
		settings.lookahead = settings.lookahead == true
		settings.lookaheadBeats = tonumber(settings.lookaheadBeats) or 4
		settings.lookaheadVolume = tonumber(settings.lookaheadVolume) or 1
		settings.lookaheadLeft = settings.lookaheadLeft == true
	end
	return settings
end

local function save()
	dpf.saveJson(PATH, settings)
end

local function bindFor(key)
	for _, b in ipairs(load().binds) do
		if b.key == key then
			return b
		end
	end
end

local function enabled()
	return ShellyMod.config.noteRecorder and cs and cs.name == "Editor"
end

-- Recording ------------------------------------------------------------------

-- { prevRate, notes, open = {key -> note}, queue, unwrapped, lastAngle, flashes }
local rec
-- { level, notes, beatSnap, angleSnap, shiftMs }
local pending
local listening -- index of the bind waiting for a key, or "new"
local saveSoon, setting

local function wrap180(d)
	return (d + 180) % 360 - 180
end

-- level.bpm is left scaled by the last play's rateMod
local function songBpm(st)
	for _, e in ipairs(st.level.events) do
		if e.type == "play" and tonumber(e.bpm) then
			return e.bpm
		end
	end
	return st.level.bpm or 100
end

local function nowBeat(st)
	return st.cBeat - st.gm:msToBeat(savedata.options.game.inputOffset)
end

local function snapIndexOf(list, value)
	for i, v in ipairs(list) do
		if v == value then
			return i
		end
	end
	return -1
end

local function startRecording(st)
	local s = load()
	rec = {
		prevRate = st.rateMod,
		notes = {},
		open = {},
		queue = {},
		flashes = {},
	}
	st.rateMod = s.speed
	-- as the editor's own "play level from editorBeat"
	st.startBeat = st.editorBeat + st.offset - 1
	st:playLevel()
end

local function closeNote(note, beat)
	note.endTime = math.max(beat, note.time)
	note.angle2 = note.angle2 or note.angle
end

-- A long-pressed point note is a hold past the threshold, decided at display time.
local function isLong(n)
	local s = load()
	return n.holdAs and s.longPress and n.lastTime - n.time >= s.holdThreshold
end

local function noteType(n)
	return isLong(n) and n.holdAs or n.type
end

local function finishRecording(st)
	local r = rec
	rec = nil
	st.rateMod = r.prevRate
	for _, n in pairs(r.open) do
		closeNote(n, n.lastTime)
	end
	if #r.notes == 0 then
		return
	end
	if pending and pending.level == st.level then
		for _, n in ipairs(r.notes) do
			pending.notes[#pending.notes + 1] = n
		end
	else
		pending = {
			level = st.level,
			notes = r.notes,
			beatSnap = st.beatSnap == 0 and 0 or st:getBeatSnapValue(),
			angleSnap = st.angleSnap == 0 and 0 or st:getAngleSnapValue(),
			shiftMs = 0,
		}
	end
	table.sort(pending.notes, function(a, b) return a.time < b.time end)
end

local function updateRecording(st)
	if st.editMode then
		finishRecording(st)
		return
	end
	local angle = st.p.angle
	if rec.unwrapped then
		rec.unwrapped = rec.unwrapped + wrap180(angle - rec.lastAngle)
	else
		rec.unwrapped = angle % 360
	end
	rec.lastAngle = angle
	local beat = nowBeat(st)
	for _, n in pairs(rec.open) do
		n.lastTime = beat
		n.angle2 = n.angle + (rec.unwrapped - n.startUnwrapped)
	end
	for _, ev in ipairs(rec.queue) do
		if ev.down then
			local note = { type = ev.type, time = beat, angle = rec.unwrapped % 360 }
			rec.notes[#rec.notes + 1] = note
			if IS_HOLD[ev.type] or HOLD_OF[ev.type] then
				note.holdAs = HOLD_OF[ev.type]
				note.startUnwrapped = rec.unwrapped
				note.lastTime = beat
				rec.open[ev.key] = note
			end
			rec.flashes[#rec.flashes + 1] = { angle = note.angle, t = love.timer.getTime() }
		else
			local note = rec.open[ev.key]
			if note then
				rec.open[ev.key] = nil
				note.lastTime = beat
				closeNote(note, beat)
			end
		end
	end
	rec.queue = {}
end

-- Pending notes -> events ---------------------------------------------------

local function snapTo(x, step)
	if step == 0 then
		return x
	end
	return math.floor(x * step + 0.5) / step
end

local function snapAngle(a, divisions)
	if divisions == 0 then
		return a
	end
	local step = 360 / divisions
	return math.floor(a / step + 0.5) * step
end

-- Returns the events and how many duplicates were merged away.
local function pendingEvents(st)
	local p = pending
	local shift = p.shiftMs / 60000 * songBpm(st)
	local out, seen, merged = {}, {}, 0
	for _, n in ipairs(p.notes) do
		local e = { type = noteType(n), time = snapTo(n.time + shift, p.beatSnap) }
		local a1 = snapAngle(n.angle, p.angleSnap)
		local wrap = math.floor(a1 / 360) * 360
		e.angle = a1 - wrap
		if IS_HOLD[e.type] then
			local endTime = snapTo(n.endTime + shift, p.beatSnap)
			if endTime <= e.time and n.endTime > n.time and p.beatSnap ~= 0 then
				endTime = e.time + 1 / p.beatSnap
			end
			e.duration = math.max(endTime - e.time, 0)
			e.angle2 = snapAngle(n.angle2, p.angleSnap) - wrap
		end
		local id = table.concat({ e.type, e.time, e.angle, e.duration or "", e.angle2 or "" }, "|")
		if seen[id] then
			merged = merged + 1
		else
			seen[id] = true
			out[#out + 1] = e
		end
	end
	return out, merged
end

local function accept(st)
	local events = pendingEvents(st)
	pending = nil
	if #events == 0 then
		return
	end
	st.cmd:startGroup()
	st.cmd:executeNew(cmd.CreateMultiple, events)
	st.cmd:endGroup("Record " .. #events .. " notes")
	st.unsavedChanges = true
	st:updateBiggestBeat()
	st.p:hurtPulse()
end

-- UI ---------------------------------------------------------------------------

local function snapCombo(label, list, value, fmt)
	local idx = snapIndexOf(list, value)
	local preview = idx == -1 and "custom" or fmt(value)
	if imgui.BeginCombo(label, preview) then
		for _, v in ipairs(list) do
			if imgui.Selectable_Bool(fmt(v), v == value) then
				value = v
			end
		end
		if imgui.Selectable_Bool("custom", idx == -1) and idx ~= -1 then
			value = math.max(value, 1) * 2
		end
		imgui.EndCombo()
	end
	if snapIndexOf(list, value) == -1 then
		imgui.SameLine()
		imgui.SetNextItemWidth(80)
		value = math.max(helpers.InputInt("##" .. label, value), 1)
	end
	return value
end

local function beatFmt(v)
	return v == 0 and "none" or ("1/" .. v)
end

local function angleFmt(v)
	return v == 0 and "none" or (v .. " directions")
end

-- Saves when a widget changed the value.
setting = function(new, old)
	if new ~= old then
		saveSoon = true
	end
	return new
end

local function longPressWidgets(s)
	s.longPress = setting(helpers.InputBool("Long press makes a hold", s.longPress), s.longPress)
	imgui.SetItemTooltip("Holding a block key past the threshold makes a hold; a mine key, a mine hold. Also applies to pending notes.")
	imgui.BeginDisabled(not s.longPress)
	imgui.SetNextItemWidth(110)
	s.holdThreshold = setting(math.max(helpers.InputFloat("Hold threshold (beats)", s.holdThreshold, 0.125), 0), s.holdThreshold)
	imgui.SetItemTooltip("Song beats, so it scales with the recording speed. Compared before snapping.")
	imgui.EndDisabled()
end

local function drawWindow(st)
	local s = load()
	helpers.SetNextWindowPos(10, 280, "ImGuiCond_FirstUseEver")
	helpers.SetNextWindowSize(290, 330, "ImGuiCond_FirstUseEver")
	imgui.Begin("Note recorder")

	imgui.SetNextItemWidth(150)
	local speed = helpers.SliderFloat("Speed##recspeed", s.speed, 0.1, 2, "%.2fx")
	speed = math.floor(speed * 20 + 0.5) / 20
	if speed ~= s.speed then
		s.speed = math.max(speed, 0.1)
		save()
	end
	if imgui.Button("Record from editor beat") then
		startRecording(st)
	end
	imgui.SetItemTooltip("Plays from the editor beat; Esc or P stops. Pending notes play along, and new ones join them.")

	if pending then
		local events, merged = pendingEvents(st)
		imgui.SeparatorText("Pending")
		imgui.Text(#events .. " notes" .. (merged > 0 and (" (" .. merged .. " duplicates merged)") or ""))
		imgui.SetNextItemWidth(110)
		pending.beatSnap = snapCombo("Beat snap", BEAT_SNAPS, pending.beatSnap, beatFmt)
		imgui.SetNextItemWidth(110)
		pending.angleSnap = snapCombo("Angle snap", ANGLE_SNAPS, pending.angleSnap, angleFmt)
		imgui.SetNextItemWidth(110)
		pending.shiftMs = helpers.InputFloat("Shift (ms)", pending.shiftMs, 5)
		imgui.SetItemTooltip("Moves every pending note later (or earlier, negative), before snapping.")
		longPressWidgets(s)
		if imgui.Button("Playtest") then
			st.startBeat = st.editorBeat + st.offset - 1
			st:playLevel()
		end
		imgui.SetItemTooltip("From the editor beat, at the editor's playback speed. P works too; pending notes are in every playtest.")
		imgui.SameLine()
		if imgui.Button("Accept") then
			accept(st)
		end
		imgui.SameLine()
		if imgui.Button("Discard") then
			pending = nil
		end
	end
	imgui.SeparatorText("Lookahead")
	s.lookahead = setting(helpers.InputBool("Hear the song ahead in one ear", s.lookahead), s.lookahead)
	imgui.SetItemTooltip("While recording, one ear plays the song now and the other plays it ahead. Both are mixed down to mono.")
	imgui.BeginDisabled(not s.lookahead)
	imgui.SetNextItemWidth(110)
	s.lookaheadBeats = setting(math.max(helpers.InputFloat("Beats ahead", s.lookaheadBeats, 1), 0), s.lookaheadBeats)
	imgui.SetNextItemWidth(110)
	if imgui.BeginCombo("Ahead ear", s.lookaheadLeft and "left" or "right") then
		if imgui.Selectable_Bool("left", s.lookaheadLeft) then s.lookaheadLeft = setting(true, s.lookaheadLeft) end
		if imgui.Selectable_Bool("right", not s.lookaheadLeft) then s.lookaheadLeft = setting(false, s.lookaheadLeft) end
		imgui.EndCombo()
	end
	imgui.SetNextItemWidth(110)
	s.lookaheadVolume = setting(helpers.SliderFloat("Ahead volume", s.lookaheadVolume, 0, 1, "%.2f"), s.lookaheadVolume)
	imgui.EndDisabled()

	imgui.SeparatorText("Keys")
	local remove
	for i, b in ipairs(s.binds) do
		imgui.PushID_Int(i)
		if imgui.Button(listening == i and "press a key..." or b.key, imgui.ImVec2_Float(110, 0)) then
			listening = i
		end
		imgui.SameLine()
		imgui.SetNextItemWidth(100)
		if imgui.BeginCombo("##type", b.type) then
			for _, t in ipairs(TYPES) do
				if imgui.Selectable_Bool(t, t == b.type) then
					b.type = t
					save()
				end
			end
			imgui.EndCombo()
		end
		imgui.SameLine()
		if imgui.SmallButton("x") then
			remove = i
		end
		imgui.PopID()
	end
	if remove then
		table.remove(s.binds, remove)
		listening = nil
		save()
	end
	if imgui.Button(listening == "new" and "press a key..." or "Add key") then
		listening = "new"
	end
	imgui.TextDisabled("Hold types last while the key is held.")
	if not pending then
		longPressWidgets(s)
	end

	imgui.End()
	if saveSoon and not imgui.IsAnyItemActive() then
		saveSoon = false
		save()
	end
end

-- Drawing -------------------------------------------------------------------

local overlay

local function drawTransformed(canvas)
	local c = cs.vfx.canvPos
	love.graphics.draw(canvas, c.x, c.y, math.rad(c.r), c.sx, c.sy, c.ox, c.oy, c.kx, c.ky)
end

local function drawPending(st)
	overlay = overlay or love.graphics.newCanvas(project.res.x, project.res.y)
	love.graphics.push("all")
	love.graphics.origin()
	love.graphics.setCanvas(overlay)
	love.graphics.clear()
	local from, to = st.editorBeat, st.editorBeat + st.drawDistance
	for _, e in ipairs(pendingEvents(st)) do
		if Event.checkActiveRange[e.type](e, from, to) then
			st:drawEvent(e)
		end
	end
	love.graphics.pop()
	love.graphics.setColor(0.4, 0.7, 1, 0.75)
	drawTransformed(overlay)
	love.graphics.setColor(1, 1, 1, 1)
end

local function drawRecording(st)
	local p = st.p
	local now = love.timer.getTime()
	local keep = {}
	love.graphics.setLineWidth(2)
	for _, f in ipairs(rec.flashes) do
		local age = now - f.t
		if age < 0.4 then
			keep[#keep + 1] = f
			local pos = helpers.rotate(p:getDistance() + age * 40, f.angle, p.x, p.y)
			love.graphics.setColor(1, 1, 1, 1 - age / 0.4)
			love.graphics.circle("line", pos[1], pos[2], 6 + age * 10)
		end
	end
	rec.flashes = keep
	for _, n in pairs(rec.open) do
		local pos = helpers.rotate(p:getDistance(), n.angle2 or n.angle, p.x, p.y)
		local short = n.holdAs and not isLong(n)
		love.graphics.setColor(1, 1, 1, short and 0.3 or 1)
		love.graphics.circle("fill", pos[1], pos[2], 4)
	end
	local text = string.format("REC %d  %.2fx", #rec.notes, st.rateMod)
	local font = love.graphics.getFont()
	love.graphics.setColor(0, 0, 0, 1)
	love.graphics.rectangle("fill", 4, 4, font:getWidth(text) + 8, font:getHeight() + 2)
	love.graphics.setColor(1, 1, 1, 1)
	love.graphics.print(text, 8, 5)
end

M.startRecording = startRecording
M.accept = accept
function M.pendingEvents(st)
	return pending and pendingEvents(st)
end
function M.pending()
	return pending
end
function M.discard()
	pending = nil
end
function M.recording()
	return rec ~= nil
end
M.settings = load

-- Hooks ---------------------------------------------------------------------

local baseSetFgDraw = Gamestate.setFgDraw
function Gamestate:setFgDraw(f)
	if self.name == "Editor" then
		local base = f
		f = function(st, ...)
			base(st, ...)
			if not enabled() then
				return
			end
			if rec and not st.editMode then
				drawRecording(st)
			elseif st.editMode and st.level and project.useImgui
				and not (st.newLevel or st.choosingVariant or st.chooseVariantDialogue or st.doQuit) then
				if pending and pending.level ~= st.level then
					pending = nil
				end
				if pending then
					drawPending(st)
				end
				drawWindow(st)
			end
		end
	end
	return baseSetFgDraw(self, f)
end

local function lookaheadOn()
	local s = load()
	return rec and enabled() and s.lookahead and s.lookaheadBeats > 0
end

-- Pending notes go into the play's copy of the events (resetLevel), and
-- straight back out. With lookahead, the song starts early (see play's onBeat).
local function wrapPlayLevel(st)
	local base = st.playLevel
	function st.playLevel(self, ...)
		local added = enabled() and pending and pending.level == self.level and pendingEvents(self) or {}
		local events = self.level.events
		local n = #events
		for _, e in ipairs(added) do
			events[#events + 1] = e
		end
		local ok, err = pcall(base, self, ...)
		for i = #events, n + 1, -1 do
			events[i] = nil
		end
		if not ok then
			error(err, 0)
		end
		if lookaheadOn() then
			for _, e in ipairs(self.playEvents or {}) do
				if e.type == "play" and not e.shellyTime then
					e.shellyTime = e.time
					e.time = e.time - load().lookaheadBeats
				end
			end
		end
	end
end

local baseSetUpdate = Gamestate.setUpdate
function Gamestate:setUpdate(f)
	if self.name == "Editor" and self.playLevel then
		wrapPlayLevel(self)
	end
	return baseSetUpdate(self, f)
end

-- Stereo copy of the song: one channel now, the other `shift` frames ahead,
-- starting `shift` frames early so the ahead one starts with the song.
local lookaheadCache
local function lookaheadData(sd, shift, left, volume)
	local c = lookaheadCache
	if c and c.sd == sd and c.shift == shift and c.left == left and c.volume == volume then
		return c.data
	end
	local n, ch = sd:getSampleCount(), sd:getChannelCount()
	local out = love.sound.newSoundData(n + shift, sd:getSampleRate(), 16, 2)
	local dst = ffi.cast("int16_t*", out:getFFIPointer())
	local nowCh, aheadCh = left and 1 or 0, left and 0 or 1
	if sd:getBitDepth() == 16 then
		local src = ffi.cast("int16_t*", sd:getFFIPointer())
		local mono
		if ch == 2 then
			mono = function(i) return (src[2 * i] + src[2 * i + 1]) * 0.5 end
		else
			mono = function(i) return src[i * ch] end
		end
		for j = 0, n + shift - 1 do
			dst[2 * j + nowCh] = j >= shift and mono(j - shift) or 0
			dst[2 * j + aheadCh] = j < n and mono(j) * volume or 0
		end
	else
		local function mono(i)
			local v = 0
			for c = 1, ch do
				v = v + sd:getSample(i, c)
			end
			return math.max(-32768, math.min(32767, v / ch * 32767))
		end
		for j = 0, n + shift - 1 do
			dst[2 * j + nowCh] = j >= shift and mono(j - shift) or 0
			dst[2 * j + aheadCh] = j < n and mono(j) * volume or 0
		end
	end
	lookaheadCache = { sd = sd, shift = shift, left = left, volume = volume, data = out }
	return out
end

function M.lookaheadCache()
	return lookaheadCache
end

local basePlayOnBeat = Event.onBeat.play
Event.onBeat.play = function(event, ...)
	if not (lookaheadOn() and cs.soundData) then
		return basePlayOnBeat(event, ...)
	end
	local s = load()
	local sd = cs.soundData
	local rate = sd:getSampleRate()
	local shift = math.floor(s.lookaheadBeats * 60 / event.bpm * rate + 0.5)
	local initial = cs.timingInfo.initial
	local time = event.shellyTime or event.time
	cs.timingInfo.initial = {
		bpm = initial.bpm,
		timeOffsetSeconds = (initial.timeOffsetSeconds or 0) + shift / rate,
		beatOffset = time,
	}
	cs.soundData = lookaheadData(sd, shift, s.lookaheadLeft, s.lookaheadVolume)
	local ok, err = pcall(basePlayOnBeat, event, ...)
	cs.soundData = sd
	cs.timingInfo.initial = initial
	cs.songOffset = time
	if not ok then
		error(err, 0)
	end
end

local baseUpdate = Gamestate.update
function Gamestate:update(dt)
	baseUpdate(self, dt)
	if self.name ~= "Editor" or self ~= cs then
		return
	end
	if rec then
		updateRecording(self)
	end
end

local baseInit = Gamestate.init
function Gamestate:init(...)
	-- a pending batch belongs to the level it was recorded in
	rec, pending, listening = nil, nil, nil
	return baseInit(self, ...)
end

local baseKeypressed = love.keypressed
function love.keypressed(key, scancode, isrepeat, ...)
	if enabled() then
		if listening and not isrepeat then
			if not RESERVED[key] then
				local s = load()
				if listening == "new" then
					s.binds[#s.binds + 1] = { key = key, type = "block" }
				elseif s.binds[listening] then
					s.binds[listening].key = key
				end
				save()
			end
			listening = nil
			return
		end
		if rec and not isrepeat and not cs.editMode then
			local b = bindFor(key)
			if b then
				rec.queue[#rec.queue + 1] = { down = true, key = key, type = b.type }
			end
		end
	end
	return baseKeypressed(key, scancode, isrepeat, ...)
end

local baseKeyreleased = love.keyreleased
function love.keyreleased(key, ...)
	if rec and enabled() and bindFor(key) then
		rec.queue[#rec.queue + 1] = { down = false, key = key }
	end
	if baseKeyreleased then
		return baseKeyreleased(key, ...)
	end
end
