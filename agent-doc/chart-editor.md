# Chart editor

`chart-editor/` (GTK4 + OpenGL via glow, Rust) and the bridge
`shelly-mod/features/remote-editor.lua`.

Why it's built this way (decided with shelvacu, 2026-11-28):

- A separate app, not a mod: not limited to the game's window/pixels, can sit
  on another monitor. Not LÖVE: they disliked imgui-quality UI/text input,
  immediate mode, JIT runtimes and Lua. Native widgets for the inspector,
  GL only for the time columns.
- Must stay smooth at 360 fps with a 2-hour map (e.g. a whole movie) fully
  zoomed out. Notes, hold segments and MIDI notes are instance buffers
  uploaded on change; a frame only sets uniforms and draws visible ranges
  (binary search on sorted beats). Beats are split into integer + fraction
  f32s for precision. Wrapping is drawn as a few copies offset by 360°.
- The game is the source of truth. Edits go through the game's
  CommandHandler, so undo/save/playtest are the game's.

## Protocol

Newline-delimited JSON on 127.0.0.1:47321 (`SHELLY_EDITOR_PORT`), game is the
server. Every message has `t`.

Both sides open with `hello` carrying `proto` (`PROTO` in
`remote-editor.lua` and `bridge.rs`; a cargo test checks they match). Bump it
whenever either side's messages change incompatibly. On a mismatch the game
ignores that client (no broadcasts, `error` replies) and draws a red banner;
the editor ignores the game and shows the mismatch in place of the chart. A
client whose first message isn't `hello` counts as proto 0 (pre-handshake
editors).

Game → editor:

- `hello`, then `schema` (`types[type] = {name, chart, tooltip, hideOrder,
  hideVariant, props: [{kind, key, tip, opts}]}`, `enums`). Props are captured
  by running each type's `editorProperties` with `Event.property` replaced by
  a recorder and `imgui` stubbed; a type whose function errors partway keeps
  the props recorded before the error (`err` says why).
- `level`: full snapshot (`path`, `dir` real path, `variant`, `variants`,
  `song.path`, `unsaved`, `events` each with `_id`). Without `events`: no
  level open. Sent on connect and when the editor's level changes.
- `delta`: `set` (whole events) and `del` (ids). The bridge hooks every
  `cmd.*` class's execute/undo and records which events they touched;
  unknown commands (or a count mismatch) trigger a full compare.
- `play` (`beat`, `bpm` already rate-scaled, `rec`) every frame of a playtest,
  `{stopped: true}` after. `cursor` when the in-game editor beat moves.
  `select` (ids). `pending` (the recorder's pending events, snaps, shift).
  `status` (`unsaved`). `error` (`msg`).

Editor → game: `edit` (`ops`: `set` {id, set, unset}, `add` {event with
optional client `_id`}, `del` {id}; one undo group), `undo`, `redo`, `save`,
`playtest` {beat, rate, raise}, `record` {beat, raise}, `stop`, `seek`,
`select`, `pendingSet`, `accept`, `discard`, `open` {path, variant} (works
outside the editor), `raise`.

Ids: `g<n>` assigned by the game (weak table, stable while the event table
lives, including through undo), or the client's own for events it added.

Removal uses `ShellyRemoveSet` (O(n)); the game's `RemoveMultiple` is O(n·m).

## Testing

- Protocol: run the rig with `NOBOT=1` and the worktree's `shelly-mod`, then
  talk to the port from Python (send `{"t":"hello","proto":N}` first, then `open` for
  `levels/Finished levels/coderemix/` variant `normal`).
- GUI: its own Xvfb with the rig's mesa env vars, `GSK_RENDERER=gl`,
  `GDK_BACKEND=x11`, screenshots with ImageMagick `import -window root`,
  input with xdotool. Separate `XDG_CONFIG_HOME`/`XDG_CACHE_HOME`.
- The rig's Xvfb display number comes from `xvfb-run -a`; find it from the
  run (other sessions' rigs may hold :99), don't assume.
- Recorder keys: xdotool `keydown`/`keyup` on the game's display with the
  pointer over its window.
- Under llvmpipe, frame rate is meaningless (2–20 fps); `perf` showed the
  editor's own code at 0.3% of CPU while panning a zoomed-out 81k-event chart,
  the rest rasterization.

## Preview audio

`audio.rs`: a decoder thread per play (symphonia, seek, linear resampling at
the preview speed) mixes ticks in at their exact source sample and keeps 0.4 s
in a buffer; the cpal callback only copies. 0.12 s underran on the loaded
test VM. The UI's position is frames consumed minus the reported output
latency. `BBCE_AUDIO_DUMP=<file.wav>` replaces the device with a real-time
writer, for tests: ticks landed within 0.1 ms of the chart's note times, and
playback from mid-song matched the song (checked against ffmpeg).

## Retiming

`timing::retimed` changes one timing event (`play` bpm/offset or a `setBPM`)
and, with keep-on-audio, recomputes later timing events' beats from their old
song times; `App::retime_ops` then remaps every later event's `time` (and
`duration`) through old seconds → new beats. One edit, so one undo step.
Times are rounded to 1e-6 beats, BPMs to 1e-4.

During a drag nothing is rebuilt: `timing::BeatMap` is that remap as one
linear piece per old timing point, and `canvas::mapped` draws each piece's
instance range (buffers are sorted by beat) with the renderer's map set
(`u_vbeat` = the old beat landing at the view, `u_bscale`). Notes use it
only with keep-on-audio; MIDI always (it is audio-locked). Holds crossing a
timing point bend at the point only after release.

## Known gaps

- Not checked on a real GPU or Wayland yet.
- Rebuilding instance data after an edit is a full rebuild (~tens of ms on
  80k events); fine so far, incremental if it hitches.
- The spectrogram keeps its whole pyramid in RAM (~370 MB for 2 hours) as
  well as on the GPU.
- In the Xvfb test setup (no window manager) popovers don't close, so test
  them last or restart the editor.
