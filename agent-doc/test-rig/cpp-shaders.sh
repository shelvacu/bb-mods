#!/usr/bin/env bash
# usage: cpp-shaders.sh <shader files...>
# Preprocesses each `#ifdef PIXEL ... #ifdef VERTEX ...` shader file in place.
# love validates with glslang's ES profile, which rejects ## and filename #line
# (compute-shader-tools output uses both).
set -eu
CPP=$(nix build --no-link --print-out-paths --inputs-from "${DISS:-$HOME/dev/beatblock-dissection}" nixpkgs#gcc | tail -1)/bin/cpp
for f in "$@"; do
  src=$(grep -v '^#extension GL_GOOGLE_cpp_style_line_directive' "$f")
  pix=$("$CPP" -P -undef -nostdinc -DPIXEL - <<<"$src")
  vert=$("$CPP" -P -undef -nostdinc -DVERTEX - <<<"$src")
  printf '#ifdef PIXEL\n%s\n#endif\n#ifdef VERTEX\n%s\n#endif\n' "$pix" "$vert" > "$f"
done
