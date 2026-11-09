-- json.decode through yyjson (native/, built by the flake). Anything yyjson
-- rejects goes to the Lua decoder, which keeps its error messages and what it
-- accepts beyond strict JSON (hex numbers, lone surrogates, ...).
local ffi = require("ffi")
local bit = require("bit")

local LIBS = {
	Linux = { x64 = "linux-x86_64/libyyjson.so" },
	Windows = { x64 = "windows-x86_64/yyjson.dll" },
	OSX = { x64 = "macos-x86_64/libyyjson.dylib", arm64 = "macos-aarch64/libyyjson.dylib" },
}

local M = {}

local lib
do
	local rel = (LIBS[jit.os] or {})[jit.arch]
	local ok, res = pcall(function()
		assert(rel, "no build for " .. jit.os .. " " .. jit.arch)
		pcall(ffi.cdef, [[
			typedef struct shelly_yyjson_val {
				uint32_t tag, taghi;
				union { double f64; uint32_t u32[2]; const char *str; } uni;
			} shelly_yyjson_val;
			typedef struct shelly_yyjson_doc {
				shelly_yyjson_val *root;
				void *(*malloc)(void *ctx, size_t size);
				void *(*realloc)(void *ctx, void *ptr, size_t old_size, size_t size);
				void (*free)(void *ctx, void *ptr);
				void *ctx;
				size_t dat_read, val_read;
				char *str_pool;
			} shelly_yyjson_doc;
			shelly_yyjson_doc *yyjson_read_opts(const char *dat, size_t len, uint32_t flg, const void *alc, void *err);
		]])
		return ffi.load(require("lovely").mod_dir .. "/shelly-mods/native/" .. rel)
	end)
	if ok then
		lib = res
	else
		print("shelly-mods: fast json unavailable: " .. tostring(res))
	end
end
M.available = lib ~= nil

-- the Lua decoder accepts these too
local ALLOW_TRAILING_COMMAS = 4
local NEG_ZERO = 1 / -math.huge

local band, rshift = bit.band, bit.rshift
local ffistring = ffi.string
local tnew = require("table.new")

-- One loop rather than recursion, which LuaJIT traces much better. Containers
-- are attached to their parent when opened, then filled from the stack.
local function build(vals)
	local root
	local tbls, left, objs, idxs = {}, {}, {}, {}
	local depth = 0
	local i = 0
	repeat
		local key
		if depth > 0 and objs[depth] then
			local v = vals[i]
			key = ffistring(v.uni.str, rshift(v.tag, 8) + v.taghi * 16777216)
			i = i + 1
		end
		local v = vals[i]
		local tag = v.tag
		local t = band(tag, 7)
		local x, n
		if t == 5 then
			x = ffistring(v.uni.str, rshift(tag, 8) + v.taghi * 16777216)
		elseif t == 4 then
			local sub = band(tag, 0x18)
			if sub == 0x10 then
				x = v.uni.f64
			else
				local lo, hi = v.uni.u32[0], v.uni.u32[1]
				if sub ~= 0x08 then
					x = hi * 4294967296 + lo
				elseif hi == 0 and lo == 0 then
					-- yyjson reads -0 as a signed integer
					x = NEG_ZERO
				else
					x = (hi - 4294967296) * 4294967296 + lo
				end
			end
		elseif t == 6 then
			n = rshift(tag, 8) + v.taghi * 16777216
			x = tnew(n, 0)
		elseif t == 7 then
			n = rshift(tag, 8) + v.taghi * 16777216
			x = tnew(0, n)
		elseif t == 3 then
			x = band(tag, 0x18) ~= 0
		end
		i = i + 1

		if depth == 0 then
			root = x
		else
			if key then
				tbls[depth][key] = x
			else
				local j = idxs[depth] + 1
				idxs[depth] = j
				tbls[depth][j] = x
			end
			left[depth] = left[depth] - 1
		end
		if n and n > 0 then
			depth = depth + 1
			tbls[depth], left[depth], objs[depth], idxs[depth] = x, n, t == 7, 0
		end
		while depth > 0 and left[depth] == 0 do
			tbls[depth] = nil
			depth = depth - 1
		end
	until depth == 0
	return root
end

-- true and the value, or false if yyjson rejected it
function M.decode(str)
	local doc = lib.yyjson_read_opts(str, #str, ALLOW_TRAILING_COMMAS, nil, nil)
	if doc == nil then
		return false
	end
	local ok, res = pcall(build, doc.root)
	-- yyjson_doc_free, which is inline in yyjson.h
	local free, ctx = doc.free, doc.ctx
	if doc.str_pool ~= nil then
		free(ctx, doc.str_pool)
	end
	free(ctx, doc)
	if not ok then
		error(res, 0)
	end
	return true, res
end

function M.wrap(luaDecode)
	if not lib then
		return luaDecode
	end
	return function(str)
		if type(str) == "string" and (ShellyMods or require("shelly-mods")).config.fastJson then
			local ok, res = M.decode(str)
			if ok then
				return res
			end
		end
		return luaDecode(str)
	end
end

return M
