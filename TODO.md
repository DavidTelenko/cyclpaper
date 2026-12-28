# cycle paper

A color-cycling animation generator, CLI toolkit, and wallpaper daemon.
The core format pairs an **indexed `PNG` base image** (`PLTE` + optional `tRNS`, lossless `R8` indices) with a **human-readable `JSON` manifest**.

Implement in rust, benchmark implementation and ensure performance never dips below 1000fps (this is really stupid rough estimate, but for current setup it's absurd if it's worse than that).

## Reference & Testing

- Baseline reference: `https://github.com/johnantoni/canvascycle` (use multi-range scenes and both `standard` and `blend` cycle modes as parity fixtures).
- Keep `version: 1` across manifests and JSON Schemas during alpha iteration to avoid example churn—enforce structural/magic checks and strict validation in `cycl validate` so breaking alpha changes fail loudly instead of silently mis-decoding.

## Format & Schemas

### Animation Cycle Manifest (`*.cycle.json`)

```json
{
  "$schema": "https://example.com/schemas/color-cycle-manifest-v1.json",
  "version": 1,
  "title": "Jungle Waterfall - Morning",
  "blend_mode": "standard",
  "fps_hint": 60,
  "image": "scene.png", // default, can be omitted
  "cycles": [
    {
      "name": "main_waterfall",
      "start": 16,
      "end": 31,
      "rate_hz": 12.0,
      "mode": "forward"
    },
    {
      "name": "mist_shimmer",
      "start": 32,
      "end": 47,
      "rate_hz": 4.5,
      "mode": "pingpong"
    },
    {
      "name": "lower_stream",
      "start": 48,
      "end": 63,
      "rate_hz": 8.0,
      "mode": "reverse"
    },
    {
      "name": "sunbeams",
      "start": 64,
      "end": 71,
      "rate_hz": 1.2,
      "mode": "pingpong"
    }
  ]
}
```

### Animation Cycle Pack Manifest (`pack.json`)

```json
{
  "$schema": "https://example.com/schemas/color-cycle-pack-v1.json",
  "version": 1,
  "pack": "jungle_waterfall",
  "title": "Jungle Waterfall",
  "default_variant": "day",
  "variants": {
    "directory": "variants", // default, can be omitted
    "dawn": {
      "manifest": "manifest.json", // default, can be omitted
      "tags": ["day-phase", "morning"]
    },
    "day": {
      "tags": ["day-phase"]
    },
    "dusk": {
      "tags": ["day-phase", "evening"]
    },
    "night": {
      "tags": ["night-phase"]
    }
  },
  "transitions": {
    "default_duration_ms": 4000,
    "curve": "smoothstep",
    "preserve_cycle_phase": true
  },
  "schedule_hints": {
    "clock": {
      "dawn": "06:00",
      "day": "09:00",
      "dusk": "17:30",
      "night": "21:00"
    }
  }
}
```

### Mono-Layer Cycl (Single Scene / Single Variant)

One indexed PNG + one manifest inside the `.cycl` archive:

```text
jungle_waterfall_morning.cycl
├── manifest.json
└── scene.png                 # indexed PNG (PLTE + R8 indices)

```

### Multi-Layer Cycl (Day / Night / Dawn / Dusk Variants)

The structure of each variant is tree like, following mono-layer cycl in it's variant leaves.

```text
jungle_waterfall.cycl
├── pack.json
└── variants/
    ├── dawn/
    │   ├── manifest.json
    │   └── scene.png
    ├── day/
    │   ├── manifest.json
    │   └── scene.png
    ├── dusk/
    │   ├── manifest.json
    │   └── scene.png
    └── night/
        ├── manifest.json
        └── scene.png
```

### Quick Rules for Both

- **Relative paths only:** Keep `manifest` and `image` paths relative to the archive root (no leading `/` or `..`). Paths to sub manifests and images are optional and default to `manifest.json` and `scene.png` respectively, the custom names are user convenience for bulk export tools management and readability.
- **Single root entry point:** A loader checks for `pack.json` first (multi-variant); if absent, it looks for `manifest.json` (mono-layer).

## Workspace & Platform Boundaries

Keep Wayland/compositor and OS surface specifics strictly at the **crate boundary**—never behind `#[cfg]` branches inside `cycl-core` or `cyclpaper` CLI parsing:

- `cycl-core`: Pure state machine, indexed PNG decoder (`PLTE`/`tRNS`), CLUT rotation/interpolation (`standard` & `blend`), and `ResolvedPlan` math. No OS surface or IPC deps.

- `cycl-ipc`: Shared wire/RPC protocol (`Apply`, `Set`, `ClockTick`, `Status`, `Reload`, `Stop`) so daemon and CLI cannot drift.

- `cycl`: Thin CLI wrapper over `cycl-core`:
  - `play`: Opens a native window and renders the cycle/pack.
  - `transform`: Converts source scenes (explicitly scope v1 inputs: IFF/LBM `CRNG`/`CCRT`/`DRNG` and/or `canvascycle` JSON exports) into indexed `PNG` + `*.cycle.json`.
  - `render`: Bakes animation into `webm` or `apng`.
  - `pack`: Packages a manifest tree into a single `.cycl` (zip) archive. If the directory already contains `.cycl` archives as mono layers for variants instead of directories, assemble the resulting archive as flat archive (do not bail out in such situations).
  - `validate`: Validates directory packs, manifests, and in-memory `.cycl` archives (rejecting path traversal, missing variant assets, out-of-bounds ranges, and broken `schedule_hints.clock` targets).

- `cyclpaper`: Daemon controller CLI (IPC client only; no Wayland or KDE crates). Supports dynamic subcommand plugins (`cyclpaper-<name>` probed via `--cyclpaper-plugin-meta` from `cycl-ipc::PluginMeta`) so DE-specific commands only appear when active in the current environment.
  - `daemon`: Spawns/connects to the platform wallpaper host (add `examples/systemd/cyclpaper.service` user unit).
  - `apply`: Applies a variant (`dawn`/`day`/`dusk`/`night`/weather) with optional transition duration and sticky/TTL override.
  - `set`: Sets playback position explicitly (define exact semantics: frame index vs normalized phase vs step offset) and marks a manual override until `apply` or reset.
  - `clock`: Resolves current system clock to a variant; supports `--watch <ms>` (document safe floor/polling guidance and handle resume/TZ jumps against current wall time).
  - `status`
  - `reload`
  - `stop`

- `cyclpaper-wayland` (Linux target for v1): Layer-shell / GPU LUT wallpaper host implementing the daemon trait from `cycl-ipc` + `cycl-core`.
- `cyclpaper-kde` (KDE Plasma 6 native wallpaper plugin): Rust C-ABI host (`libcyclpaper_kde.so`) wrapping `cycl-ipc::DaemonEngine` + `IpcListener`, paired with a Qt6/QML `QQuickItem` (`org.cyclpaper.kde`), Plasma 6 `Plasma/Wallpaper` package (`org.cyclpaper.wallpaper`), and the `cyclpaper-kde` plugin CLI binary exposing `cyclpaper kde install|uninstall|status` dynamically inside KDE sessions (no shell install script). Works on both KDE Wayland and X11 because `plasmashell` renders it directly inside the desktop containment while still accepting `cyclpaper` CLI IPC commands (`apply`, `set`, `clock`, `status`, `reload`, `stop`).
- Future Windows host lives in its own crate without touching core logic.
