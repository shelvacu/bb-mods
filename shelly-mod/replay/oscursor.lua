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
	float SDL_GetWindowPixelDensity(void *window);
	uint32_t SDL_GetDisplayForWindow(void *window);
	float SDL_GetDisplayContentScale(uint32_t display);
	typedef struct {
		uint32_t displayID;
		uint32_t format;
		int w, h;
		float pixel_density;
		float refresh_rate;
		int refresh_rate_numerator, refresh_rate_denominator;
		void *internal;
	} SDL_DisplayMode;
	const SDL_DisplayMode *SDL_GetDesktopDisplayMode(uint32_t display);
	int setenv(const char *name, const char *value, int overwrite);
	int unsetenv(const char *name);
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

-- lovely is preloaded into anything started with LD_PRELOAD, and panics in a shell
local function run(cmd)
	local preload = os.getenv("LD_PRELOAD")
	if preload then
		ffi.C.unsetenv("LD_PRELOAD")
	end
	local ok, out = pcall(function()
		local p = io.popen(cmd .. " 2>/dev/null")
		local s = p:read("*a")
		p:close()
		return s
	end)
	if preload then
		ffi.C.setenv("LD_PRELOAD", preload, 1)
	end
	return ok and out or ""
end

local function envThemeAndSize()
	local theme, size = os.getenv("XCURSOR_THEME"), tonumber(os.getenv("XCURSOR_SIZE") or "")
	if theme or size then
		return theme or "default", size or 24, "env"
	end
end

local function gsettingsThemeAndSize()
	local theme = run("gsettings get org.gnome.desktop.interface cursor-theme"):match("'(.-)'")
	local size = tonumber(run("gsettings get org.gnome.desktop.interface cursor-size"):match("(%d+)") or "")
	if theme or size then
		return theme or "Adwaita", size or 24, "gsettings"
	end
end

-- What SDL itself reads when it draws the cursor client-side.
local function portalThemeAndSize()
	local call = "busctl --user call org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop "
		.. "org.freedesktop.portal.Settings ReadOne ss org.gnome.desktop.interface "
	local theme = run(call .. "cursor-theme"):match('^v s "(.-)"')
	local size = tonumber(run(call .. "cursor-size"):match("^v i (%d+)") or "")
	if theme or size then
		return theme or "default", size or 24, "portal"
	end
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

local function hyprcursorDir(theme)
	for _, d in ipairs(iconDirs()) do
		local manifest = readFile(d .. "/" .. theme .. "/manifest.hl")
		if manifest then
			return d .. "/" .. theme .. "/" .. (manifest:match("cursors_directory%s*=%s*([^\n]-)%s*\n") or "hyprcursors")
		end
	end
end

-- An .hlc is a zip of meta.hl and its images. Only the PNG sizes are used.
local function readHlc(path)
	local data = readFile(path)
	if not data then
		return nil
	end
	local fd = love.filesystem.newFileData(data, "cursor.hlc")
	if not love.filesystem.mount(fd, "shelly-hlc") then
		return nil
	end
	local ok, res = pcall(function()
		local meta = (love.filesystem.read("shelly-hlc/meta.hl") or "") .. "\n"
		local r = { meta = meta, sizes = {}, overrides = {}, images = {} }
		for o in meta:gmatch("define_override%s*=%s*([^\n]+)") do
			for name in o:gmatch("[^;%s]+") do
				r.overrides[name] = true
			end
		end
		for sz, file in meta:gmatch("define_size%s*=%s*(%d+)%s*,%s*([^,\n]-)%s*[,\n]") do
			if file:lower():match("%.png$") and tonumber(sz) > 0 then
				r.sizes[#r.sizes + 1] = { size = tonumber(sz), file = file }
				r.images[file] = love.filesystem.read("shelly-hlc/" .. file)
			end
		end
		return r
	end)
	love.filesystem.unmount(fd)
	return ok and res or nil
end

-- Hyprland's own format, picked the way hyprcursor does: the shape's file or
-- one that overrides it, then the smallest PNG size at least the target (else
-- the biggest), resized with its resize_algorithm.
local function findHyprcursor(theme, names, target)
	local dir = hyprcursorDir(theme)
	if not dir then
		return nil
	end
	local hlc, file
	for _, name in ipairs(names) do
		file = dir .. "/" .. name .. ".hlc"
		hlc = readHlc(file)
		if hlc then
			break
		end
	end
	if not hlc then
		for f in run("ls -1 '" .. dir:gsub("'", "'\\''") .. "'"):gmatch("[^\n]+%.hlc") do
			local h = readHlc(dir .. "/" .. f)
			if h and (h.overrides[names[1]] or h.overrides[names[2]]) then
				hlc, file = h, dir .. "/" .. f
				break
			end
		end
	end
	if not hlc or #hlc.sizes == 0 then
		return nil
	end
	table.sort(hlc.sizes, function(a, b)
		return a.size < b.size
	end)
	local side = math.floor(target / (tonumber(hlc.meta:match("nominal_size%s*=%s*([%d.]+)") or "") or 1) + 0.5)
	local pick = hlc.sizes[#hlc.sizes]
	for _, e in ipairs(hlc.sizes) do
		if e.size >= side then
			pick = e
			break
		end
	end
	local resize = hlc.meta:match("resize_algorithm%s*=%s*(%a+)") or "nearest"
	local img = love.image.newImageData(love.filesystem.newFileData(hlc.images[pick.file], pick.file))
	local w, h = img:getDimensions()
	local hx = tonumber(hlc.meta:match("hotspot_x%s*=%s*([%d.]+)") or "") or 0
	local hy = tonumber(hlc.meta:match("hotspot_y%s*=%s*([%d.]+)") or "") or 0
	return {
		file = file,
		name = file:match("([^/]+)%.hlc$"),
		theme = theme,
		nominal = pick.size,
		width = w,
		height = h,
		xhot = hx * w,
		yhot = hy * h,
		image = img,
		resize = resize,
		-- resampled to `side` pixels, except with "none"
		drawScale = resize == "none" and 1 or side / pick.size,
		format = "hyprcursor",
	}
end

-- With cursor-shape-v1 (SDL3 asks for the shape by name) the compositor draws
-- the cursor from its own settings; without it SDL draws it from the
-- portal's settings, then XCURSOR_*.
local function waylandThemeAndSize()
	local desktop = (os.getenv("XDG_CURRENT_DESKTOP") or ""):lower()
	if desktop:find("kde") then
		return kdeThemeAndSize()
	end
	if desktop:find("gnome") or desktop:find("unity") or desktop:find("budgie") or desktop:find("pantheon") or desktop:find("cinnamon") then
		local theme, size, source = gsettingsThemeAndSize()
		if theme then
			return theme, size, source
		end
		return "Adwaita", 24, "default"
	end
	-- sway, river, labwc, niri, COSMIC, Wayfire and Hyprland (for Xcursor
	-- themes) export the theme in their config to clients as XCURSOR_*
	local theme, size, source = envThemeAndSize()
	if theme then
		return theme, size, source
	end
	theme, size, source = portalThemeAndSize()
	if theme then
		return theme, size, source
	end
	return "default", 24, "default"
end

-- What a replay needs to draw the cursor the player saw, or nil (not Linux,
-- or no theme found). `gamePx` is screen pixels per game pixel, and the
-- image covers `drawScale` screen pixels per pixel.
function M.capture()
	if love.system.getOS() ~= "Linux" then
		return nil
	end
	local driver = videoDriver()
	local theme, size, source
	-- the compositor scales a window without high pixel density up to the display's scale
	local displayScale, density = 1, 1
	if driver == "wayland" then
		theme, size, source = waylandThemeAndSize()
		-- SDL3 puts the output's scale in the desktop mode's pixel density, or
		-- with scale-to-display, in its content scale
		pcall(function()
			local win = ffi.C.SDL_GL_GetCurrentWindow()
			local dpy = ffi.C.SDL_GetDisplayForWindow(win)
			local mode = ffi.C.SDL_GetDesktopDisplayMode(dpy)
			local s = ffi.C.SDL_GetDisplayContentScale(dpy) * (mode ~= nil and mode.pixel_density or 1)
			local d = ffi.C.SDL_GetWindowPixelDensity(win)
			displayScale = s > 0 and s or 1
			density = d > 0 and d or 1
		end)
	else
		theme, size, source = x11ThemeAndSize()
	end
	-- SDL3 loads the CSS name, SDL2's font cursor is left_ptr
	local names = { "default", "left_ptr" }
	local c
	local hypr = driver == "wayland" and os.getenv("HYPRLAND_INSTANCE_SIGNATURE") and os.getenv("HYPRCURSOR_THEME")
	if hypr then
		local hsize = tonumber(os.getenv("HYPRCURSOR_SIZE") or "") or size
		c = findHyprcursor(hypr, names, hsize * displayScale)
		if c then
			theme, size, source = hypr, hsize, "hyprcursor env"
		end
	end
	local target = size * displayScale
	c = c or findCursor(theme, names, target)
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
		format = c.format or "xcursor",
		-- hyprcursor's resize_algorithm; "nearest" stays pixelated
		resize = c.resize,
		-- the compositor scales the nearest size to the one asked for
		drawScale = c.drawScale or driver == "wayland" and target / c.nominal or 1,
		pixelDensity = density,
		gamePx = shuv.scale * love.graphics.getDPIScale() * displayScale / density,
		png = love.data.encode("string", "base64", c.image:encode("png"):getString()),
	}
end

return M
