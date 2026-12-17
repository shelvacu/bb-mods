-- Crank Window: instead of the player moving around inside a stationary
-- window, keep the player pinned to the middle of the desktop and slide the
-- whole window around underneath them.
--
-- The window is moved through SDL directly rather than love.window.setPosition
-- because setPosition is relative to the display's own origin in a way that
-- gets confusing across multi-monitor setups, and because it triggers extra
-- bookkeeping in love that we don't want once per frame.
--
-- The two halves of the mod that have to be in place before love.load gets as
-- far as loading mods (helpers.windowSizes and the mouse adjustment) live in
-- lovely/ instead of here.

local ffi = require("ffi")

-- pcall'd because a second load of this file would otherwise error on the
-- duplicate typedefs.
pcall(ffi.cdef, [[
	typedef uint32_t SDL_DisplayID;
	typedef struct SDL_Rect
	{
			int x, y;
			int w, h;
	} SDL_Rect;
	typedef struct SDL_Window SDL_Window;
	SDL_DisplayID * SDL_GetDisplays(int *count);
	bool SDL_GetDisplayBounds(SDL_DisplayID displayID, SDL_Rect *rect);
	bool SDL_SetWindowPosition(SDL_Window *window, int x, int y);
]])

local function getDisplayInfoImpl()
	local windowWidth, windowHeight, res = love.window.getMode()
	local desktopWidth, desktopHeight = love.window.getDesktopDimensions(res.display)
	res.windowWidth = windowWidth
	res.windowHeight = windowHeight
	res.desktopWidth = desktopWidth
	res.desktopHeight = desktopHeight
	res.maxWindowX = res.desktopWidth - res.windowWidth
	res.maxWindowY = res.desktopHeight - res.windowHeight
	res.centerWindowX = math.floor(res.maxWindowX / 2)
	res.centerWindowY = math.floor(res.maxWindowY / 2)

	local displayIdx = 1
	if res.display ~= nil then
		displayIdx = res.display
	end

	-- love's display indices are 1-based, SDL's array is 0-based.
	local display_count_container = ffi.new("int[1]")
	local displays = ffi.C.SDL_GetDisplays(display_count_container)
	res.sdl_display_id = displays[displayIdx - 1]
	local rect = ffi.new("SDL_Rect")
	local success = ffi.C.SDL_GetDisplayBounds(res.sdl_display_id, rect)
	assert(success)
	res.sdl_display_bounds = rect

	return res
end

function GameManager:getDisplayInfo(force_refresh)
	if force_refresh or self.cachedDisplayInfo == nil then
		self.cachedDisplayInfo = getDisplayInfoImpl()
	end
	return self.cachedDisplayInfo
end

-- x/y are desktop coordinates of the window's top-left corner, clamped so the
-- window always stays fully on screen.
function GameManager:setWindowPosition(x, y)
	local displayInfo = self:getDisplayInfo()
	x = math.floor(x)
	y = math.floor(y)
	if x < 0 then
		x = 0
	end
	if x > displayInfo.maxWindowX then
		x = displayInfo.maxWindowX
	end
	if y < 0 then
		y = 0
	end
	if y > displayInfo.maxWindowY then
		y = displayInfo.maxWindowY
	end
	if self.lastWindowPositionX == x and self.lastWindowPositionY == y then
		return
	end

	if self.lastWindowPositionX ~= nil and self.lastWindowPositionY ~= nil then
		local dx = x - self.lastWindowPositionX
		local dy = y - self.lastWindowPositionY
		-- the mouse is staying still relative to desktop-position
		-- the whole window is moving (dx, dy)
		-- thus relative to the window-position, the mouse will appear to moving in the opposite direction:
		mouse:addArtificialMovement(-dx, -dy)
	end

	local window_ptr = love.window.getPointer()
	ffi.C.SDL_SetWindowPosition(window_ptr, displayInfo.sdl_display_bounds.x + x, displayInfo.sdl_display_bounds.y + y)

	self.lastWindowPositionX = x
	self.lastWindowPositionY = y
end

function GameManager:setWindowPositionFromPlayer()
	local displayInfo = self:getDisplayInfo()
	local ws = helpers.windowSizes()
	-- cs.p only exists from resetLevel on, so convert player 1's canvas coordinates as it does
	local p1 = PlayerData.players[1].p
	local px = p1.x / PlayerData.canvasW * project.res.x
	local py = p1.y / PlayerData.canvasH * project.res.y
	local player_dx = (px - project.res.cx) / project.res.x * ws.x
	local player_dy = (py - project.res.cy) / project.res.y * ws.y
	self:setWindowPosition(displayInfo.centerWindowX - player_dx, displayInfo.centerWindowY - player_dy)
end

-- Upstream calls these inline, right after creating the player and
-- right after drawHud(). Wrapping the methods gets to the same place without
-- needing to patch obj/GameManager.lua.

local baseInitialize = GameManager.initialize
function GameManager:initialize(params)
	baseInitialize(self, params)
	if ShellyMod.config.crankWindow then
		self:setWindowPositionFromPlayer()
	end
end

local baseDraw = GameManager.draw
function GameManager:draw()
	baseDraw(self)
	if ShellyMod.config.crankWindow then
		self:setWindowPositionFromPlayer()
	end
end
