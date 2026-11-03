# replay internals

## Format

`"VACUREPLAY1\n"`, then the header length as decimal, `"\n"`, the header
JSON (song, variant, rate, seed, settings, result, ...), then a zlib blob of
frames.

There is one frame per Game-state update after the level starts. Each frame
holds `dt`, the real time delta (µs), and lists of beats, taps and angles,
plus pause/resume/extPause flags. Fields are zigzag varints. Beats are ×1e6
with a second-order predictor. Angles are ×1024 deltas. The per-frame flags
varint is
`#beats + #taps*8 + #angles*64 + pause*512 + resume*1024 + extPause*2048`.

Changing any of this means bumping the magic.

## Playback

- The RNG is seeded at Game init, then reseeded with seed+1 at level start.
- While a recorded frame is being stepped, maininput is neutered. The hooks
  inject recorded values:
  - `R.beatHook` (lovely, after `cs.cBeat = cs.source:getBeat()`)
  - `R.angleHook` (lovely, before `self.angleDelta = ...` in Player)
  - a wrapper on `GameManager:getTapInputs`
- `SETTINGS` paths are swapped into savedata for the replay. `sdfunc.save`
  is wrapped so the real values are what gets written.
- Seeking backwards restarts the level and fast-forwards.
- `goToResults` is overridden on the instance, setting `reachedResults`. The
  desync check is skipped after that, because the original clears entities
  and the last frame would always report a false desync.

## Export

Each output frame draws `shuv.canvasShaded` scaled into an export canvas,
adding chromatic aberration if it's active. That is read back with
`love.graphics.readbackTexture` and PNG-encoded on worker threads.
`ffmpeg.txt` holds a mux command with `adelay`/`-ss` for the song offset,
plus `asetrate` for rate mods.

## Known issues

- `exportInterpolate` adds extra judged steps, so results diverge
  (79/9/562 became 76/15/565 in testing). It is off by default.
- After a pause, the audio offset in `ffmpeg.txt` drifts, because unpausing
  rewinds the song.
- Marathon plays aren't recorded.
- Only tested with the passthrough-shader rig ([testing.md](testing.md)).
