local cfg = mod.config

cfg.record = helpers.InputBool("Record plays", cfg.record)
imgui.BeginDisabled(not cfg.record)
cfg.saveUnfinished = helpers.InputBool("Also save quit and restarted plays", cfg.saveUnfinished)
imgui.SetItemTooltip("Saved with -quit or -restart at the end of the file name.")
imgui.EndDisabled()
cfg.showCursor = helpers.InputBool("Show cursor in replays and exports", cfg.showCursor)
imgui.TextWrapped("Export options are chosen when exporting (F7 while watching).")
