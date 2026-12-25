# beatblock-mods

My Beatblock mods, as [Beatblock Plus](https://github.com/BeatblockTools/BeatblockPlus)
mods driven by [lovely-injector](https://github.com/ethangreen-dev/lovely-injector).

These started life as direct edits to a decompiled game tree
(`beatblock-as-src`), which meant rebasing them onto every game update by hand.
They're now one mod that patches the shipped game at runtime, so they survive
updates as long as the code they anchor to doesn't move.

## Install

Requires lovely-injector and Beatblock Plus to already be working. Build the
mod with nix, which adds the native JSON library for Linux, Windows and macOS
(`native/`), then copy it into the Beatblock `Mods` directory as `shelly-mod`
(its early config loading looks for that folder):

```sh
nix build git+https://git.uninsane.org/shelvacu/beatblock-mods#shelly-mod
# on Linux native:
cp -rL --no-preserve=mode result ~/.local/share/beatblock/Mods/shelly-mod
```

The `shelly-mod` folder in this repo also works on its own; without
`native/` JSON is parsed in Lua as usual.

Each feature is toggled in the mod's settings in the in-game Mods menu.
Everything is on by default except `crankWindow`. Most toggles take effect
immediately; `replay` and `linuxDpi` need a restart.

### With nix

```sh
nix run git+https://git.uninsane.org/shelvacu/beatblock-mods
```

This runs the game from `beatblock-dissection` with lovely and a patched
Beatblock Plus, which loads mods from
`$XDG_STATE_HOME/beatblock-modded/Mods` (or `$BBP_MODS_DIR`) instead of the
save dir's `Mods`. The mod is re-copied on every launch; its `config.json` and
enabled state are kept. Other arguments go to the dissection's runner.

## Features

Downloaded Workshop maps stay playable with Steam closed. If the Workshop
menu is missing, launch once with Steam running so the mod can remember
your library location. Steam still handles downloads and updates.

| Toggle | What it does |
| --- | --- |
| `crankWindow` | Moves the OS window every frame so Cranky stays put on your desktop and the world slides around them. Includes the matching mouse-coordinate correction, so aiming still works while the window is moving. |
| `escSelectsExit` | On the main menu, the back/escape key jumps the selection to "exit game" instead of doing nothing. |
| `devLevelSelect` | Always offers the developer level select, not just on non-release builds. |
| `editorTextDifficulty` | A chart variant's difficulty can be free text (`??`, `EX`) instead of being forced to an integer. |
| `costumeDrawStick` | Adds `shellyDrawStick` to `costume.json`; set it `false` to hide that costume's paddle handle. Defaults to vanilla behaviour. |
| `decoIdMissing` | Decos and textdecos saved with a blank `id` never render. Gives them the id `ID_MISSING` once, as part of the level-format upgrade chain. |
| `playHistory` | Writes one JSON file per finished play into `savedata/shelly-play-history/`, with the chart, score, rate mod and accessibility settings in use. |
| `mapNotes` | Press N in the song select to write a note on the selected level ("too hard", "meme map", ...). It shows on the level's row and in its song info. The editor offers the notes you use most as one-click picks. Stored in `savedata/shelly-map-notes.json`, keyed by level folder. Needs imgui. |
| `noteRecorder` | A "Note recorder" window in the editor for charting by playing along. "Record from editor beat" playtests at the recorder's speed (0.1x–2x), with the song, Cranky and the existing notes. Each bound key (default `a` `s` `d` `f` block, `r` hold) places a note at Cranky's angle and the current beat, corrected for input offset. Hold types (hold, mineHold, trace) run from press to release, ending at Cranky's angle on release. Holding a block (or mine) key past a threshold (default 0.5 song beats, adjustable, can be turned off) makes a hold (or mineHold) instead; both settings also apply to pending notes. Esc or P stops; the notes are then pending, drawn in blue, with their own beat snap, angle snap and a ms shift (taken before snapping), until Accept (one undo step) or Discard. Pending notes are in every editor playtest (P, or Playtest in the window), and recording again adds to them. With "lookahead" on, recordings play the song in mono in one ear and N beats ahead in the other, so you can hear what's coming. Settings are saved in `savedata/shelly-note-recorder.json`. Needs imgui. |
| `remoteEditor` | Lets the [chart editor](#chart-editor) edit the level open in the game's editor, over a localhost socket (port 47321, or `SHELLY_EDITOR_PORT`). |
| `linuxDpi` | On Linux, ignores the display scale factor (e.g. 150% under XWayland), which otherwise renders the game bigger than its window so only the top-left shows. Same as `project.forceDPIScale = true` / `useDPIScale = false`, without editing `project.lua`. |
| `ingameFps` | Appends an FPS readout to the in-game accuracy/miss counter. |
| `fastJson` | Parses JSON (levels, charts, save data) with [yyjson](https://github.com/ibireme/yyjson) through LuaJIT's FFI, about 5x faster than the game's Lua parser. Anything yyjson rejects goes to the Lua parser, so its errors and what it accepts are unchanged. |
| `caseInsensitivePaths` | Levels made on Windows often refer to files with the wrong case (`Song.ogg` for `song.ogg`), which only works there. When a path doesn't exist, looks for one matching it ignoring case. Does nothing on Windows. |
| `jsonErrorPaths` | `json.encode` errors say *where* in the structure the offending value was (`unexpected type 'function' at level.events.[12].shader`) instead of just naming the type. |
| `replay` | Records the input of every play (`replayRecord`) into `savedata/shelly-replays/` (quit and restarted ones get `-quit`/`-restart` in the name, and can be turned off with `replaySaveUnfinished`), then plays it back in game with seeking, frame stepping and speed control (F6 on the results screen, or drop a `.sbbr.zip` on the window). F7 during playback opens an export dialog (framerate, exact frames, upscale, quality, score screen length) and exports PNG frames. See below. |

`crankWindow` is the only one that's more than a nudge — it needs SDL FFI to
move the window, and it rewrites how `lib/mouse.lua` turns a pointer position
into game coordinates. The rest are a handful of lines each.

## Chart editor

`chart-editor/` is a separate app (Rust, GTK4, OpenGL) for charting, in its
own window at whatever size you like:

```sh
nix run git+https://git.uninsane.org/shelvacu/beatblock-mods#chart-editor
```

Open a level in the game's editor (with `remoteEditor` on); the chart editor
connects and shows it. The game stays the source of truth: every edit is an
editor command in the game, so undo/redo, save and playtest are the game's own,
and the in-game editor sees the same level.

Columns, left to right, all sharing one time axis (later is up):

- **Inspector**: the selected events' properties, as the game's own property
  panels define them, plus any other fields as raw JSON. Several events at
  once: editing a field sets it on all of them.
- **Events lane**: non-note events (VFX, BPM changes, ...), selectable.
- **Notes**: angle left to right, wrapping forever (pan with shift+wheel).
- **MIDI** (optional): a piano roll of a `.mid` in the level folder, or one
  dropped on the window, with a per-level offset and per-track toggles. Its
  note onsets can also be drawn as lines in the notes column, and snapped to.
- **Spectrogram**: mel spectrogram of the song, cached in
  `~/.cache/bb-chart-editor`.

Space previews the song in the editor from the cursor, with a tick on every
chart note (or MIDI note, or both; View menu), at the speed in the toolbar. Holding the right mouse button on the
spectrogram or MIDI column plays from there instead, without moving the
cursor (drag to move it, release to stop). P
playtests in the game from the cursor, R records with `noteRecorder`; the
recorder's pending notes show in blue with its snap/shift controls and
Accept/Discard in the inspector. The key and mouse bindings are listed in the
inspector when nothing is selected.

- **MIDI to notes**: select MIDI notes (click, or drag a box in the MIDI
  column) and the inspector offers to turn them into chart notes: type, angle
  (following the melody's contour, from pitch, stepping, or fixed), what to do
  with chords, long notes as holds, snapping.
- **Bookmarks** are the game's `bookmark` events: B adds one at the cursor,
  `[`/`]` jump between them, the Bookmarks menu lists them with their times.
- **Tempo**: the Timing tool (0) lets you grab the spectrogram and drop a hit
  on a beat line, which changes the tempo before it (shift: moves the whole
  song instead). Clicking adds a tempo change to drag after. T while
  previewing taps a tempo; Enter gives the current section that tempo. With
  "Retiming keeps notes on the audio" (on by default), everything after the
  change, notes, bookmarks and later tempo changes, moves so it stays where it
  was in the song.

## `replay`

A replay is one entry per Game state update from the moment the level starts:
the `dt` it was given, the real time since the previous entry, the beat read off
the song, the tap input, and Cranky's final angle. Recording the angle rather
than the mouse covers every input mode (mouse, circle snap, controller, crank)
and includes the per-frame angle cap. Replay feeds those back through the same
update calls, with the RNG seeded the same way, so judgements match the
original play; the overlay says so (or shows `DESYNC`) when playback reaches
the end. Pauses are recorded and replayed too. A quit or restarted play ends
where it was cut short (paused, if it was quit from the pause menu). The judgement-relevant settings
(accessibility, input offset, costume, ...) are stored and swapped in while
the replay runs. Each replay also records hashes of the level's and costume's
files, the game's files and every mod, plus versions, all options, window mode
and controllers; watching one warns if the level, game or mods differ from
when it was recorded.

### Replay files

A `.sbbr.zip` is a zip archive (Linux only: it's written and read with the
system's zlib through FFI), written as the play goes:

- `mimetype`: `application/vnd.shelly-bb-replay+zip`, stored first and
  uncompressed (as in EPUB/ODF), so the file has `mimetype` at byte 30 and the
  type at byte 38.
- `info.json`: the header (level, variant, rate mod, RNG seed, settings, the
  OS cursor image, ...).
- `pre.tsv`: the dts the level's objects saw while it was loading, before it
  started, one per line.
- `frames.tsv`: one line per Game update (below).
- `result.json`: written when the play ends: how it ended, the result and the
  environment hashes. Without it (the game closed mid-play) the replay still
  plays, up to the last second or so before; such a file has no central
  directory, which the replay reader doesn't need, but other zip tools might.

Edit it with any zip tool. When reading, entries are found by name alone (in
any order or folder, any case, any extension), `mimetype` isn't needed, and
`#` lines, blank lines and a header row (starting `dt`) are skipped. Each
`frames.tsv` line is tab-separated; missing trailing columns count as empty:

| Column | |
| --- | --- |
| `dt` | the update's dt, in 60ths of a second |
| `t` | real seconds since the level started (only used for the timeline); `-` when it's the sum of `dt`/60 since the last written `t`, rounded to the µs |
| `beats` | the beat read off the song, each time it was read |
| `taps` | each tap-input check: 0 nothing, 1 pressed, 2 released, 3 both |
| `angles` | Cranky's angle in degrees, each time the player updated |
| `mx`, `my` | the cursor in game pixels (600x360) after the update |
| `events` | `pause`, `resume`, `extPause` (paused between updates, e.g. by the window losing focus) |
| `inputs` | each `kind:name` maininput query that returned true, e.g. `pressed:back` |
| `mouse` | `pressed,altpress,wheelX,wheelY` after the mouse update |

Lists are comma-separated, `-` when empty. Numbers are written exactly (the
shortest decimal that reads back as the same double), since judgements depend
on the exact values. An edited replay plays back as edited; expect `DESYNC`
when the outcome no longer matches the header's `result`.
Older replays still load: `.bbreplay` files, gzipped text (`SHELLYREPLAY6`,
`SHELLYREPLAY5` with `t` on every line, `SHELLYREPLAY4` with everything in the
header) or binary (`VACUREPLAY`, `SHELLYREPLAY3`).

Controls while watching: space pause, left/right seek 5s (shift: 1s), `,`/`.`
step one recorded frame, `[`/`]` halve/double speed, F7 export, H hide the
overlay, Esc back to where the play came from. Click or drag the bar to seek.
Seeking backwards restarts the level and fast-forwards silently, so it takes a
moment on long charts.

F7 opens a dialog with the export options; they're remembered until the game
closes. Export writes `NNNNNN.png` into `savedata/shelly-replays/<replay>-<fps>fps/`,
captured from the game's own 600x360 canvas (before it is scaled to the
window), without the overlay. After the level, it keeps exporting the score
screen for the chosen number of seconds (default 10; 0 to skip). Saving the
score, play history and unlocks are suppressed for that. Frame *n* shows the state at `n/fps` seconds after the level started.
By default that is the last recorded frame at or before that time, so
exporting above the framerate the play was recorded at repeats frames. The
"interpolate" option instead adds simulation steps at the in-between times,
with the beat and angle interpolated. Those steps are judged like any other,
so the result drifts from the original (a bot play with jittery aim went from
79 misses / 9 barelies to 76 / 15); the overlay will say `DESYNC`. Audio isn't exported, but the
export directory gets an `ffmpeg.txt` with a command that muxes the frames with
the level's song, offset to where it started playing (and sped up for rate
mods). A play that was paused partway will drift after the pause, since
unpausing rewinds the song.

## How these are built

Two mechanisms, picked per change:

- **`features/*.lua`** (loaded by `main.lua`) — for anything that can be done by adding to or wrapping a
  global after the game has loaded. BBP loads mods late in `love.load`, by
  which point `helpers`, `mouse` and the entity classes all exist, so e.g.
  `crankWindow` wraps `GameManager.initialize` and `GameManager.draw` rather
  than patching their call sites. This is much more robust than patching
  source, so it's preferred where it works.
- **`lovely/*.toml`** — for code that has to change *inside* a function body,
  or that has to be in place before mods are loaded at all. `lib/mouse.lua` is
  required and `mouse:update()` is called hundreds of lines before BBP gets
  control, which is why `crankWindow` injects `helpers.windowSizes` and the
  mouse methods rather than defining them in `features/crank-window.lua`.

Every pattern patch is anchored on the shipped (non-reformatted) source and
pinned with `times = 1`, so a pattern that stops matching — or starts matching
somewhere new — shows up as a lovely warning instead of silently doing nothing
or patching twice.

Lovely applies every patch regardless of the toggles, so each payload checks
its toggle in `ShellyMod.config` at runtime and otherwise behaves like vanilla.

## Deliberately not migrated

From the old source tree, these were local build quirks rather than mods:

- `project.forceDPIScale = true` and `project.lua` DPI settings — machine-specific.
- `errorhandlerbypass = true` — BBP already replaces the crash handler and
  flags modded builds.
- `require "cimgui"` instead of `require "lib.cimgui"` — an artifact of how the
  nix runner packages the imgui library.
- The `"with shelly mods"` version-string suffix — BBP's mod list covers this.
- GLSL strictness fixes to 21 shaders (dropping illegal `uniform x = 1.0;`
  initialisers, int/float literal fixes, a `#pragma language glsl3`). Still
  only in `beatblock-as-src`.

Two other diffs against the source tree were no-ops and were dropped:

- `obj/Player.lua` defaulted costume metadata to
  `{name = 'MISSING NAME', desc = 'MISSING DESC'}` vs `{}`; the next two lines
  fill in both fields either way.
- `obj/RadialList.lua` explicitly set `self.exitIndex = nil` in `initialize`.

## Verifying a game update

When Beatblock updates, the thing that breaks is pattern anchors. Lovely logs a
warning per pattern that matched a number of times other than `times`, to
`Mods/lovely/log`, so checking that log after an update is the quickest signal.
The patched output is also dumped to `Mods/lovely/dump` (every patch file here
sets `dump_lua = true`) if you need to see what actually landed.
