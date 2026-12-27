#!/usr/bin/env bash
# Downloads every canvascycle demo scene and converts it with `cycl transform`.
#
# Scenes sharing a number (V08, V08AM, V08PM, V08RAIN, ...) are variants of one location and are
# assembled into a pack: examples/canvascycle/<pack>/{pack.json,variants/<variant>/...}.
# Remaining scenes become mono-layer scene directories: examples/canvascycle/<scene>/.
# Directory names are the snake_cased scene part of the title (before ` - `).
# Every scene directory holds `manifest.json` + `scene.png`. Sources land in
# examples/canvascycle/source (git-ignored).
set -euo pipefail
cd "$(dirname "$0")/canvascycle"
base=https://www.effectgames.com/demos/canvascycle
cycl() { cargo run -q --release -p cycl -- --quiet "$@"; }
slug() { tr 'A-Z' 'a-z' | sed -E 's/[^a-z0-9]+/_/g; s/^_+|_+$//g'; }

mkdir -p source
find . -mindepth 1 -maxdepth 1 -type d ! -name source -exec rm -rf {} +

scenes=$(curl -sfL "$base/scenes.js" | tr -d '\r' | awk -F"'" '/name:/ {name=$2} /title:/ {print name "\t" $2}')
while IFS=$'\t' read -r name _; do
  [ -f "source/$name.LBM.json" ] || curl -sfL -o "source/$name.LBM.json" "$base/images/$name.LBM.json"
done <<<"$scenes"

declare -A count
while IFS=$'\t' read -r name _; do
  count[${name:0:3}]=$(( ${count[${name:0:3}]:-0} + 1 ))
done <<<"$scenes"

declare -A first
while IFS=$'\t' read -r name title; do
  key=${name:0:3}
  if [[ $name =~ ^V[0-9]+ && ${count[$key]} -gt 1 ]]; then
    pack=$(slug <<<"${title%% - *}")
    variant=$(slug <<<"${title##* - }")
    dir=$pack/variants/$variant
    cycl transform "source/$name.LBM.json" --out "$dir" --title "$title"
    if [ -z "${first[$pack]:-}" ]; then
      first[$pack]=$variant
      printf '{ "version": 1, "pack": "%s", "title": "%s", "default_variant": "%s", "variants": {} }\n' \
        "$pack" "${title%% - *}" "$variant" >"$pack/pack.json"
    fi
    # Register the variant (keeps pack.json sorted and pretty).
    python3 - "$pack/pack.json" "$variant" <<'PY'
import json, sys
path, variant = sys.argv[1:]
pack = json.load(open(path))
pack["variants"][variant] = {}
json.dump(pack, open(path, "w"), indent=2)
open(path, "a").write("\n")
PY
    echo "$name -> pack $pack, variant $variant"
  else
    dir=$(slug <<<"${title%% - *}")
    [ ! -e "$dir" ] || { echo "directory name collision: $dir ($name)" >&2; exit 1; }
    cycl transform "source/$name.LBM.json" --out "$dir" --title "$title"
    echo "$name -> scene $dir: $title"
  fi
done <<<"$scenes"
