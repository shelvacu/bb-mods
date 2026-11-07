# Headless testing

`test-rig/run.sh <workdir> <mod dirs...>` builds the game and tools from
`~/dev/beatblock-dissection` (override with `DISS=`), clones BBP, installs the
given mods plus `test-rig/bot` into a scratch save dir, and runs under Xvfb.
`test-rig/kill.sh` stops a stuck run. The bot quits when the game reaches its
error screen; wrap runs in `timeout` anyway.

By default the bot plays `bot/level` (installed as `Mods/aaa-bot/level/`): ~20s
at 120 then 150 BPM with every note type, paddles, setBounceHeight, setBPM,
playSound, some vfx, and showResults with a 2-beat fade. `song.ogg` is a
generated click track. A full replay test (play, watch with seeks, export)
takes a few minutes; Code Remix (`BOT_LEVEL='levels/Finished levels/coderemix/'
BOT_VARIANT=easy`) takes ~15.

```sh
agent-doc/test-rig/run.sh /tmp/.../rig replay > rig.log 2>&1
grep -a '\[BOT\]' rig.log
```

The bot (`aaa-bot`, loads first) starts a level directly after 120 frames,
aims at the next block with noise, clicks via `xdotool` at 80% of taps, then
drives the `replay` player (F6, seeks, F7 then export with `BOT_*` options, Esc) and prints judgement
totals. It's written for `replay`; adapt the phases for other mods.
Env: `BOT_LEVEL`, `BOT_VARIANT`, `BOT_FPS` (export fps), `BOT_INTERP=1`, `BOT_EXACT=1`, `BOT_SCALE`, `BOT_RESULTS` (score screen seconds, default 3), `BOT_SONGFADE` (beat), `BOT_PAUSE` (beat), `BOT_END=quit|restart` (at `BOT_END_BEAT`, default 20; watches that cut-short play), `BOT_COSTUME` (costume name), `BOT_TAMPER=1` (adds a file to the level before watching, so the replay should report the level differs),
`NOBOT=1`, `BOT_ALLSHADERS=0`.

## Why it looks like this

- The VM has no `/run/opengl-driver`; mesa+libglvnd from the dissection
  nixpkgs are wired in by env vars. Use the dissection's nixpkgs for
  everything: the system registry's glibc doesn't match love's.
- love links glibc 2.42 but openal drags in an alsa-lib needing 2.43, hence
  alsa-lib on `LD_LIBRARY_PATH`.
- Preload lovely **only** into love. In bash/Xvfb/gdb's shell it panics
  ("failed to initiate panic"). gdb needs `set startup-with-shell off`.
- The game's shaders fail mesa's strict GLSL, and llvmpipe segfaults compiling
  one of them. softpipe works but runs at ~2fps. `bot/lovely/shaders.toml`
  swaps every shader for a passthrough (`BOT_ALLSHADERS=1`, the default), so
  llvmpipe runs at ~30fps. Colours and effects are wrong, but gameplay is fine.
  **Rendering is never visually verified by this rig.**
- cimgui comes from the runner's `DEFAULT_LUA_PATH`/`DEFAULT_LUA_CPATH`;
  without them the game logs "module 'cimgui' not found" and disables imgui
  (and with it BBP's UI and replay's export dialog).
- `cs:init(path, variant)` needs the full manifest variant table
  (with `levelFile`), not just a name.
- `pkill -f <pattern>` kills the tool's own shell if the pattern is in its
  command line; use `kill.sh`.
