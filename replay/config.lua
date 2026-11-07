local cfg = mod.config

cfg.record = helpers.InputBool("Record plays", cfg.record)
cfg.showCursor = helpers.InputBool("Show cursor in replays and exports", cfg.showCursor)
imgui.TextWrapped("Export options are chosen when exporting (F7 while watching).")
