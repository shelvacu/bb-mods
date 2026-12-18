#!/usr/bin/env bash
# usage: run.sh <workdir> [mod dirs to install...]
# env: NOBOT=1 skips the bot; BOT_* vars are read by bot/main.lua;
# RIG_WAYLAND_SCALE=1.5 runs natively under a headless sway at that scale;
# RIG_KWIN_SCALE=1.5 under a virtual KWin (RIG_KWIN_X11=1: through its Xwayland)
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
W=$(mkdir -p "$1" && cd "$1" && pwd); shift
DISS=${DISS:-$HOME/dev/beatblock-dissection}
b() { nix build --no-link --print-out-paths --inputs-from "$DISS" "$@" | tail -1; }

# its love has lovely linked in
RUNNER=$(nix build --no-link --print-out-paths --impure --expr \
  "((builtins.getFlake \"$DISS\").packages.x86_64-linux.beatblock-modded.override { withSteam = false; }).runner")
LOVE=$(sed -n 's/^declare -- LOVE_BIN="\(.*\)"/\1/p' "$RUNNER/bin/beatblock")
# cimgui-love; without it the game disables imgui
LUAP=$(sed -n 's/^declare -- DEFAULT_LUA_PATH="\(.*\)"/\1/p' "$RUNNER/bin/beatblock")
LUACP=$(sed -n 's/^declare -- DEFAULT_LUA_CPATH="\(.*\)"/\1/p' "$RUNNER/bin/beatblock")
MESA=$(b nixpkgs#mesa); GLVND=$(b nixpkgs#libglvnd); ALSA=$(b nixpkgs#alsa-lib)
XVFB=$(b nixpkgs#xvfb-run); XDO=$(b nixpkgs#xdotool)

if [[ ! -d $W/game ]]; then cp -r "$RUNNER/share/beatblock" "$W/game"; chmod -R u+w "$W/game"; fi
[[ -d $W/bbp ]] || git clone -q https://github.com/BeatblockTools/BeatblockPlus "$W/bbp"

export HOME=$W/home XDG_DATA_HOME=$W/home/.local/share XDG_CONFIG_HOME=$W/home/.config
MODS=$XDG_DATA_HOME/beatblock/Mods
rm -rf "$MODS"; mkdir -p "$MODS"
cp -r "$W/bbp" "$MODS/BeatblockPlus"; rm -rf "$MODS/BeatblockPlus/.git"
# nix store paths lose their hash prefix
for m in "$@"; do
  d=$MODS/$(basename "$m" | sed -E 's/^[0-9a-z]{32}-//')
  cp -r "$m" "$d"; chmod -R u+w "$d"
done
[[ ${NOBOT:-} ]] || cp -r "$HERE/bot" "$MODS/aaa-bot"

cat > "$W/inner.sh" <<IN
#!/usr/bin/env bash
cd "$W/game"
exec env LUA_PATH="$LUAP" LUA_CPATH="$LUACP" LD_LIBRARY_PATH=$ALSA/lib:$MESA/lib:$GLVND/lib \
  __GLX_VENDOR_LIBRARY_NAME=mesa __EGL_VENDOR_LIBRARY_FILENAMES=$MESA/share/glvnd/egl_vendor.d/50_mesa.json \
  LIBGL_DRIVERS_PATH=$MESA/lib/dri GALLIUM_DRIVER=${GALLIUM_DRIVER:-llvmpipe} \
  "$LOVE" --fused -- .
IN
chmod +x "$W/inner.sh"

export BOT_ALLSHADERS=${BOT_ALLSHADERS-1} LOVELY_MOD_DIR=$MODS ALSOFT_DRIVERS=null SDL_AUDIO_DRIVER=dummy
export PATH=$PATH:$XDO/bin
# for Xvfb's GLX; without it SDL only gets GLES (over EGL), or no context at all
export LD_LIBRARY_PATH=$MESA/lib:$GLVND/lib LIBGL_DRIVERS_PATH=$MESA/lib/dri GALLIUM_DRIVER=${GALLIUM_DRIVER:-llvmpipe}
if [[ ${RIG_WAYLAND_SCALE:-} ]]; then
  SWAY=$(b nixpkgs#sway); GRIM=$(b nixpkgs#grim)
  export XDG_RUNTIME_DIR=$W/run WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 SDL_VIDEO_DRIVER=wayland
  unset DISPLAY WAYLAND_DISPLAY
  mkdir -p "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
  cat > "$W/sway.conf" <<SW
xwayland disable
output HEADLESS-1 resolution 1920x1200 scale $RIG_WAYLAND_SCALE
exec sh -c '"$W/inner.sh"; $SWAY/bin/swaymsg exit'
exec sh -c 'sleep \${RIG_SHOT_AFTER:-15}; $GRIM/bin/grim "$W/shot.png"; $SWAY/bin/swaymsg -t get_tree > "$W/tree.json"'
SW
  exec "$SWAY/bin/sway" -c "$W/sway.conf"
fi
if [[ ${RIG_KWIN_SCALE:-} ]]; then
  KWIN=$(b nixpkgs#kdePackages.kwin); DBUS=$(b nixpkgs#dbus)
  [[ ${RIG_KWIN_X11:-} ]] && PATH=$(b nixpkgs#xwayland)/bin:$PATH
  KSCREEN=$(nix build --no-link --print-out-paths --inputs-from "$DISS" nixpkgs#kdePackages.libkscreen | grep -v -- -dev)
  export XDG_RUNTIME_DIR=$W/run SDL_VIDEO_DRIVER=${RIG_KWIN_X11:+x11}
  SDL_VIDEO_DRIVER=${SDL_VIDEO_DRIVER:-wayland}
  unset DISPLAY WAYLAND_DISPLAY
  mkdir -p "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
  cat > "$W/kwin-session.sh" <<SH
#!/usr/bin/env bash
$KSCREEN/bin/kscreen-doctor output.1.scale.$RIG_KWIN_SCALE
"$W/inner.sh"
SH
  chmod +x "$W/kwin-session.sh"
  exec "$DBUS/bin/dbus-run-session" -- "$KWIN/bin/kwin_wayland" --virtual --width "${RIG_KWIN_W:-2560}" --height "${RIG_KWIN_H:-1600}" \
    --socket rig ${RIG_KWIN_X11:+--xwayland} --exit-with-session "$W/kwin-session.sh"
fi
exec "$XVFB/bin/xvfb-run" -a -s "-screen 0 1280x800x24" "$W/inner.sh"
