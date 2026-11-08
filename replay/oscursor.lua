-- The cursor the OS draws over the game window (Linux only): which Xcursor
-- theme and size are in use, and the image, found the way libXcursor/KWin do.

local ffi = require("ffi")

local M = {}

pcall(ffi.cdef, [[
	typedef struct _XDisplay Display;
	Display *XOpenDisplay(const char *name);
	int XCloseDisplay(Display *dpy);
	char *XResourceManagerString(Display *dpy);
	int XDefaultScreen(Display *dpy);
	int XDisplayWidth(Display *dpy, int screen);
	int XDisplayHeight(Display *dpy, int screen);
	const char *SDL_GetCurrentVideoDriver(void);
	void *SDL_GL_GetCurrentWindow(void);
	float SDL_GetWindowDisplayScale(void *window);
]])

local function readFile(path)
	local f = io.open(path, "rb")
	if not f then
		return nil
	end
	local s = f:read("*a")
	f:close()
	return s
end

local function videoDriver()
	local ok, d = pcall(function()
		return ffi.C.SDL_GetCurrentVideoDriver()
	end)
	return ok and d ~= nil and ffi.string(d) or nil
end

-- libXcursor: XCURSOR_THEME/SIZE, then Xcursor.theme/size from the X
-- resources, then Xft.dpi * 16 / 72, then the screen's smaller side / 48.
local function x11ThemeAndSize()
	local theme, size = os.getenv("XCURSOR_THEME"), tonumber(os.getenv("XCURSOR_SIZE") or "")
	local res, dim = "", nil
	local ok = pcall(function()
		local X = ffi.load("libX11.so.6")
		local dpy = X.XOpenDisplay(nil)
		if dpy == nil then
			return
		end
		local s = X.XResourceManagerString(dpy)
		res = s ~= nil and ffi.string(s) or ""
		local scr = X.XDefaultScreen(dpy)
		dim = math.min(X.XDisplayWidth(dpy, scr), X.XDisplayHeight(dpy, scr))
		X.XCloseDisplay(dpy)
	end)
	res = "\n" .. res .. "\n"
	local function resource(name)
		return res:match("\n" .. name:gsub("%.", "%%.") .. ":[ \t]*([^\n]-)[ \t]*\n")
	end
	theme = theme or resource("Xcursor.theme")
	size = size or tonumber(resource("Xcursor.size") or "")
	if not size or size <= 0 then
		local dpi = tonumber(resource("Xft.dpi") or "")
		size = dpi and math.floor(dpi * 16 / 72) or 0
	end
	if size <= 0 and dim then
		size = math.floor(dim / 48)
	end
	return theme or "default", size, ok and "libX11" or "env"
end

-- KWin draws Wayland clients' cursors itself, from Plasma's settings.
local function kdeThemeAndSize()
	local home = os.getenv("HOME") or ""
	local rc = readFile((os.getenv("XDG_CONFIG_HOME") or home .. "/.config") .. "/kcminputrc") or ""
	local mouseSection = rc:match("%[Mouse%]\n(.-)\n%[") or rc:match("%[Mouse%]\n(.*)") or ""
	local theme = mouseSection:match("cursorTheme=([^\n]+)")
	local size = tonumber(mouseSection:match("cursorSize=(%d+)") or "")
	return theme or "breeze_cursors", size or 24, "kcminputrc"
end

-- libXcursor's default search path
local function iconDirs()
	local home = os.getenv("HOME") or ""
	local dirs = {}
	local path = os.getenv("XCURSOR_PATH")
	if path then
		for d in path:gmatch("[^:]+") do
			dirs[#dirs + 1] = (d:gsub("^~", home))
		end
		return dirs
	end
	dirs[1] = (os.getenv("XDG_DATA_HOME") or home .. "/.local/share") .. "/icons"
	dirs[2] = home .. "/.icons"
	for d in (os.getenv("XDG_DATA_DIRS") or "/usr/local/share:/usr/share"):gmatch("[^:]+") do
		dirs[#dirs + 1] = d .. "/icons"
	end
	dirs[#dirs + 1] = "/usr/share/pixmaps"
	return dirs
end

local function u32(s, pos)
	local a, b, c, d = s:byte(pos, pos + 3)
	return a + b * 256 + c * 65536 + d * 16777216
end

local IMAGE = 0xfffd0002

-- The first image at the nominal size closest to `size`, as libXcursor picks it.
local function loadXcursor(data, size)
	if not data or data:sub(1, 4) ~= "Xcur" then
		return nil
	end
	local ntoc = u32(data, 13)
	local best, bestPos
	for i = 0, ntoc - 1 do
		local e = 17 + i * 12
		if u32(data, e) == IMAGE then
			local nominal = u32(data, e + 4)
			if not best or math.abs(nominal - size) < math.abs(best - size) then
				best, bestPos = nominal, u32(data, e + 8) + 1
			end
		end
	end
	if not bestPos then
		return nil
	end
	local w, h = u32(data, bestPos + 16), u32(data, bestPos + 20)
	local xhot, yhot = u32(data, bestPos + 24), u32(data, bestPos + 28)
	local px = bestPos + 36
	local img = love.image.newImageData(w, h)
	-- ARGB, premultiplied
	img:mapPixel(function(x, y)
		local p = px + (y * w + x) * 4
		local b, g, r, a = data:byte(p, p + 3)
		if a == 0 then
			return 0, 0, 0, 0
		end
		return r / a, g / a, b / a, a / 255
	end)
	return { nominal = best, width = w, height = h, xhot = xhot, yhot = yhot, image = img }
end

local function findCursor(theme, names, size, seen)
	seen = seen or {}
	if seen[theme] then
		return nil
	end
	seen[theme] = true
	local dirs = iconDirs()
	for _, name in ipairs(names) do
		for _, d in ipairs(dirs) do
			local file = d .. "/" .. theme .. "/cursors/" .. name
			local c = loadXcursor(readFile(file), size)
			if c then
				c.file, c.name, c.theme = file, name, theme
				return c
			end
		end
	end
	for _, d in ipairs(dirs) do
		local index = readFile(d .. "/" .. theme .. "/index.theme")
		local inherits = index and index:match("\nInherits%s*=%s*([^\n]+)")
		if inherits then
			for parent in inherits:gmatch("[^,;%s]+") do
				local c = findCursor(parent, names, size, seen)
				if c then
					return c
				end
			end
			break
		end
	end
	return nil
end

-- What a replay needs to draw the cursor the player saw, or nil (not Linux,
-- or no theme found). `gamePx` is window pixels per game pixel, and the
-- image is drawn at `drawScale` times its pixel size.
function M.capture()
	if love.system.getOS() ~= "Linux" then
		return nil
	end
	local driver = videoDriver()
	local theme, size, source, displayScale
	if driver == "wayland" then
		local desktop = os.getenv("XDG_CURRENT_DESKTOP") or ""
		if desktop:find("KDE") then
			theme, size, source = kdeThemeAndSize()
		else
			theme, size, source = os.getenv("XCURSOR_THEME") or "default", tonumber(os.getenv("XCURSOR_SIZE") or "") or 24, "env"
		end
		local ok, s = pcall(function()
			return ffi.C.SDL_GetWindowDisplayScale(ffi.C.SDL_GL_GetCurrentWindow())
		end)
		displayScale = ok and s > 0 and s or 1
	else
		theme, size, source = x11ThemeAndSize()
		displayScale = 1
	end
	local target = size * displayScale
	-- SDL3 loads the CSS name, SDL2's font cursor is left_ptr
	local c = findCursor(theme, { "default", "left_ptr" }, target)
	if not c then
		log("replay: no cursor found for theme " .. tostring(theme) .. " at size " .. tostring(target), "warning")
		return nil
	end
	return {
		driver = driver,
		source = source,
		theme = theme,
		size = size,
		displayScale = displayScale,
		file = c.file,
		name = c.name,
		foundIn = c.theme,
		nominal = c.nominal,
		width = c.width,
		height = c.height,
		xhot = c.xhot,
		yhot = c.yhot,
		-- the compositor scales the nearest size to the one asked for
		drawScale = driver == "wayland" and target / c.nominal or 1,
		gamePx = shuv.scale * love.graphics.getDPIScale(),
		png = love.data.encode("string", "base64", c.image:encode("png"):getString()),
	}
end

return M
