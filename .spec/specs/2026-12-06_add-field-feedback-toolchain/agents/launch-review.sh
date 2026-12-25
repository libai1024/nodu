#!/bin/bash
# usage: launch-review.sh <name> <supplement-file>   Read-only review lane.
HERE="$(cd "$(dirname "$0")" && pwd)"; REPO="$(cd "$HERE/../../../.." && pwd)"
NAME="$1"; SUPP="$2"; RUNS="$HERE/runs"; STAMP="$(date +%Y%m%d-%H%M%S)"
PROMPT="$RUNS/$NAME.$STAMP.prompt.md"; OUT="$RUNS/$NAME.$STAMP.out"
cat "$HERE/prompts/_common.md" "$HERE/prompts/review.md" "$SUPP" > "$PROMPT"
cd "$REPO"; echo "lane=$NAME started=$(date '+%F %T') prompt=$PROMPT" > "$RUNS/$NAME.status"
devin -p --config "$HERE/worker-config.json" --model claude-opus-5-5-xhigh --permission-mode dangerous --prompt-file "$PROMPT" > "$OUT" 2>&1
CODE=$?; echo "lane=$NAME finished=$(date '+%F %T') exit=$CODE out=$OUT" >> "$RUNS/$NAME.status"; echo "$NAME exit=$CODE"
