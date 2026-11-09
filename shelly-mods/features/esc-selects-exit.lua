-- RadialList:setExit() marks the option that was added most recently as the
-- list's "exit" entry. The `back` input then jumps the selection straight to
-- it (see lovely/esc-selects-exit.toml).
--
-- RadialList is loaded by preload/entities.lua, which runs earlier in
-- love.load than BBP's mod loading, so the class is available here.
function RadialList:setExit()
	self.exitIndex = #self.options["main"]
end
