#!/usr/bin/env bash
# Render one ccblip status line from fixed, fake sample data (used by demo.tape).
# Usage: demo/demo.sh <context%> <5h%> <7d%> <columns>
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
now=$(date +%s)
cat <<JSON | COLUMNS="$4" "$root/target/release/ccblip"
{"model":{"display_name":"Opus 5.5"},"effort":{"level":"high"},
 "workspace":{"current_dir":"$root"},
 "context_window":{"used_percentage":$1},
 "cost":{"total_cost_usd":1.42,"total_lines_added":120,"total_lines_removed":34},
 "rate_limits":{"five_hour":{"used_percentage":$2,"resets_at":$((now + 8040))},
                "seven_day":{"used_percentage":$3,"resets_at":$((now + 399900))}}}
JSON
