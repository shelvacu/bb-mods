#!/usr/bin/env bash
# usage: all-levels.sh <workdir> [mod dirs...]; runs BOT_ALL=1, restarting after crashes
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
W=$(mkdir -p "$1" && cd "$1" && pwd); shift
NEXT=$W/home/.local/share/beatblock/bot-all-next
rm -f "$NEXT"
while [[ $(cat "$NEXT" 2>/dev/null) != done ]]; do
  before=$(cat "$NEXT" 2>/dev/null)
  BOT_ALL=1 timeout "${ALL_TIMEOUT:-3600}" "$HERE/run.sh" "$W" "$@"
  if [[ $(cat "$NEXT" 2>/dev/null) == "$before" ]]; then echo "[BOT] no progress, giving up"; exit 1; fi
done
