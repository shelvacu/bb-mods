-- helpers.InputTextOrNumber: an imgui text box that gives back a number when
-- the text is exactly the canonical rendering of a number, and the raw string
-- otherwise. Used so a variant difficulty can be "??" or "EX" without the
-- editor coercing it to an int.
--
-- `helpers` is already a global by the time mods load, and lib/imguihelper.lua
-- (which is required later in love.load) only adds to the same table, so
-- defining this here is safe.
function helpers.InputTextOrNumber(label, textOrNumber, size)
	local res = helpers.InputText(label, "" .. textOrNumber, size)
	local resNum = tonumber(res)
	if resNum ~= nil and ("" .. resNum) == res then
		return resNum
	else
		return res
	end
end
