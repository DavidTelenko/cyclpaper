---
name: cycle-paper-mask-pair
description: Generate a Cycle Paper base illustration and pixel-aligned flat semantic color mask pair, plus a matching mask-effects.toml config for cycl produce.
---

# Cycle Paper Mask Pair

Use this workflow to produce a base artwork image, a matching flat semantic mask, and an optional `mask-effects.toml` mapping for **Cycle Paper** (`cycl produce`).

## Workflow

1. **Generate the base image first**
   - Produce a clean, high-resolution scene with distinct animatable regions (waterfalls, pools, rain, mist/sunbeams, fire/embers, magic/auroras) and clear static structure.
   - `cycl produce` automatically pixelates high-resolution images down to Mark Ferrari pixel-art scale (`<= 640` px wide, preserving aspect ratio — e.g. `640x360` for 16:9) unless `--size <WxH|W>` is explicitly specified.
2. **Generate the semantic mask from the base image**
   - Reference the exact generated base image so silhouettes, edges, and aspect ratio stay aligned.
   - Use **flat, unshaded, solid colors** with no gradients, lighting, or textures.
   - Prefer PNG (lossless) over JPEG when possible to avoid compression fringes on mask borders.
   - Only mask genuinely luminous mist/sky/glints with `#FFF2A6` — leave dark shadowed archways, distant dark foliage, and rocks strictly `#000000` (static).
3. **Use the fixed semantic color table**
   - `#000000` — Static / unmasked background
   - `#00A8FF` — Waterfalls / fast directional flow (`flow_y`, `forward`, 1 band)
   - `#1B3B6F` — Pools / slow water / rain (`luminance`, `forward`, 4 tonal shimmer bands)
   - `#FFF2A6` — Mist / foam / sunbeams / glints (`luminance`, `forward`, 4 tonal shimmer bands)
   - `#FF6A00` — Fire / lava / embers (`flow_y`, `reverse`, 1 band)
   - `#4B0082` — Arcane / energy / aurora (`hue`, `forward`, 4 tonal shimmer bands)
4. **Emit `mask-effects.toml` (optional — `cycl produce` includes these defaults built-in)**
   - Include only the animated mask colors actually used in the generated mask (do not list `#000000` under `[[effects]]`; it is configured by `defaults.static_color`).
   - Example matching the `cycl produce` TOML schema:

```toml
[defaults]
tolerance = 48          # Euclidean RGB distance; absorbs AI/JPEG mask drift
dither = "bayer4"       # none | bayer4 | bayer8 | atkinson | floyd_steinberg
erode_border = 1        # 1-px morphological border cleanup before strict check
min_static_slots = 16   # static background gets all remaining slots up to 256
reserve_index_zero = false
static_color = "#000000"
blend_mode = "blend"

[prepass]
denoise = 0.0           # 0.0..=1.0 edge-preserving denoise (off by default)
saturation = 1.0        # > 1.0 boosts chroma
flatten = 0.0           # 0.0..=1.0 edge-guided cell flattening (off by default)

[[effects]]
color = "#00A8FF"
name = "waterfalls"
slots = 16
rate_hz = 10.0
mode = "forward"        # forward | reverse | pingpong
ramp_sort = "flow_y"    # luminance | hue | flow_y | flow_x
wavelength = 24.0       # optional wave period in pixels
angle_deg = 90.0        # travel direction: 0 = +x (right), 90 = +y (down), 180 = -x, 270 = -y

[[effects]]
color = "#1B3B6F"
name = "pools"
slots = 24
rate_hz = 4.5
mode = "forward"
ramp_sort = "luminance"
wavelength = 18.0
bands = 4               # tonal shimmer sub-bands (prevents dark/bright inversion)
shimmer = 0.11          # 0.02..=1.0 luminance shimmer amplitude
angle_deg = 90.0        # horizontally elongated ripples advancing gently downward

[[effects]]
color = "#FFF2A6"
name = "mist"
slots = 24
rate_hz = 3.5
mode = "forward"
ramp_sort = "luminance"
wavelength = 36.0
bands = 4
shimmer = 0.08
angle_deg = 0.0         # horizontal cloud/mist drift (e.g. set 110.0 for slanted sunbeams)
```

5. **Run `cycl produce` and validate**
   ```text
   cycl produce --image base.png --mask mask.png --config mask-effects.toml \
     --size 640x360 --out out/scene --preview-ramp out/scene/preview-ramp.png --strict
   cycl validate --strict --check-images out/scene
   ```

## Validation Notes

- `cycl produce` downscales masks strictly with nearest-neighbor sampling before snapping and indexing.
- Outputs always follow Cycle Paper `version: 1` `manifest.json` conventions (`scene.png` + `manifest.json`).
