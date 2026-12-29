# Getting Started with cyclpaper

This guide covers building **cyclpaper**, previewing scenes locally, and running animated color-cycling wallpapers on Linux (Wayland `wlr-layer-shell` compositors and KDE Plasma 6) and Windows 10/11.

---

## 1. Prerequisites & Building

### Rust Toolchain

Building from source requires Rust **1.90+** (Edition 2024):

```sh
git clone https://github.com/DavidTelenko/cyclpaper.git
cd cyclpaper
cargo build --release
```

This produces the binaries in `target/release/`:

- `cycl` — authoring, conversion, validation, rendering, and preview CLI
- `cyclpaper` — wallpaper daemon controller CLI
- `cyclpaper-wayland` — Linux Wayland `wlr-layer-shell` wallpaper host
- `cyclpaper-windows` — Windows 10/11 desktop wallpaper host
- `cyclpaper-kde` + `libcyclpaper_kde.so` — KDE Plasma 6 native plugin CLI and shared library

Optionally install them onto your `$PATH` (for example, `/usr/local/bin`, `~/.local/bin`, or a folder on your Windows `PATH`), keeping `cyclpaper` in the same directory as its platform host (`cyclpaper-wayland` / `cyclpaper-windows.exe`) and plugins so `cyclpaper` discovers them automatically.

---

## 2. Previewing Scenes Locally (`cycl play`)

Fetch and convert the Canvas Cycle / Worlds demo scenes locally (the artwork itself is not checked into the repository):

```sh
./examples/fetch-canvascycle.py
cycl play examples/canvascycle/jungle_waterfall_clear
```

### Interactive Controls

Hover the mouse cursor inside the window to reveal the **settings cogwheel** in the corner, which opens an overlay panel with:

- **Time-of-day slider** (for packs with `schedule_hints.clock`)
- **Variant switcher** (manual selection or live clock)
- **Play / Pause**
- **Cycle blend** (`standard` stepped vs. `blend` smooth interpolation)
- **Variant blend** (smooth crossfades between time-of-day variants)

Keyboard shortcuts:

| Key              | Action                                    |
| ---------------- | ----------------------------------------- |
| `Space`          | Play / pause                              |
| `B`              | Toggle cycle blend (`standard` ↔ `blend`) |
| `V`              | Toggle variant blend                      |
| `Left` / `Right` | Previous / next variant                   |
| `Esc` / `Q`      | Quit                                      |

You can also pass flags such as `--variant dusk`, `--speed 1.5`, `--fps-cap 60`, `--no-variant-blend`, or `--fullscreen`. See [CLI.md](../../CLI.md#cycl-play) for all options.

---

## 3. Running on Wayland (`wlr-layer-shell`)

Works on compositors supporting `zwlr_layer_shell_v1` (Sway, Hyprland, River, Niri, Wayfire, etc.).

### Manual Start

```sh
# Launch in the background (blocks briefly until the IPC socket is ready)
cyclpaper daemon --pack examples/canvascycle/jungle_waterfall_clear --pause-on-fullscreen
```

Check status and control playback at runtime:

```sh
# Inspect active pack, variant, override state, and next scheduled boundary
cyclpaper status

# Crossfade to a specific variant
cyclpaper apply --variant dusk --transition 4s

# Hold a variant for 30 minutes, then return to clock schedule
cyclpaper apply --variant night --for 30m

# Hold a variant indefinitely until the next apply or reload
cyclpaper apply --variant dawn --sticky

# Adjust playback speed, blend mode, or pause/resume
cyclpaper set --speed 0.75 --blend blend
cyclpaper set --pause
cyclpaper set --resume

# Sync to current wall-clock time (one-shot or continuous)
cyclpaper clock
cyclpaper clock --watch 60000

# Reload manifests/PNGs from disk without resetting cycle phase
cyclpaper reload --hot

# Shut down the daemon cleanly
cyclpaper stop
```

### Configuration File (`config.json`)

To avoid repeating flags, create `$XDG_CONFIG_HOME/cyclpaper/config.json` (defaults to `~/.config/cyclpaper/config.json`):

```json
{
  "pack": "/home/you/.local/share/cyclpaper/packs/jungle_waterfall_clear",
  "variant": "day",
  "fps_cap": 60,
  "pause_on_fullscreen": true
}
```

You can also specify `"socket"` (custom IPC socket path) or `"scene"` (for a single standalone `manifest.json` instead of `"pack"`). CLI flags always override values in `config.json`.

### `systemd --user` Service

An example unit is provided at [examples/systemd/cyclpaper.service](../../examples/systemd/cyclpaper.service):

```sh
mkdir -p ~/.config/systemd/user
cp examples/systemd/cyclpaper.service ~/.config/systemd/user/
# Edit ExecStart if your binary or pack path differs
systemctl --user daemon-reload
systemctl --user enable --now cyclpaper.service
```

To keep time-of-day variants synced automatically, run `cyclpaper clock --watch 60000` in a companion user service or trigger `cyclpaper clock` from a `systemd` timer. Because `clock` re-evaluates local wall time on every tick, waking from suspend or changing timezones snaps immediately to the right variant.

---

## 4. Running on KDE Plasma 6 (Wayland & X11)

Because KWin does not expose `wlr-layer-shell` to external wallpaper clients, **cyclpaper** ships a native Plasma 6 wallpaper plugin (`cyclpaper-kde`) that renders directly inside `plasmashell` and speaks the exact same `cycl-ipc` protocol.

### Build Dependencies (Qt6 + CMake)

Install the Qt6 development packages for your distribution:

- **Debian / Ubuntu / KDE neon:** `sudo apt install cmake g++ qt6-base-dev qt6-declarative-dev`
- **Arch Linux:** `sudo pacman -S cmake qt6-base qt6-declarative`
- **Fedora:** `sudo dnf install cmake gcc-c++ qt6-qtbase-devel qt6-qtdeclarative-devel`

### Install the Plugin

Inside a KDE Plasma session, `cyclpaper` automatically detects `cyclpaper-kde` and exposes the `cyclpaper kde` subcommand:

```sh
# Ensure libcyclpaper_kde.so is built first
cargo build --release -p cyclpaper-kde

# Build and install the Qt6/QML module + Plasma 6 wallpaper package
./target/release/cyclpaper kde install
```

> **Note:** Installing the QML module into the system Qt6 QML directory may prompt for `sudo`. To install purely into your home directory without `sudo`, pass `--user` and export `QML_IMPORT_PATH=$HOME/.local/lib/qt6/qml` in `~/.config/environment.d/cyclpaper.conf`.

Verify the installation:

```sh
./target/release/cyclpaper kde status
```

Then restart `plasmashell`:

```sh
systemctl --user restart plasma-plasmashell
```

Right-click your desktop → **Desktop and Wallpaper** → select **Cycle Paper** as the wallpaper type, and choose your scene, pack directory, or `.cycl` archive.

### Controlling KDE Plasma via `cyclpaper` CLI

You do **not** run `cyclpaper daemon` on KDE Plasma. `plasmashell` hosts `cyclpaper-kde` and listens on `$XDG_RUNTIME_DIR/cyclpaper.sock` automatically (on multi-monitor setups, the primary instance binds the IPC socket and secondary monitors render independently). All standard controller commands work identically:

```sh
cyclpaper status
cyclpaper apply --variant dusk --transition 4s
cyclpaper clock --watch 60000
cyclpaper reload --hot
```

To remove the plugin later:

```sh
cyclpaper kde uninstall
```

---

## 5. Running on Windows 10 & Windows 11

`cyclpaper-windows` embeds per-monitor animated wallpaper surfaces behind the Windows desktop icons (`Progman`/`WorkerW` on Windows 10 & Windows 11 <= 23H2, and layered `Progman` child Z-order on Windows 11 24H2+), supports multi-monitor DPI scaling and hotplug, detects fullscreen occlusion when `--pause-on-fullscreen` is set, and restores your static desktop wallpaper cleanly on shutdown.

### Start & Control

```powershell
# Launch cyclpaper-windows.exe detached in the background
.\target\release\cyclpaper.exe daemon --pack examples\canvascycle\jungle_waterfall_clear --pause-on-fullscreen

# Or run attached to the terminal for live diagnostics
.\target\release\cyclpaper.exe daemon --foreground --verbose --pack examples\canvascycle\jungle_waterfall_clear

# Control it at runtime (identical commands to Linux)
.\target\release\cyclpaper.exe status
.\target\release\cyclpaper.exe apply --variant dusk --transition 4s
.\target\release\cyclpaper.exe clock --watch 60000
.\target\release\cyclpaper.exe stop
```

On Windows, default paths are:

- **Config file:** `%APPDATA%\cyclpaper\config.json` (overridable via `--config` or `XDG_CONFIG_HOME`)
- **IPC socket:** `%LOCALAPPDATA%\cyclpaper\cyclpaper.sock` (overridable via `--socket` or `XDG_RUNTIME_DIR`)

For automatic startup at login on Linux (`systemd --user`, compositor autostart, KDE) and Windows (Task Scheduler, Startup folder), see [Startup & Autostart](autostart.md).

---

## 6. Troubleshooting

- **`cyclpaper kde` does not appear in `cyclpaper --help`:** `cyclpaper-kde` only activates when `XDG_CURRENT_DESKTOP` contains `KDE` or `KDE_FULL_SESSION` is set. Make sure `cyclpaper-kde` is in the same directory as `cyclpaper` (or on `$PATH` / `CYCLPAPER_PLUGIN_PATH`). You can inspect inactive plugins with `CYCLPAPER_SHOW_ALL_PLUGINS=1 cyclpaper --help`.
- **Connection refused on `cyclpaper status`:** Verify the daemon (or Plasma wallpaper plugin) is running and check the socket path with `--verbose`. Default socket is `$XDG_RUNTIME_DIR/cyclpaper.sock`.
- **Invalid scene or pack errors:** Run `cycl validate --check-images --strict <PATH>` to get a complete diagnostic report of all errors and warnings.
