# Cycle Paper CLI Reference

Workspace layout for **cycle paper**:

- `cycl-core` — pure state machine, indexed PNG decoder (`PLTE`/`tRNS`), CLUT rotation/interpolation (`standard` & `blend`), and `ResolvedPlan` math.
- `cycl-ipc` — shared wire/RPC protocol crate (`Apply`, `Set`, `ClockTick`, `Status`, `Reload`, `Stop`).
- `cycl` — authoring, conversion, validation, packaging, baking, and preview CLI.
- `cyclpaper` — wallpaper daemon controller CLI (IPC client only; no Wayland crates).
- `cyclpaper-wayland` — Linux Wayland (`layer-shell` + GPU LUT) wallpaper host implementing the daemon contract over `cycl-ipc` + `cycl-core`.
- `cyclpaper-kde` — KDE Plasma 6 native wallpaper plugin host (`libcyclpaper_kde.so` + Qt6/QML `Plasma/Wallpaper` package) implementing the same `cycl-ipc` daemon contract directly inside `plasmashell` (Wayland and X11).

> **Alpha note:** Keep `version: 1` in manifests and JSON Schemas during alpha iteration; rely on `cycl validate` structural checks, archive entry/path checks, and magic headers to catch breaking changes loudly.

---

## Global Flags (`cycl` & `cyclpaper`)

| Flag              | Applies To   | Behavior                                                    |
| ----------------- | ------------ | ----------------------------------------------------------- |
| `--json`          | All commands | Emit machine-readable JSON on `stdout`                      |
| `--quiet`         | All commands | Suppress non-error logs                                     |
| `--verbose`       | All commands | Debug logging (IPC frames, file watch, LUT/shader ticks)    |
| `--config <PATH>` | All commands | Override config path (defaults to XDG config / `%APPDATA%`) |

---

## 1. `cycl` (Authoring, Validation & Pipeline CLI)

Offline/local toolkit wrapping `cycl-core`. Does not require a running `cyclpaper` daemon.

### `cycl play`

Opens a native window and renders a standalone `.cycle.json` manifest or a `pack.json` / `.cycl` archive.

```text
cycl play <PATH> [OPTIONS]
  --variant <NAME>           Initial variant when playing a pack/archive
  --speed <FLOAT>            Global rate multiplier [default: 1.0]
  --blend <standard|blend>   Override manifest blend mode
  --fps-cap <INT>            Max presentation FPS [default: 60]
  --fullscreen               Start borderless/fullscreen

```

### `cycl transform`

Converts legacy sources (IFF/LBM `CRNG`/`CCRT`/`DRNG` or `canvascycle`-derived JSON fixtures) into indexed `scene.png` + `manifest.json` (written into `--out`) (or a pack tree).

```text
cycl transform <INPUT> --out <DIR> [OPTIONS]
  --from <auto|canvascycle>      Source parser [default: auto] (IFF/LBM not implemented yet)
  --title <TEXT>                 Manifest title
  --overwrite                    Replace existing output files

```

### `cycl render`

Pre-bakes a cycle or pack variant into a standalone baked format for players without `cycl-core`.

```text
cycl render <PATH> --out <FILE> [OPTIONS]
  --format <apng>            Output container (inferred from ext; webm not implemented yet)
  --variant <NAME>           Pack variant to bake [default: default_variant]
  --duration <DURATION>      Loop duration (e.g. 10s, 500ms)
  --fps <INT>                Output framerate [default: 60]
  --speed <FLOAT>            Cycle speed multiplier [default: 1.0]
  --blend <standard|blend>   Step vs smooth interpolation
  --loop-count <INT>         0 for infinite (where supported) [default: 0]

```

### `cycl pack`

Packages a manifest directory (`pack.json` or `*.cycle.json` + PNGs) into a single `.cycl` (ZIP) archive.

```text
cycl pack <DIR> --out <FILE.cycl> [OPTIONS]
  --compression <store|deflate>  Archive compression mode [default: deflate]
  --include-schema               Bundle schema metadata if present
  --overwrite                    Overwrite existing archive

```

### `cycl validate`

Validates directory packs, standalone manifests, and **in-memory `.cycl` archives** without extracting untrusted paths to disk.

```text
cycl validate <PATH> [OPTIONS]
  --strict                   Fail on overlapping ranges, unused spans, or warnings
  --check-images             Decode PNG headers/PLTE and verify variant image parity

```

Checks enforced:

- Rejects path traversal (`..`, drive prefixes, leading `/`) inside `.cycl` entries.
- Verifies `variants.<name>.image` matches the referenced manifest's `image` path.
- Confirms `default_variant` and `schedule_hints.clock` targets exist in `variants`.
- Ensures every cycle satisfies `start <= end < palette.len()`.

---

## 2. `cyclpaper` (Wallpaper Daemon Controller CLI)

Thin IPC client talking to the active wallpaper host (`cyclpaper-wayland` or the KDE Plasma `cyclpaper-kde` plugin) over `AF_UNIX` (e.g., `$XDG_RUNTIME_DIR/cyclpaper.sock`, newline-delimited JSON using `cycl-ipc` messages).

### `cyclpaper daemon`

Starts the standalone Wayland wallpaper daemon (`cyclpaper-wayland`). Ship an example user unit at `examples/systemd/cyclpaper.service`. On KDE Plasma 6, you do not need to run `cyclpaper daemon`—`plasmashell` hosts `cyclpaper-kde` directly and listens on the same IPC socket, so `apply`, `set`, `clock`, `status`, `reload`, and `stop` work identically.

```text
cyclpaper daemon [OPTIONS]
  --pack <PATH>              Initial pack directory or .cycl archive
  --scene <PATH>             Initial standalone .cycle.json
  --variant <NAME>           Initial variant override
  --socket <PATH>            IPC socket path [default: $XDG_RUNTIME_DIR/cyclpaper.sock]
  --fps-cap <INT>            Max LUT presentation FPS [default: 60]
  --pause-on-fullscreen      Suspend cycling ticks when occluded
  --foreground               Keep attached to terminal (default for systemd)

```

### `cyclpaper apply`

Sends `Apply` over IPC to switch the active pack/scene or variant (daytime, weather, mood).

```text
cyclpaper apply [OPTIONS] [PACK_OR_SCENE]
  --variant <NAME>           Target variant inside active or given pack
  --transition <DURATION>    Crossfade length (e.g. 4s, 500ms) [default: pack default]
  --sticky                   Hold manual override until `apply` or `reload`/reset
  --for <DURATION>           Temporary override TTL before returning to schedule

```

### `cyclpaper set`

Sends `Set` over IPC to pin playback to an explicit position/frame and engages a manual override so background scheduling does not immediately overwrite it.

```text
cyclpaper set [OPTIONS]
  --frame <INT>              Target frame index
  --phase <FLOAT>            Normalized cycle phase in [0.0, 1.0)
  --step <INT>               Relative cycle-step offset
  --speed <FLOAT>            Optional speed multiplier update
  --blend <standard|blend>   Optional blend mode update
  --pause                    Freeze accumulators after applying

```

### `cyclpaper clock`

Sends `ClockTick` (or resolves locally against `schedule_hints.clock` and dispatches `Apply`) to align the wallpaper with the current system clock.

```text
cyclpaper clock [OPTIONS]
  --pack <PATH>              Pack to evaluate (defaults to daemon's active pack)
  --at <ISO8601>             Evaluate against explicit timestamp (testing/dry-run)
  --watch <MS>               Poll/tick interval in milliseconds (e.g. 60000; avoid tight sub-second loops)
  --transition <DURATION>    Crossfade duration on variant change
  --dry-run                  Print resolved variant & plan without sending Apply

```

### `cyclpaper status`

Sends `Status` over IPC and prints active pack/variant, override state, speed, blend mode, socket path, and next scheduled boundary.

```text
cyclpaper status [OPTIONS]
  --socket <PATH>            Override IPC socket path

```

### `cyclpaper reload`

Sends `Reload` over IPC to re-read manifests/PNGs from disk and re-verify palette/range bounds.

```text
cyclpaper reload [OPTIONS]
  --hot                      Preserve active cycle phase counters across reload

```

### `cyclpaper stop`

Sends `Stop` over IPC for graceful daemon shutdown (with optional timeout fallback).

```text
cyclpaper stop [OPTIONS]
  --timeout <DURATION>       Wait before reporting failure [default: 5s]

```

### Dynamic Subcommand Plugins (`cyclpaper <plugin>`)

`cyclpaper` dynamically discovers external `cyclpaper-<name>` plugin binaries (searching `CYCLPAPER_PLUGIN_PATH`, the `cyclpaper` executable directory, and `$PATH`) by probing `--cyclpaper-plugin-meta` (`cycl_ipc::PluginMeta`). Plugins whose `active` field is `true` for the current environment are automatically registered in `cyclpaper --help` and dispatched with global flags forwarded via `CYCLPAPER_*` environment variables.

#### `cyclpaper kde` (provided by `cyclpaper-kde`, active only in KDE Plasma sessions)

```text
cyclpaper kde install [OPTIONS]
  --user                     Install QML plugin to ~/.local/lib/qt6/qml (no sudo)
  --qml-dir <DIR>            Override Qt6 QML plugin install directory
  --lib-dir <DIR>            Override directory containing libcyclpaper_kde.so
  --source-dir <DIR>         Use a local crates/cyclpaper-kde checkout instead of embedded sources
  --no-sudo                  Never invoke sudo

cyclpaper kde uninstall [--user] [--qml-dir <DIR>] [--no-sudo]
cyclpaper kde status    [--qml-dir <DIR>] [--json]

```

---

## Example `systemd --user` Flow (`examples/systemd/cyclpaper.service`)

```ini
[Unit]
Description=Cycle Paper Wayland Wallpaper Daemon
PartOf=graphical-session.target
After=graphical-session.target

[Service]
Type=simple
ExecStart=/usr/local/bin/cyclpaper daemon --foreground --pack %h/.local/share/cyclpaper/packs/jungle_waterfall
ExecReload=/usr/local/bin/cyclpaper reload --hot
Restart=on-failure

[Install]
WantedBy=graphical-session.target

```

Pair with a user timer or `cyclpaper clock --watch 60000` (and re-trigger on resume/TZ changes) to keep variants synced to the clock.
