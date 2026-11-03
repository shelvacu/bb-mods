local cfg = mod.config

cfg.record = helpers.InputBool("Record plays", cfg.record)

imgui.SeparatorText("PNG export")

cfg.exportFps = math.max(1, helpers.InputInt("Framerate", cfg.exportFps))
cfg.exportScale = math.max(1, helpers.InputInt("Scale (x600x360)", cfg.exportScale))
cfg.exportThreads = math.max(1, helpers.InputInt("Encoder threads", cfg.exportThreads))
cfg.exportInterpolate = helpers.InputBool("Interpolate between recorded frames", cfg.exportInterpolate)
imgui.SetItemTooltip("Adds simulation steps at video frame times that fall between recorded frames. Smoother when exporting above the framerate the play was recorded at, but the extra steps change when notes are judged, so the result can differ from the original play.")
