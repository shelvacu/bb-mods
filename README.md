# beatblock-mods

My Beatblock mods, as [Beatblock Plus](https://github.com/BeatblockTools/BeatblockPlus)
mods driven by [lovely-injector](https://github.com/ethangreen-dev/lovely-injector).

These started life as direct edits to a decompiled game tree
(`beatblock-as-src`), which meant rebasing them onto every game update by hand.
Each one is now a self-contained mod that patches the shipped game at runtime,
so they survive updates as long as the code they anchor to doesn't move.

## Install

Requires lovely-injector and Beatblock Plus to already be working. Then drop
whichever mods you want into the Beatblock `Mods` directory — each mod is its
own directory, and they're all independent:

```sh
git clone https://git.uninsane.org/shelvacu/beatblock-mods
cd beatblock-mods
# on Linux native:
cp -r crank-window esc-selects-exit ~/.local/share/beatblock/Mods/
```

They show up individually in the in-game Mods menu and can be toggled there.

## The mods

| Mod | What it does |
| --- | --- |
| `crank-window` | Moves the OS window every frame so Cranky stays put on your desktop and the world slides around them. Includes the matching mouse-coordinate correction, so aiming still works while the window is moving. |
| `esc-selects-exit` | On the main menu, the back/escape key jumps the selection to "exit game" instead of doing nothing. |
| `dev-level-select` | Always offers the developer level select, not just on non-release builds. |
| `editor-text-difficulty` | A chart variant's difficulty can be free text (`??`, `EX`) instead of being forced to an integer. |
| `costume-draw-stick` | Adds `vacuDrawStick` to `costume.json`; set it `false` to hide that costume's paddle handle. Defaults to vanilla behaviour. |
| `deco-id-missing` | Decos and textdecos saved with a blank `id` never render. Gives them the id `ID_MISSING` once, as part of the level-format upgrade chain. |
| `play-history` | Writes one JSON file per finished play into `savedata/vacu-play-history/`, with the chart, score, rate mod and accessibility settings in use. |
| `ingame-fps` | Appends an FPS readout to the in-game accuracy/miss counter. |
| `json-error-paths` | `json.encode` errors say *where* in the structure the offending value was (`unexpected type 'function' at level.events.[12].shader`) instead of just naming the type. |

`crank-window` is the only one that's more than a nudge — it needs SDL FFI to
move the window, and it rewrites how `lib/mouse.lua` turns a pointer position
into game coordinates. The rest are a handful of lines each.

## How these are built

Two mechanisms, picked per change:

- **`main.lua`** — for anything that can be done by adding to or wrapping a
  global after the game has loaded. BBP loads mods late in `love.load`, by
  which point `helpers`, `mouse` and the entity classes all exist, so e.g.
  `crank-window` wraps `GameManager.initialize` and `GameManager.draw` rather
  than patching their call sites. This is much more robust than patching
  source, so it's preferred where it works.
- **`lovely/*.toml`** — for code that has to change *inside* a function body,
  or that has to be in place before mods are loaded at all. `lib/mouse.lua` is
  required and `mouse:update()` is called hundreds of lines before BBP gets
  control, which is why `crank-window` injects `helpers.windowSizes` and the
  mouse methods rather than defining them in its `main.lua`.

Every pattern patch is anchored on the shipped (non-reformatted) source and
pinned with `times = 1`, so a pattern that stops matching — or starts matching
somewhere new — shows up as a lovely warning instead of silently doing nothing
or patching twice.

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
