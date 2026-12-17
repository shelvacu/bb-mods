# Game internals

Beatblock runs on LÖVE 12. The dissected source is in `~/dev/beatblock-dissection`. Patch against the
game the rig runs (`<workdir>/game`, from `beatblock-modded`), not
`.#beatblock-unpacked`, which was an older version on 2026-11-10 (its
SongSelect still printed the artist with `love.graphics.print`).

## BBP / lovely

- A mod's `main.lua` runs late in `love.load`, in an env whose global writes
  go to `_G`.
- `lovely/*.toml` pattern patches match with leading whitespace ignored. Use
  `times = 1` so a moved anchor fails loudly instead of silently.
- `mod.json` `config` holds settings; `config.lua` edits them with BBP's imgui
  helpers. Read them at runtime via `bbp.loader.mods[id].config`.
- Lovely only loads patches of enabled mods, and BBP reads config after most
  of `love.load`. `shelly-mod`'s toggles are `ShellyMod.config`, loaded from
  `conf.lua` by the lovely module `shelly-mod` (`early.lua`), which reads
  `<lovely.mod_dir>/shelly-mod/{mod,config}.json` itself; `main.lua` swaps in
  BBP's live table. Files loaded in threads (`threads/loadLevel.lua` loads
  `lib/json.lua` and `obj/LevelManager.lua`) have no `ShellyMod` global, so
  their patches use `(ShellyMod or require("shelly-mod"))`.
- `caseInsensitivePaths` wraps love's path-taking functions per Lua state, so
  the threads install it too. Fallback lookups only happen on misses (a few
  dozen per session, e.g. the built-in levels' missing `level.json`).

- LÖVE 12 sends no `love.textinput` until `love.keyboard.setTextInput(true)`;
  the game only turns it on in its editors (and BBP in its Mods menu), so an
  imgui text box elsewhere has to. Test typing with `xdotool type` (keys reach
  the window when the pointer is over it), not `imgui.love.TextInput`, which
  skips this.

## Drawing

- In a state's fg draw the canvas is `shuv.canvas` under a scale transform
  (`shuv.internal_scale`). Drawing into your own 600x360 canvas there needs
  `love.graphics.push("all")`/`origin()` first, or it lands at 2x, mostly off
  the canvas.

## Editor

- The editor's playtest runs in the Editor state itself (`editMode = false`,
  `playLevel`/`stopLevel`). It ends on `back` (Esc) or `play` (P).
- `play`'s onLoad multiplies `cs.level.bpm` by `cs.rateMod`, so during a play
  `gm:msToBeat` is already in song beats at that rate.
- `noteRecorder` test: a scratch mod that loads the Editor on the rig level
  (as the variant picker does), calls `ShellyMod.noteRecorder.startRecording`
  and sends keys with `xdotool key`/`keydown`/`keyup`; run with `NOBOT=1`.

## Main loop

- `love.update` calls `cs:update(dt)` with `dt = min(d*60, 6)`, so `dt` is
  in 60ths of a second.
- `Gamestate:update` runs maininput and mouse update, then `updateFunc`, flux,
  then `em.update`.
- `GameManager:update` sets `cs.cBeat` from lovebpm `cs.source:getBeat()`.
- `Player:update` turns input into `self.angle` and applies the per-frame
  angle cap. It also handles the unpause "time travel" rewind.
- `GameManager:getTapInputs` is the only path for tap input.
- Pause and resume go through `maininput:pressed("pause")`/`("back")`.
  `resume()` calls `resetLevel()` then `gm:update(0)`.
- `goToResults` clears entities and loads Results.
- `bs.load(name)` re-executes the state chunk, so each load is a fresh
  instance. Overriding methods on that instance is safe.

## Misc

- The game's `json.encode` emits newlines; don't assume one-line JSON.
- `LadybugManager.gamerMode` is `isLevelPassed(ladybugCastle 80%) or cs.isEditor`,
  so nil in a Game when that isn't passed. A level `setBoolean` on it (workshop
  3784663059, Tetris) then errors ("tried to access non-boolean variable").
- Level objects that read `maininput` directly, so levels use them as input:
  c-me_b-me's CharacterSelect with `p2control` (menu_left/right moves P2's
  pick in that level's background), an enabled in-level pause menu's
  OptionsList (menu keys, wheel via `mouse.syInteger`, clicks).

## Judging is framerate-dependent

- Blocks are judged on the first frame with `cBeat >= hb`, using the paddle
  angle at that frame (`Block.lua` update).
- The paddle angle cap, `max(15, smallest paddle size)` degrees, is per
  frame and not scaled by `dt`.
- Tap timing comes from the frame's `cBeat` at the moment
  `maininput:pressed` fires, not from the real input timestamp.

So any change to the update step sizes changes the judgements. This is why
replay replays the recorded steps exactly.

## fastJson

- `lib/json.lua`'s decoder is rxi's, and accepts more than JSON: trailing
  commas, anything `tonumber` reads (hex, `1e400` as inf), lone surrogates
  (encoded as 3-byte sequences). Shipped levels use trailing commas and `-0`.
- yyjson is read with only `ALLOW_TRAILING_COMMAS`; whatever else it rejects
  falls back to the Lua decoder. yyjson reads `-0` as a signed integer 0, so
  that case is turned back into -0.
- `yyjson_doc_free` and the value accessors are inline in `yyjson.h`, so
  `fastjson.lua` mirrors the `yyjson_val`/`yyjson_doc` layouts instead.
- The tree is walked in one loop with an explicit stack; the recursive
  version traced badly and was ~1.6x slower. The rest of the time is
  creating Lua strings and tables (parsing is ~20% of it).
- Checked by decoding all 706 JSON files in the game with both decoders and
  deep-comparing (signed zero included).

## Wayland

- Drag and drop needs beatblock-dissection's SDL patch
  (`pkgs/love_12/sdl3-wayland-drop.patch`): stock 3.4.x reads `text/plain`
  instead of `text/uri-list` when both are offered, and gives the source 14 ms.

## Players (2.0.0+)

Players live in `PlayerData.players[i].p`, in per-player canvas coordinates.
`cs.p` is only a proxy that `GameManager:resetLevel` sets up: reads go to
player 1 (x/y converted to screen coordinates), writes go to every player.
So it's nil during `GameManager:initialize`, and `pl == cs.p` is never true;
compare against `PlayerData.players[1].p`. Scores moved to `player.score`
(`player.score.misses` etc.).
