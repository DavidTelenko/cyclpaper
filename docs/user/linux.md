# Linux Guide

This guide covers installing **cyclpaper** on Linux, running animated color-cycling wallpapers on **Wayland** (`wlr-layer-shell` compositors) and **KDE Plasma 6** (Wayland & X11), and configuring automatic startup at login.

---

## 1. Installation

Building from source requires Rust **1.90+** (Edition 2024) and ensures `~/.cargo/bin` is on your `$PATH`.

```sh
git clone https://github.com/davidtelenko/cyclpaper.git
cd cyclpaper

# Install the controller CLI (required) and authoring/preview CLI (optional)
cargo install --path crates/cyclpaper
cargo install --path crates/cycl
```

Then install the wallpaper host matching your desktop environment:

- **Wayland (`wlr-layer-shell` — Sway, Hyprland, Niri, River, Wayfire, etc.):**
  ```sh
  cargo install --path crates/cyclpaper-wayland
  ```
- **KDE Plasma 6 (Wayland & X11):**
  ```sh
  cargo install --path crates/cyclpaper-kde
  cargo build --release -p cyclpaper-kde   # builds libcyclpaper_kde.so (not installed by cargo install)
  ```

`cargo install` places `cyclpaper` and its host/plugin binaries side-by-side in `~/.cargo/bin` so `cyclpaper` discovers them automatically.

---

## 2. Configuration (`config.json`)

Create `$XDG_CONFIG_HOME/cyclpaper/config.json` (defaults to `~/.config/cyclpaper/config.json`) so manual starts and autostart services do not need to hardcode pack paths or flags:

```json
{
  "pack": "/home/you/.local/share/cyclpaper/packs/jungle_waterfall_clear",
  "variant": "day",
  "fps_cap": 60,
  "pause_on_fullscreen": true
}
```

- All fields are optional (`socket`, `pack`, `scene`, `variant`, `fps_cap`, `pause_on_fullscreen`); CLI flags always override `config.json`.
- Default IPC socket path: `$XDG_RUNTIME_DIR/cyclpaper.sock` (overridable via `--socket` or `"socket"`).

See [CLI Reference](../../CLI.md#configuration-file--environment-variables) for all keys and environment variables.

---

## 3. Wayland (`wlr-layer-shell`)

Works on compositors supporting `zwlr_layer_shell_v1` (Sway, Hyprland, River, Niri, Wayfire, etc.).

### Manual Start & Runtime Control

```sh
# Start detached in the background (reads config.json automatically)
cyclpaper daemon

# Or pass a pack directly without config.json
cyclpaper daemon --pack examples/canvascycle/jungle_waterfall_clear --pause-on-fullscreen

# Or stay attached to the terminal with live diagnostics
cyclpaper daemon --foreground --verbose
```

Control playback at runtime over the IPC socket:

```sh
# Inspect PID, active pack, variant, override state, and next scheduled boundary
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

### Autostart: `systemd --user` Service (Recommended)

An example unit is provided at [examples/systemd/cyclpaper.service](../../examples/systemd/cyclpaper.service). Install and enable it for your user session:

```sh
mkdir -p ~/.config/systemd/user
cat > ~/.config/systemd/user/cyclpaper.service <<'EOF'
[Unit]
Description=Cycle Paper Wallpaper Daemon
PartOf=graphical-session.target
After=graphical-session.target

[Service]
Type=simple
ExecStart=%h/.cargo/bin/cyclpaper daemon --foreground
ExecReload=%h/.cargo/bin/cyclpaper reload --hot
Restart=on-failure
RestartSec=2

[Install]
WantedBy=graphical-session.target
EOF

systemctl --user daemon-reload
systemctl --user enable --now cyclpaper.service
```

To keep time-of-day packs synced automatically (including after suspend/resume or timezone changes), enable a companion clock watcher service:

```sh
cat > ~/.config/systemd/user/cyclpaper-clock.service <<'EOF'
[Unit]
Description=Cycle Paper Wall-Clock Sync
PartOf=cyclpaper.service
After=cyclpaper.service

[Service]
Type=simple
ExecStart=%h/.cargo/bin/cyclpaper clock --watch 60000
Restart=on-failure
RestartSec=5

[Install]
WantedBy=graphical-session.target
EOF

systemctl --user daemon-reload
systemctl --user enable --now cyclpaper-clock.service
```

Check service health and logs:

```sh
systemctl --user status cyclpaper.service
journalctl --user -u cyclpaper.service -f
```

### Autostart: Compositor Config

If your compositor does not use `systemd --user`, launch the daemon from your compositor configuration (ensure `~/.cargo/bin` is in your session `$PATH`):

- **Sway** (`~/.config/sway/config`):
  ```text
  exec cyclpaper daemon
  ```
- **Hyprland** (`~/.config/hypr/hyprland.conf`):
  ```text
  exec-once = cyclpaper daemon
  ```
- **Niri** (`~/.config/niri/config.kdl`):
  ```kdl
  spawn-at-startup "cyclpaper" "daemon"
  ```
- **River** (`~/.config/river/init`):
  ```sh
  cyclpaper daemon &
  ```

---

## 4. KDE Plasma 6 (Wayland & X11)

Because KWin does not expose `wlr-layer-shell` to external wallpaper clients, **cyclpaper** ships a native Plasma 6 wallpaper plugin (`cyclpaper-kde`) that renders directly inside `plasmashell` and speaks the exact same `cycl-ipc` protocol.

### Build Dependencies (Qt6 + CMake)

Install the Qt6 development packages for your distribution:

- **Debian / Ubuntu / KDE neon:** `sudo apt install cmake g++ qt6-base-dev qt6-declarative-dev`
- **Arch Linux:** `sudo pacman -S cmake qt6-base qt6-declarative`
- **Fedora:** `sudo dnf install cmake gcc-c++ qt6-qtbase-devel qt6-qtdeclarative-devel`

### Install the Plasma Plugin

Inside a KDE Plasma session, `cyclpaper` automatically detects `cyclpaper-kde` and exposes the `cyclpaper kde` subcommand. From the repository root (so `cyclpaper kde install` finds `target/release/libcyclpaper_kde.so`):

```sh
# Install the CLI binaries and build the native shared library
cargo install --path crates/cyclpaper
cargo install --path crates/cyclpaper-kde
cargo build --release -p cyclpaper-kde

# Build and install the Qt6/QML module + Plasma 6 wallpaper package
cyclpaper kde install
```

> **Note:** Installing the QML module into the system Qt6 QML directory may prompt for `sudo`. To install purely into your home directory without `sudo`, pass `--user` and export `QML_IMPORT_PATH=$HOME/.local/lib/qt6/qml` in `~/.config/environment.d/cyclpaper.conf`.

Verify the installation and restart `plasmashell`:

```sh
cyclpaper kde status
systemctl --user restart plasma-plasmashell
```

Right-click your desktop → **Desktop and Wallpaper** → select **Cycle Paper** as the wallpaper type, and choose your scene, pack directory, or `.cycl` archive.

### Autostart & Runtime Control on KDE Plasma 6

You do **not** run `cyclpaper daemon` on KDE Plasma. Once **Cycle Paper** is selected in **Desktop and Wallpaper** settings, `plasmashell` starts and manages the wallpaper worker automatically at every login and listens on `$XDG_RUNTIME_DIR/cyclpaper.sock` (on multi-monitor setups, the primary instance binds the IPC socket and secondary monitors render independently).

All standard controller commands work identically:

```sh
cyclpaper status
cyclpaper apply --variant dusk --transition 4s
cyclpaper clock --watch 60000
cyclpaper reload --hot
```

For automatic time-of-day switching on KDE Plasma 6, you can enable the `cyclpaper-clock.service` unit from Section 3 with `PartOf=plasma-plasmashell.service` and `After=plasma-plasmashell.service`.

To remove the plugin later:

```sh
cyclpaper kde uninstall
```

---

## 5. Troubleshooting

- **`cyclpaper kde` does not appear in `cyclpaper --help`:** `cyclpaper-kde` only activates when `XDG_CURRENT_DESKTOP` contains `KDE` or `KDE_FULL_SESSION` is set. Make sure `cyclpaper-kde` is in the same directory as `cyclpaper` (e.g. `~/.cargo/bin`) or on `$PATH` / `CYCLPAPER_PLUGIN_PATH`. Inspect inactive plugins with `CYCLPAPER_SHOW_ALL_PLUGINS=1 cyclpaper --help`.
- **`libcyclpaper_kde.so` not found during `cyclpaper kde install`:** Run `cargo build --release -p cyclpaper-kde` in the repository root first, and run `cyclpaper kde install` from that directory (or pass `--lib-dir /path/to/target/release`).
- **Daemon exits immediately on startup:** Run `cyclpaper daemon --foreground --verbose` to see the exact error (commonly a typo in `config.json`, a missing pack path, or `cyclpaper-wayland` not installed alongside `cyclpaper`).
- **Connection refused on `cyclpaper status`:** Verify the daemon (or Plasma wallpaper plugin) is running and check the socket path with `--verbose` (default: `$XDG_RUNTIME_DIR/cyclpaper.sock`).
- **`IPC socket is already in use`:** Another wallpaper worker is already running. Check `cyclpaper status` or stop it first with `cyclpaper stop`.
