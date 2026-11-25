-- Zip files with zlib through FFI (Linux only): a writer whose entries can be
-- streamed (deflate with sync flushes, sizes in a data descriptor), and a
-- reader that takes what it can from damaged or hand-made archives.

local ffi = require("ffi")

local M = {}

pcall(ffi.cdef, [[
	typedef struct shelly_z_stream {
		const unsigned char *next_in;
		unsigned avail_in;
		unsigned long total_in;
		unsigned char *next_out;
		unsigned avail_out;
		unsigned long total_out;
		const char *msg;
		void *state;
		void *zalloc;
		void *zfree;
		void *opaque;
		int data_type;
		unsigned long adler;
		unsigned long reserved;
	} shelly_z_stream;
	const char *zlibVersion(void);
	int deflateInit2_(shelly_z_stream *s, int level, int method, int windowBits, int memLevel, int strategy,
		const char *version, int stream_size);
	int deflate(shelly_z_stream *s, int flush);
	int deflateEnd(shelly_z_stream *s);
	int inflateInit2_(shelly_z_stream *s, int windowBits, const char *version, int stream_size);
	int inflate(shelly_z_stream *s, int flush);
	int inflateEnd(shelly_z_stream *s);
	unsigned long crc32(unsigned long crc, const unsigned char *buf, unsigned len);
]])

local z = ffi.load("libz.so.1")

local Z_SYNC_FLUSH, Z_FINISH = 2, 4
local Z_OK, Z_STREAM_END, Z_BUF_ERROR = 0, 1, -5
local CHUNK = 65536

local function crc32(crc, s)
	return tonumber(z.crc32(crc, s, #s))
end

local function u16(n)
	return string.char(n % 256, math.floor(n / 256) % 256)
end

local function u32(n)
	return u16(n % 65536) .. u16(math.floor(n / 65536) % 65536)
end

local function rd16(s, i)
	local a, b = s:byte(i, i + 1)
	return b and a + b * 256
end

local function rd32(s, i)
	local a, b = rd16(s, i), rd16(s, i + 2)
	return b and a + b * 65536
end

local function newDeflate()
	local s = ffi.gc(ffi.new("shelly_z_stream"), z.deflateEnd)
	-- raw deflate, level 9
	assert(z.deflateInit2_(s, 9, 8, -15, 9, 0, z.zlibVersion(), ffi.sizeof(s)) == Z_OK, "deflateInit failed")
	local buf = ffi.new("unsigned char[?]", CHUNK)
	return function(text, flush)
		s.next_in = text
		s.avail_in = #text
		local out = {}
		while true do
			s.next_out = buf
			s.avail_out = CHUNK
			local ret = z.deflate(s, flush)
			assert(ret == Z_OK or ret == Z_STREAM_END or ret == Z_BUF_ERROR, "deflate failed")
			out[#out + 1] = ffi.string(buf, CHUNK - s.avail_out)
			if flush == Z_FINISH and ret == Z_STREAM_END or flush ~= Z_FINISH and s.avail_out ~= 0 then
				break
			end
		end
		return table.concat(out)
	end
end

-- Raw-inflates data from byte `start`. A truncated or corrupt stream gives
-- what decoded before the damage. Returns the text, the bytes consumed and
-- whether the stream ended properly.
function M.inflate(data, start)
	if start > #data then
		return "", 0, false
	end
	local s = ffi.gc(ffi.new("shelly_z_stream"), z.inflateEnd)
	assert(z.inflateInit2_(s, -15, z.zlibVersion(), ffi.sizeof(s)) == Z_OK, "inflateInit failed")
	local buf = ffi.new("unsigned char[?]", CHUNK)
	s.next_in = ffi.cast("const unsigned char *", data) + (start - 1)
	s.avail_in = #data - start + 1
	local out, ended = {}, false
	while true do
		s.next_out = buf
		s.avail_out = CHUNK
		local ret = z.inflate(s, 0)
		out[#out + 1] = ffi.string(buf, CHUNK - s.avail_out)
		if ret == Z_STREAM_END then
			ended = true
			break
		elseif ret ~= Z_OK or (s.avail_in == 0 and s.avail_out ~= 0) then
			break
		end
	end
	return table.concat(out), tonumber(s.total_in), ended
end

-- --- writing -----------------------------------------------------------------

local Writer = {}
Writer.__index = Writer

-- `out(bytes)` appends to the file.
function M.newWriter(out)
	local t = os.date("*t")
	return setmetatable({
		out = out,
		pos = 0,
		entries = {},
		time = t.hour * 2048 + t.min * 32 + math.floor(t.sec / 2),
		date = (t.year - 1980) * 512 + t.month * 32 + t.day,
	}, Writer)
end

function Writer:emit(s)
	self.out(s)
	self.pos = self.pos + #s
end

function Writer:localHeader(e)
	self:emit(u32(0x04034b50) .. u16(20) .. u16(e.flags) .. u16(e.method) .. u16(self.time) .. u16(self.date)
		.. u32(e.crc) .. u32(e.csize) .. u32(e.usize) .. u16(#e.name) .. u16(0) .. e.name)
end

-- A whole entry, stored, or deflated with `compress`.
function Writer:add(name, data, compress)
	assert(not self.cur, "an entry is still open")
	local body = compress and newDeflate()(data, Z_FINISH) or data
	local e = {
		name = name,
		offset = self.pos,
		flags = 0,
		method = compress and 8 or 0,
		crc = crc32(0, data),
		csize = #body,
		usize = #data,
	}
	self.entries[#self.entries + 1] = e
	self:localHeader(e)
	self:emit(body)
end

-- Starts a deflated entry that `write` appends to. Everything written so far
-- can be decompressed after each write.
function Writer:open(name)
	assert(not self.cur, "an entry is still open")
	local e = { name = name, offset = self.pos, flags = 8, method = 8, crc = 0, csize = 0, usize = 0 }
	self.entries[#self.entries + 1] = e
	self:localHeader(e)
	e.deflate = newDeflate()
	self.cur = e
end

function Writer:write(text, final)
	local e = assert(self.cur, "no open entry")
	local body = e.deflate(text, final and Z_FINISH or Z_SYNC_FLUSH)
	e.crc = crc32(e.crc, text)
	e.usize = e.usize + #text
	e.csize = e.csize + #body
	self:emit(body)
end

function Writer:close()
	local e = assert(self.cur, "no open entry")
	self:write("", true)
	e.deflate = nil
	self.cur = nil
	self:emit(u32(0x08074b50) .. u32(e.crc) .. u32(e.csize) .. u32(e.usize))
end

function Writer:finish()
	if self.cur then
		self:close()
	end
	local start, cd = self.pos, {}
	for _, e in ipairs(self.entries) do
		cd[#cd + 1] = u32(0x02014b50) .. u16(20) .. u16(20) .. u16(e.flags) .. u16(e.method) .. u16(self.time)
			.. u16(self.date) .. u32(e.crc) .. u32(e.csize) .. u32(e.usize) .. u16(#e.name) .. u16(0) .. u16(0)
			.. u16(0) .. u16(0) .. u32(0) .. u32(e.offset) .. e.name
	end
	cd = table.concat(cd)
	self:emit(cd)
	self:emit(u32(0x06054b50) .. u16(0) .. u16(0) .. u16(#self.entries) .. u16(#self.entries) .. u32(#cd)
		.. u32(start) .. u16(0))
end

-- --- reading -----------------------------------------------------------------

local function extract(data, method, start, csize)
	if method == 0 then
		if not csize then
			return nil
		end
		local s = data:sub(start, start + csize - 1)
		return s, #s, #s == csize
	elseif method == 8 then
		return M.inflate(data, start)
	end
end

-- The central directory, if there is a usable one.
local function fromDirectory(data)
	local eocd
	for i = #data - 21, math.max(1, #data - 21 - 65535), -1 do
		if data:sub(i, i + 3) == "PK\5\6" then
			eocd = i
			break
		end
	end
	if not eocd then
		return nil
	end
	local count, cdSize, cdOffset = rd16(data, eocd + 10), rd32(data, eocd + 12), rd32(data, eocd + 16)
	local cdStart = eocd - cdSize
	-- offsets are relative to wherever the archive starts (data prepended to it shifts them)
	local base = cdStart - cdOffset
	if cdStart < 1 or base < 1 then
		return nil
	end
	local out, p = {}, cdStart
	for _ = 1, count do
		if data:sub(p, p + 3) ~= "PK\1\2" then
			return nil
		end
		local method, csize = rd16(data, p + 10), rd32(data, p + 20)
		local nameLen, extraLen, commentLen = rd16(data, p + 28), rd16(data, p + 30), rd16(data, p + 32)
		local lh = base + rd32(data, p + 42)
		local name = data:sub(p + 46, p + 45 + nameLen)
		if data:sub(lh, lh + 3) == "PK\3\4" then
			local start = lh + 30 + rd16(data, lh + 26) + rd16(data, lh + 28)
			local text, _, complete = extract(data, method, start, csize)
			out[#out + 1] = { name = name, data = text, complete = complete, method = method }
		end
		p = p + 46 + nameLen + extraLen + commentLen
	end
	return out
end

-- Walks the local headers, for an archive without a (usable) central
-- directory, e.g. one whose writing was cut off.
local function fromLocalHeaders(data)
	local out, p = {}, 1
	while true do
		p = data:find("PK\3\4", p, true)
		if not p then
			break
		end
		local flags, method, csize = rd16(data, p + 6), rd16(data, p + 8), rd32(data, p + 18)
		local nameLen, extraLen = rd16(data, p + 26), rd16(data, p + 28)
		if not extraLen then
			break
		end
		local name = data:sub(p + 30, p + 29 + nameLen)
		local start = p + 30 + nameLen + extraLen
		-- with a data descriptor the header's sizes are 0
		local streamed = flags and flags % 16 >= 8
		local text, used, complete = extract(data, method, start, not streamed and csize or nil)
		out[#out + 1] = { name = name, data = text, complete = complete, method = method }
		p = start + math.max(used or 0, 1)
	end
	return out
end

-- Every entry found: `name`, `data` (nil for a method other than stored or
-- deflate), `complete` (false when it was cut off or damaged).
function M.read(data)
	local ok, entries = pcall(fromDirectory, data)
	if ok and entries and #entries > 0 then
		return entries
	end
	return fromLocalHeaders(data)
end

return M
