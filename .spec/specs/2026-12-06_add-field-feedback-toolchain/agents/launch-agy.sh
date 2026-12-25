#!/bin/bash
# Run one implementer or review lane via Antigravity CLI (agy) on Gemini 4 Carbon (High).
# Usage:
#   launch-agy.sh <name> --prompt-files <file1> [file2 ...]
#   launch-agy.sh <name> --resume <agy-conv-id> --prompt-files <file1> [file2 ...]
set -uo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../../../.." && pwd)"
LANE="$1"; shift
RUNS="$HERE/runs"; mkdir -p "$RUNS"
STAMP="$(date +%Y%m%d-%H%M%S)"
OUT="$RUNS/$LANE.$STAMP.out"
ERR="$RUNS/$LANE.$STAMP.err"
PROMPT="$RUNS/$LANE.$STAMP.prompt.md"

RESUME_ID=""
if [ "${1:-}" = "--resume" ]; then
  RESUME_ID="$2"
  shift 2
fi

if [ "${1:-}" = "--prompt-files" ]; then
  shift
  : > "$PROMPT"
  for f in "$@"; do
    cat "$f" >> "$PROMPT"
    printf '\n' >> "$PROMPT"
  done
else
  echo "Expected --prompt-files" >&2
  exit 2
fi

export PATH="/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
export NODU_DACIR_HOME="$(mktemp -d)"
export NODU_EMBEDDED_HOME="$(mktemp -d)"

ARGS=(
  --model gemini-4-carbon-high
  --dangerously-skip-permissions
  --disable-slash-commands
  --settings "$HERE/agy-worker-settings.json"
  --output-format stream-json
)
if [ -n "$RESUME_ID" ]; then
  ARGS+=(--conversation "$RESUME_ID")
fi

cd "$REPO"
echo "lane=$LANE model=gemini-4-carbon-high started=$(date '+%F %T') prompt=$PROMPT" > "$RUNS/$LANE.status"
agy "${ARGS[@]}" -p "$(cat "$PROMPT")" > "$OUT" 2> "$ERR"
CODE=$?
CONV_ID="$(grep -m1 '"conversation_id"' "$OUT" 2>/dev/null | sed -E 's/.*"conversation_id":"([^"]+)".*/\1/' || true)"
echo "lane=$LANE conv=${CONV_ID:-unknown} finished=$(date '+%F %T') exit=$CODE out=$OUT err=$ERR" >> "$RUNS/$LANE.status"
rm -rf "$NODU_DACIR_HOME" "$NODU_EMBEDDED_HOME" 2>/dev/null || true
echo "$LANE exit=$CODE conv=${CONV_ID:-unknown}"
exit $CODE
