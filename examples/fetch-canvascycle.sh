#!/usr/bin/env bash
# Downloads every canvascycle demo scene and converts it with `cycl transform`.
# Sources land in examples/canvascycle/source (git-ignored), results in examples/canvascycle/<NAME>/.
set -euo pipefail
cd "$(dirname "$0")/canvascycle"
base=https://www.effectgames.com/demos/canvascycle
mkdir -p source
curl -sfL "$base/scenes.js" | tr -d '\r' |
  awk -F"'" '/name:/ {name=$2} /title:/ {print name "\t" $2}' |
  while IFS=$'\t' read -r name title; do
    [ -f "source/$name.LBM.json" ] || curl -sfL -o "source/$name.LBM.json" "$base/images/$name.LBM.json"
    cargo run -q --release -p cycl -- --quiet transform "source/$name.LBM.json" \
      --out "$name" --name "$name" --title "$title" --overwrite
    echo "$name: $title"
  done
