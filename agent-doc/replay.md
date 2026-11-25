# replay internals

## Format

v7 is a `.sbbr.zip`; the layout is in `../README.md`. It's written while
recording, so the end of a play doesn't pause to encode it: `mimetype`,
`info.json` and `pre.tsv` when the level starts, then `frames.tsv` as one
deflate stream (zlib through FFI, `zip.lua`) with a `Z_SYNC_FLUSH` after the
pending lines every second of real time, so everything flushed is decodable.
Its local header has flag bit 3 and zero sizes; the CRC and sizes follow in a
data descriptor. Then `result.json` and the central directory. love's own
compression is one-shot, so it can't produce a single growing entry.
`Zip.read` uses the central directory when there is a usable one (offsets
relative to where it finds it, so prepended data is fine), otherwise it walks
the local headers, inflating a streamed entry to its end or to where the data
runs out. A cut-off entry drops its unfinished last line. `result.json`'s
keys are merged into the header; without it, `ending = "incomplete"` and no
`result`. CRCs aren't checked.

v4 to v6 (`SHELLYREPLAY4`..`6`, `.bbreplay`) are gzipped text: the magic, the
header as one JSON line, `pre\t<dt>` lines, `f\t...` lines (the same columns
as `frames.tsv`) and an `end\t<json>` line (what's now `result.json`), each
second's lines as their own gzip member. love's `decompress` stops after the
first member, so each member's header has an FEXTRA subfield `SR` holding the
member's length (u32 LE); `gunzipMembers` walks them, dropping a truncated
last one. A single plain member (an edited file, v4) is read whole.
v5 writes `t` on every line. Since v6 the
recorder keeps the decoder's prediction (the last written `t`, exact and
unrounded, plus each `dt`/60) and writes `t` only when that, rounded to the
µs, differs; then it writes the exact real time and the prediction restarts
from it. They nearly always agree: `dt` is `love.update`'s dt times 60, and
`t` the sum of those dts.
They differ when the game clamps dt (at 6, a 100 ms hitch) or on a rounding tie.
v4 is the same text with `ending`, `duration`, `result` and `env` in the header
and no `end` line.

Values
are what the hooks saw, unquantized; numbers are the shortest decimal that
reads back as the same double, which playback needs (shader `time` is a sum
of dts, judging depends on exact beats and angles). Inputs and mouse buttons
are read by level objects directly: c-me_b-me's CharacterSelect
(`p2control`), an in-level pause menu's OptionsList (menu keys, wheel,
clicks), RadialList. `mouse` is `pressed`, `altpress`, `sxInteger`,
`syInteger` right after the game's `mouse:update` (which `Gamestate.update`
starts with).

Older replays are binary and still load (`decodeFrames`):
`"SHELLYREPLAY3\n"` / `"VACUREPLAY3\n"` (2 and 1 too), the header length in
decimal, `"\n"`, the header JSON, then a zlib blob of zigzag varints: v3 starts
with the pre-start dts (count, raw doubles), then per frame a flags varint
(`#beats + #taps*8 + #angles*64 + pause*512 + resume*1024 + extPause*2048 +
hasInputs*4096 + hasMouseButtons*8192`), dt in µs (delta), real time in µs
(delta from dt), the exact dt (raw double, v3), beats ×1e6 with a second-order
predictor, taps, angles ×1024 deltas, `mouse.rx`/`ry` ×16 deltas (v2+), then if
flagged the maininput queries (count, `(nameIndex-1)*3 + kind`, names in the
header's `inputNames`) and the 4 mouse button values. v2 lacks maininput
queries and mouse buttons, v1 also cursor positions.

Changing the format means bumping `version` in `info.json` (the magic, for the text format).

The header's `ending` is `results`, `restart`, `quit` or `incomplete` (missing before
2026-11-07, when only finished plays were saved). A recording is finished when
its Game state is left: in the `Gamestate:init` wrapper for a restart (the new
Game is already `cs`), otherwise in the `love.update` wrapper. The last frame
of a cut-short play isn't desync-checked, like a finished one's.

## Environment

The header's `env` (from 2026-11-07) records what else might have affected
the play. It defends against mistakes, not malice: nothing is signed.

- Hashes are sha256. A tree's `hash` is the sha256 of its manifest: sorted
  `path\tsha256\n` lines, paths relative to the tree's root.
- `level`: every file in the level folder (`files` per path).
- `costumeFiles`: the current costume's folder, found by name under
  `costumes`, `Custom Costumes` and `Workshop`.
- `game`: everything from the game's source except `levels/`, `costumes/` and
  the mods dir, and anything whose real directory is the save dir. ~1100
  files, so only the total and one hash per top-level folder (`folders`).
- `mods`: every BBP mod: version, enabled, config, and file hashes (without
  `config.json` and the (no)lovelyignore markers, so a settings change doesn't
  look like a different mod).
- Versions (game, love, lovely, OS, renderer), window mode, joysticks, all of
  `savedata.options`, costume, April Fools, restartOn/noBarelyJudgements,
  `startedFrom` (`returnData.state`) and `uptime`.

Hashing runs on one thread: the game and the mods once at startup (what's
loaded, not what's on disk later), the level and costume from `Gamestate:init`.
Writing `result.json` waits for unfinished ones (up to 10 s each).

`recordedAt` (and the file name) is when the level started. A quit or
restarted play's file is renamed to add `-quit`/`-restart` (`os.rename` on the
save dir's real path; love has no rename); an unsaved one is deleted.

Watching re-hashes the level and compares it, the game, the game version and
the enabled mods with the session's; differences go in the overlay (orange)
and the log.

## OS cursor

When the game shows the OS cursor (`cursorMode` "default", circle snap
off), the header's `cursor` (from 2026-11-08, Linux only, `oscursor.lua`)
holds the image the OS was drawing, as a base64 PNG with its hotspot, and
where it came from. It's captured once at level start.

- X11/XWayland: theme and size the way libXcursor picks them:
  `XCURSOR_THEME`/`XCURSOR_SIZE`, then the X resources (`Xcursor.theme`,
  `Xcursor.size`, `Xft.dpi * 16 / 72`, read through libX11 by FFI), then the
  screen's smaller side / 48.
- Wayland: SDL3 asks for the shape by name (cursor-shape-v1) and the
  compositor draws it from its own settings, chosen by `XDG_CURRENT_DESKTOP`:
  - KDE: `kcminputrc` `[Mouse]` `cursorTheme`/`cursorSize` (default
    breeze_cursors, 24).
  - GNOME, Unity, Budgie, Pantheon, Cinnamon: `gsettings`
    `org.gnome.desktop.interface cursor-theme`/`cursor-size` (default Adwaita, 24).
  - Anything else (sway, river, labwc, niri, COSMIC, Wayfire, Hyprland's
    Xcursor fallback): `XCURSOR_*`, which they set from their config for
    clients; then the portal's `org.gnome.desktop.interface` settings (via
    `busctl`, what SDL uses when it draws the cursor itself); then default, 24.
  - Hyprland with `HYPRCURSOR_THEME`: the hyprcursor theme (`manifest.hl`,
    `<cursors_directory>/<shape>.hlc` zips of `meta.hl` + images, mounted with
    `love.filesystem.mount`), size `HYPRCURSOR_SIZE`. As hyprcursor does: the
    shape's file or one whose `define_override` names it, side
    `round(target / nominal_size)`, that size or the smallest bigger PNG,
    resampled with `resize_algorithm` (default nearest, which `resize` keeps
    pixelated in playback and export; `none` isn't resampled). SVG-only
    shapes aren't supported and fall back to Xcursor.

  The target is the size times the output's scale: SDL3 reports it as the
  desktop mode's `pixel_density` (or the content scale with
  scale-to-display), not `SDL_GetWindowDisplayScale`, which is 1 for a window
  without high pixel density. Xcursor compositors scale the nearest size to
  the target, hence `drawScale`.
- Subprocesses (`gsettings`, `busctl`, `ls`) run with `LD_PRELOAD` unset
  around `io.popen` (FFI `unsetenv`/`setenv`), because lovely panics in a
  shell. Our nix build links lovely instead, but the usual Linux lovely setup
  preloads it.
- The image is the cursor `default` (SDL3's name), else `left_ptr` (SDL2), in
  `<icon dir>/<theme>/cursors/`, following `index.theme`'s `Inherits`, and of
  that file the first image at the nominal size closest to the target, as
  libXcursor does. Search path: `XCURSOR_PATH`, else `$XDG_DATA_HOME/icons`,
  `~/.icons`, `$XDG_DATA_DIRS/icons`, `/usr/share/pixmaps`.
- `gamePx` is screen pixels per game pixel: `shuv.scale` times love's DPI
  scale times the output scale over the window's pixel density (the
  compositor upscales a window without high pixel density). The cursor is
  drawn at `drawScale / gamePx` of its pixels per game pixel.

Tested (2026-11-08) with `oscursor.lua` alone in a love project under
headless sway (`WLR_BACKENDS=headless WLR_RENDERER=pixman`; love gets GL 4.6
on Wayland there, so the full game could run too), with lovely preloaded and
each compositor's settings faked: sway's `seat xcursor_theme`, fake
`gsettings`/`busctl` on `PATH`, a `kcminputrc`, a generated hyprcursor
theme, output scale 1 and 2. Not tested on real KWin, Mutter or Hyprland.

A replay without it uses `sprites.mouse`.

## Playback

- The RNG is seeded at Game init, then reseeded with seed+1 at level start.
- Pre-start updates (v3): `Game:update` returns early while `startPending`, but
  `Gamestate.update` still runs `em.update(dt)`/flux, and a level's entities
  exist from the update its data arrives in (`resetLevel` runs onLoad events,
  which create deco shaders). So their dts are recorded from then on and
  replayed: dt 0 while the level is still loading, `pauseTimer` held at
  `math.huge` until the last recorded dt, which gets `pauseTimer = 0`. Before
  v3, `spawn` sets `pauseTimer = 0` and pre-start runs on real dt, so a deco
  shader's `time` started off by however long the original's pre-start took.
- While a recorded frame is being stepped, maininput's `pressed`/`released`/`down`
  answer from the frame's recorded queries (v3), or (v2) only `pressed` for
  `pause`/`back` from the pause/resume flags. The mouse button/wheel fields and
  the cursor are written right after the step's `mouse:update` (the live
  values are restored afterwards). The hooks inject recorded values:
  - `R.beatHook` (lovely, after `cs.cBeat = cs.source:getBeat()`)
  - `R.angleHook` (lovely, before `self.angleDelta = ...` in Player)
  - a wrapper on `GameManager:getTapInputs`
- The recorded cursor is written into `mouse.rx`/`ry` before and after each
  step (circle snap overwrites it inside Player:update). Some level objects
  follow it, e.g. 3bit's TrumpetGirl. With the header's `cursor` (below) it's
  drawn with that image, otherwise with `sprites.mouse`, over the live view
  and into exports (`showCursor`).
- `SETTINGS` paths are swapped into savedata for the replay. `sdfunc.save`
  is wrapped so the real values are what gets written.
- Seeking backwards restarts the level and fast-forwards.
- `restartLevel` and `quitLevel` are no-ops on the instance, so a cut-short
  play's recorded menu choice doesn't leave the viewer; it stays on the last frame.
- `goToResults` is overridden on the instance, setting `reachedResults`. The
  desync check is skipped after that, because the original clears entities
  and the last frame would always report a false desync.

## Export

Each output frame draws `shuv.canvasShaded` 1:1 (600x360; the game never
calls `shuv.internal_rescale`) into an export canvas,
adding chromatic aberration if it's active. That is read back with
`love.graphics.readbackTexture` and PNG-encoded on worker threads.
A recorded OS cursor isn't drawn into the frames, since it isn't pixelated
like the game: `cursor.png` is the recorded image and `cursor.txt` a
`sendcmd` script moving `overlay@cursor` (off screen when hidden, and during
the score screen) on the video's timeline. `ffmpeg.txt` lanczos-scales the
PNG to `scale * drawScale / gamePx` and overlays it after the
nearest-neighbour upscale.
Exact mode captures the level start and then one frame per recorded
frame, and writes `frames.txt` (ffconcat with each frame's real duration;
the last file is listed twice, otherwise its duration is ignored). Every
entry sets `option framerate 1000`, which needs `-safe 0`: without it image2
rounds each frame's timestamp to 1/25 s.
Sound effects can't be read back from OpenAL, so while exporting `te.play`
is wrapped to log each sound's time (the step's `f.t`), volume and pitch with
te's tag levels applied (volume clamped to 1 like `Source:setVolume`).
`te.playOne` is deduped per step instead of per `love.update`, since the
original play had one step per update. At the end they're mixed (linear
resampling for pitch) into `sfx.wav`, 48 kHz stereo float, exactly the video's
length.
The song's position is logged after every export step, converted from the
beat the step read (lovebpm's timing points, as in `syncAudio`), as an offset
from the video's timeline. A step that ends paused or with the song stopped ends a
segment (not one without a beat: during showResults' grow transition
GameManager skips its update but the song plays on); the next beat starts a new one (unpausing rewinds the song). Only
pauses split: the beat jitters by over 0.1 s for the first ~0.7 s while
lovebpm syncs to `tell()`, so the median offset is used.
`ffmpeg.txt` holds a mux command: each segment is an `asplit` branch of the
song with `atrim` (from the median offset), `asetrate` for rate mods and
`adelay`; they're mixed, then `volume@song` at the song's starting volume, and
`amix`ed onto `sfx.wav` (`duration=first`, so no `-shortest`),
plus a nearest-neighbour `scale` filter for the upscale option. At odd scales,
4:2:0 chroma blocks straddle game pixels and fringe edges (dark yellow up-left
of light shapes), so odd scales encode yuv444p and even ones yuv420p. The
RGB->YUV step uses and tags BT.709 (swscale defaults to untagged BT.601).
love's PNG encoder picks pal8 for frames with few colours, which caused the
"yellow outline" bug, so `-vf` starts with `format=rgb24`. Root cause
(ffmpeg 9.0.2, still in master as of 2026-11-06): vf_scale advertises PAL8
output, lavfi picks it as the no-loss match for a pal8 input, and vf_scale
then renders BGR8 (3:3:2) with the systematic palette. swscale's BGR8
error diffusion (`yuv2rgb_write_full`, `SWS_DITHER_ED`) computes the error
from the unclipped value, and 3-bit levels top out at 7*36 = 252, so every
white pixel adds ~3 to red/green error that is never spent. The backlog
dumps into the first dark pixels to the right/below. Blue's 3*85 = 255 is
exact, hence yellow. [swscale-ed-clip.patch](swscale-ed-clip.patch) (clip
before computing the error) fixes it with unchanged gradient dithering.
x264's default crf 23 rings around hard edges far more than chroma does (max
error 53/255 vs 8 at `-crf 12 -tune animation`), hence the crf option (default 12).
The rig can't show any of this: its passthrough shaders make 1-bit frames. The song's
`volume` is logged after every export step; if it changes (Damoclism fades it
when you die), `songvolume.txt` holds `asendcmd` commands for `volume@song`,
timed on the video's timeline (the filter sits after `adelay`/`asetrate`).
The segment mix (ffmpeg 9.0.2) emits frames with no pts once the first
segment's input ends, and asendcmd ignores those, so `asetpts=N/SR/TB` goes
before it; the mix starts at 0 and is gapless, so that's the video timeline.

Options come from the F7 dialog (imgui, drawn from the `love.update` wrapper
after the base update, i.e. between `NewFrame` and `Render`), kept in
`R.exportOpts` for the session.

The score screen: the instance's `goToResults` override saves its args, and
after the last frame `enterResults` calls the real one under
`withoutSideEffects`: `sdfunc.save`, `dpf.saveJson` and UnlockManager's
mutators are stubbed, `seenCredits`/`era_unlock_start` are faked so Era
Chimaera doesn't go to Credits, and savedata is snapshotted and restored in
place. `goToHidden`/`changeToHidden` are disabled afterwards. The Results
state is stepped at the export fps (also in exact mode) with input neutered
and the mouse off screen. Without a fade time goToResults stops the song, so
the open song segment is closed there. When the export ends or is cancelled,
`leaveResults` respawns the Game and seeks to the end.

Some levels keep state on the GPU: canvases that deco shaders update from
their own previous contents (e.g. workshop 3784663059, Tetris, built with
compute-shader-tools), and some read input back from `cs.canv`'s pixels. That
state advances once per draw, so it only matches the original play when each
step gets exactly one draw. Exact export guarantees this: when no step ran
since the last draw (level start, worker backlog), the Game's `draw` is
replaced for that frame by a blit of the last `shuv.canvasShaded`. Watching,
seeking and fps exports don't, so such levels diverge there.

## Known issues

- Interpolation adds extra judged steps, so results diverge
  (79/9/562 became 76/15/565 in testing). It is off by default.
- Marathon plays aren't recorded.
- OpenAL's mono panning isn't reproduced in `sfx.wav`.
- Only tested with the passthrough-shader rig ([testing.md](testing.md)).
