-- Lets the chart editor app (chart-editor/ in this repo) edit the level that
-- is open in the game's editor, over a localhost TCP socket. One JSON object
-- per line, both ways; see agent-doc/chart-editor.md for the protocol.
-- The game stays the source of truth: edits go through the editor's command
-- handler, so undo, save and playtest are the editor's own.
local socket = require("socket")
local ffi = require("ffi")

local PORT = tonumber(os.getenv("SHELLY_EDITOR_PORT")) or 47321
-- must equal PROTO in chart-editor/src/bridge.rs
local PROTO = 2
-- at most this often while something keeps changing (e.g. a drag in game)
local SNAPSHOT_INTERVAL = 0.1

pcall(ffi.cdef, [[
	typedef struct SDL_Window SDL_Window;
	SDL_Window *SDL_GL_GetCurrentWindow(void);
	bool SDL_RaiseWindow(SDL_Window *window);
]])

local M = {}
ShellyMod.remoteEditor = M

local function enabled()
	return ShellyMod.config.remoteEditor
end

-- JSON ----------------------------------------------------------------------

local ARRAY = {}
local function array(t)
	return setmetatable(t or {}, ARRAY)
end

local function encodeNumber(x)
	if x ~= x or x == math.huge or x == -math.huge then
		return "null"
	end
	if x == math.floor(x) and math.abs(x) < 2 ^ 53 and not (x == 0 and 1 / x < 0) then
		return string.format("%d", x)
	end
	for p = 15, 16 do
		local s = string.format("%." .. p .. "g", x)
		if tonumber(s) == x then
			return s
		end
	end
	return string.format("%.17g", x)
end

local ESC = { ['"'] = '\\"', ["\\"] = "\\\\", ["\n"] = "\\n", ["\r"] = "\\r", ["\t"] = "\\t" }
local function encodeString(s)
	return '"' .. s:gsub('[%c"\\]', function(c)
		return ESC[c] or string.format("\\u%04x", c:byte())
	end) .. '"'
end

local encode
local function isArray(t)
	if getmetatable(t) == ARRAY then
		return true
	end
	local n = #t
	if n == 0 then
		return false
	end
	local count = 0
	for _ in pairs(t) do
		count = count + 1
	end
	return count == n
end

encode = function(v, out, depth)
	local tv = type(v)
	if tv == "string" then
		out[#out + 1] = encodeString(v)
	elseif tv == "number" then
		out[#out + 1] = encodeNumber(v)
	elseif tv == "boolean" then
		out[#out + 1] = v and "true" or "false"
	elseif tv == "table" and depth < 32 then
		if isArray(v) then
			out[#out + 1] = "["
			for i = 1, #v do
				if i > 1 then
					out[#out + 1] = ","
				end
				encode(v[i], out, depth + 1)
			end
			out[#out + 1] = "]"
		else
			out[#out + 1] = "{"
			local first = true
			for k, val in pairs(v) do
				local tk, tval = type(k), type(val)
				if (tk == "string" or tk == "number")
					and (tval == "string" or tval == "number" or tval == "boolean" or tval == "table") then
					if not first then
						out[#out + 1] = ","
					end
					first = false
					out[#out + 1] = encodeString(tostring(k))
					out[#out + 1] = ":"
					encode(val, out, depth + 1)
				end
			end
			out[#out + 1] = "}"
		end
	else
		out[#out + 1] = "null"
	end
end

local function toJson(v)
	local out = {}
	encode(v, out, 0)
	return table.concat(out)
end

-- Event ids -----------------------------------------------------------------

local idOf = setmetatable({}, { __mode = "k" })
local byId = setmetatable({}, { __mode = "v" })
local nextId = 0

local function idFor(e)
	local id = idOf[e]
	if not id then
		nextId = nextId + 1
		id = "g" .. nextId
		idOf[e], byId[id] = id, e
	end
	return id
end

-- Clients -------------------------------------------------------------------

local server
local clients = {}
local serverError

local function listen()
	if server or serverError then
		return
	end
	local s, err = socket.bind("127.0.0.1", PORT)
	if not s then
		serverError = err
		print("shelly-mod remoteEditor: couldn't listen on port " .. PORT .. ": " .. tostring(err))
		return
	end
	s:settimeout(0)
	server = s
end

local function send(c, msg)
	c.out[#c.out + 1] = toJson(msg) .. "\n"
end

local function broadcast(msg)
	if #clients == 0 then
		return
	end
	local line = toJson(msg) .. "\n"
	for _, c in ipairs(clients) do
		if not c.warn then
			c.out[#c.out + 1] = line
		end
	end
end

local function flush(c)
	while #c.out > 0 do
		local data = c.out[1]
		local last, err, partial = c.sock:send(data, c.outPos)
		last = last or partial
		if last == #data then
			table.remove(c.out, 1)
			c.outPos = 1
		else
			if last and last >= c.outPos then
				c.outPos = last + 1
			end
			if err and err ~= "timeout" then
				c.dead = true
			end
			return
		end
	end
end

-- State sent to clients -------------------------------------------------------

local function editor()
	if cs and cs.name == "Editor" and cs.level and not cs.choosingVariant and not cs.newLevel then
		return cs
	end
end

local schema
local function captureSchema(st)
	local types = {}
	local realProperty, realImgui = Event.property, imgui
	local stub = setmetatable({}, { __index = function() return function() return false end end })
	for name, info in pairs(Event.info) do
		local props = array()
		local function copyOpts(o)
			local r = {}
			for k, v in pairs(o or {}) do
				local tv = type(v)
				if tv == "string" or tv == "number" or tv == "boolean" then
					r[k] = v
				end
			end
			return r
		end
		Event.property = function(ev, kind, key, tip, opts)
			props[#props + 1] = { kind = kind, key = key, tip = tip, opts = copyOpts(opts) }
			if ev[key] == nil and opts and not opts.optional then
				ev[key] = opts.default
			end
		end
		imgui = stub
		local ok, err = true, nil
		local f = Event.editorProperties[name]
		if f then
			ok, err = pcall(f, { type = name, time = 0, angle = 0 })
		end
		imgui, Event.property = realImgui, realProperty
		types[name] = {
			name = info.name,
			chart = info.storeInChart and true or false,
			tooltip = info.tooltip,
			description = info.description,
			hideOrder = info.hideOrder,
			hideVariant = info.hideVariant,
			props = props,
			err = not ok and tostring(err) or nil,
		}
	end
	local enums = {}
	for k, v in pairs(Event.enum) do
		if type(v) == "table" and type(v[1]) == "string" then
			enums[k] = v
		end
	end
	return { t = "schema", types = types, enums = enums }
end

local rev = 0
-- full snapshot needed (new client, new level)
local dirty = true
local lastSnapshot = -1
-- events changed since the last delta; present = in the level as last sent
local touched = setmetatable({}, { __mode = "k" })
local present = setmetatable({}, { __mode = "k" })
local presentCount = 0
local rescan = false

local function setPresent(e, v)
	if (present[e] == true) ~= v then
		presentCount = presentCount + (v and 1 or -1)
	end
	present[e] = v or nil
end
local lastLevel, lastSelected, lastEditorBeat, lastUnsaved
local lastPlaying = false
local lastPendingSig
-- a client's edit is answered the same frame
local immediate = false

local function songInfo(st)
	for _, e in ipairs(st.level.events) do
		if e.type == "play" and type(e.file) == "string" and e.file ~= "" then
			local rel = cLevel .. e.file
			local dir = love.filesystem.getRealDirectory(rel)
			return { file = e.file, path = dir and (dir .. "/" .. rel) or nil }
		end
	end
end

local function encodeEvent(e)
	local copy = {}
	for k, v in pairs(e) do
		if type(k) == "string" and k:sub(1, 5) ~= "play_" then
			copy[k] = v
		end
	end
	copy._id = idFor(e)
	return copy
end

local function snapshot(st)
	rev = rev + 1
	local events = array()
	present = setmetatable({}, { __mode = "k" })
	touched = setmetatable({}, { __mode = "k" })
	rescan = false
	presentCount = #st.level.events
	for i, e in ipairs(st.level.events) do
		present[e] = true
		events[i] = encodeEvent(e)
	end
	local dir = love.filesystem.getRealDirectory(cLevel)
	return {
		t = "level",
		rev = rev,
		path = cLevel,
		dir = dir and (dir .. "/" .. cLevel) or nil,
		variant = st.variant and st.variant.name or nil,
		variants = st.variants and (function()
			local r = array()
			for _, v in ipairs(st.variants) do
				r[#r + 1] = v.name
			end
			return r
		end)() or array(),
		song = songInfo(st),
		unsaved = st.unsavedChanges and true or false,
		properties = st.level.properties,
		metadata = st.level.metadata,
		events = events,
	}
end

-- nil when nothing changed
local function delta(st)
	local evs = st.level.events
	if rescan or presentCount ~= #evs then
		local now = setmetatable({}, { __mode = "k" })
		for _, e in ipairs(evs) do
			now[e] = true
			if not present[e] then
				touched[e] = true
			end
		end
		for e in pairs(present) do
			if not now[e] then
				touched[e] = true
			end
		end
		present, presentCount, rescan = now, #evs, false
	end
	if next(touched) == nil then
		return nil
	end
	local set, del = array(), array()
	for e in pairs(touched) do
		if present[e] then
			set[#set + 1] = encodeEvent(e)
		elseif idOf[e] then
			del[#del + 1] = idOf[e]
		end
	end
	touched = setmetatable({}, { __mode = "k" })
	rev = rev + 1
	return { t = "delta", rev = rev, set = set, del = del }
end

local function selectedIds(st)
	local ids = array()
	if st.multiselect and st.multiselect.events then
		for _, e in ipairs(st.multiselect.events) do
			ids[#ids + 1] = idFor(e)
		end
	elseif st.selectedEvent then
		ids[1] = idFor(st.selectedEvent)
	end
	return ids
end

local function pendingMsg(st)
	local rec = ShellyMod.noteRecorder
	local p = rec and rec.pending()
	if not (p and p.level == st.level) then
		return { t = "pending" }
	end
	local events = array()
	for i, e in ipairs(rec.pendingEvents(st) or {}) do
		events[i] = e
	end
	return { t = "pending", events = events, beatSnap = p.beatSnap, angleSnap = p.angleSnap, shiftMs = p.shiftMs }
end

local function pendingSig(st)
	local rec = ShellyMod.noteRecorder
	local p = rec and rec.pending()
	if not (p and p.level == st.level) then
		return "none"
	end
	local s = rec.settings()
	-- long presses become holds by these at display time
	return table.concat({ tostring(p), #p.notes, p.beatSnap, p.angleSnap, p.shiftMs,
		tostring(s.longPress), s.holdThreshold }, "|")
end

local function hello(c)
	send(c, { t = "hello", proto = PROTO, version = project and project.version or nil })
	local st = editor()
	if st then
		schema = schema or captureSchema(st)
		send(c, schema)
	end
	dirty = true
	lastSelected, lastEditorBeat, lastPendingSig = nil, nil, nil
end

-- Which events each command touched, so only those are sent. Commands not
-- known here make the next delta compare the whole level against what was sent.
local ADDS = { CreateMultiple = "events", CreateEvent = "event" }
local REMOVES = { RemoveMultiple = "events", RemoveEvent = "event", ShellyRemoveSet = "events" }

local function each(self, field, f)
	local v = self[field]
	if field == "event" then
		if v then f(v) end
	else
		for _, e in ipairs(v or {}) do f(e) end
	end
end

local function noteCommand(self, undo)
	local name = self.class and self.class.name
	local add, rem = ADDS[name], REMOVES[name]
	if undo then
		add, rem = rem, add
	end
	if add then
		each(self, add, function(e) touched[e] = true; setPresent(e, true) end)
	elseif rem then
		each(self, rem, function(e) touched[e] = true; setPresent(e, false) end)
	elseif name == "ModifyKeys" or name == "RecolorEvent" then
		touched[self.event] = true
	elseif name == "MoveMultiple" then
		for _, d in ipairs(self.data or {}) do touched[d.event] = true end
	elseif name == "GroupCommand" then
		-- its commands are hooked themselves
	elseif (name == "TableInsert" or name == "TableRemove") and cs and cs.level and self.table == cs.level.events then
		local e = self.value
		if type(e) == "table" then
			touched[e] = true
			local inserted = (name == "TableInsert") ~= (undo == true)
			setPresent(e, inserted)
		end
	elseif name == "TableSort" then
		-- order only
	else
		rescan = true
	end
end

local hooked = {}
local function hookCommandClass(class)
	if type(class) ~= "table" or hooked[class] or not class.execute then
		return
	end
	hooked[class] = true
	local exec, undo = class.execute, class.undo
	class.execute = function(self, ...)
		local r = exec(self, ...)
		noteCommand(self, false)
		return r
	end
	class.undo = function(self, ...)
		local r = undo(self, ...)
		noteCommand(self, true)
		return r
	end
end

-- O(n) instead of RemoveMultiple's O(n*m), which is minutes on a huge chart
local ShellyRemoveSet = class("ShellyRemoveSet")
function ShellyRemoveSet:initialize(events)
	self.events = events
end
function ShellyRemoveSet:execute()
	local gone = {}
	for _, e in ipairs(self.events) do gone[e] = true end
	local evs, j = cs.level.events, 0
	for i = 1, #evs do
		local e = evs[i]
		evs[i] = nil
		if not gone[e] then
			j = j + 1
			evs[j] = e
		end
	end
end
function ShellyRemoveSet:undo()
	for _, e in ipairs(self.events) do
		table.insert(cs.level.events, e)
	end
end
function ShellyRemoveSet:read()
	return "Remove " .. #self.events .. " events"
end

local function hookAll()
	for _, class in pairs(cmd) do
		hookCommandClass(class)
	end
	hookCommandClass(ShellyRemoveSet)
end
hookAll()

-- Commands from clients -------------------------------------------------------

local function raiseWindow()
	pcall(function()
		local w = ffi.C.SDL_GL_GetCurrentWindow()
		if w ~= nil then
			ffi.C.SDL_RaiseWindow(w)
		end
	end)
end

local function startBeatFor(st, beat)
	-- as the editor's own "play from editorBeat": one beat of lead-in
	return beat + st.offset - 1
end

local function applyEdit(st, msg)
	local created, removed = {}, {}
	st.cmd:startGroup()
	for _, op in ipairs(msg.ops or {}) do
		if op.op == "set" then
			local e = byId[op.id]
			if e then
				local mod, any = {}, false
				for k, v in pairs(op.set or {}) do
					if k ~= "_id" then
						mod[k], any = v, true
					end
				end
				for _, k in ipairs(op.unset or {}) do
					mod[k], any = "__MAKENIL__", true
				end
				if any then
					st.cmd:executeNew(cmd.ModifyKeys, e, mod)
				end
			end
		elseif op.op == "add" and type(op.event) == "table" and Event.info[op.event.type] then
			local e = op.event
			local id = e._id
			e._id = nil
			if type(id) == "string" and not byId[id] then
				idOf[e], byId[id] = id, e
			end
			created[#created + 1] = e
		elseif op.op == "del" then
			local e = byId[op.id]
			if e then
				removed[#removed + 1] = e
			end
		end
	end
	if #created > 0 then
		st.cmd:executeNew(cmd.CreateMultiple, created)
	end
	if #removed > 0 then
		st.cmd:executeNew(ShellyRemoveSet, removed)
		st.selectedEvent = nil
		st:clearMultiselectVars()
	end
	st.cmd:endGroup(msg.label or "Chart editor: %d changes")
	st:updateBiggestBeat()
end

local function openLevel(path, variantName)
	if cs.source then
		cs.source:stop()
	end
	if cs.menuMusicManager then
		cs.menuMusicManager:stop()
	end
	if cs.name ~= "Editor" then
		returnData = returnData or { state = "SongSelect", vars = {} }
	end
	cLevel = path
	cs = bs.load("Editor")
	cs:init()
	local st = cs
	if not st.chooseVariantDialogue then
		return
	end
	for _, v in ipairs(st.variants) do
		if v.name == variantName or (variantName == nil and #st.variants == 1) then
			st.variant = v
			st.level, st.forceSaveBoth = LevelManager:loadLevel(cLevel, v)
			st.gm:resetLevel()
			st.zoom = st.level.properties.speed or 40
			st:updateBiggestBeat()
			st.lastSaved = love.timer.getTime()
			st.chooseVariantDialogue = false
			st.choosingVariant = false
			st:updateVariantEnum()
			return
		end
	end
end

local handlers = {}

function handlers.edit(st, msg)
	applyEdit(st, msg)
end

function handlers.undo(st)
	st.cmd:undo()
end

function handlers.redo(st)
	st.cmd:redo()
end

function handlers.save(st)
	LevelManager:saveLevel(st.level, cLevel, true, st.variant)
	st.forceSaveBoth = false
	st.unsavedChanges = false
	st.lastSaved = love.timer.getTime()
	st.p:hurtPulse()
end

function handlers.playtest(st, msg)
	if not st.editMode then
		st:stopLevel()
	end
	if tonumber(msg.rate) then
		st.rateMod = math.max(0.1, math.min(4, msg.rate))
	end
	st.startBeat = startBeatFor(st, tonumber(msg.beat) or st.editorBeat)
	st:playLevel()
	if msg.raise then
		raiseWindow()
	end
end

function handlers.record(st, msg)
	local rec = ShellyMod.noteRecorder
	if not (rec and ShellyMod.config.noteRecorder) then
		error("the note recorder is turned off")
	end
	if not st.editMode then
		st:stopLevel()
	end
	if tonumber(msg.beat) then
		st.editorBeat = msg.beat
	end
	rec.startRecording(st)
	if msg.raise then
		raiseWindow()
	end
end

function handlers.stop(st)
	if not st.editMode then
		st:stopLevel()
	end
end

function handlers.seek(st, msg)
	if st.editMode and tonumber(msg.beat) then
		st.editorBeat = msg.beat
		lastEditorBeat = msg.beat
	end
end

function handlers.select(st, msg)
	if not st.editMode then
		return
	end
	local evs = {}
	for _, id in ipairs(msg.ids or {}) do
		if byId[id] then
			evs[#evs + 1] = byId[id]
		end
	end
	st:clearMultiselectVars()
	st.selectedEvent = #evs == 1 and evs[1] or nil
	lastSelected = toJson(selectedIds(st))
end

function handlers.pendingSet(st, msg)
	local p = ShellyMod.noteRecorder and ShellyMod.noteRecorder.pending()
	if p then
		p.beatSnap = tonumber(msg.beatSnap) or p.beatSnap
		p.angleSnap = tonumber(msg.angleSnap) or p.angleSnap
		p.shiftMs = tonumber(msg.shiftMs) or p.shiftMs
	end
end

function handlers.accept(st)
	ShellyMod.noteRecorder.accept(st)
end

function handlers.discard()
	ShellyMod.noteRecorder.discard()
end

-- these work outside the editor too
local global = {}

function global.open(_, msg)
	openLevel(msg.path, msg.variant)
end

function global.raise()
	raiseWindow()
end

local function handle(c, line)
	local ok, msg = pcall(json.decode, line)
	if not ok or type(msg) ~= "table" then
		send(c, { t = "error", msg = "bad message" })
		return
	end
	if msg.t == "hello" or c.proto ~= PROTO then
		if c.proto == nil or msg.t == "hello" then
			-- an editor from before the handshake sends no hello: proto 0
			c.proto = msg.t == "hello" and tonumber(msg.proto) or 0
			if c.proto ~= PROTO then
				local older = c.proto < PROTO and "the chart editor" or "the game (shelly-mod)"
				c.warn = ("Chart editor speaks link protocol %d, game %d: update and restart %s")
					:format(c.proto, PROTO, older)
				print("shelly-mod remoteEditor: " .. c.warn)
			end
		end
		if c.warn then
			send(c, { t = "error", msg = c.warn })
		end
		return
	end
	local st = editor()
	local h = global[msg.t] or (st and handlers[msg.t])
	if not h then
		send(c, { t = "error", msg = st and ("unknown message " .. tostring(msg.t)) or "no level is open in the editor" })
		return
	end
	local ok2, err = pcall(h, st, msg)
	if not ok2 then
		-- a group left open would swallow every later command
		if st and st.cmd and st.cmd.group then
			st.cmd.group = nil
		end
		send(c, { t = "error", msg = tostring(err) })
	end
	immediate = true
	if msg.t == "open" then
		dirty = true
	end
end

-- Per frame -----------------------------------------------------------------

local function poll()
	listen()
	if not server then
		return
	end
	while true do
		local s = server:accept()
		if not s then
			break
		end
		s:settimeout(0)
		s:setoption("tcp-nodelay", true)
		local c = { sock = s, buf = "", out = {}, outPos = 1 }
		clients[#clients + 1] = c
		hello(c)
	end
	for _, c in ipairs(clients) do
		while not c.dead do
			local line, err, partial = c.sock:receive("*l", c.buf)
			if line then
				c.buf = ""
				handle(c, line)
			else
				c.buf = partial or c.buf
				if err ~= "timeout" then
					c.dead = true
				end
				break
			end
		end
	end
end

local function sendState()
	local st = editor()
	if not st then
		if lastLevel then
			lastLevel = nil
			broadcast({ t = "level" })
		end
		return
	end
	if not schema then
		schema = captureSchema(st)
		broadcast(schema)
	end
	local now = love.timer.getTime()
	if st.level ~= lastLevel then
		lastLevel, dirty = st.level, true
	end
	if dirty then
		dirty, lastSnapshot = false, now
		broadcast(snapshot(st))
		lastUnsaved = st.unsavedChanges
	elseif now - lastSnapshot >= SNAPSHOT_INTERVAL or immediate then
		local d = delta(st)
		if d then
			lastSnapshot = now
			broadcast(d)
		end
	end
	immediate = false
	if st.unsavedChanges ~= lastUnsaved then
		lastUnsaved = st.unsavedChanges
		broadcast({ t = "status", unsaved = st.unsavedChanges and true or false })
	end
	local playing = not st.editMode
	if playing then
		broadcast({
			t = "play",
			beat = st.cBeat,
			rate = st.rateMod,
			bpm = st.level.bpm,
			rec = ShellyMod.noteRecorder and ShellyMod.noteRecorder.recording and ShellyMod.noteRecorder.recording() or false,
		})
	elseif lastPlaying then
		broadcast({ t = "play", stopped = true })
	end
	lastPlaying = playing
	if st.editMode and st.editorBeat ~= lastEditorBeat then
		lastEditorBeat = st.editorBeat
		broadcast({ t = "cursor", beat = st.editorBeat })
	end
	local sel = toJson(selectedIds(st))
	if sel ~= lastSelected then
		lastSelected = sel
		broadcast({ t = "select", ids = selectedIds(st) })
	end
	local sig = pendingSig(st)
	if sig ~= lastPendingSig then
		lastPendingSig = sig
		broadcast(pendingMsg(st))
	end
end

local function tick()
	if not enabled() then
		if server then
			for _, c in ipairs(clients) do
				c.sock:close()
			end
			clients = {}
			server:close()
			server = nil
		end
		return
	end
	poll()
	if #clients > 0 then
		sendState()
	end
	local keep = {}
	for _, c in ipairs(clients) do
		if not c.dead then
			flush(c)
		end
		if c.dead then
			c.sock:close()
		else
			keep[#keep + 1] = c
		end
	end
	clients = keep
end


local baseUpdate = love.update
function love.update(...)
	baseUpdate(...)
	local ok, err = pcall(tick)
	if not ok then
		print("shelly-mod remoteEditor: " .. tostring(err))
	end
end

local baseDraw = love.draw
function love.draw(...)
	baseDraw(...)
	for _, c in ipairs(clients) do
		if c.warn and not c.dead then
			love.graphics.push("all")
			love.graphics.origin()
			love.graphics.setCanvas()
			local f = love.graphics.getFont()
			local w = f:getWidth(c.warn) + 16
			love.graphics.setColor(0.5, 0.05, 0.05, 0.9)
			love.graphics.rectangle("fill", 0, 0, w, f:getHeight() + 10)
			love.graphics.setColor(1, 1, 1, 1)
			love.graphics.print(c.warn, 8, 5)
			love.graphics.pop()
			break
		end
	end
end

M.port = PORT
function M.clientCount()
	return #clients
end
