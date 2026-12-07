#!/bin/bash
# usage: wait.sh <seconds> <lane>...   Block until one of the lanes finishes or the time runs out.
HERE="$(cd "$(dirname "$0")" && pwd)"; LIMIT="$1"; shift
END=$(( $(date +%s) + LIMIT ))
finished() { grep -q "finished=" "$HERE/runs/$1.status" 2>/dev/null; }
START_DONE=""; for l in "$@"; do finished "$l" && START_DONE="$START_DONE $l"; done
ALL=1; for l in "$@"; do finished "$l" || ALL=0; done
while [ "$ALL" = 0 ] && [ "$(date +%s)" -lt "$END" ]; do
  for l in "$@"; do
    if finished "$l" && ! echo "$START_DONE" | grep -qw "$l"; then NEW="$l"; break 2; fi
  done
  sleep 10
done
echo "time=$(date '+%T') newly_finished=${NEW:-none}"
for l in "$@"; do
  if finished "$l"; then echo "  $l: $(tail -1 "$HERE/runs/$l.status" | sed -E 's/.*(finished=[^ ]+ [^ ]+ exit=[0-9]+).*/\1/') report=$([ -s "$HERE/runs/$l.report.md" ] && echo yes || echo no)"
  else echo "  $l: running out_bytes=$(cat "$HERE"/runs/$l.*.out 2>/dev/null | wc -c | tr -d ' ')"; fi
done
