# Headless testing

`test-rig/run.sh <workdir> <mod dirs...>` builds the game and tools from
`~/dev/beatblock-dissection` (override with `DISS=`), clones BBP, installs the
given mods plus `test-rig/bot` into a scratch save dir, and runs under Xvfb.
Pass `.#shelly-mod` rather than the `shelly-mod` dir to get the native
libraries (`git add` new files first; the flake only sees tracked files).
`test-rig/kill.sh` stops a stuck run. The bot quits when the game reaches its
error screen; wrap runs in `timeout` anyway.

By default the bot plays `bot/level` (installed as `Mods/aaa-bot/level/`): ~20s
at 120 then 150 BPM with every note type, paddles, setBounceHeight, setBPM,
playSound, some vfx, and showResults with a 2-beat fade. `song.ogg` is a
generated click track. A full replay test (play, watch with seeks, export)
takes a few minutes; Code Remix (`BOT_LEVEL='levels/Finished levels/coderemix/'
BOT_VARIANT=easy`) takes ~15.

```sh
agent-doc/test-rig/run.sh /tmp/.../rig $(nix build --print-out-paths .#shelly-mod) > rig.log 2>&1
grep -a '\[BOT\]' rig.log
```

The bot (`aaa-bot`, loads first) starts a level directly after 120 frames,
aims at the next block with noise, clicks via `xdotool` at 80% of taps, then
drives the `replay` player (F6, seeks, F7 then export with `BOT_*` options, Esc) and prints judgement
totals. It's written for `replay`; adapt the phases for other mods.
Env: `BOT_LEVEL`, `BOT_VARIANT`, `BOT_FPS` (export fps), `BOT_INTERP=1`, `BOT_EXACT=1`, `BOT_SCALE`, `BOT_RESULTS` (score screen seconds, default 3), `BOT_SONGFADE` (beat), `BOT_PAUSE` (beat), `BOT_END=quit|restart` (at `BOT_END_BEAT`, default 20; watches that cut-short play), `BOT_COSTUME` (costume name), `BOT_CURSORMODE` (e.g. `default` for the OS cursor; the game's default is `large`), `BOT_TAMPER=1` (adds a file to the level before watching, so the replay should report the level differs),
`BOT_WATCH=<savedata path>` (watch that replay instead of the one just recorded),
`BOT_VISIT=1` (instead of playing: copies the level into `Custom Levels/bot/`, notes it in map-notes, browses song select with random menu keys, then opens it in the editor and quits),
`BOT_ALL=1` (plays every variant under the game's `levels/` for `BOT_ALLFRAMES` frames each (default 300), logging `LOAD`/`OK`/`SKIP`/`ERROR`/`CRASH` lines; skips variants whose level or chart file is missing (hidden dev leftovers, ~14 in 2.0.0b); use `test-rig/all-levels.sh <workdir> <mods...>`, which restarts after a crash from the next variant; ~1h),
`BOT_CONFIG="crankWindow=true ..."` (sets `ShellyMod.config` keys at boot),
`BOT_KEYS=1` (presses a random menu_left/right/up/down every 7 frames while playing),
`BOT_HASHCANVAS=<vfx canvas id>` (logs that canvas (hex if at most 256 bytes, else an md5) after each draw with a new cBeat; compare the play's lines with an exact export's),
`BOT_DECOSHADER=<deco shader name>` (adds that deco shader's `time` and `em.paused` to the canvas lines),
`BOT_WATCHFRAMES` (realtime watching before the seeks, default 300),
`BOT_REALSHADERS=<a|b|...>` (compile shaders whose code contains any of these strings for real despite the passthrough),
`GALLIUM_DRIVER` (default llvmpipe),
`RIG_WAYLAND_SCALE=<scale>` (run natively under a headless sway at that output scale instead of Xvfb; screenshot at `$W/shot.png` after `RIG_SHOT_AFTER` seconds, default 15),
`RIG_KWIN_SCALE=<scale>` (run under `kwin_wayland --virtual`, 2560x1600 or `RIG_KWIN_W`/`RIG_KWIN_H`, with the output scale set by `kscreen-doctor`; kwin's own `--scale` only multiplies the resolution. `RIG_KWIN_X11=1` runs the game through KWin's Xwayland. No screenshot: spectacle crashed the virtual KWin. Run with `WAYLAND_DEBUG=1` and grep `preferred_scale`, `toplevel#*.configure(`, `set_destination`, `create_buffer` to see logical vs buffer size),
`NOBOT=1`, `BOT_ALLSHADERS=0`.

## Why it looks like this

- The VM has no `/run/opengl-driver`; mesa+libglvnd from the dissection
  nixpkgs are wired in by env vars, for Xvfb too: without them Xvfb has no
  GLX, and SDL then only gets GLES over EGL (`sdl3-min`), or no context at all
  (default `sdl3`). Under GLES, love also validates shaders with glslang's ES
  profile, which rejects `##` and filename `#line`. Use the dissection's nixpkgs for
  everything: the system registry's glibc doesn't match love's.
- love links glibc 2.42 but openal drags in an alsa-lib needing 2.43, hence
  alsa-lib on `LD_LIBRARY_PATH`.
- lovely is linked into love (`beatblock-modded`'s `love`: patchelf
  `--add-needed`), not `LD_PRELOAD`ed: preloaded, it gets inherited by every
  subprocess (shells, zenity for the crash dialog) and panics there
  ("failed to initiate panic", or `libluajit-5.1.so.2: cannot open`).
- `bot/lovely/shaders.toml` swaps every shader for a passthrough
  (`BOT_ALLSHADERS=1`, the default). Colours and effects are then wrong, but
  gameplay is fine. Under GLES the game's shaders failed or crashed llvmpipe;
  since Xvfb has GLX (GL 4.6 core) they all compile and a full bot run passes
  with `BOT_ALLSHADERS=0`. **Rendering is still never visually verified by this rig.**
- cimgui comes from the runner's `DEFAULT_LUA_PATH`/`DEFAULT_LUA_CPATH`;
  without them the game logs "module 'cimgui' not found" and disables imgui
  (and with it BBP's UI and replay's export dialog).
- `cs:init(path, variant)` needs the full manifest variant table
  (with `levelFile`), not just a name.
- To run a level's own shaders (e.g. GPU-state levels like workshop
  3784663059, Tetris): put the level in the save dir (`$W/home/.local/share/beatblock/<dir>/`,
  `BOT_LEVEL=<dir>/`) and pass `BOT_REALSHADERS=iTexel`. Mesa rejects the
  `#extension GL_GOOGLE_cpp_style_line_directive` that compute-shader-tools
  emits (it ends up after love's header), so `shaders.toml` strips it and the
  `#line`s before compiling.
- `pkill -f <pattern>` kills the tool's own shell if the pattern is in its
  command line; use `kill.sh`.
