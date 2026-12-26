#!/usr/bin/env bash
# Puts the end of every log in $RUNNER_TEMP on the page of the run, which everybody can read without the full log.
set -euo pipefail
for log in "$RUNNER_TEMP"/*.log; do
  [ -f "$log" ] || continue
  text=$({ grep -E -A 12 '^error|panicked at' "$log" | head -n 90; echo ...; tail -n 60 "$log"; } | cut -c1-300)
  text=${text//'%'/'%25'}; text=${text//$'\r'/}; text=${text//$'\n'/'%0A'}
  echo "::error title=$(basename "$log" .log)::$text"
done
