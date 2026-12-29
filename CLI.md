# Cycle Paper CLI Reference

Complete command reference for the **cyclpaper** binaries:

- `cycl` — offline authoring, conversion, validation, packaging, rendering, and preview CLI.
- `cyclpaper` — wallpaper daemon controller CLI (IPC client + dynamic `cyclpaper-<name>` plugin loader).
- `cyclpaper-wayland` — Linux Wayland (`wlr-layer-shell` + `wl_shm`) wallpaper daemon host.
- `cyclpaper-windows` — Windows 10/11 (`Progman`/`WorkerW` + per-monitor DIB) wallpaper daemon host.
- `cyclpaper-kde` — KDE Plasma 6 native wallpaper plugin CLI (exposed as `cyclpaper kde` inside KDE sessions).

See [Getting Started](docs/user/getting-started.md), the [Linux Guide](docs/user/linux.md), and the [Windows Guide](docs/user/windows.md) for setup walkthroughs, and [Authoring Scenes & Packs](docs/user/authoring-scenes.md) for scene and pack formats.

---

## Global Flags

| Flag              | `cycl` | `cyclpaper` | Behavior                                                                 |
| ----------------- | :----: | :---------: | ------------------------------------------------------------------------ |
| `--json`          |  yes   |     yes     | Emit machine-readable JSON on `stdout`                                   |
| `--quiet`         |  yes   |     yes     | Suppress non-error output (conflicts with `--verbose`)                   |
| `--verbose`       |  yes   |     yes     | Print debug diagnostics on `stderr`                                      |
| `--config <PATH>` |   no   |     yes     | Override config file path (default: `$XDG_CONFIG_HOME/cyclpaper/config.json` or `%APPDATA%\cyclpaper\config.json`) |
| `--socket <PATH>` |   no   |     yes     | Override IPC socket path (default: `$XDG_RUNTIME_DIR/cyclpaper.sock` or `%LOCALAPPDATA%\cyclpaper\cyclpaper.sock`) |

---

## 1. `cycl` — Authoring, Validation & Preview

Offline/local toolkit wrapping `cycl-core`. Does not require a running wallpaper daemon.

### `cycl play`

Opens a native preview window and renders a standalone manifest (`manifest.json` / `*.cycle.json`), pack directory (`pack.json`), or `.cycl` archive.

```text
cycl play <PATH> [OPTIONS]
  --variant <NAME>           Initial variant when playing a pack/archive
  --speed <FLOAT>            Global rate multiplier [default: 1.0]
  --blend <standard|blend>   Override cycle blend mode [default: blend]
  --no-variant-blend         Disable smooth variant blending (enabled by default)
  --fps-cap <INT>            Maximum presentation FPS [default: 60]
  --fullscreen               Start borderless/fullscreen
```

**Interactive controls:** hover the window to reveal the settings cogwheel (time-of-day slider, variant switcher, play/pause, cycle & variant blend toggles). Keyboard shortcuts: `Space` pause/resume, `B` toggle cycle blend, `V` toggle variant blend, `Left`/`Right` switch variants, `Esc` or `Q` quit.

### `cycl produce`

Converts a base artwork image (`PNG`, `JPEG`, or `WebP`) and an aligned semantic color mask into an indexed `scene.png` + `version: 1` `manifest.json` with partitioned, non-overlapping palette ramps per active mask region.

```text
cycl produce --image <PATH> --mask <PATH> --out <DIR> [OPTIONS]
  --config <PATH>            Optional mask-effects.toml (defaults to built-in 6-color semantic table)
  --size <WxH|W>             Output resolution (defaults to aspect-preserving <= 640px wide)
  --strict                   Fail on unmapped mask colors or palette slot overflow
  --preview-ramp <PATH>      Write a debug PNG strip showing PLTE swatches and [start..=end] brackets
  --title <TEXT>             Manifest title
  --blend <standard|blend>   Override emitted manifest blend_mode
  --overwrite                Replace existing output files
```

Masks are always resized with nearest-neighbor sampling and cleaned with a configurable 1-px morphological border pass before snapping. Built-in semantic mask colors: `#000000` (static), `#00A8FF` (`waterfalls`), `#1B3B6F` (`pools`), `#FFF2A6` (`mist`), `#FF6A00` (`fire`), and `#4B0082` (`arcane`).

### `cycl transform`

Converts legacy scene exports (`canvascycle` `*.LBM.json` or `effectgames/worlds` prebuilt caches) into indexed `scene.png` + `manifest.json` (or a multi-variant pack tree).

```text
cycl transform <INPUT> --out <DIR> [OPTIONS]
  --from <auto|canvascycle|worlds>  Source parser [default: auto]
  --title <TEXT>                    Manifest or pack title
  --pack <SLUG>                     Pack identifier slug (worlds packs; defaults to output dir name)
  --remap <INDEX=R,G,B>             Remap a palette index across worlds timeline stops (repeatable)
  --overwrite                       Replace existing output files
```

### `cycl render`

Pre-bakes a scene or pack variant into an animated PNG (APNG) for players without `cycl-core`.

```text
cycl render <PATH> --out <FILE> [OPTIONS]
  --format <apng>            Output container (inferred from extension; webm not yet implemented)
  --variant <NAME>           Pack variant to bake [default: pack's default_variant]
  --duration <DURATION>      Animation length, e.g. 10s, 500ms [default: 10s]
  --fps <INT>                Output framerate [default: 60]
  --speed <FLOAT>            Cycle speed multiplier [default: 1.0]
  --blend <standard|blend>   Override cycle blend mode
  --loop-count <INT>         Number of plays; 0 loops forever [default: 0]
  --overwrite                Replace existing output file
```

### `cycl pack`

Packages a scene or pack directory (`pack.json` or `manifest.json` + PNGs) into a single `.cycl` (ZIP) archive. If a pack directory contains nested `.cycl` files for variants, they are flattened into the output archive.

```text
cycl pack <DIR> --out <FILE.cycl> [OPTIONS]
  --compression <store|deflate>  Archive compression mode [default: deflate]
  --include-schema               Bundle schema metadata if present
  --overwrite                    Replace existing output archive
```

### `cycl validate`

Validates scene manifests, pack directories, and **in-memory `.cycl` archives** without extracting untrusted entries to disk.

```text
cycl validate <PATH> [OPTIONS]
  --strict                   Fail on warnings as well as errors
  --check-images             Fully decode PNGs and verify pixel indices, unused spans, and variant parity
```

Checks enforced:

- Rejects path traversal (`..`, drive prefixes, leading `/`) and symlink escapes.
- Verifies schema version (`1`), required fields, and rejects unknown fields.
- Confirms `default_variant` and all `schedule_hints.clock` targets exist in `variants`.
- Ensures `fps_hint > 0`, `start <= end < palette.len()`, and `rate_hz` is finite and `>= 0`.
- Warns on inactive (`rate_hz == 0`) cycles, duplicate cycle names, overlapping active ranges, and (with `--check-images`) unused palette spans or dimension mismatches across variants.

---

## 2. `cyclpaper` — Wallpaper Daemon Controller

Thin IPC client communicating with the active wallpaper host (`cyclpaper-wayland`, `cyclpaper-windows`, or the KDE Plasma `cyclpaper-kde` plugin) over an `AF_UNIX` domain socket using newline-delimited versioned JSON (`cycl-ipc`).

### `cyclpaper daemon`

Spawns the platform wallpaper host (`cyclpaper-wayland` on Unix, `cyclpaper-windows.exe` on Windows, or the binary in `CYCLPAPER_HOST`). On KDE Plasma 6, you do **not** run `cyclpaper daemon` — `plasmashell` hosts `cyclpaper-kde` directly and listens on the same IPC socket.

```text
cyclpaper daemon [OPTIONS]
  --pack <PATH>              Initial pack directory or .cycl archive (conflicts with --scene)
  --scene <PATH>             Initial standalone scene manifest (conflicts with --pack)
  --variant <NAME>           Initial variant override
  --fps-cap <INT>            Maximum presentation FPS [default: config or 60]
  --pause-on-fullscreen      Suspend cycling ticks when occluded
  --foreground               Keep attached to terminal (useful for systemd, Task Scheduler, or debugging)
```

### `cyclpaper apply`

Switches the active pack/scene or variant with an optional crossfade and override policy.

```text
cyclpaper apply [PATH] [OPTIONS]
  --variant <NAME>           Target variant inside active or given pack
  --transition <DURATION>    Crossfade length, e.g. 4s, 500ms [default: pack default]
  --sticky                   Hold manual override until another apply or reload (conflicts with --for)
  --for <DURATION>           Temporary override TTL before returning to schedule, e.g. 30m, 2h
```

### `cyclpaper set`

Pins playback position or parameters explicitly and engages a `manual_set` override so clock ticks do not immediately overwrite it. At least one option is required.

```text
cyclpaper set [OPTIONS]
  --frame <INT>              Absolute frame index at the active scene's fps_hint
  --phase <FLOAT>            Normalized cycle phase in [0.0, 1.0)
  --step <INT>               Relative cycle-step offset (may be negative)
  --speed <FLOAT>            Speed multiplier update
  --blend <standard|blend>   Cycle blend mode update
  --pause                    Freeze accumulators after applying (conflicts with --resume)
  --resume                   Unfreeze accumulators after applying (conflicts with --pause)
```

When multiple positioning flags are provided together, they are applied in order: `--frame`, then `--phase`, then `--step`.

### `cyclpaper clock`

Aligns the active wallpaper with local wall-clock time using `schedule_hints.clock`.

```text
cyclpaper clock [OPTIONS]
  --pack <PATH>              Pack to evaluate (defaults to daemon's active pack)
  --at <TIME>                Evaluate against explicit time (`HH:MM[:SS]` or ISO-8601)
  --watch <MS>               Poll interval in milliseconds (minimum: 1000; e.g. 60000)
  --transition <DURATION>    Crossfade duration on variant change
  --dry-run                  Print resolved variant and next boundary without sending IPC
```

In `--watch` mode, each tick re-evaluates current local wall time so suspend/resume cycles and timezone changes snap immediately to the right variant.

### `cyclpaper status`

Queries the running host and prints PID, socket path, active pack/scene, variant, override state, playback parameters, and next scheduled boundary.

```text
cyclpaper status [--socket <PATH>] [--json]
```

### `cyclpaper reload`

Re-reads manifests and PNGs from disk and re-verifies palette/range bounds.

```text
cyclpaper reload [OPTIONS]
  --hot                      Preserve active cycle phase counters across reload
```

### `cyclpaper stop`

Requests graceful shutdown of the running daemon and waits for the socket to close.

```text
cyclpaper stop [OPTIONS]
  --timeout <DURATION>       Wait duration before reporting failure [default: 5s]
```

---

## 3. Dynamic Subcommand Plugins (`cyclpaper <plugin>`)

`cyclpaper` discovers external `cyclpaper-<name>` executables across `CYCLPAPER_PLUGIN_PATH`, the `cyclpaper` executable's directory, and `$PATH` by probing `<binary> --cyclpaper-plugin-meta`. Plugins reporting `"active": true` are registered automatically in `cyclpaper --help`, and global flags are forwarded via `CYCLPAPER_JSON`, `CYCLPAPER_QUIET`, `CYCLPAPER_VERBOSE`, and `CYCLPAPER_SOCKET`. Set `CYCLPAPER_SHOW_ALL_PLUGINS=1` to expose inactive plugins (e.g. for testing or inspection).

### `cyclpaper kde` (`cyclpaper-kde`)

Active automatically inside KDE Plasma sessions (`XDG_CURRENT_DESKTOP` contains `KDE` or `KDE_FULL_SESSION` is set).

```text
cyclpaper kde install [OPTIONS]
  --user                     Install QML plugin to ~/.local/lib/qt6/qml (no sudo)
  --qml-dir <DIR>            Override Qt6 QML plugin install directory
  --lib-dir <DIR>            Directory containing libcyclpaper_kde.so
  --source-dir <DIR>         Use a local crates/cyclpaper-kde checkout instead of embedded sources
  --package-dir <DIR>        Install only the Plasma wallpaper package into DIR (skips CMake/Qt6 build)
  --no-sudo                  Never invoke sudo

cyclpaper kde uninstall [OPTIONS]
  --user                     Uninstall from ~/.local/lib/qt6/qml
  --qml-dir <DIR>            Override Qt6 QML plugin directory
  --package-dir <DIR>        Override Plasma wallpaper package directory
  --no-sudo                  Never invoke sudo

cyclpaper kde status [OPTIONS]
  --qml-dir <DIR>            Override Qt6 QML plugin directory to check
  --package-dir <DIR>        Override Plasma wallpaper package directory to check
```

---

## 4. Direct Host Invocation (`cyclpaper-wayland` / `cyclpaper-windows`)

Normally launched via `cyclpaper daemon`, but `cyclpaper-wayland` (Linux) and `cyclpaper-windows` (Windows) share identical startup flags and can also be invoked directly:

```text
cyclpaper-wayland | cyclpaper-windows [OPTIONS]
  --pack <PATH>              Initial pack directory or .cycl archive (conflicts with --scene)
  --scene <PATH>             Initial standalone scene manifest (conflicts with --pack)
  --variant <NAME>           Initial variant override
  --socket <PATH>            IPC socket path [default: $XDG_RUNTIME_DIR/cyclpaper.sock or %LOCALAPPDATA%\cyclpaper\cyclpaper.sock]
  --fps-cap <INT>            Maximum presentation FPS [default: 60]
  --pause-on-fullscreen      Suspend ticks when occluded by fullscreen windows
  --quiet                    Suppress non-error logs (conflicts with --verbose)
  --verbose                  Print debug diagnostics on stderr
```

---

## Configuration File & Environment Variables

`cyclpaper` reads an optional JSON configuration file from `$XDG_CONFIG_HOME/cyclpaper/config.json` (or `~/.config/cyclpaper/config.json`, overridable via `--config`):

```json
{
  "socket": "/run/user/1000/cyclpaper.sock",
  "pack": "/home/you/.local/share/cyclpaper/packs/jungle_waterfall_clear",
  "variant": "day",
  "fps_cap": 60,
  "pause_on_fullscreen": true
}
```

All fields are optional; unknown fields are rejected. Valid keys: `socket`, `pack`, `scene`, `variant`, `fps_cap`, `pause_on_fullscreen`.

| Variable                     | Purpose                                                              |
| ---------------------------- | -------------------------------------------------------------------- |
| `CYCLPAPER_HOST`             | Override host binary launched by `cyclpaper daemon`                  |
| `CYCLPAPER_PLUGIN_PATH`      | Colon-separated directories searched for `cyclpaper-*` plugins first |
| `CYCLPAPER_SHOW_ALL_PLUGINS` | Set to `1` or `true` to show inactive plugins in `cyclpaper`         |
| `XDG_RUNTIME_DIR`            | Default directory for `cyclpaper.sock`                               |
| `XDG_CONFIG_HOME`            | Default base directory for `cyclpaper/config.json`                   |
