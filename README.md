# cyclpaper

Color-cycling (palette-animation) wallpapers: indexed-PNG scenes whose palettes rotate over time, in the style of Canvas Cycle.

In the window, hover to reveal the settings cogwheel (time-of-day slider, variant switcher, play/pause, cycle & variant blend toggles), or use Space to pause, B to toggle cycle blend, V to toggle variant blend, Left/Right to switch variants, and Esc or Q to quit.

## Layout

- `crates/cycl-core` — state machine, indexed PNG decoder, palette rotation/blending.
- `crates/cycl-ipc` — shared IPC wire protocol, Unix socket transport, and daemon playback engine.
- `crates/cycl` — CLI to play, transform, render, pack and validate scenes.
- `crates/cyclpaper` — wallpaper daemon controller CLI (IPC client + dynamic `cyclpaper-<name>` plugin loader).
- `crates/cyclpaper-wayland` — Linux Wayland (`wlr-layer-shell`) wallpaper daemon host.
- `crates/cyclpaper-kde` — KDE Plasma 6 native wallpaper plugin (`libcyclpaper_kde.so`, Qt6/QML Plasma package, and `cyclpaper-kde` plugin CLI providing `cyclpaper kde install|uninstall|status`).
- `schemas/` — JSON Schemas for manifests and packs.
- `examples/canvascycle` — scenes converted from Canvas Cycle (`fetch-canvascycle.sh` downloads the sources).
- `examples/systemd/cyclpaper.service` — example `systemd --user` unit.

## Build

```sh
cargo build --release
cargo run -p cycl -- --help
```

See [CLI.md](CLI.md) for the full command reference (including planned daemon crates) and [TODO.md](TODO.md) for status.

## License

MIT OR Apache-2.0
