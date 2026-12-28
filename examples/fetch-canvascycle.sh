#!/usr/bin/env bash
# Downloads the union of demos from both effectgames.com/demos/worlds and
# effectgames.com/demos/canvascycle and converts them with `cycl transform`.
#
# - `worlds` scenes each contain a 24h timeline of palettes sharing one base image, so every
#   worlds scene becomes a scheduled multi-variant pack (`pack.json` + shared `scene.png` +
#   `variants/t_HH_MM/manifest.json`).
# - `canvascycle` scenes that are not already covered by a `worlds` 24h timeline pack are
#   converted as mono-layer scenes (or packs when multiple variants remain).
# - Already-downloaded source files under examples/canvascycle/source (git-ignored) are reused.
set -euo pipefail
mkdir -p "$(dirname "$0")/canvascycle"
cd "$(dirname "$0")/canvascycle"

worlds_base=https://www.effectgames.com/demos/worlds
cc_base=https://www.effectgames.com/demos/canvascycle

cargo build --release -p cycl --quiet
cycl() { "$(git rev-parse --show-toplevel)/target/release/cycl" --quiet "$@"; }

mkdir -p source
find . -mindepth 1 -maxdepth 1 -type d ! -name source -exec rm -rf {} +

# Fetch scenes.js from both sites (cache in source/ if needed, always refresh metadata).
worlds_js=$(curl -sfL "$worlds_base/scenes.js")
cc_js=$(curl -sfL "$cc_base/scenes.js")

# Parse worlds/scenes.js and canvascycle/scenes.js in Python to build a deduplicated union plan.
plan=$(python3 - "$worlds_js" "$cc_js" <<'PY'
import re, sys

worlds_js, cc_js = sys.argv[1], sys.argv[2]

def slug(s: str) -> str:
    return re.sub(r'[^a-z0-9]+', '_', s.lower()).strip('_')

# Strip JS /* ... */ and // ... comments before parsing.
def strip_comments(s: str) -> str:
    s = re.sub(r'/\*.*?\*/', '', s, flags=re.S)
    s = re.sub(r'//.*', '', s)
    return s

# Parse worlds entries: { ... }
worlds = []
for blk in re.findall(r'\{[^{}]*(?:\{[^{}]*\}[^{}]*)*\}', strip_comments(worlds_js)):
    name = re.search(r"name:\s*'([^']+)'", blk)
    month = re.search(r"month:\s*'([^']+)'", blk)
    scpt = re.search(r"scpt:\s*'([^']+)'", blk)
    title = re.search(r"title:\s*'([^']+)'", blk)
    if not (name and month and scpt and title):
        continue
    remaps = []
    rm = re.search(r'remap:\s*\{([^}]*)\}', blk, flags=re.S)
    if rm:
        for idx, r, g, b in re.findall(r'(\d+)\s*:\s*\[\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*\]', rm.group(1)):
            remaps.append(f'{idx}={r},{g},{b}')
    # Title format: "Month - Location - Weather" (e.g. "Early October - Haunted Ruins - Clear").
    parts = [p.strip() for p in title.group(1).split(' - ')]
    if len(parts) >= 3:
        prefix = 'early_' if parts[0].lower().startswith('early ') else ('late_' if parts[0].lower().startswith('late ') else '')
        loc_slug = slug(parts[1])
        weather_slug = slug(parts[2])
        dir_name = f'{loc_slug}_{prefix}{weather_slug}'
        clean_title = f'{parts[1]} ({parts[0]}) - {parts[2]}' if prefix else f'{parts[1]} - {parts[2]}'
    else:
        dir_name = slug(title.group(1))
        clean_title = title.group(1)
    worlds.append((name.group(1), month.group(1), scpt.group(1), dir_name, clean_title, ';'.join(remaps)))

# Track base scene families already covered by worlds 24h timelines:
# Exact names plus time-of-day variants of the same weather (AM/PM/AURA/HAUNT/JOE).
covered_cc = set()
for name, *_ in worlds:
    covered_cc.add(name)
    if name == 'V20JOE':
        covered_cc.add('V20')
    if name == 'V05AM':
        covered_cc.add('V05HAUNT')
    if re.fullmatch(r'V\d+', name):
        for suffix in ('AM', 'PM', 'AURA'):
            covered_cc.add(name + suffix)

cc = []
for blk in re.findall(r'\{[^{}]*\}', strip_comments(cc_js)):
    name = re.search(r"name:\s*'([^']+)'", blk)
    title = re.search(r"title:\s*'([^']+)'", blk)
    if not (name and title):
        continue
    n = name.group(1)
    if n in covered_cc:
        continue
    t = title.group(1)
    # Keep distinct weather suffix when location overlaps with a worlds location (e.g. Seascape - Fog).
    base_loc = slug(t.split(' - ')[0])
    if any(w[3].startswith(base_loc + '_') for w in worlds) and ' - ' in t:
        dir_name = slug(t)
    else:
        dir_name = base_loc
    cc.append((n, dir_name, t))

for row in worlds:
    print('WORLD\t' + '\t'.join(row))
for row in cc:
    print('CC\t' + '\t'.join(row))
PY
)

while IFS=$'\t' read -r kind a b c d e f; do
  if [ "$kind" = "WORLD" ]; then
    name=$a month=$b scpt=$c dir=$d title=$e remaps=$f
    file="source/${name}-${month}-${scpt}.js"
    [ -f "$file" ] || curl -sfL -o "$file" "$worlds_base/cache/${name}-${month}-${scpt}.js"
    remap_args=()
    if [ -n "$remaps" ]; then
      IFS=';' read -ra items <<<"$remaps"
      for item in "${items[@]}"; do
        remap_args+=(--remap "$item")
      done
    fi
    cycl transform "$file" --from worlds --out "$dir" --pack "$dir" --title "$title" --overwrite "${remap_args[@]}"
    echo "worlds: $name ($month/$scpt) -> pack $dir"
  elif [ "$kind" = "CC" ]; then
    name=$a dir=$b title=$c
    file="source/${name}.LBM.json"
    [ -f "$file" ] || curl -sfL -o "$file" "$cc_base/images/${name}.LBM.json"
    cycl transform "$file" --from canvascycle --out "$dir" --title "$title" --overwrite
    echo "canvascycle: $name -> scene $dir"
  fi
done <<<"$plan"
