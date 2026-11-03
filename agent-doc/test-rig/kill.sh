#!/usr/bin/env bash
# pkill -f would match the calling shell's own command line
for p in $(pgrep -x love; pgrep -x .love-wrapped; pgrep -x Xvfb); do kill "$p"; done
true
