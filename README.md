# cyclpaper

[![CI](https://github.com/davidtelenko/cyclpaper/actions/workflows/ci.yml/badge.svg)](https://github.com/davidtelenko/cyclpaper/actions/workflows/ci.yml)

**Color-cycling (palette-animation) wallpapers and authoring toolkit in Rust** — bringing smooth, living indexed-PNG scenes and time-of-day transitions to Linux and Windows desktops.

## About

**Color cycling** (palette animation) is a classic computer-graphics technique popularized by Deluxe Paint and [Mark Ferrari's Canvas Cycle](http://www.effectgames.com/demos/canvascycle/). Instead of decoding heavy video loops, a single indexed-color image comes to life — flowing waterfalls, drifting clouds, shimmering rain, flickering firelight — purely by rotating and blending ranges of its 256-color palette over time.

**cyclpaper** brings this technique to modern desktops with an open scene format, a fast platform-free engine (`cycl-core`), and two focused tools:

- **`cycl`** — an offline authoring CLI for previewing scenes interactively, converting legacy Canvas Cycle / Worlds exports, validating packs, packaging `.cycl` archives, and baking APNGs.
- **`cyclpaper`** — a unified IPC controller CLI that drives native desktop wallpaper hosts on **Linux Wayland**, **KDE Plasma 6**, and **Windows 10/11**, complete with smooth time-of-day scheduling (`dawn` → `day` → `dusk` → `night`) and fullscreen pause support.

Because only animated palette indices are expanded each frame, 1080p scenes render on the CPU in under a millisecond with minimal memory and power overhead.

## Highlights

- **Compact, open format** — lossless indexed `PNG` (`PLTE` + optional `tRNS`) paired with human-readable JSON/JSONC manifests (`manifest.json`, `pack.json`) or single-file `.cycl` ZIP archives.
- **Smooth color cycling & time-of-day packs** — supports classic stepped rotation (`standard`) and fractional interpolation (`blend`), plus multi-variant packs with wall-clock scheduling and eased crossfades.
- **Fast incremental rendering** — animated-run CPU palette expansion in `cycl-core` targeting sub-millisecond 1080p frame times, with optional fullscreen occlusion pausing.
- **Native desktop integration** — one `cyclpaper` IPC CLI controls Linux Wayland (`wlr-layer-shell`), KDE Plasma 6 (Wayland & X11), and Windows 10/11 hosts seamlessly.
- **Complete authoring toolkit** — preview (`cycl play`), convert legacy exports (`cycl transform`), bake APNGs (`cycl render`), package `.cycl` archives (`cycl pack`), and strictly validate in memory (`cycl validate`).

## Platform Support

| Platform | Host | Integration | Autostart |
| --- | --- | --- | --- |
| **Linux Wayland** (`wlr-layer-shell`) | `cyclpaper-wayland` | Sway, Hyprland, Niri, River, Wayfire, etc. | `systemd --user` or compositor exec |
| **KDE Plasma 6** (Wayland & X11) | `cyclpaper-kde` | Native Qt6/QML Plasma wallpaper plugin | Managed by `plasmashell` |
| **Windows 10 & 11** (incl. 24H2+) | `cyclpaper-windows` | Native per-monitor desktop surface | Task Scheduler or Startup folder |

## Quick Start

### Install

Requires Rust **1.90+** (Edition 2024). Install the crates onto your `PATH` with `cargo install --path`:

```sh
cargo install --path crates/cycl
cargo install --path crates/cyclpaper

# Plus the wallpaper host for your platform:
cargo install --path crates/cyclpaper-wayland   # Linux Wayland (wlr-layer-shell)
cargo install --path crates/cyclpaper-windows   # Windows 10 & 11
# Or for KDE Plasma 6:
cargo install --path crates/cyclpaper-kde && cargo build --release -p cyclpaper-kde
```

### Preview an Example Scene

Fetch and convert the Canvas Cycle demo scenes locally first (the artwork is not bundled in this repository):

```sh
python3 examples/fetch-canvascycle.py
cycl play examples/canvascycle/jungle_waterfall_clear
```

Hover over the preview window to reveal the settings cogwheel (time-of-day slider, variant switcher, play/pause, cycle & variant blend toggles), or use keyboard shortcuts:

| Key | Action |
| --- | --- |
| `Space` | Play / pause |
| `B` | Toggle cycle blend (`standard` / `blend`) |
| `V` | Toggle variant blend |
| `Left` / `Right` | Previous / next variant |
| `Esc` / `Q` | Quit |

### Run as a Wallpaper

**Linux Wayland (`wlr-layer-shell`) & Windows 10/11:**

```sh
# Start the platform daemon in the background (cyclpaper-wayland on Linux, cyclpaper-windows.exe on Windows)
cyclpaper daemon --pack examples/canvascycle/jungle_waterfall_clear

# Control it at runtime
cyclpaper status
cyclpaper apply --variant dusk --transition 4s
cyclpaper clock --watch 60000
```

**KDE Plasma 6 (Wayland & X11):**

```sh
# Install the native Plasma 6 wallpaper plugin (requires cmake, g++, qt6-base & qt6-declarative dev headers)
cyclpaper kde install

# Restart plasmashell, select "Cycle Paper" in Desktop & Wallpaper settings, then control via IPC:
cyclpaper status
cyclpaper apply --variant night
```

See the [Linux Guide](docs/user/linux.md) or [Windows Guide](docs/user/windows.md) for platform setup, `config.json`, autostart at login, and troubleshooting.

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

- [Getting Started](docs/user/getting-started.md) — installing with Cargo, previewing example scenes, and choosing your platform guide
- [Linux Guide](docs/user/linux.md) — Wayland (`wlr-layer-shell`), KDE Plasma 6, `systemd --user`, and compositor autostart
- [Windows Guide](docs/user/windows.md) — Windows 10/11 desktop host, Task Scheduler, and Startup folder autostart
- [Authoring Scenes & Packs](docs/user/authoring-scenes.md) — format reference (`manifest.json`, `pack.json`, `.cycl`), converting legacy scenes, validation, and APNG rendering
- [CLI Reference](CLI.md) — every command, flag, configuration key, and environment variable

### Developer Guides

- [Architecture & Internals](docs/dev/architecture.md) — crate boundaries, rendering pipeline, security/validation invariants, testing, and benchmarks
- [Extending cyclpaper](docs/dev/extending.md) — IPC wire protocol, implementing a new wallpaper host, and writing dynamic `cyclpaper-<name>` CLI plugins
- [Roadmap & TODO](TODO.md) — completed milestones and planned features
