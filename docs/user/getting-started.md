# Getting Started with cyclpaper

This guide covers installing **cyclpaper** with Cargo, previewing color-cycling scenes locally with `cycl play`, and choosing the right wallpaper guide for your OS.

---

## 1. Prerequisites & Installing

Building from source requires Rust **1.90+** (Edition 2024). Clone the repository and install the crates you need onto your `PATH` (`~/.cargo/bin` on Linux, `%USERPROFILE%\.cargo\bin` on Windows) using `cargo install --path`:

```sh
git clone https://github.com/davidtelenko/cyclpaper.git
cd cyclpaper

# Authoring, conversion, validation, packaging, and preview CLI
cargo install --path crates/cycl

# Wallpaper daemon controller CLI
cargo install --path crates/cyclpaper
```

Then install the desktop wallpaper host for your platform:

| Platform | Command | Next Step |
| --- | --- | --- |
| **Linux Wayland** (`wlr-layer-shell`) | `cargo install --path crates/cyclpaper-wayland` | [Linux Guide](linux.md) |
| **Linux KDE Plasma 6** (Wayland & X11) | `cargo install --path crates/cyclpaper-kde` + `cargo build --release -p cyclpaper-kde` | [Linux Guide (KDE Plasma 6)](linux.md#4-kde-plasma-6-wayland--x11) |
| **Windows 10 & 11** | `cargo install --path crates/cyclpaper-windows` | [Windows Guide](windows.md) |

Because `cargo install` puts `cyclpaper` and its platform host/plugin binaries in the same directory, `cyclpaper` discovers them automatically without extra configuration.

---

## 2. Previewing Scenes Locally (`cycl play`)

Fetch and convert the Canvas Cycle / Worlds demo scenes locally (the artwork itself is not checked into the repository):

```sh
python3 examples/fetch-canvascycle.py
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

You can also pass flags such as `--variant dusk`, `--speed 1.5`, `--fps-cap 60`, `--no-variant-blend`, or `--fullscreen`. See [CLI Reference](../../CLI.md#cycl-play) for all options.

---

## 3. Running as a Desktop Wallpaper

Continue with the guide for your operating system to configure `config.json`, run the wallpaper host, control playback over IPC, and set up automatic startup at login:

- **[Linux Guide](linux.md)** — Wayland (`wlr-layer-shell`), KDE Plasma 6 (Wayland & X11), `systemd --user`, compositor autostart, and Linux troubleshooting.
- **[Windows Guide](windows.md)** — Windows 10 & 11 desktop host (`cyclpaper-windows`), Task Scheduler, Startup folder, and Windows troubleshooting.

---

## 4. Validating & Authoring Scenes

To create your own scenes, multi-variant time-of-day packs, or `.cycl` archives, see [Authoring Scenes & Packs](authoring-scenes.md).

If you hit invalid scene or pack errors, run `cycl validate` for a full diagnostic report:

```sh
cycl validate --check-images --strict <PATH>
```
