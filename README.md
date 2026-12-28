# cyclpaper

Color-cycling (palette-animation) wallpapers: indexed-PNG scenes whose palettes rotate over time, in the style of Canvas Cycle.

In the window, hover to reveal the settings cogwheel (time-of-day slider, variant switcher, play/pause, cycle & variant blend toggles), or use Space to pause, B to toggle cycle blend, V to toggle variant blend, Left/Right to switch variants, and Esc or Q to quit.

## Layout

- `crates/cycl-core` — state machine, indexed PNG decoder, palette rotation/blending.
- `crates/cycl` — CLI to play, transform, render, pack and validate scenes.
- `schemas/` — JSON Schemas for manifests and packs.
- `examples/canvascycle` — scenes converted from Canvas Cycle (`fetch-canvascycle.sh` downloads the sources).

## Build

```sh
cargo build --release
cargo run -p cycl -- --help
```

See [CLI.md](CLI.md) for the full command reference (including planned daemon crates) and [TODO.md](TODO.md) for status.

## License

MIT OR Apache-2.0
