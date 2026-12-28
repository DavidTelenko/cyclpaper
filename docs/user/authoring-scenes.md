# Authoring Scenes & Packs

**cyclpaper** uses a simple, transparent file format: an **indexed-color PNG** (`PLTE` + optional `tRNS`, 8-bit palette indices) paired with human-readable **JSON / JSONC** manifests (`//` and `/* */` comments are accepted when reading).

Machine-readable JSON Schemas (`draft/2020-12`) live in:

- [schemas/color-cycle-manifest-v1.json](../../schemas/color-cycle-manifest-v1.json)
- [schemas/color-cycle-pack-v1.json](../../schemas/color-cycle-pack-v1.json)

---

## 1. Single Scene (`manifest.json`)

A standalone scene consists of an indexed PNG and a manifest in the same directory:

```text
harbor_town/
├── manifest.json
└── scene.png       # indexed PNG (color type 3: PLTE + optional tRNS)
```

Example `manifest.json`:

```jsonc
{
  "$schema": "https://example.com/schemas/color-cycle-manifest-v1.json",
  "version": 1,
  "title": "Jungle Waterfall - Morning",
  "blend_mode": "standard", // "standard" (stepped) or "blend" (smooth interpolation)
  "fps_hint": 60,           // nominal FPS used for --frame seeking
  "image": "scene.png",     // optional; defaults to "scene.png"
  "cycles": [
    {
      "name": "main_waterfall",
      "start": 16,          // inclusive palette index (0..=255)
      "end": 31,            // inclusive palette index (start <= end < palette.len())
      "rate_hz": 12.0,      // palette steps per second (0 disables the cycle)
      "mode": "forward"     // "forward", "reverse", or "pingpong"
    },
    {
      "name": "mist_shimmer",
      "start": 32,
      "end": 47,
      "rate_hz": 4.5,
      "mode": "pingpong"
    }
  ]
}
```

### Optional `palette` Override

A scene manifest may also include an optional `"palette": [[r, g, b], ...]` array. When present, it overrides the PNG's `PLTE` chunk so multiple variants in a pack can share a single `scene.png` while supplying different time-of-day palettes.

### Rules & Defaults

- `version` is required and must be `1`.
- `image` defaults to `"scene.png"` (relative to the manifest directory).
- `blend_mode` defaults to `"standard"`.
- `fps_hint` defaults to `60` and must be `> 0`.
- `cycles` defaults to `[]`; each cycle's `mode` defaults to `"forward"`.
- Unknown fields are rejected to catch typos early.

---

## 2. Multi-Variant Pack (`pack.json`)

A pack groups multiple scenes (e.g. `dawn`, `day`, `dusk`, `night`, or weather states) with transition settings and optional wall-clock scheduling.

```text
jungle_waterfall/
├── pack.json
├── scene.png                # optional shared indexed PNG inherited by variants
└── variants/                # default directory (configurable via "variants_dir")
    ├── dawn/
    │   ├── manifest.json
    │   └── scene.png        # optional if pack.json provides a shared "image"
    ├── day/
    │   └── manifest.json
    ├── dusk/
    │   └── manifest.json
    └── night/
        └── manifest.json
```

Example `pack.json`:

```jsonc
{
  "$schema": "https://example.com/schemas/color-cycle-pack-v1.json",
  "version": 1,
  "pack": "jungle_waterfall",
  "title": "Jungle Waterfall",
  "default_variant": "day",
  "variants_dir": "variants", // optional; defaults to "variants"
  "image": "scene.png",       // optional shared PNG inherited by variants
  "variants": {
    "dawn":  { "manifest": "manifest.json", "tags": ["day-phase", "morning"] },
    "day":   { "tags": ["day-phase"] },
    "dusk":  { "tags": ["day-phase", "evening"] },
    "night": { "tags": ["night-phase"] }
  },
  "transitions": {
    "default_duration_ms": 4000,
    "curve": "smoothstep",      // "linear", "smoothstep", "ease_in", "ease_out", "ease_in_out"
    "preserve_cycle_phase": true
  },
  "schedule_hints": {
    "clock": {
      "dawn": "06:00",          // HH:MM or HH:MM:SS (24-hour local time)
      "day": "09:00",
      "dusk": "17:30",
      "night": "21:00"
    }
  }
}
```

### Shared-Image vs. Distinct-Image Crossfades

- **Shared pixels (palette-space crossfade):** When two variants share the same dimensions and pixel indices (for example via a pack-level `"image": "scene.png"` and per-variant `"palette"` overrides), `cycl-core` interpolates directly in palette space for crisp, artifact-free transitions.
- **Distinct pixels (pixel-space fallback):** When variants use different pixel layouts, `cycl-core` automatically falls back to pixel-space alpha crossfading.

---

## 3. `.cycl` Archives

A `.cycl` file is a standard ZIP archive containing either:

- **Mono-layer scene:** `manifest.json` + `scene.png` at the archive root.
- **Multi-layer pack:** `pack.json` + `variants/<name>/...` at the archive root.

Loaders always check for `pack.json` first and fall back to `manifest.json`.

### Path Safety Rules

- All `manifest`, `image`, and `variants_dir` paths must be relative to their base directory.
- Leading `/`, Windows drive prefixes, `..` traversal components, and symlinks escaping the bundle root are rejected.
- `cycl validate` inspects `.cycl` archives entirely in memory without extracting files to disk.

### Packaging with `cycl pack`

```sh
# Package a directory into a compressed .cycl archive
cycl pack examples/canvascycle/jungle_waterfall_clear --out jungle_waterfall.cycl

# Store uncompressed (faster load, larger file) and overwrite if existing
cycl pack my_scene/ --out my_scene.cycl --compression store --overwrite
```

If a pack's `variants/` directory contains mono-layer `.cycl` archives (`variants/dawn.cycl`, etc.) instead of subdirectories, `cycl pack` automatically flattens them into the resulting `.cycl` archive.

---

## 4. Converting Legacy Scenes (`cycl transform`)

`cycl transform` imports two legacy formats:

1. **Canvas Cycle (`*.LBM.json`)** — produces a single scene (`manifest.json` + `scene.png`).
2. **EffectGames Worlds (`CanvasCycle.initScene(...)`)** — produces a multi-variant time-of-day pack (`pack.json`, shared `scene.png`, and timeline variants).

```sh
# Auto-detect format and convert
cycl transform V08.LBM.json --out ./jungle_waterfall --title "Jungle Waterfall"

# Convert a Worlds scene with custom pack slug and palette index remapping
cycl transform world_scene.js \
  --from worlds \
  --out ./my_world \
  --pack my_world \
  --remap 0=0,0,0 \
  --overwrite
```

You can also fetch the Canvas Cycle example sources using `examples/fetch-canvascycle.sh`.

---

## 5. Validating & Baking APNGs

### Validate

Always validate scenes, packs, and `.cycl` archives before distributing them:

```sh
# Standard structural validation
cycl validate my_pack/

# Full image decode + fail on warnings (recommended for CI)
cycl validate --check-images --strict my_pack.cycl
```

Add `--json` for machine-readable CI output.

### Render to APNG

Bake a looping APNG preview for sharing on platforms without `cycl-core`:

```sh
cycl render my_pack.cycl \
  --variant dusk \
  --duration 8s \
  --fps 30 \
  --blend blend \
  --out dusk_preview.apng
```
