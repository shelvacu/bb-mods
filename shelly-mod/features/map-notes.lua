-- Per-level notes, shown in the song select (lovely/map-notes.toml) and edited
-- there with N. Keyed by the menu item's folder path.
local ffi = require("ffi")
local utf8 = require("utf8")

local PATH = "savedata/shelly-map-notes.json"
local BUFSIZE = 1024

local M = {}
ShellyMod.mapNotes = M

local notes

local function load()
	if not notes then
		local s = love.filesystem.read(PATH)
		local ok, res = pcall(json.decode, s or "{}")
		notes = ok and type(res) == "table" and res or {}
	end
	return notes
end

function M.get(item)
	if not (ShellyMod.config.mapNotes and item and item.isLevel and item.filename) then
		return nil
	end
	return load()[item.filename]
end

function M.set(item, text)
	text = text:gsub("^%s+", ""):gsub("%s+$", "")
	load()[item.filename] = text ~= "" and text or nil
	dpf.saveJson(PATH, notes)
end

-- Distinct notes, most used first, for the editor's quick picks.
local function commonNotes(limit)
	local counts = {}
	for _, n in pairs(load()) do
		counts[n] = (counts[n] or 0) + 1
	end
	local list = {}
	for n in pairs(counts) do
		list[#list + 1] = n
	end
	table.sort(list, function(a, b)
		if counts[a] ~= counts[b] then
			return counts[a] > counts[b]
		end
		return a < b
	end)
	for i = limit + 1, #list do
		list[i] = nil
	end
	return list
end

local function ellipsize(line, font, width)
	while #line > 0 and font:getWidth(line .. "...") > width do
		line = line:sub(1, utf8.offset(line, -1) - 1)
	end
	return line .. "..."
end

local function firstLine(text, font, width)
	local line = text:match("^[^\n]*")
	if font:getWidth(line) <= width then
		return line
	end
	return ellipsize(line, font, width)
end

-- White on black, right-aligned between left and right. False if not even
-- the start of the note fits.
local function badge(note, font, left, right, top)
	local text = firstLine(note, font, right - left - 6)
	if #text <= 4 and text:sub(-3) == "..." then
		return false
	end
	local w = font:getWidth(text) + 6
	color("black")
	love.graphics.rectangle("fill", right - w, top + 1, w, font:getHeight() - 2)
	color("white")
	love.graphics.print(text, right - w + 3, top)
	color("black")
	return true
end

-- On the artist line of a song list row, or the name line if the variant
-- boxes leave no room; arguments as the row's.
function M.drawRow(item, x, y, xOffset, artistXOffset, selectProgress)
	local note = M.get(item)
	if not note then
		return
	end
	local font = love.graphics.getFont()
	local right = x + 262
	if item.variants and #item.variants >= 2 and selectProgress ~= 0 then
		right = x + cs.variantBoxOffset + (1 - #item.variants) * cs.variantBoxWidth - cs.variantBoxHeight - 8
	end
	local left = x + 10 + artistXOffset + font:getWidth(rtf:sanitize_text(item.artist or "")) + 8
	if badge(note, font, left, right, y + 4) then
		return
	end
	left = x + 10 + xOffset + 2 * font:getWidth(rtf:sanitize_text(item.name or "")) + 8
	badge(note, font, left, x + 262, y - 23 + math.floor(font:getHeight() / 2))
end

-- A band like the seizure warning, above the charter line; at most 3 lines,
-- right of the circle. Returns the new charter line y.
function M.drawInfo(item, xBorder, charterY)
	local note = M.get(item)
	if not note then
		return charterY
	end
	local font = love.graphics.getFont()
	local _, lines = font:getWrap(note, 250)
	if #lines > 3 then
		lines = { lines[1], lines[2], ellipsize(lines[3], font, 250) }
	end
	local h = #lines * 17
	local y = charterY + 17 - h
	color(1)
	love.graphics.rectangle("fill", xBorder, y, project.res.x, h)
	color()
	love.graphics.printf(table.concat(lines, "\n"), xBorder + 212, y + 1, 250, "center")
	return charterY - h
end

-- Editor ---------------------------------------------------------------------

local editing -- { item, buf, focus }

local function selectedLevel()
	if cs.name ~= "SongSelect" or cs.inOptionsMenu or cs.goingToLevel or not cs.menuItems then
		return nil
	end
	local item = cs.menuItems[cs.selection]
	return item and item.isLevel and item.filename and item or nil
end

local function openEditor(item)
	local buf = ffi.new("char[?]", BUFSIZE)
	local cur = load()[item.filename] or ""
	ffi.copy(buf, cur, math.min(#cur, BUFSIZE - 1))
	editing = { item = item, buf = buf, focus = true, textInput = love.keyboard.hasTextInput() }
	love.keyboard.setTextInput(true)
end

local function closeEditor()
	love.keyboard.setTextInput(editing.textInput)
	editing = nil
	-- maininput isn't updated while imgui has the keyboard, so the Enter or
	-- Esc that closed the editor would read as a new press next frame
	maininput:update()
	maininput:update()
end

local function drawEditor()
	local e = editing
	local scale = imgui.canvasScale or 1
	imgui.SetNextWindowPos(imgui.ImVec2_Float(project.res.x * scale / 2, project.res.y * scale / 2),
		imgui.ImGuiCond_Always, imgui.ImVec2_Float(0.5, 0.5))
	local flags = bit.bor(imgui.ImGuiWindowFlags_AlwaysAutoResize, imgui.ImGuiWindowFlags_NoCollapse,
		imgui.ImGuiWindowFlags_NoSavedSettings, imgui.ImGuiWindowFlags_NoMove)
	imgui.Begin("Map note", nil, flags)
	imgui.TextWrapped(rtf:sanitize_text(e.item.name or "") .. " - " .. (e.item.artist or ""))
	if e.focus then
		imgui.SetKeyboardFocusHere()
		e.focus = false
	end
	imgui.SetNextItemWidth(500)
	local save = imgui.InputText("##note", e.buf, BUFSIZE, imgui.ImGuiInputTextFlags_EnterReturnsTrue)
	local close = imgui.IsKeyPressed(imgui.ImGuiKey_Escape)
	local quick = commonNotes(8)
	for i, n in ipairs(quick) do
		if i > 1 then
			imgui.SameLine()
		end
		if imgui.SmallButton(n .. "##q" .. i) then
			ffi.copy(e.buf, n, math.min(#n, BUFSIZE - 1))
			e.buf[math.min(#n, BUFSIZE - 1)] = 0
			save = true
		end
	end
	imgui.Separator()
	if imgui.Button("Save") then
		save = true
	end
	imgui.SameLine()
	if imgui.Button("Clear") then
		e.buf[0] = 0
		save = true
	end
	imgui.SameLine()
	if imgui.Button("Cancel") then
		close = true
	end
	imgui.End()
	if save then
		M.set(e.item, ffi.string(e.buf))
	end
	if save or close then
		closeEditor()
	end
end

local swallowText

local baseUpdate = love.update
function love.update(d)
	swallowText = nil
	baseUpdate(d)
	if editing then
		if cs.name ~= "SongSelect" or not ShellyMod.config.mapNotes then
			closeEditor()
		else
			drawEditor()
		end
	end
end

local baseKeypressed = love.keypressed
function love.keypressed(key, ...)
	if key == "n" and not editing and ShellyMod.config.mapNotes and project.useImgui
		and not imgui.love.GetWantCaptureKeyboard() then
		local item = selectedLevel()
		if item then
			-- without text input on, the "n" isn't sent as text at all
			swallowText = love.keyboard.hasTextInput()
			openEditor(item)
			return
		end
	end
	return baseKeypressed(key, ...)
end

-- the "n" that opened the editor would otherwise be typed into it
local baseTextinput = love.textinput
function love.textinput(t, ...)
	if swallowText then
		swallowText = nil
		return
	end
	return baseTextinput(t, ...)
end
