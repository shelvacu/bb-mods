-- Replay: record the input of every finished play, then watch/scrub it in
-- game or export it frame-by-frame as PNGs.
--
-- A recording is one entry per Game state update after the level has started:
-- the dt it was given, the real time since the previous entry, and whatever
-- the hooks saw during it (the beat read off the song, the tap input, the
-- player's final angle, which maininput queries returned true, and the mouse
-- buttons/wheel). Replay feeds those back through the same update calls,
-- so judgements come out the same as the original play.

ShellyReplay = ShellyReplay or {}
local R = ShellyReplay
local cfg = mod.config
local osCursor = love.filesystem.load(mod.path .. "/replay/oscursor.lua")()
local Zip = love.filesystem.load(mod.path .. "/replay/zip.lua")()

local DIR = "savedata/shelly-replays"
local EXT = ".sbbr.zip"
local MIMETYPE = "application/vnd.shelly-bb-replay+zip"
-- The gzipped text format: v5 always writes t, v4 also has the whole header
-- on line 2 and no end line
local TEXT_MAGICS = { ["SHELLYREPLAY6\n"] = true, ["SHELLYREPLAY5\n"] = true, ["SHELLYREPLAY4\n"] = true }
-- The old binary format. v2 has no maininput queries or mouse buttons/wheel,
-- v1 no cursor positions.
local BINARY_VERSIONS = {
	["SHELLYREPLAY3\n"] = 3,
	["VACUREPLAY3\n"] = 3,
	["VACUREPLAY2\n"] = 2,
	["VACUREPLAY1\n"] = 1,
}
local INPUT_KINDS = { "pressed", "released", "down" }
local FRAME_COLUMNS = "dt\tt\tbeats\ttaps\tangles\tmx\tmy\tevents\tinputs\tmouse"
local BEAT_Q = 1e6
local ANGLE_Q = 1024
local MOUSE_Q = 16
local US = 1e6
local FLUSH_SECONDS = 1

local rec = nil

local function round(x)
	return math.floor(x + 0.5)
end

local function reseed(seed)
	math.randomseed(seed)
	love.math.setRandomSeed(seed)
end

-- --- codec -------------------------------------------------------------------

-- the shortest decimal that reads back as exactly x
local function num(x)
	if x == math.floor(x) and math.abs(x) < 2 ^ 53 then
		return string.format("%d", x)
	end
	for p = 15, 16 do
		local str = string.format("%." .. p .. "g", x)
		if tonumber(str) == x then
			return str
		end
	end
	return string.format("%.17g", x)
end

local function list(t)
	if #t == 0 then
		return "-"
	end
	local out = {}
	for i, v in ipairs(t) do
		out[i] = type(v) == "number" and num(v) or v
	end
	return table.concat(out, ",")
end

local function encodeFrame(f, tCol)
	local events = {}
	if f.pause then
		events[#events + 1] = "pause"
	end
	if f.resume then
		events[#events + 1] = "resume"
	end
	if f.extPause then
		events[#events + 1] = "extPause"
	end
	local mb = f.mb
	local hasMb = mb[1] ~= 0 or mb[2] ~= 0 or mb[3] ~= 0 or mb[4] ~= 0
	return table.concat({
		num(f.dt), tCol, list(f.beats), list(f.taps), list(f.angles), num(f.mx), num(f.my),
		list(events), list(f.inputs), hasMb and list(mb) or "-",
	}, "\t")
end

-- The gzipped text format was written one gzip member at a time. love's
-- decompress stops after the first member, so each one's length is stored in
-- an extra field ("SR", 4 bytes little-endian) of its gzip header.
-- A truncated last member (the game closed mid-write) is dropped.
local function gunzipMembers(data)
	local out, pos = {}, 1
	while pos <= #data do
		local len
		if data:byte(pos + 3) == 4 and data:sub(pos + 12, pos + 13) == "SR" then
			local b1, b2, b3, b4 = data:byte(pos + 16, pos + 19)
			len = b1 + b2 * 256 + b3 * 65536 + (b4 or 0) * 16777216
		elseif pos == 1 then
			len = #data
		else
			error("unknown data at byte " .. pos)
		end
		local ok, text = pcall(love.data.decompress, "string", "gzip", data:sub(pos, pos + len - 1))
		if not ok then
			if pos == 1 then
				error(text, 0)
			end
			break
		end
		out[#out + 1] = text
		pos = pos + len
	end
	return table.concat(out)
end

local function splitList(str, conv)
	local out = {}
	if str ~= "-" then
		for v in str:gmatch("[^,]+") do
			out[#out + 1] = conv and assert(conv(v), "bad number " .. v) or v
		end
	end
	return out
end

-- One frame from its columns, `c[first]` being dt. Missing trailing columns
-- count as empty; a missing cursor stays where it was.
local function decodeFrame(c, first, state)
	local function col(k)
		local v = c[first + k - 1]
		return (v == nil or v == "") and "-" or v
	end
	local events = {}
	for _, e in ipairs(splitList(col(8))) do
		events[e] = true
	end
	local dt = assert(tonumber(col(1)), "bad dt")
	if col(2) == "-" then
		state.realT = state.realT + dt / 60
	else
		state.realT = assert(tonumber(col(2)), "bad t")
	end
	local f = {
		dt = dt,
		t = round(state.realT * US) / US,
		beats = splitList(col(3), tonumber),
		taps = splitList(col(4), tonumber),
		angles = splitList(col(5), tonumber),
		mx = col(6) == "-" and state.mx or assert(tonumber(col(6)), "bad mx"),
		my = col(7) == "-" and state.my or assert(tonumber(col(7)), "bad my"),
		pause = events.pause,
		resume = events.resume,
		extPause = events.extPause,
		inputs = { pressed = {}, released = {}, down = {} },
		mb = { 0, 0, 0, 0 },
	}
	state.mx, state.my = f.mx, f.my
	for _, q in ipairs(splitList(col(9))) do
		local kind, name = q:match("^(%a+):(.+)$")
		assert(kind and f.inputs[kind], "bad input " .. q)
		f.inputs[kind][name] = true
	end
	if col(10) ~= "-" then
		f.mb = splitList(col(10), tonumber)
		assert(#f.mb == 4, "expected 4 mouse values")
	end
	return f
end

local function newFrameState()
	return { realT = 0, mx = 0, my = 0 }
end

local function splitColumns(line)
	local c = {}
	for v in (line:gsub("\r$", "") .. "\t"):gmatch("([^\t]*)\t") do
		c[#c + 1] = v
	end
	return c
end

-- The gzipped text format (v4 to v6).
local function decodeText(text)
	local header
	local preDts, frames = {}, {}
	local n = 0
	local state = newFrameState()
	for line in text:gmatch("([^\n]*)\n?") do
		n = n + 1
		if n == 2 then
			header = json.decode(line)
		elseif line:sub(1, 4) == "end\t" then
			for k, v in pairs(json.decode(line:sub(5))) do
				header[k] = v
			end
			header.complete = true
		elseif n > 2 and line ~= "" and line:sub(1, 1) ~= "#" then
			local c = splitColumns(line)
			local ok, err = pcall(function()
				if c[1] == "pre" then
					preDts[#preDts + 1] = assert(tonumber(c[2]))
				elseif c[1] == "f" then
					frames[#frames + 1] = decodeFrame(c, 2, state)
				else
					error("unknown line type " .. c[1])
				end
			end)
			if not ok then
				error("line " .. n .. ": " .. tostring(err), 0)
			end
		end
	end
	return header, frames, preDts
end

-- The rows of a TSV entry, skipping blank lines, `#` comments and a column
-- header row (first cell `dt`). A line type in the first column (`f`, `pre`,
-- as in the text format) is dropped. When `cut` (the entry was truncated) the
-- unfinished last line is too.
local function tsvRows(text, cut)
	if cut then
		text = text:match("^(.*\n)") or ""
	end
	local rows = {}
	local n = 0
	for line in text:gmatch("([^\n]*)\n?") do
		n = n + 1
		local c = splitColumns(line)
		if c[1] == "f" or c[1] == "pre" then
			table.remove(c, 1)
		end
		if line:match("%S") and line:sub(1, 1) ~= "#" and c[1] ~= "dt" then
			rows[#rows + 1] = { n = n, c = c }
		end
	end
	return rows
end

-- Entries are found by file name alone, in any order and folder, any case and
-- with any extension; `mimetype` isn't needed.
local function decodeZip(data)
	local found = {}
	for _, e in ipairs(Zip.read(data)) do
		local base = e.name:gsub("\\", "/"):match("[^/]*$"):lower()
		local key = base:match("^([^.]+)")
		if key and not e.name:lower():find("__macosx", 1, true) and not found[key] and e.data then
			found[key] = e
		end
	end
	local info = found.info
	if not info then
		error("no info.json", 0)
	end
	local header = json.decode(info.data)
	assert(type(header) == "table", "info.json isn't an object")
	local result = found.result
	if result then
		local ok, t = pcall(json.decode, result.data)
		if ok and type(t) == "table" then
			for k, v in pairs(t) do
				header[k] = v
			end
			header.complete = true
		end
	end
	local preDts = {}
	if found.pre then
		for _, row in ipairs(tsvRows(found.pre.data, not found.pre.complete)) do
			local d = tonumber(row.c[1])
			if not d then
				error("pre line " .. row.n .. ": bad dt", 0)
			end
			preDts[#preDts + 1] = d
		end
	end
	local frames = {}
	if found.frames then
		local state = newFrameState()
		for _, row in ipairs(tsvRows(found.frames.data, not found.frames.complete)) do
			local ok, f = pcall(decodeFrame, row.c, 1, state)
			if not ok then
				error("frames line " .. row.n .. ": " .. tostring(f), 0)
			end
			frames[#frames + 1] = f
		end
	end
	return header, frames, preDts
end

local NO_INPUTS = { pressed = {}, released = {}, down = {} }

local ffi = require("ffi")
local dbuf = ffi.new("double[1]")

-- The old binary format. `inputNames` is nil before v3. Returns the frames and
-- (v3) the pre-start dts.
local function decodeFrames(s, count, hasMouse, inputNames)
	local pos = 1
	local function d()
		if pos + 7 > #s then
			error("replay data is truncated")
		end
		ffi.copy(dbuf, s:sub(pos, pos + 7), 8)
		pos = pos + 8
		return dbuf[0]
	end
	local function u()
		local n, mul = 0, 1
		while true do
			local b = s:byte(pos)
			if not b then
				error("replay data is truncated")
			end
			pos = pos + 1
			if b < 128 then
				return n + b * mul
			end
			n = n + (b - 128) * mul
			mul = mul * 128
		end
	end
	local function sv()
		local n = u()
		if n % 2 == 0 then
			return n / 2
		end
		return -(n + 1) / 2
	end

	local preDts
	if inputNames then
		preDts = {}
		for i = 1, u() do
			preDts[i] = d()
		end
	end
	local frames = {}
	local pdt, pb1, pb2, pa, mx, my = 0, 0, 0, 0, 0, 0
	local t = 0
	for i = 1, count do
		local flags = u()
		local f = {
			beats = {},
			taps = {},
			angles = {},
			pause = flags % 1024 >= 512,
			resume = flags % 2048 >= 1024,
			extPause = flags % 4096 >= 2048,
		}
		pdt = pdt + sv()
		f.dt = pdt * 60 / US
		t = t + (pdt + sv()) / US
		f.t = t
		if inputNames then
			f.dt = d()
		end
		for _ = 1, flags % 8 do
			local b = sv() + 2 * pb1 - pb2
			pb2, pb1 = pb1, b
			f.beats[#f.beats + 1] = b / BEAT_Q
		end
		for _ = 1, math.floor(flags / 8) % 8 do
			f.taps[#f.taps + 1] = u()
		end
		for _ = 1, math.floor(flags / 64) % 8 do
			pa = pa + sv()
			f.angles[#f.angles + 1] = pa / ANGLE_Q
		end
		if hasMouse then
			mx, my = mx + sv(), my + sv()
			f.mx, f.my = mx / MOUSE_Q, my / MOUSE_Q
		end
		if inputNames then
			f.inputs = NO_INPUTS
			if flags % 8192 >= 4096 then
				f.inputs = { pressed = {}, released = {}, down = {} }
				for _ = 1, u() do
					local c = u()
					f.inputs[INPUT_KINDS[c % 3 + 1]][inputNames[math.floor(c / 3) + 1]] = true
				end
			end
			f.mb = { 0, 0, 0, 0 }
			if flags >= 8192 then
				for j = 1, 4 do
					f.mb[j] = sv()
				end
			end
		end
		frames[i] = f
	end
	return frames, preDts
end

-- json.encode chokes on functions and userdata (variants can carry loaded
-- images), so copy out just the plain data.
local function plain(v, depth)
	local t = type(v)
	if t == "string" or t == "number" or t == "boolean" then
		return v
	end
	if t ~= "table" or depth > 8 then
		return nil
	end
	local out = {}
	for k, x in pairs(v) do
		if type(k) == "string" or type(k) == "number" then
			out[k] = plain(x, depth + 1)
		end
	end
	return out
end

local function parseReplay(data)
	if data:sub(1, 2) == "PK" then
		local ok, header, frames, preDts = pcall(decodeZip, data)
		if not ok then
			return nil, "bad replay: " .. tostring(header)
		end
		if not header.complete then
			header.ending = "incomplete"
		end
		return header, frames, preDts
	end
	if data:sub(1, 2) == "\31\139" then
		local ok, text = pcall(gunzipMembers, data)
		if not ok then
			return nil, "bad replay file: " .. tostring(text)
		end
		if not TEXT_MAGICS[text:match("^[^\n]*\n")] then
			return nil, "not a replay file"
		end
		local ok2, header, frames, preDts = pcall(decodeText, text)
		if not ok2 then
			return nil, "bad replay: " .. tostring(header)
		end
		if not header.complete and header.version >= 5 then
			header.ending = "incomplete"
		end
		return header, frames, preDts
	end
	local magicEnd = data:find("\n", 1, true)
	local version = magicEnd and BINARY_VERSIONS[data:sub(1, magicEnd)]
	if not version then
		return nil, "not a replay file"
	end
	-- the game's json.encode puts newlines in, so the header is length-prefixed
	local nl = data:find("\n", magicEnd + 1, true)
	local len = nl and tonumber(data:sub(magicEnd + 1, nl - 1))
	if not len then
		return nil, "replay header is truncated"
	end
	local headerEnd = nl + len
	local ok, header = pcall(json.decode, data:sub(nl + 1, headerEnd))
	if not ok then
		return nil, "bad replay header: " .. tostring(header)
	end
	local ok2, frames, preDts = pcall(function()
		local data = love.data.decompress("string", "zlib", data:sub(headerEnd + 1))
		return decodeFrames(data, header.frames, version >= 2, version >= 3 and (header.inputNames or {}) or nil)
	end)
	if not ok2 then
		return nil, "bad replay data: " .. tostring(frames)
	end
	return header, frames, preDts
end

-- --- settings that change how a play is judged or drawn ----------------------

local SETTINGS = {
	{ "options", "accessibility" },
	{ "options", "game", "inputOffset" },
	{ "options", "game", "hidePaddle" },
	{ "options", "game", "disableClick" },
	{ "costumes", "currentCostume" },
}

local function getPath(path)
	local t = savedata
	for i = 1, #path - 1 do
		t = t and t[path[i]]
	end
	return t, path[#path]
end

local function captureSettings()
	local out = {}
	for _, path in ipairs(SETTINGS) do
		local t, k = getPath(path)
		out[table.concat(path, ".")] = t and plain(t[k], 0)
	end
	return out
end

-- Swaps the given settings into savedata and returns what was there, so
-- calling it again with the return value undoes it. With `merge`, recorded
-- tables are laid over a copy of the current ones, so options added since the
-- recording keep their current value instead of going missing.
local function swapSettings(settings, merge)
	local old = {}
	for _, path in ipairs(SETTINGS) do
		local key = table.concat(path, ".")
		local t, k = getPath(path)
		local v = settings[key]
		if t and v ~= nil then
			if merge and type(v) == "table" and type(t[k]) == "table" then
				local merged = {}
				for mk, mv in pairs(t[k]) do
					merged[mk] = mv
				end
				for mk, mv in pairs(v) do
					merged[mk] = mv
				end
				v = merged
			end
			old[key] = t[k]
			t[k] = v
		end
	end
	return old
end

local baseSave = sdfunc.save
function sdfunc.save(...)
	local p = R.player
	if p and p.realSettings then
		local replaySettings = swapSettings(p.realSettings)
		local res = { baseSave(...) }
		swapSettings(replaySettings)
		return unpack(res)
	end
	return baseSave(...)
end

-- --- environment -------------------------------------------------------------
-- What else might have affected a play, so a replay that doesn't match can be
-- explained. Files are hashed on a thread; a tree's hash is the sha256 of its
-- manifest, sorted "path\tsha256\n" lines with paths relative to the root.

local HASHER = [[
require("love.filesystem")
require("love.data")
local jobs, done = ...

local function set(s)
	local t = {}
	for x in (s or ""):gmatch("[^\n]+") do
		t[x] = true
	end
	return t
end

local function sha(data)
	return love.data.encode("string", "hex", love.data.hash("string", "sha256", data))
end

-- costumes can be nested in category folders
local function findCostume(dir, name)
	for _, item in ipairs(love.filesystem.getDirectoryItems(dir)) do
		local p = dir .. "/" .. item
		if love.filesystem.getInfo(p .. "/costume.json") then
			if item == name then
				return p
			end
		elseif #love.filesystem.getDirectoryItems(p) > 0 then
			local found = findCostume(p, name)
			if found then
				return found
			end
		end
	end
end

while true do
	local job = jobs:demand()
	if job == "stop" then
		return
	end
	local root = job.root
	if job.costume then
		root = nil
		for dir in job.costume:gmatch("[^\n]+") do
			root = findCostume(dir, job.name)
			if root then
				break
			end
		end
	end
	local excludeTop, excludeReal = set(job.excludeTop), set(job.excludeReal)
	local lines = {}
	local function walk(dir, rel)
		for _, item in ipairs(love.filesystem.getDirectoryItems(dir)) do
			local p = dir == "" and item or dir .. "/" .. item
			local r = rel == "" and item or rel .. "/" .. item
			if not (rel == "" and excludeTop[item]) and not excludeReal[love.filesystem.getRealDirectory(p) or ""] then
				local info = love.filesystem.getInfo(p)
				-- physfs reports symlinks without saying what they point at
				if info and (info.type == "directory" or info.type == "symlink" and #love.filesystem.getDirectoryItems(p) > 0) then
					walk(p, r)
				elseif info then
					local data = love.filesystem.read(p)
					lines[#lines + 1] = r .. "\t" .. (data and sha(data) or "unreadable")
				end
			end
		end
	end
	if root then
		walk(root, "")
	end
	table.sort(lines)
	done:push({ id = job.id, root = root or "", manifest = #lines > 0 and table.concat(lines, "\n") .. "\n" or "" })
end
]]

local hasher = { jobs = love.thread.newChannel(), done = love.thread.newChannel(), results = {}, pending = {}, discard = {} }
hasher.thread = love.thread.newThread(love.filesystem.newFileData(HASHER, "shelly-replay-hash.lua"))
hasher.thread:start(hasher.jobs, hasher.done)

local function hashTree(id, job)
	job.id = id
	hasher.pending[id] = true
	hasher.results[id] = nil
	hasher.jobs:push(job)
end

local function parseManifest(r)
	local files, count = {}, 0
	for path, h in r.manifest:gmatch("([^\t\n]+)\t([^\n]+)") do
		files[path] = h
		count = count + 1
	end
	return {
		root = r.root,
		hash = love.data.encode("string", "hex", love.data.hash("string", "sha256", r.manifest)),
		count = count,
		files = files,
	}
end

local function collectHashes(wait, id)
	if wait and hasher.thread:getError() then
		log("replay: hashing failed: " .. hasher.thread:getError(), "warning")
		wait = nil
	end
	while true do
		local r
		if wait and hasher.pending[id] then
			r = hasher.done:demand(wait)
			if not r then
				local err = hasher.thread:getError()
				log("replay: gave up waiting for hashes of " .. id .. (err and ": " .. err or ""), "warning")
				return
			end
		else
			r = hasher.done:pop()
		end
		if not r then
			return
		end
		hasher.pending[r.id] = nil
		if hasher.discard[r.id] then
			hasher.discard[r.id] = nil
		else
			hasher.results[r.id] = parseManifest(r)
		end
	end
end

-- The game's files can be ~100MB, so they're summarised per top-level folder.
local function summarise(tree)
	local groups, lines = {}, {}
	for path, h in pairs(tree.files) do
		local top = path:match("^[^/]+")
		groups[top] = groups[top] or {}
		table.insert(groups[top], path .. "\t" .. h)
	end
	for top, g in pairs(groups) do
		table.sort(g)
		lines[top] = love.data.encode("string", "hex",
			love.data.hash("string", "sha256", table.concat(g, "\n") .. "\n"))
	end
	return { hash = tree.hash, count = tree.count, folders = lines }
end

do
	local excludeTop = { "levels", "costumes", "Mods", bbpModsDir or "Mods" }
	hashTree("game", {
		root = "",
		excludeTop = table.concat(excludeTop, "\n"),
		excludeReal = love.filesystem.getSaveDirectory(),
	})
	for id, m in pairs(bbp and bbp.loader.mods or {}) do
		hashTree("mod:" .. id, { root = m.path, excludeTop = ".lovelyignore\n.nolovelyignore\nconfig.json" })
	end
end

local function lovelyVersion()
	local ok, lovely = pcall(require, "lovely")
	return ok and type(lovely) == "table" and lovely.version or nil
end

-- Things that are already known when a level starts.
local function captureEnvironment(g)
	local w, h, flags = love.window.getMode()
	local joysticks = {}
	for _, j in ipairs(love.joystick.getJoysticks()) do
		joysticks[#joysticks + 1] = { name = j:getName(), guid = j:getGUID(), gamepad = j:isGamepad() }
	end
	local name, gver, vendor, device = love.graphics.getRendererInfo()
	local maj, min, rev, codename = love.getVersion()
	return {
		gameVersion = version,
		love = string.format("%d.%d.%d %s", maj, min, rev, codename),
		lovely = lovelyVersion(),
		os = love.system.getOS(),
		renderer = { name = name, version = gver, vendor = vendor, device = device },
		window = { width = w, height = h, flags = plain(flags, 0) },
		joysticks = joysticks,
		options = plain(savedata.options, 0),
		costume = savedata.costumes and savedata.costumes.currentCostume,
		theFunnyIsActivated = TheFunnyIsActivated,
		restartOn = g.restartOn,
		noBarelyJudgements = g.noBarelyJudgements,
		startedFrom = returnData and returnData.state,
		uptime = love.timer.getTime(),
	}
end

local function startTreeHashes(r)
	r.hashIds = { level = "level:" .. tostring(r), costume = "costume:" .. tostring(r) }
	hashTree(r.hashIds.level, { root = (r.cLevel or ""):gsub("/$", "") })
	local costume = savedata.costumes and savedata.costumes.currentCostume
	if costume and costume ~= "none" then
		hashTree(r.hashIds.costume, { costume = "costumes\nCustom Costumes\nWorkshop", name = costume })
	else
		r.hashIds.costume = nil
	end
end

-- Waits for anything still being hashed: a play rarely ends that soon.
local function finishEnvironment(r)
	local env = r.env
	local res = hasher.results
	for _, id in pairs(r.hashIds) do
		collectHashes(10, id)
	end
	collectHashes(10, "game")
	env.level = res[r.hashIds.level] and plain(res[r.hashIds.level], 0)
	env.costumeFiles = r.hashIds.costume and res[r.hashIds.costume] and plain(res[r.hashIds.costume], 0)
	env.game = res.game and summarise(res.game)
	env.mods = {}
	for id, m in pairs(bbp and bbp.loader.mods or {}) do
		collectHashes(10, "mod:" .. id)
		local t = res["mod:" .. id]
		env.mods[id] = {
			version = m.version,
			enabled = m.enabled and true or false,
			config = plain(m.config, 0),
			hash = t and t.hash,
			files = t and plain(t.files, 0),
		}
	end
	for _, id in pairs(r.hashIds) do
		res[id] = nil
	end
	return env
end

-- --- recording ---------------------------------------------------------------

local function newFrame()
	return { beats = {}, taps = {}, angles = {}, inputs = {}, inputSeen = {} }
end

local function slug(s)
	s = tostring(s or "replay"):gsub("[^%w%-_ ]", ""):gsub("%s+", "_")
	if s == "" then
		s = "replay"
	end
	return s:sub(1, 48)
end

local function writeRaw(r, bytes)
	if r.file and not r.file:write(bytes) then
		log("replay: failed to write " .. r.path, "warning")
		r.file:close()
		r.file = nil
	end
end

local function flushFrames(r)
	if #r.pending > 0 then
		r.zip:write(table.concat(r.pending, "\n") .. "\n")
		r.pending = {}
	end
	r.flushedAt = r.realT
end

-- When the level starts. The rest of the header goes in result.json.
local function startFile(r)
	local g = r.state
	local metadata = g.level and g.level.metadata or {}
	local header = {
		version = 7,
		level = r.level,
		cLevel = r.cLevel,
		variant = plain(r.variant, 0),
		songName = metadata.songName,
		artist = metadata.artist,
		rateMod = r.rateMod,
		seed = r.seed,
		settings = r.settings,
		cursor = r.cursor,
		recordedAt = os.time(),
	}
	local pre = { "dt" }
	for _, d in ipairs(r.preDts) do
		pre[#pre + 1] = num(d)
	end
	love.filesystem.createDirectory(DIR)
	r.name = header.recordedAt .. "-" .. slug(metadata.songName)
	r.path = DIR .. "/" .. r.name .. EXT
	r.file = love.filesystem.newFile(r.path, "w")
	if not r.file then
		log("replay: can't write " .. r.path, "warning")
	end
	r.pending = {}
	r.zip = Zip.newWriter(function(bytes)
		writeRaw(r, bytes)
	end)
	-- first and stored, so the file starts with "mimetype" and the type at byte 38, as in EPUB/ODF
	r.zip:add("mimetype", MIMETYPE, false)
	r.zip:add("info.json", json.encode(header), true)
	r.zip:add("pre.tsv", table.concat(pre, "\n") .. "\n", true)
	r.zip:open("frames.tsv")
	r.zip:write(FRAME_COLUMNS .. "\n")
	r.flushedAt = 0
end

local function finishFile(r, ending)
	local g = r.state
	flushFrames(r)
	local trailer = {
		ending = ending,
		duration = r.lastT,
		env = finishEnvironment(r),
		result = {
			misses = g.misses,
			barelies = g.barelies,
			hits = g.hits,
			maxHits = g.maxHits,
			maxCombo = g.maxCombo,
		},
	}
	r.zip:close()
	r.zip:add("result.json", json.encode(trailer), true)
	r.zip:finish()
	if not r.file then
		return
	end
	r.file:close()
	local path = r.path
	if ending ~= "results" then
		path = DIR .. "/" .. r.name .. "-" .. ending .. EXT
		local base = love.filesystem.getSaveDirectory() .. "/"
		local ok, err = os.rename(base .. r.path, base .. path)
		if not ok then
			log("replay: can't rename " .. r.path .. ": " .. tostring(err), "warning")
			path = r.path
		end
	end
	R.lastSaved = path
	log("saved replay " .. path .. " (" .. r.count .. " frames)")
end

-- Once the play's Game state has been left: for the results screen, a restart
-- (the new Game is already cs) or anything else.
local function finishRecording(r)
	local ending = r.state.results and "results" or cs.name == "Game" and "restart" or "quit"
	if r.file and r.count > 0 and (ending == "results" or cfg.replaySaveUnfinished ~= false) then
		finishFile(r, ending)
		return
	end
	if r.file then
		r.file:close()
		love.filesystem.remove(r.path)
	end
	for _, id in pairs(r.hashIds) do
		if hasher.pending[id] then
			hasher.discard[id] = true
		end
		hasher.results[id] = nil
	end
end

-- Called with the update loop's own dt, from the Gamestate.update wrapper.
local baseUpdate = Gamestate.update

local function recordUpdate(self, dt)
	local r = rec
	local wasPending, wasPaused = self.startPending, self.paused
	if not r.started then
		baseUpdate(self, dt)
		-- restarted: Gamestate:init already finished r
		if rec ~= r then
			return
		end
		-- the level's entities exist (and see dt) from the update the level data arrives in
		if self.level then
			r.preDts[#r.preDts + 1] = dt
		end
		if wasPending and not self.startPending then
			r.started = true
			r.env = captureEnvironment(self)
			-- otherwise the game hides the OS cursor and draws its own
			local opts = savedata.options.game
			if opts.cursorMode == "default" and opts.circleSnap == "disabled" then
				local ok, c = pcall(osCursor.capture)
				if ok then
					r.cursor = c
				else
					log("replay: couldn't capture the OS cursor: " .. tostring(c), "warning")
				end
			end
			r.rateMod = self.rateMod
			r.endPaused = self.paused
			r.pendingReal = 0
			startFile(r)
			reseed(r.seed + 1)
		end
		return
	end

	local f = newFrame()
	f.extPause = wasPaused and not r.endPaused
	local function sampleMb()
		f.mb = { mouse.pressed or 0, mouse.altpress or 0, mouse.sxInteger or 0, mouse.syInteger or 0 }
	end
	sampleMb()
	-- Gamestate.update starts with mouse:update
	local mouseUpdate = rawget(mouse, "update")
	mouse.update = function(...)
		mouseUpdate(...)
		sampleMb()
	end
	r.cur = f
	for _, kind in ipairs(INPUT_KINDS) do
		local base = maininput[kind]
		maininput[kind] = function(m, name)
			local v = base(m, name)
			local q = kind .. ":" .. name
			if v and not f.inputSeen[q] then
				f.inputSeen[q] = true
				f.inputs[#f.inputs + 1] = q
			end
			return v
		end
	end
	baseUpdate(self, dt)
	maininput.pressed, maininput.released, maininput.down = nil, nil, nil
	mouse.update = mouseUpdate
	r.cur = nil
	if rec ~= r then
		return
	end
	f.pause = (not wasPaused) and self.paused
	f.resume = wasPaused and not self.paused
	r.endPaused = self.paused
	f.dt = dt
	r.realT = r.realT + r.pendingReal
	f.t = round(r.realT * US) / US
	-- t is left out when the decoder's sum of dts rounds to it
	local tCol = "-"
	r.predT = r.predT + dt / 60
	if round(r.predT * US) / US ~= f.t then
		tCol = num(r.realT)
		r.predT = r.realT
	end
	f.mx = mouse.rx or 0
	f.my = mouse.ry or 0
	r.pendingReal = 0
	r.count = r.count + 1
	r.lastT = f.t
	r.pending[#r.pending + 1] = encodeFrame(f, tCol)
	if r.realT - r.flushedAt >= FLUSH_SECONDS then
		flushFrames(r)
	end
end

-- --- replay ------------------------------------------------------------------

local Player = {}
Player.__index = Player

local function noInput()
	return false
end

local function leaveCurrentState()
	if cs.leave then
		cs:leave()
	end
	if cs.menuMusicManager then
		cs.menuMusicManager:stop()
	end
	if cs.bg then
		cs.bg.delete = true
	end
	em.clear()
end

function Player:spawn()
	local p = self
	cLevel = self.header.cLevel
	local g = bs.load("Game")
	cs = g
	g.rateMod = self.header.rateMod
	self.state = g
	self.started = false
	self.idx = 1
	self.pos = 0
	self.clock = 0
	self.finished = false
	self.reachedResults = false
	self.desync = 0
	self.lastBeat, self.lastAngle, self.lastRealT, self.consumed = nil, nil, 0, 0
	self.lastMouse, self.cursor = nil, nil
	self.resultsArgs = nil
	self.preIdx = 0

	self.realGoToResults = g.goToResults
	g.goToResults = function(st, ...)
		if not st.results then
			p.resultsArgs = { n = select("#", ...), ... }
		end
		st.results = true
		p.reachedResults = true
	end
	g.restartLevel = function() end
	g.quitLevel = function() end
	local basePause = g.pauseGame
	g.pauseGame = function(st)
		if p.allowPause then
			return basePause(st)
		end
	end

	g:init(self.header.level, self.header.variant)
	g.pauseTimer = 0
end

function R.watch(data, name)
	local header, frames, preDts = parseReplay(data)
	if not header then
		log("can't play replay " .. tostring(name) .. ": " .. frames, "warning")
		R.message = "can't play replay: " .. frames
		return
	end

	local p = setmetatable({
		header = header,
		frames = frames,
		preDts = preDts,
		name = name and name:gsub("^.*/", ""):gsub("%.bbreplay$", ""):gsub("%.sbbr%.zip$", "") or "replay",
		total = #frames > 0 and frames[#frames].t or 0,
		speed = 1,
		paused = false,
		showOverlay = true,
	}, Player)

	local c = header.cursor
	if c and c.png then
		local ok, img = pcall(function()
			local file = love.filesystem.newFileData(love.data.decode("string", "base64", c.png), "cursor.png")
			return love.graphics.newImage(love.image.newImageData(file))
		end)
		if ok then
			local f = c.resize == "nearest" and "nearest" or "linear"
			img:setFilter(f, f)
			p.osCursor = { info = c, image = img, png = love.data.decode("string", "base64", c.png) }
		else
			log("replay: bad cursor image: " .. tostring(img), "warning")
		end
	end

	if header.env then
		p.envPending = true
		hashTree("watch:level", { root = (header.cLevel or ""):gsub("/$", "") })
	end

	leaveCurrentState()
	R.player = p
	p.realSettings = swapSettings(header.settings or {}, true)
	p.mouseHidden = mouse.hidden
	mouse.hidden = true
	p:spawn()
end

-- What differs between the recording's environment and now, or nil.
local function names(t, max)
	table.sort(t)
	if #t > max then
		return table.concat(t, ", ", 1, max) .. ", +" .. (#t - max)
	end
	return table.concat(t, ", ")
end

local function diffFiles(old, new)
	local out = {}
	for path, h in pairs(old or {}) do
		if not new[path] then
			out[#out + 1] = path .. " missing"
		elseif new[path] ~= h then
			out[#out + 1] = path
		end
	end
	for path in pairs(new) do
		if not (old or {})[path] then
			out[#out + 1] = path .. " added"
		end
	end
	return out
end

function Player:compareEnvironment()
	local env, res = self.header.env, hasher.results
	local parts = {}
	if env.gameVersion ~= version then
		parts[#parts + 1] = "game version"
	end
	if env.game and res.game and env.game.hash ~= res.game.hash then
		local now = summarise(res.game).folders
		local folders = {}
		for top, h in pairs(env.game.folders or {}) do
			if now[top] ~= h then
				folders[#folders + 1] = top
			end
		end
		for top in pairs(now) do
			if not (env.game.folders or {})[top] then
				folders[#folders + 1] = top
			end
		end
		parts[#parts + 1] = "game files (" .. names(folders, 4) .. ")"
	end
	local level = res["watch:level"]
	if env.level and level and env.level.hash ~= level.hash then
		parts[#parts + 1] = "level (" .. names(diffFiles(env.level.files, level.files), 3) .. ")"
	end
	local mods = {}
	for id, m in pairs(env.mods or {}) do
		local now = bbp and bbp.loader.mods[id]
		local t = res["mod:" .. id]
		if m.enabled and not (now and now.enabled) then
			mods[#mods + 1] = id .. " missing"
		elseif m.enabled and t and m.hash ~= t.hash then
			mods[#mods + 1] = id
		end
	end
	for id, now in pairs(bbp and bbp.loader.mods or {}) do
		if now.enabled and not ((env.mods or {})[id] or {}).enabled then
			mods[#mods + 1] = id .. " added"
		end
	end
	if #mods > 0 then
		parts[#parts + 1] = "mods (" .. names(mods, 3) .. ")"
	end
	if #parts > 0 then
		return "differs from the recording: " .. table.concat(parts, "; ")
	end
end

-- Hashes still coming in are checked again on later frames.
function Player:checkEnvironment()
	if not self.envPending then
		return
	end
	collectHashes()
	for id in pairs(hasher.pending) do
		if id == "game" or id == "watch:level" or id:match("^mod:") then
			return
		end
	end
	self.envPending = false
	self.envDiff = self:compareEnvironment()
	if self.envDiff then
		log("replay " .. self.name .. " " .. self.envDiff, "warning")
	end
end

function R.watchFile(path)
	local data = love.filesystem.read(path)
	if not data then
		R.message = "can't read " .. path
		return
	end
	R.watch(data, path)
end

function Player:mute(on)
	if on and not self.savedVolume then
		self.savedVolume = love.audio.getVolume()
		love.audio.setVolume(0)
	elseif not on and self.savedVolume then
		love.audio.setVolume(self.savedVolume)
		self.savedVolume = nil
	end
end

function Player:owns(state)
	return state == self.state or (state ~= nil and state == self.resultsState)
end

function Player:cleanup()
	R.player = nil
	self:mute(false)
	if self.resultsState then
		self.resultsState:leave()
		self.resultsState = nil
	end
	if self.realSettings then
		swapSettings(self.realSettings)
		self.realSettings = nil
	end
	mouse.hidden = self.mouseHidden
	if self.export then
		self:stopExport()
	end
end

-- Game:leave needs the level loaded (vfx is set up by then).
local function leaveGame(g)
	if g.vfx then
		g:leave()
	else
		if g.loadThread then
			g.loadThread:release()
		end
		em.clear()
	end
end

function Player:requestExit()
	R.queue = function()
		local g = self.state
		self:cleanup()
		if cs ~= g then
			return
		end
		leaveGame(g)
		local rd = returnData or { state = "Menu", vars = {} }
		cs = bs.load(rd.state)
		for k, v in pairs(rd.vars or {}) do
			cs[k] = v
		end
		cs:init()
	end
end

-- Restart the level from scratch and fast-forward to `t`.
function Player:restartAt(t)
	leaveGame(self.state)
	self:spawn()
	self.seekTarget = t
end

function Player:seek(t)
	t = math.max(0, math.min(t, self.total))
	if t < self.pos or not self.started and self.pos > 0 then
		self:restartAt(t)
	else
		self.seekTarget = t
	end
end

-- What a baton method returns during a replayed step. Before v3 only the
-- keypresses that paused/resumed the original play are known.
local function stepInput(f, kind)
	if f.inputs then
		local set = f.inputs[kind]
		return function(_, name)
			return set[name] or false
		end
	end
	if kind ~= "pressed" then
		return noInput
	end
	return function(_, name)
		return (name == "pause" and f.pause) or (name == "back" and f.resume) or false
	end
end

local MOUSE_BUTTONS = { "pressed", "altpress", "sxInteger", "syInteger" }

function Player:step(f, synthetic)
	local g = self.state
	self.cur = f
	self.bi, self.ti, self.ai = 0, 0, 0

	if f.extPause then
		self.allowPause = true
		g:pauseGame()
		self.allowPause = false
	end

	-- set again afterwards because circle snap writes mouse.rx/ry in Player:update
	local function injectMouse()
		if f.mx then
			mouse.rx, mouse.ry = f.mx, f.my
		end
	end
	if f.mx then
		self.cursor = { f.mx, f.my }
	end
	injectMouse()

	local liveMb
	if f.mb then
		liveMb = {}
		for i, k in ipairs(MOUSE_BUTTONS) do
			liveMb[i] = mouse[k]
		end
	end
	-- Gamestate.update starts with mouse:update, which would bring back the live mouse
	local mouseUpdate = rawget(mouse, "update")
	mouse.update = function(...)
		mouseUpdate(...)
		injectMouse()
		if f.mb then
			for i, k in ipairs(MOUSE_BUTTONS) do
				mouse[k] = f.mb[i]
			end
		end
	end

	local savedDt = dt
	dt = f.dt
	maininput.pressed = stepInput(f, "pressed")
	maininput.released = stepInput(f, "released")
	maininput.down = stepInput(f, "down")
	self.allowPause = true
	self.stepT = f.t
	self.stepped = true
	local ok, err = pcall(baseUpdate, g, f.dt)
	self.allowPause = false
	maininput.pressed, maininput.released, maininput.down = nil, nil, nil
	mouse.update = mouseUpdate
	if liveMb then
		for i, k in ipairs(MOUSE_BUTTONS) do
			mouse[k] = liveMb[i]
		end
	end
	dt = savedDt
	self.cur = nil
	injectMouse()
	if self.export then
		self:flushSounds()
		self:logSong()
		self:logSongVolume()
	end
	self.stepT = nil
	if not ok then
		error(err, 0)
	end

	-- The original's goToResults (or quit, or restart) cleared the entities
	-- partway through its last frame, so the player never consumed that frame's angle.
	if not synthetic then
		local cutShort = self.header.ending ~= "results" and self.idx > #self.frames
		if not self.reachedResults and not cutShort and (self.bi ~= #f.beats or self.ti ~= #f.taps or self.ai ~= #f.angles) then
			self.desync = self.desync + 1
		end
		self.lastBeat = f.beats[#f.beats] or self.lastBeat
		self.lastAngle = f.angles[#f.angles] or self.lastAngle
		self.lastMouse = f.mx and { f.mx, f.my } or self.lastMouse
		self.lastRealT = f.t
		self.consumed = 0
	end
	self.pos = f.t
end

-- An extra step at time t, partway to the next recorded frame, with the beat
-- and angle interpolated and that frame's dt split between the two.
function Player:interpolatedStep(t)
	local f = self.frames[self.idx]
	if not f or not self.lastBeat or not self.lastAngle or t <= self.pos
		or #f.beats ~= 1 or #f.angles ~= 1 or f.pause or f.resume or f.extPause then
		return
	end
	local span = f.t - self.lastRealT
	if span <= 0 then
		return
	end
	local a = (t - self.lastRealT) / span
	local da = (f.angles[1] - self.lastAngle + 180) % 360 - 180
	local stepDt = f.dt * (t - self.pos) / span
	local taps = {}
	for i = 1, #f.taps do
		taps[i] = 0
	end
	local mx, my
	if f.mx and self.lastMouse then
		mx = self.lastMouse[1] + (f.mx - self.lastMouse[1]) * a
		my = self.lastMouse[2] + (f.my - self.lastMouse[2]) * a
	end
	self:step({
		t = t,
		dt = stepDt,
		beats = { self.lastBeat + (f.beats[1] - self.lastBeat) * a },
		angles = { self.lastAngle + da * a },
		taps = taps,
		mx = mx,
		my = my,
	}, true)
	self.consumed = self.consumed + stepDt
end

function Player:advanceTo(t, budget, limit)
	local deadline = budget and love.timer.getTime() + budget
	local steps = 0
	while self.idx <= #self.frames and self.frames[self.idx].t <= t and steps ~= limit do
		steps = steps + 1
		local f = self.frames[self.idx]
		if self.consumed > 0 then
			f = setmetatable({ dt = f.dt - self.consumed }, { __index = f })
		end
		self.idx = self.idx + 1
		self:step(f)
		if cs ~= self.state then
			return
		end
		if deadline and love.timer.getTime() > deadline then
			return
		end
	end
	if self.idx > #self.frames and not self.finished then
		self.finished = true
		self:setPaused(true)
	end
end

function Player:syncAudio()
	local src = cs.source
	if not (src and src.source) or self.export or self.seekTarget then
		return
	end
	local pitch = (cs.rateMod or 1) * self.speed
	if src.pitch ~= pitch then
		src:setPitch(pitch)
	end
	local tp = src:findTimingPointByBeat(cs.cBeat)
	local want = tp.time + (cs.cBeat - tp.beat) * 60 / tp.bpm
	if math.abs(src:getTime() - want) > 0.05 then
		src:setTime(want)
	end
end

function Player:setPaused(paused)
	self.paused = paused
	local src = self.state.source
	if paused and src and src.source then
		src.source:pause()
	end
end

local function hasPlaySound(level)
	for _, v in ipairs(level.events) do
		if v.type == "playSound" then
			return true
		end
	end
	return false
end

-- The recorded pre-start dts, with the start held back (pauseTimer) until the
-- last one, and 0 while the level is still loading.
function Player:preStartDt(g, realDt)
	local pre = self.preDts
	if not pre or #pre == 0 then
		return realDt
	end
	g.pauseTimer = math.huge
	if not g.level then
		return 0
	end
	if self.preIdx < #pre - 1 then
		self.preIdx = self.preIdx + 1
		return pre[self.preIdx]
	end
	if g.preloadSoundData or not hasPlaySound(g.level) then
		self.preIdx = #pre
		g.pauseTimer = 0
		return pre[#pre]
	end
	return 0
end

function Player:update(g, realDt)
	local d = love.timer.getDelta()
	self:checkEnvironment()

	if not self.started then
		local savedPressed = maininput.pressed
		maininput.pressed = noInput
		baseUpdate(g, self:preStartDt(g, realDt))
		maininput.pressed = savedPressed
		self.stepped = true
		if not g.startPending then
			self.started = true
			reseed(self.header.seed + 1)
		end
	elseif self.seekTarget then
		self:mute(true)
		self:advanceTo(self.seekTarget, 0.03)
		if self.pos >= self.seekTarget or self.finished or self.frames[self.idx].t > self.seekTarget then
			self.clock = self.seekTarget
			self.seekTarget = nil
			if not self.export then
				self:mute(false)
			end
			if self.paused then
				self:setPaused(true)
			end
		end
	elseif self.export then
		self:exportUpdate()
	elseif not self.paused then
		self.clock = math.min(self.clock + d * self.speed, self.total)
		self:advanceTo(self.clock)
	end

	love.mouse.setVisible(true)
	love.mouse.setRelativeMode(false)
	love.mouse.setGrabbed(false)
end

-- --- hooks -------------------------------------------------------------------

function R.beatHook()
	if rec and rec.cur and cs == rec.state then
		local b = rec.cur.beats
		b[#b + 1] = cs.cBeat
	end
	local p = R.player
	if p and p.cur then
		p.bi = p.bi + 1
		local b = p.cur.beats[p.bi]
		if b then
			cs.cBeat = b
		end
		p.stepBeat = cs.cBeat
		p:syncAudio()
	end
end

function R.angleHook(pl)
	if pl ~= PlayerData.players[1].p then
		return
	end
	if rec and rec.cur and cs == rec.state then
		local a = rec.cur.angles
		a[#a + 1] = pl.angle
	end
	local p = R.player
	if p and p.cur then
		p.ai = p.ai + 1
		local a = p.cur.angles[p.ai]
		if a then
			pl.angle = a
		end
	end
end

local baseGetTapInputs = GameManager.getTapInputs
function GameManager:getTapInputs()
	local p = R.player
	if p and p.cur then
		p.ti = p.ti + 1
		local t = p.cur.taps[p.ti] or 0
		return t % 2 == 1, t >= 2
	end
	local pressed, released = baseGetTapInputs(self)
	if rec and rec.cur and cs == rec.state then
		local t = rec.cur.taps
		t[#t + 1] = (pressed and 1 or 0) + (released and 2 or 0)
	end
	return pressed, released
end

-- OpenAL output can't be read back, so during an export every sound effect is
-- logged and mixed into sfx.wav. playOne is deduped per step rather than per
-- love.update, matching the original play's one step per update.
local baseTePlay = te.play
local baseTePlayOne = te.playOne

local function exporting()
	local p = R.player
	return p and p:owns(cs) and p.export and not p.export.ending and p
end

function te.play(sound, sourceType, tags, volume, pitch, func)
	if type(sound) == "table" then
		sound = sound[love.math.random(#sound)]
	end
	local p = exporting()
	if p then
		p:logSound(sound, tags, volume, pitch)
	end
	return baseTePlay(sound, sourceType, tags, volume, pitch, func)
end

function te.playOne(sound, sourceType, tags, volume, pitch, func)
	local p = exporting()
	if p and p.stepT then
		p.export.pendingOne[sound] = { sourceType, tags, volume, pitch, func }
		return
	end
	return baseTePlayOne(sound, sourceType, tags, volume, pitch, func)
end

local baseInit = Gamestate.init
function Gamestate:init(...)
	if self.name == "Game" then
		local p = R.player
		if p and p.state == self then
			reseed(p.header.seed)
		else
			if rec and rec.state ~= self then
				finishRecording(rec)
			end
			rec = nil
			if cfg.replayRecord and not self.marathonData then
				local level, variant = ...
				rec = {
					state = self,
					seed = love.math.random(0, 2 ^ 31 - 1),
					level = level,
					cLevel = cLevel,
					variant = variant,
					settings = captureSettings(),
					count = 0,
					lastT = 0,
					pendingReal = 0,
					realT = 0,
					predT = 0,
					preDts = {},
				}
				startTreeHashes(rec)
				reseed(rec.seed)
			end
		end
	end
	return baseInit(self, ...)
end

function Gamestate:update(dt)
	local p = R.player
	if p and p:owns(self) then
		return p:update(self, dt)
	end
	if rec and rec.state == self then
		return recordUpdate(self, dt)
	end
	return baseUpdate(self, dt)
end

-- --- PNG export --------------------------------------------------------------

local WORKER = [[
require("love.image")
require("love.filesystem")
local jobs, done = ...
while true do
	local job = jobs:demand()
	if job == "stop" then
		return
	end
	love.filesystem.write(job[1], job[2]:encode("png"))
	job[2]:release()
	done:push(true)
end
]]

local EXPORT_DEFAULTS = {
	exact = false,
	fps = 60,
	scale = 3,
	crf = 12,
	threads = 4,
	interpolate = false,
	resultsLength = 10,
}

-- What the export dialog last used, for this session.
R.exportOpts = R.exportOpts or {}
for k, v in pairs(EXPORT_DEFAULTS) do
	if R.exportOpts[k] == nil then
		R.exportOpts[k] = v
	end
end

function Player:startExport(opts)
	self.exportDialog = false
	local fps = math.max(1, math.floor(opts.fps))
	local exact = opts.exact and true or false
	local dir = DIR .. "/" .. self.name .. "-" .. (exact and "exact" or fps .. "fps")
	love.filesystem.createDirectory(dir)

	local ex = {
		fps = fps,
		exact = exact,
		interpolate = opts.interpolate and not exact,
		resultsLength = math.max(0, opts.resultsLength),
		crf = math.max(0, math.min(51, math.floor(opts.crf))),
		times = {},
		scale = math.max(1, math.floor(opts.scale)),
		dir = dir,
		n = 0,
		sent = 0,
		doneCount = 0,
		jobs = love.thread.newChannel(),
		done = love.thread.newChannel(),
		workers = {},
		sounds = {},
		pendingOne = {},
		songVolumes = {},
		songSegments = {},
		cursorTrack = {},
		lastStepT = 0,
		-- native resolution; ffmpeg.txt does the upscale
		canvas = love.graphics.newCanvas(shuv.canvasShaded:getDimensions()),
	}
	local code = love.filesystem.newFileData(WORKER, "shelly-replay-png.lua")
	for i = 1, math.max(1, math.floor(opts.threads)) do
		local th = love.thread.newThread(code)
		th:start(ex.jobs, ex.done)
		ex.workers[i] = th
	end
	self.export = ex
	self.paused = false
	self.seekTarget = nil
	self:mute(true)
	self:restartAt(0)
	self.seekTarget = nil
end

function Player:stopExport()
	local ex = self.export
	self.export = nil
	for _ = 1, #ex.workers do
		ex.jobs:push("stop")
	end
	for _, th in ipairs(ex.workers) do
		local err = th:getError()
		if err then
			log("replay png worker: " .. err, "warning")
		end
	end
	self:mute(false)
	if self.resultsState then
		self:leaveResults()
	end
end

local function deepCopy(v)
	if type(v) ~= "table" then
		return v
	end
	local out = {}
	for k, x in pairs(v) do
		out[k] = deepCopy(x)
	end
	return out
end

-- In place, since other code holds references to savedata's subtables.
local function restoreInto(t, snapshot)
	for k in pairs(t) do
		if snapshot[k] == nil then
			t[k] = nil
		end
	end
	for k, v in pairs(snapshot) do
		if type(v) == "table" and type(t[k]) == "table" then
			restoreInto(t[k], v)
		else
			t[k] = v
		end
	end
end

local UNLOCK_SIDE_EFFECTS = {
	"queueToast",
	"triggerAchievement",
	"postLevelComplete",
	"checkAchievementPredicate",
	"checkRankAchievements",
	"setSaveValue",
	"setUnlockState",
	"saveUnlockSaveData",
	"checkCostumeUnlocks",
	"checkMapUnlocks",
}

-- Results:init saves the score and play history, unlocks things, and can head
-- off to Credits (Era Chimaera) or a hidden level. A replay should do none of it.
local function withoutSideEffects(fn)
	local snapshot = deepCopy(savedata)
	local saved = {}
	local function stub(t, k, v)
		saved[#saved + 1] = { t, k, t[k] }
		t[k] = v
	end
	local function noop() end
	stub(sdfunc, "save", noop)
	stub(dpf, "saveJson", noop)
	for _, k in ipairs(UNLOCK_SIDE_EFFECTS) do
		stub(UnlockManager, k, noop)
	end
	local grab = UnlockManager.grabSaveValue
	stub(UnlockManager, "grabSaveValue", function(key, ...)
		if key == "era_unlock_start" then
			return false
		end
		return grab(key, ...)
	end)
	savedata.seenCredits = true

	local ok, err = pcall(fn)
	for i = #saved, 1, -1 do
		local s = saved[i]
		s[1][s[2]] = s[3]
	end
	restoreInto(savedata, snapshot)
	if not ok then
		error(err, 0)
	end
end

-- Runs the game's own goToResults, which the replay skipped, so the score
-- screen can be exported after the last frame.
function Player:enterResults()
	local ex = self.export
	local g = self.state
	if ex.resultsLength <= 0 or not self.resultsArgs or cs ~= g then
		return false
	end
	g.results = false
	local args = self.resultsArgs
	withoutSideEffects(function()
		self.realGoToResults(g, unpack(args, 1, args.n))
	end)
	if cs == g or cs.name ~= "Results" then
		return false
	end
	local rs = cs
	self.resultsState = rs
	rs.goToHidden = false
	rs.changeToHidden = function() end
	self.cursor = nil
	-- without a fade, goToResults stops the song
	local seg = ex.songSegments[#ex.songSegments]
	if seg and not seg.tEnd and not (rs.source and rs.source.source) then
		seg.tEnd = self.pos
	end
	ex.resultsStart = self.pos
	ex.resultsEnd = self.pos + ex.resultsLength
	return true
end

function Player:resultsStep(t)
	local rs = self.resultsState
	local mouseUpdate = rawget(mouse, "update")
	-- off screen, so no menu option is hovered
	mouse.update = function(m)
		m.rx, m.ry, m.pressed, m.syInteger = -1000, -1000, 0, 0
	end
	maininput.pressed, maininput.released, maininput.down = noInput, noInput, noInput
	self.stepT = t
	local ok, err = pcall(baseUpdate, rs, (t - self.pos) * 60)
	maininput.pressed, maininput.released, maininput.down = nil, nil, nil
	mouse.update = mouseUpdate
	if cs == rs then
		self:flushSounds()
		self:logSongVolume()
	end
	self.stepT = nil
	self.pos = t
	self.clock = t
	if not ok then
		error(err, 0)
	end
end

-- Back to the Game state, at the end of the replay.
function Player:leaveResults()
	local rs = self.resultsState
	self.resultsState = nil
	rs:leave()
	em.clear()
	self:spawn()
	self.seekTarget = self.total
end

function Player:exportUpdate()
	local ex = self.export
	while ex.done:pop() do
		ex.doneCount = ex.doneCount + 1
	end
	for _, th in ipairs(ex.workers) do
		local err = th:getError()
		if err then
			R.message = "export failed: " .. err
			self:stopExport()
			return
		end
	end

	if ex.ending then
		if ex.doneCount >= ex.sent then
			self:writeMuxHint()
			R.message = "exported " .. ex.sent .. " frames to "
				.. love.filesystem.getSaveDirectory() .. "/" .. ex.dir
			self:stopExport()
			self.paused = true
		end
		return
	end
	if ex.sent - ex.doneCount >= #ex.workers * 2 then
		return
	end

	local t
	if not ex.resultsEnd then
		if ex.exact then
			-- frame 0 is the level start, then one per recorded frame
			if ex.n == 0 then
				t = self.pos
			elseif self.idx <= #self.frames then
				self:advanceTo(self.frames[self.idx].t, nil, 1)
				t = self.pos
			end
		elseif (ex.n - 1) / ex.fps < self.total then
			t = ex.n / ex.fps
			self:advanceTo(t)
		end
		if not t and not self:enterResults() then
			ex.ending = true
			return
		end
	end
	if ex.resultsEnd then
		t = ex.exact and ex.times[ex.n] + 1 / ex.fps or ex.n / ex.fps
		if t > ex.resultsEnd + 1e-6 or cs ~= self.resultsState then
			ex.ending = true
			return
		end
		self:resultsStep(t)
	end
	ex.times[ex.n + 1] = t
	if ex.interpolate and not ex.resultsEnd then
		self:interpolatedStep(t)
	end
	self.clock = t
	ex.capturePending = true
	ex.n = ex.n + 1
end

-- ffmpeg's concat demuxer ignores the last entry's duration unless the file is
-- listed again after it. Each PNG is opened by the image2 demuxer, which rounds
-- timestamps to its framerate (25 by default), hence `option framerate`.
function Player:writeFrameList(lastDur)
	local ex = self.export
	local lines = { "ffconcat version 1.0" }
	for i = 1, ex.sent do
		local d = (ex.times[i + 1] or ex.times[i] + lastDur) - ex.times[i]
		lines[#lines + 1] = string.format("file '%06d.png'\noption framerate 1000\nduration %.6f", i - 1, d)
	end
	lines[#lines + 1] = string.format("file '%06d.png'\noption framerate 1000\n", ex.sent - 1)
	love.filesystem.write(ex.dir .. "/frames.txt", table.concat(lines, "\n"))
end

function Player:logSound(sound, tags, volume, pitch)
	local ex = self.export
	ex.sounds[#ex.sounds + 1] = {
		t = self.stepT or self.pos,
		sound = sound,
		-- Source:setVolume clamps to 1
		volume = math.min(1, (volume or 1) * te.findVolume(tags) * (te.volumeLevels.all or 1)),
		pitch = (pitch or 1) * te.findPitch(tags) * (te.pitchLevels.all or 1),
	}
end

function Player:flushSounds()
	local pending = self.export.pendingOne
	self.export.pendingOne = {}
	for sound, a in pairs(pending) do
		te.play(sound, a[1], a[2], a[3], a[4], a[5])
	end
end

-- Where the song was playing at each step, from the beat it was read at, as
-- an offset from the video's timeline. Each stretch between pauses is a
-- segment; unpausing rewinds the song.
function Player:logSong()
	local ex = self.export
	local src = cs.source
	local beat = self.stepBeat
	self.stepBeat = nil
	local seg = ex.songSegments[#ex.songSegments]
	if beat and src and src.source and cs.preloadSoundData then
		if not ex.songFile then
			local path = cLevel .. cs.preloadSoundData.path
			local real = love.filesystem.getRealDirectory(path) or "?"
			-- the game mounts the workshop content folder at "Workshop"
			if project.mountedWorkshop and path:sub(1, 9) == "Workshop/"
				and real ~= love.filesystem.getSaveDirectory() and real ~= love.filesystem.getSource() then
				path = path:sub(10)
			end
			ex.songFile = real .. "/" .. path
			ex.sampleRate = cs.soundData and cs.soundData:getSampleRate() or 44100
		end
		if not seg or seg.tEnd then
			seg = { tStart = ex.lastStepT, offsets = {} }
			ex.songSegments[#ex.songSegments + 1] = seg
		end
		local tp = src:findTimingPointByBeat(beat)
		seg.offsets[#seg.offsets + 1] = self.stepT - (tp.time + (beat - tp.beat) * 60 / tp.bpm) / (cs.rateMod or 1)
	end
	-- no beat isn't enough: showResults' grow transition skips GameManager's update with the song still playing
	if seg and not seg.tEnd and (cs.paused or not (src and src.source)) then
		seg.tEnd = self.stepT
	end
	ex.lastStepT = self.stepT
end

-- Levels can change it mid-play (Damoclism fades it out when you die).
function Player:logSongVolume()
	local src = cs.source
	if not (src and src.source) then
		return
	end
	local v = self.export.songVolumes
	if not v[#v] or v[#v].volume ~= src.volume then
		v[#v + 1] = { t = self.stepT, volume = src.volume }
	end
end

local SFX_RATE = 48000

local function loadSound(sound, cache)
	if cache[sound] == nil then
		local ok, sd = pcall(function()
			return type(sound) == "string" and love.sound.newSoundData(sound) or sound
		end)
		if not ok then
			log("replay: can't decode sound " .. tostring(sound) .. ": " .. tostring(sd), "warning")
		end
		cache[sound] = ok and sd or false
	end
	return cache[sound] or nil
end

-- Mixes the logged sounds into a stereo float WAV `length` seconds long.
function Player:writeSfx(length)
	local ffi = require("ffi")
	local ex = self.export
	local n = math.max(1, math.ceil(length * SFX_RATE))
	local mix = ffi.new("float[?]", n * 2)
	local cache = {}
	for _, e in ipairs(ex.sounds) do
		local sd = loadSound(e.sound, cache)
		if sd and e.volume > 0 and e.pitch > 0 then
			local ch, len = sd:getChannelCount(), sd:getSampleCount()
			local get
			if sd:getBitDepth() == 16 then
				local ptr = ffi.cast("const int16_t*", sd:getFFIPointer())
				get = function(i, c)
					return ptr[i * ch + c] / 32768
				end
			else
				get = function(i, c)
					return sd:getSample(i, c + 1)
				end
			end
			local step = e.pitch * sd:getSampleRate() / SFX_RATE
			local o, pos = round(e.t * SFX_RATE), 0
			if o < 0 then
				pos, o = -o * step, 0
			end
			while o < n and pos < len - 1 do
				local i = math.floor(pos)
				local f = pos - i
				for c = 0, 1 do
					local sc = ch == 1 and 0 or c
					local a = get(i, sc)
					mix[o * 2 + c] = mix[o * 2 + c] + (a + (get(i + 1, sc) - a) * f) * e.volume
				end
				o, pos = o + 1, pos + step
			end
		end
	end
	local bytes = n * 8
	local header = love.data.pack("string", "<c4I4c4c4I4I2I2I4I4I2I2c4I4",
		"RIFF", 36 + bytes, "WAVE", "fmt ", 16, 3, 2, SFX_RATE, SFX_RATE * 8, 8, 32, "data", bytes)
	love.filesystem.write(ex.dir .. "/sfx.wav", header .. ffi.string(mix, bytes))
end

function Player:writeMuxHint()
	local ex = self.export
	local length
	if ex.exact then
		local lastDur = ex.resultsEnd and 1 / ex.fps or 1 / 60
		self:writeFrameList(lastDur)
		length = ex.times[ex.sent] + lastDur - ex.times[1]
	else
		length = ex.sent / ex.fps
	end
	self:writeSfx(length)

	local video = ex.exact and "-f concat -safe 0 -i frames.txt" or string.format("-framerate %d -i '%%06d.png'", ex.fps)
	local audio
	if ex.songFile and #ex.songSegments > 0 then
		local rate = self.header.rateMod or 1
		local segs = ex.songSegments
		local parts = { string.format("[2:a]asplit=%d", #segs) }
		for i = 1, #segs do
			parts[1] = parts[1] .. "[s" .. i .. "]"
		end
		local prevEnd = 0
		for i, seg in ipairs(segs) do
			table.sort(seg.offsets)
			local offset = seg.offsets[math.ceil(#seg.offsets / 2)]
			local vStart = math.max(offset, seg.tStart, prevEnd)
			prevEnd = seg.tEnd or math.huge
			local trim = string.format("atrim=start=%.6f", (vStart - offset) * rate)
			if seg.tEnd then
				trim = trim .. string.format(":duration=%.6f", math.max(0, seg.tEnd - vStart) * rate)
			end
			local chain = { trim, "asetpts=PTS-STARTPTS" }
			if rate ~= 1 then
				chain[#chain + 1] = string.format("asetrate=%d,aresample=%d", round(ex.sampleRate * rate), ex.sampleRate)
			end
			chain[#chain + 1] = string.format("adelay=%d:all=1", round(vStart * 1000))
			parts[#parts + 1] = string.format("[s%d]%s[p%d]", i, table.concat(chain, ","), i)
		end
		local filters = {}
		local mixIn = ""
		for i = 1, #segs do
			mixIn = mixIn .. "[p" .. i .. "]"
		end
		if #segs > 1 then
			filters[1] = string.format("amix=inputs=%d:duration=longest:normalize=0", #segs)
		else
			filters[1] = "anull"
		end
		local volumes = ex.songVolumes
		if #volumes > 1 then
			local lines = {}
			for i = 2, #volumes do
				lines[#lines + 1] = string.format("%.6f volume@song volume %.4f;", volumes[i].t, volumes[i].volume)
			end
			love.filesystem.write(ex.dir .. "/songvolume.txt", table.concat(lines, "\n") .. "\n")
			-- once the first segment ends, frames come out without timestamps, which asendcmd skips
			filters[#filters + 1] = "asetpts=N/SR/TB"
			filters[#filters + 1] = "asendcmd=f=songvolume.txt"
		end
		filters[#filters + 1] = string.format("volume@song=%.4f", volumes[1] and volumes[1].volume or 1)
		parts[#parts + 1] = mixIn .. table.concat(filters, ",") .. "[m]"
		parts[#parts + 1] = "[1:a][m]amix=inputs=2:duration=first:normalize=0[a]"
		audio = string.format("-i '%s' -filter_complex '%s' -map 0:v -map '[a]'", ex.songFile, table.concat(parts, ";"))
	else
		audio = "-map 0:v -map 1:a"
	end
	-- 4:2:0 chroma blocks straddle game pixels at odd scales, fringing edges.
	-- love writes few-colour frames as pal8, which swscale's neighbour scaling
	-- turns into yellow fringes, hence rgb24 first.
	local pixFmt = ex.scale % 2 == 0 and "yuv420p" or "yuv444p"
	local vf = string.format("format=rgb24,scale=iw*%d:ih*%d:flags=neighbor", ex.scale, ex.scale)
	if self:writeCursorTrack() then
		vf = vf .. ",sendcmd=f=cursor.txt[g];" .. string.format("movie=cursor.png,format=rgba,scale=%d:%d:flags=%s[c];", ex.cursorW, ex.cursorH,
				self.osCursor.info.resize == "nearest" and "neighbor" or "lanczos")
			.. "[g][c]overlay@cursor=x=-10000:y=-10000:format=rgb"
	end
	vf = vf .. ",scale=out_color_matrix=bt709,format=" .. pixFmt
	local cmd = string.format("ffmpeg %s -i sfx.wav %s %s-vf '%s' "
		.. "-colorspace bt709 -color_primaries bt709 -color_trc bt709 -c:v libx264 -tune animation -crf %d out.mp4\n",
		video,
		audio,
		ex.exact and "-fps_mode vfr " or "",
		vf, ex.crf)
	love.filesystem.write(ex.dir .. "/ffmpeg.txt", cmd)
end

-- cursor.png at its recorded size relative to the game, and cursor.txt moving
-- it (sendcmd, on the video's timeline). False when there's nothing to show.
function Player:writeCursorTrack()
	local ex, oc = self.export, self.osCursor
	if not oc then
		return false
	end
	local info = oc.info
	local k = ex.scale * info.drawScale / info.gamePx
	ex.cursorW, ex.cursorH = math.max(1, round(info.width * k)), math.max(1, round(info.height * k))
	local lines, last, any = {}, nil, false
	for i = 1, ex.sent do
		local c = ex.cursorTrack[i]
		local x, y = -10000, -10000
		if c then
			x, y = round(c[1] * ex.scale - info.xhot * k), round(c[2] * ex.scale - info.yhot * k)
			any = true
		end
		local pos = x .. " " .. y
		if pos ~= last then
			last = pos
			local t = ex.exact and ex.times[i] - ex.times[1] or (i - 1) / ex.fps
			lines[#lines + 1] = string.format("%.6f overlay@cursor x %d, overlay@cursor y %d;", t, x, y)
		end
	end
	if not any then
		return false
	end
	love.filesystem.write(ex.dir .. "/cursor.png", oc.png)
	love.filesystem.write(ex.dir .. "/cursor.txt", table.concat(lines, "\n") .. "\n")
	return true
end

local function readback(canvas)
	if love.graphics.readbackTexture then
		return love.graphics.readbackTexture(canvas)
	end
	return canvas:newImageData()
end

function Player:capture()
	local ex = self.export
	ex.capturePending = false
	local src = shuv.canvasShaded
	local sw, sh = src:getDimensions()
	local w, h = ex.canvas:getDimensions()

	love.graphics.push("all")
	love.graphics.setCanvas(ex.canvas)
	love.graphics.origin()
	love.graphics.clear(0, 0, 0, 1)
	love.graphics.setColor(1, 1, 1, 1)
	love.graphics.setBlendMode("alpha")
	if cs.vfx and cs.vfx.chromaticAberration and cs.vfx.chromaticAberration.enabled then
		love.graphics.setShader(shaders.chromaticAberration)
	end
	love.graphics.draw(src, 0, 0, 0, w / sw, h / sh)
	love.graphics.setShader()
	-- the OS cursor isn't pixelated like the game, so ffmpeg.txt overlays it after upscaling
	if self.osCursor then
		ex.cursorTrack[ex.sent + 1] = cfg.replayShowCursor and self.cursor and { self.cursor[1], self.cursor[2] } or false
	else
		self:drawCursor(0, 0, w / project.res.x)
	end
	love.graphics.pop()

	local path = string.format("%s/%06d.png", ex.dir, ex.sent)
	ex.jobs:push({ path, readback(ex.canvas) })
	ex.sent = ex.sent + 1
end

-- `x`, `y` is where the game's 0,0 lands, `k` the scale from game pixels.
function Player:drawCursor(x, y, k)
	local c = self.cursor
	if not (cfg.replayShowCursor and c) then
		return
	end
	love.graphics.setColor(1, 1, 1, 1)
	local oc = self.osCursor
	if oc then
		local kc = k * oc.info.drawScale / oc.info.gamePx
		love.graphics.draw(oc.image, x + c[1] * k, y + c[2] * k, 0, kc, kc, oc.info.xhot, oc.info.yhot)
	elseif sprites.mouse then
		love.graphics.draw(sprites.mouse, x + c[1] * k, y + c[2] * k, 0, k, k, 1, 1)
	end
end

-- --- overlay & controls ------------------------------------------------------

local BAR_MARGIN = 20
local BAR_HEIGHT = 8

local function barRect()
	local w, h = love.graphics.getDimensions()
	return BAR_MARGIN, h - BAR_MARGIN - BAR_HEIGHT, w - BAR_MARGIN * 2, BAR_HEIGHT
end

local function fmtTime(t)
	return string.format("%d:%04.1f", math.floor(t / 60), t % 60)
end

local font
function Player:drawOverlay()
	if not self.showOverlay and not self.export then
		return
	end
	font = font or love.graphics.newFont(14)
	love.graphics.push("all")
	love.graphics.origin()
	love.graphics.setShader()
	love.graphics.setCanvas()
	love.graphics.setFont(font)

	local x, y, w, h = barRect()
	local shownPos = self.seekTarget or self.pos
	if self.dragging then
		local mx = love.mouse.getX()
		shownPos = math.max(0, math.min(1, (mx - x) / w)) * self.total
	end
	local frac = self.total > 0 and math.min(1, shownPos / self.total) or 0

	love.graphics.setColor(0, 0, 0, 0.6)
	local extra = self.envDiff and 18 or 0
	love.graphics.rectangle("fill", x - 4, y - 44 - extra, w + 8, h + 48 + extra)
	love.graphics.setColor(1, 1, 1, 0.3)
	love.graphics.rectangle("fill", x, y, w, h)
	love.graphics.setColor(1, 1, 1, 1)
	love.graphics.rectangle("fill", x, y, w * frac, h)

	local status
	if self.export then
		local ex = self.export
		local progress
		if ex.resultsEnd then
			progress = string.format("score screen %.1f / %.1fs", self.pos - ex.resultsStart, ex.resultsLength)
		else
			progress = fmtTime(self.pos) .. " / " .. fmtTime(self.total)
		end
		status = string.format("EXPORTING %s  frame %d  %s", ex.exact and "exact" or ex.fps .. " fps", ex.sent, progress)
	else
		status = string.format("REPLAY  %s / %s  x%g%s%s", fmtTime(shownPos), fmtTime(self.total), self.speed,
			self.paused and "  [paused]" or "", self.seekTarget and "  [seeking]" or "")
	end
	if self.finished and not self.export then
		local r = self.header.result or {}
		local g = self.state
		if not self.header.result then
			status = status .. "  - the recording has no result"
		elseif self.desync == 0 and g.misses == r.misses and g.barelies == r.barelies then
			status = status .. "  - matches the original"
		else
			status = status .. string.format("  - DESYNC: %s misses / %s barelies, original %s / %s",
				tostring(g.misses), tostring(g.barelies), tostring(r.misses), tostring(r.barelies))
		end
	end
	if self.envDiff then
		love.graphics.setColor(1, 0.7, 0.3, 1)
		love.graphics.print(self.envDiff, x, y - 58)
		love.graphics.setColor(1, 1, 1, 1)
	end
	love.graphics.print(status, x, y - 40)
	love.graphics.print(R.message or
		"space pause  left/right seek 5s (shift 1s)  ,/. frame  [/] speed  F7 export  H hide  esc exit",
		x, y - 22)
	love.graphics.pop()
end

function Player:keypressed(key)
	if self.exportDialog then
		if key == "escape" then
			self.exportDialog = false
			return true
		end
		-- the rest are for imgui
		return false
	end
	if self.export then
		if key == "escape" then
			self:stopExport()
			self.paused = true
			R.message = "export cancelled"
		end
		return true
	end
	local shift = love.keyboard.isDown("lshift", "rshift")
	if key == "escape" then
		self:requestExit()
	elseif key == "space" then
		self:setPaused(not self.paused)
	elseif key == "left" then
		self:seek(self.pos - (shift and 1 or 5))
	elseif key == "right" then
		self:seek(self.pos + (shift and 1 or 5))
	elseif key == "." then
		self:setPaused(true)
		local f = self.frames[self.idx]
		if f then
			self:seek(f.t)
		end
	elseif key == "," then
		self:setPaused(true)
		local f = self.frames[self.idx - 2]
		self:seek(f and f.t or 0)
	elseif key == "[" then
		self.speed = math.max(1 / 8, self.speed / 2)
	elseif key == "]" then
		self.speed = math.min(8, self.speed * 2)
	elseif key == "h" then
		self.showOverlay = not self.showOverlay
	elseif key == "f7" then
		R.message = nil
		self:setPaused(true)
		if project.useImgui then
			self.exportDialog = true
		else
			self:startExport(R.exportOpts)
		end
	else
		return false
	end
	return true
end

-- imgui, so it has to run between love.update's NewFrame and love.draw's Render.
function Player:drawExportDialog()
	local o = R.exportOpts
	local scale = imgui.canvasScale or 1
	imgui.SetNextWindowPos(imgui.ImVec2_Float(project.res.x * scale / 2, project.res.y * scale / 2),
		imgui.ImGuiCond_Always, imgui.ImVec2_Float(0.5, 0.5))
	local flags = bit.bor(imgui.ImGuiWindowFlags_AlwaysAutoResize, imgui.ImGuiWindowFlags_NoCollapse,
		imgui.ImGuiWindowFlags_NoSavedSettings, imgui.ImGuiWindowFlags_NoMove)
	imgui.Begin("Export replay", nil, flags)

	o.exact = helpers.InputBool("Exact (one PNG per recorded frame)", o.exact)
	imgui.SetItemTooltip("Exports exactly the frames the play ran at, each with its real duration, instead of a fixed framerate. ffmpeg.txt then builds a variable-framerate video from frames.txt.")
	o.fps = math.max(1, helpers.InputInt("Framerate", o.fps))
	imgui.SetItemTooltip("In exact mode, only the score screen uses this.")
	imgui.BeginDisabled(o.exact)
	o.interpolate = helpers.InputBool("Interpolate between recorded frames", o.interpolate)
	imgui.SetItemTooltip("Adds simulation steps at video frame times that fall between recorded frames. Smoother when exporting above the framerate the play was recorded at, but the extra steps change when notes are judged, so the result can differ from the original play.")
	imgui.EndDisabled()
	o.resultsLength = math.max(0, helpers.InputFloat("Score screen seconds", o.resultsLength))
	imgui.SetItemTooltip("How long to keep exporting after the level ends, showing the results screen. 0 stops at the last frame of the level.")

	imgui.SeparatorText("ffmpeg.txt")
	o.scale = math.max(1, helpers.InputInt("Video upscale", o.scale))
	imgui.SetItemTooltip("PNGs are always 600x360. ffmpeg.txt scales the video up by this factor with nearest-neighbour, keeping pixels sharp. Even factors encode as yuv420p; odd ones as yuv444p, since 4:2:0 would fringe colour edges, but some players (Firefox, many phones) can't play 4:4:4.")
	o.crf = math.max(0, math.min(51, helpers.InputInt("Video crf", o.crf)))
	imgui.SetItemTooltip("x264 quality; lower is better and bigger, 0 is lossless. x264's default of 23 rings visibly around hard pixel edges.")

	imgui.Separator()
	o.threads = math.max(1, helpers.InputInt("Encoder threads", o.threads))
	if imgui.Button("Export") then
		self:startExport(o)
	end
	imgui.SameLine()
	if imgui.Button("Cancel") then
		self.exportDialog = false
	end
	imgui.End()
end

-- --- love callbacks ----------------------------------------------------------

local baseLoveUpdate = love.update
function love.update(d)
	if R.queue then
		local q = R.queue
		R.queue = nil
		q()
	end
	if rec then
		rec.pendingReal = rec.pendingReal + d
	end

	baseLoveUpdate(d)

	local p = R.player
	if p and p.exportDialog and p:owns(cs) then
		p:drawExportDialog()
	end

	if rec and cs ~= rec.state then
		finishRecording(rec)
		rec = nil
	end
	p = R.player
	if p and not p:owns(cs) then
		p:cleanup()
		R.message = nil
	end
end

-- Levels can keep state on the GPU (canvases that shaders update from their
-- own previous contents), which advances once per draw. So an exact export
-- draws the game only after a step, as the original play did.
local function drawStale()
	love.graphics.push("all")
	love.graphics.setCanvas()
	love.graphics.setShader()
	love.graphics.setColor(1, 1, 1, 1)
	love.graphics.clear(0, 0, 0, 1)
	local k = shuv.scale / shuv.internal_scale
	love.graphics.draw(shuv.canvasShaded, shuv.xoffset, shuv.yoffset, 0, k, k)
	love.graphics.pop()
end

local baseLoveDraw = love.draw
function love.draw()
	local p = R.player
	local g = p and p.state
	if p and p.export and p.export.exact and cs == g and not p.stepped and rawget(g, "draw") == nil then
		g.draw = drawStale
		baseLoveDraw()
		g.draw = nil
	else
		baseLoveDraw()
	end
	if p then
		p.stepped = false
	end
	if p and p:owns(cs) then
		if p.export and p.export.capturePending then
			p:capture()
		end
		love.graphics.push("all")
		love.graphics.origin()
		love.graphics.setCanvas()
		love.graphics.setShader()
		p:drawCursor(shuv.xoffset, shuv.yoffset, shuv.scale / shuv.internal_scale)
		love.graphics.pop()
		p:drawOverlay()
	end
end

local baseKeypressed = love.keypressed
function love.keypressed(key, ...)
	local p = R.player
	if p and p:owns(cs) then
		if p:keypressed(key) then
			return
		end
	elseif key == "f6" and cs.name == "Results" and R.lastSaved then
		local path = R.lastSaved
		R.queue = function()
			R.watchFile(path)
		end
		return
	end
	return baseKeypressed(key, ...)
end

local baseMousepressed = love.mousepressed
function love.mousepressed(x, y, button, ...)
	local p = R.player
	if p and cs == p.state and button == 1 and not p.export and not p.exportDialog then
		local bx, by, bw, bh = barRect()
		if x >= bx and x <= bx + bw and y >= by - 6 and y <= by + bh + 6 then
			p.dragging = true
			return
		end
	end
	return baseMousepressed(x, y, button, ...)
end

local baseMousereleased = love.mousereleased
function love.mousereleased(x, y, button, ...)
	local p = R.player
	if p and p.dragging and button == 1 then
		p.dragging = false
		local bx, _, bw = barRect()
		p:seek(math.max(0, math.min(1, (x - bx) / bw)) * p.total)
		return
	end
	return baseMousereleased(x, y, button, ...)
end

local baseFiledropped = love.filedropped
function love.filedropped(file, ...)
	local name = file:getFilename()
	if name:match("%.bbreplay$") or name:match("%.sbbr%.zip$") then
		if not R.player and cs.name ~= "Game" and cs.name ~= "Editor" then
			file:open("r")
			local data = file:read()
			file:close()
			R.queue = function()
				R.watch(data, name)
			end
		end
		return
	end
	return baseFiledropped(file, ...)
end
