local cfg = mod.config

cfg.record = helpers.InputBool("Record plays", cfg.record)
cfg.showCursor = helpers.InputBool("Show cursor in replays and exports", cfg.showCursor)

imgui.SeparatorText("PNG export")

cfg.exportExact = helpers.InputBool("Exact (one PNG per recorded frame)", cfg.exportExact)
imgui.SetItemTooltip("Exports exactly the frames the play ran at, each with its real duration, instead of a fixed framerate. ffmpeg.txt then builds a variable-framerate video from frames.txt.")
imgui.BeginDisabled(cfg.exportExact)
cfg.exportFps = math.max(1, helpers.InputInt("Framerate", cfg.exportFps))
imgui.EndDisabled()
cfg.exportScale = math.max(1, helpers.InputInt("Video upscale", cfg.exportScale))
imgui.SetItemTooltip("PNGs are always 600x360. ffmpeg.txt scales the video up by this factor with nearest-neighbour, keeping pixels sharp. Even factors encode as yuv420p; odd ones as yuv444p, since 4:2:0 would fringe colour edges, but some players (Firefox, many phones) can't play 4:4:4.")
cfg.exportCrf = math.max(0, math.min(51, helpers.InputInt("Video crf", cfg.exportCrf or 12)))
imgui.SetItemTooltip("x264 quality for ffmpeg.txt; lower is better and bigger, 0 is lossless. x264's default of 23 rings visibly around hard pixel edges.")
cfg.exportThreads = math.max(1, helpers.InputInt("Encoder threads", cfg.exportThreads))
imgui.BeginDisabled(cfg.exportExact)
cfg.exportInterpolate = helpers.InputBool("Interpolate between recorded frames", cfg.exportInterpolate)
imgui.SetItemTooltip("Adds simulation steps at video frame times that fall between recorded frames. Smoother when exporting above the framerate the play was recorded at, but the extra steps change when notes are judged, so the result can differ from the original play.")
imgui.EndDisabled()
