# cyclpaper

Color-cycling (palette-animation) wallpapers and authoring toolkit in Rust — indexed-PNG scenes whose palettes rotate and blend smoothly over time, in the style of [Mark Ferrari's Canvas Cycle](http://www.effectgames.com/demos/canvascycle/).

## Highlights

- **Compact, open format** — lossless indexed `PNG` (`PLTE` + optional `tRNS`) paired with human-readable JSON/JSONC manifests (`manifest.json`, `pack.json`) or single-file `.cycl` ZIP archives.
- **Smooth color cycling & time-of-day packs** — supports both classic stepped rotation (`standard`) and smooth interpolation (`blend`), plus multi-variant packs with clock-based scheduling and eased crossfades (`dawn` / `day` / `dusk` / `night`).
- **Fast CPU palette expansion** — incremental animated-run rendering in `cycl-core` targeting sub-millisecond 1080p frame times.
- **Native desktop integration** — Linux Wayland (`wlr-layer-shell`) wallpaper daemon, a native KDE Plasma 6 wallpaper plugin (works on both KDE Wayland and X11), and a native Windows desktop wallpaper host (`cyclpaper-windows`), all controlled through the same `cyclpaper` IPC CLI.
- **Complete authoring CLI** — preview interactively (`cycl play`), convert Canvas Cycle / Worlds exports (`cycl transform`), bake APNGs (`cycl render`), package `.cycl` archives (`cycl pack`), and strictly validate everything in memory (`cycl validate`).

## Quick Start

### Build

Requires Rust **1.90+** (Edition 2024):

```sh
cargo build --release
```

### Preview an Example Scene

Fetch and convert the Canvas Cycle demo scenes locally first (the artwork is not bundled in this repository):

```sh
./examples/fetch-canvascycle.py
cargo run --release -p cycl -- play examples/canvascycle/jungle_waterfall_clear
```

Hover over the preview window to reveal the settings cogwheel (time-of-day slider, variant switcher, play/pause, cycle & variant blend toggles), or use keyboard shortcuts: `Space` pause, `B` cycle blend, `V` variant blend, `Left`/`Right` switch variants, `Esc`/`Q` quit.

### Run as a Wallpaper

**Wayland (`wlr-layer-shell` compositors — Sway, Hyprland, River, Niri, etc.) & Windows 10/11:**

```sh
# Start the platform daemon in the background (cyclpaper-wayland on Linux, cyclpaper-windows.exe on Windows)
./target/release/cyclpaper daemon --pack examples/canvascycle/jungle_waterfall_clear

# Control it at runtime
./target/release/cyclpaper status
./target/release/cyclpaper apply --variant dusk --transition 4s
./target/release/cyclpaper clock --watch 60000
```

**KDE Plasma 6 (Wayland & X11):**

```sh
# Install the native Plasma 6 wallpaper plugin (requires cmake, g++, qt6-base & qt6-declarative dev headers)
./target/release/cyclpaper kde install

# Restart plasmashell, select "Cycle Paper" in Desktop & Wallpaper settings, then control via IPC:
./target/release/cyclpaper status
./target/release/cyclpaper apply --variant night
```

See [Getting Started](docs/user/getting-started.md) for full setup instructions, `systemd --user` integration, and troubleshooting.

## Workspace Layout

| Path | Description |
| --- | --- |
| `crates/cycl-core` | Platform-free engine: indexed PNG codec, palette rotation/blending, variant crossfading, clock scheduling, `.cycl` archives, validator |
| `crates/cycl-ipc` | Shared versioned JSON-over-Unix-socket wire protocol, `DaemonEngine`, `WallpaperHost` trait, and plugin metadata contract |
| `crates/cycl` | Offline authoring CLI: `play`, `transform`, `render`, `pack`, `validate` |
| `crates/cyclpaper` | Wallpaper daemon controller CLI (IPC client + dynamic `cyclpaper-<name>` plugin loader) |
| `crates/cyclpaper-wayland` | Linux Wayland (`wlr-layer-shell` + `wl_shm`) wallpaper daemon host |
| `crates/cyclpaper-kde` | Native KDE Plasma 6 wallpaper plugin (`libcyclpaper_kde.so`, Qt6/QML package, and `cyclpaper-kde` plugin CLI) |
| `crates/cyclpaper-windows` | Windows 10/11 (`Progman`/`WorkerW` + per-monitor DIB blitting) wallpaper daemon host |
| `schemas/` | JSON Schemas (`draft/2020-12`) for `manifest.json` and `pack.json` |
| `examples/fetch-canvascycle.py` | Script to download and convert Canvas Cycle & Worlds demo scenes into `examples/canvascycle/` (gitignored) |
| `examples/systemd/` | Example `systemd --user` unit (`cyclpaper.service`) |

## Documentation

### User Guides

- [Getting Started](docs/user/getting-started.md) — building, previewing, Wayland, KDE Plasma 6, and Windows wallpaper setup
- [Startup & Autostart](docs/user/autostart.md) — launching the wallpaper worker at login on Linux (`systemd --user`, compositors, KDE) and Windows (Task Scheduler, Startup folder)
- [Authoring Scenes & Packs](docs/user/authoring-scenes.md) — format reference (`manifest.json`, `pack.json`, `.cycl`), converting legacy scenes, validation, and APNG rendering
- [CLI Reference](CLI.md) — every command, flag, configuration key, and environment variable

### Developer Guides

- [Architecture & Internals](docs/dev/architecture.md) — crate boundaries, rendering pipeline, security/validation invariants, testing, and benchmarks
- [Extending cyclpaper](docs/dev/extending.md) — IPC wire protocol, implementing a new wallpaper host, and writing dynamic `cyclpaper-<name>` CLI plugins
- [Roadmap & TODO](TODO.md) — completed milestones and planned features

## License

Dual-licensed under [MIT](https://opensource.org/licenses/MIT) OR [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0).
