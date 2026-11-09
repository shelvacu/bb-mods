-- Levels made on Windows often get the case of file names wrong. When a path
-- doesn't exist, look for one that matches ignoring case. Install once per Lua
-- state (main and each thread), after its love modules are loaded.
local fs = love.filesystem
local getInfo = fs.getInfo
local getDirectoryItems = fs.getDirectoryItems

local function resolve(path)
	if type(path) ~= "string" or #path > 4096 or path:find("\n") or getInfo(path) then
		return nil
	end
	local dir = ""
	for part in path:gmatch("[^/]+") do
		local name = dir .. part
		if not getInfo(name) then
			local lower = part:lower()
			name = nil
			for _, item in ipairs(getDirectoryItems(dir)) do
				if item:lower() == lower then
					name = dir .. item
					break
				end
			end
			if not name then
				return nil
			end
		end
		dir = name .. "/"
	end
	return dir:sub(1, -2)
end

local function wrap(t, k)
	local f = t and t[k]
	if f then
		t[k] = function(path, ...)
			return f(resolve(path) or path, ...)
		end
	end
end

local function wrapCheck(t, k)
	local f = t[k]
	if f then
		t[k] = function(path, ...)
			local res = f(path, ...)
			if res then
				return res
			end
			local r = resolve(path)
			if r then
				return f(r, ...)
			end
			return res
		end
	end
end

return function()
	if jit.os == "Windows" or fs.shellyCaseInsensitive then
		return
	end
	fs.shellyCaseInsensitive = true

	wrapCheck(fs, "getInfo")
	wrapCheck(fs, "exists")
	for _, k in ipairs({ "read", "lines", "load", "newFile", "getDirectoryItems", "getRealDirectory" }) do
		wrap(fs, k)
	end
	-- newFileData(contents, name) takes no path
	local newFileData = fs.newFileData
	fs.newFileData = function(path, ...)
		if select("#", ...) == 0 then
			path = resolve(path) or path
		end
		return newFileData(path, ...)
	end

	-- these open files through love's C++ filesystem, not the Lua functions
	local fns = {
		graphics = { "newImage", "newImageFont", "newFont", "newShader", "newVideo" },
		image = { "newImageData", "newCompressedData" },
		audio = { "newSource" },
		sound = { "newSoundData", "newDecoder" },
		video = { "newVideoStream" },
		font = { "newRasterizer", "newTrueTypeRasterizer", "newBMFontRasterizer", "newImageRasterizer" },
	}
	for mod, ks in pairs(fns) do
		for _, k in ipairs(ks) do
			wrap(love[mod], k)
		end
	end
end
