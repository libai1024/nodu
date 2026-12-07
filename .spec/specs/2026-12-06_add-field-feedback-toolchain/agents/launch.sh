#!/bin/bash
# Run one implementer lane as a headless Devin session on Claude Opus 5.5 XHigh.
# usage: launch.sh <lane> [extra-prompt-file]   (resume: launch.sh <lane> --resume <session-id> <prompt-file>)
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../../../.." && pwd)"
LANE="$1"; shift
RUNS="$HERE/runs"; mkdir -p "$RUNS"
STAMP="$(date +%Y%m%d-%H%M%S)"
OUT="$RUNS/$LANE.$STAMP.out"
ARGS=(--config "$HERE/worker-config.json" --model claude-opus-5-5-xhigh --permission-mode dangerous)
if [ "${1:-}" = "--resume" ]; then
  SESSION="$2"; PROMPT="$3"
  ARGS+=(-r "$SESSION")
else
  PROMPT="$RUNS/$LANE.$STAMP.prompt.md"
  cat "$HERE/prompts/_common.md" "$HERE/prompts/$LANE.md" > "$PROMPT"
  [ -n "${1:-}" ] && cat "$1" >> "$PROMPT"
fi
cd "$REPO"
echo "lane=$LANE started=$(date '+%F %T') prompt=$PROMPT" > "$RUNS/$LANE.status"
devin -p "${ARGS[@]}" --prompt-file "$PROMPT" > "$OUT" 2>&1
CODE=$?
echo "lane=$LANE finished=$(date '+%F %T') exit=$CODE out=$OUT" >> "$RUNS/$LANE.status"
echo "$LANE exit=$CODE"
