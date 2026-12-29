# Extending cyclpaper

This guide covers:

1. The `cycl-ipc` wire protocol
2. Building a new wallpaper host (e.g. Windows or another compositor/DE)
3. Writing a dynamic `cyclpaper-<name>` CLI subcommand plugin

---

## 1. `cycl-ipc` Wire Protocol

Communication between `cyclpaper` and any wallpaper host uses **newline-delimited JSON** over a Unix domain socket (default: `$XDG_RUNTIME_DIR/cyclpaper.sock`, max line size `1 MiB`).

Every message is wrapped in a versioned envelope (`PROTOCOL_VERSION = 1`) so client/host drift fails loudly:

```json
{"version":1,"request":{"cmd":"status"}}
```

```json
{"version":1,"response":{"status":"ok","status_info":{...}}}
```

### Requests (`Request`)

Tagged with `"cmd"` (`snake_case`):

| `cmd` | Fields | Description |
| --- | --- | --- |
| `apply` | `path?`, `variant?`, `transition_ms?`, `sticky` (bool), `ttl_ms?` | Load a new pack/scene and/or switch variant with optional transition and override policy |
| `set` | `frame?`, `phase?`, `step?`, `speed?`, `blend?`, `pause?` | Pin playback position/parameters and engage `manual_set` override (`frame` → `phase` → `step` order) |
| `clock_tick` | `time?`, `transition_ms?`, `force` (bool) | Evaluate `schedule_hints.clock` (using `time` or local wall clock) and switch variant if needed |
| `status` | *(none)* | Return current `StatusSnapshot` |
| `reload` | `hot` (bool) | Re-read manifests/PNGs from disk; if `hot`, preserve cycle phase counters |
| `stop` | *(none)* | Request graceful daemon shutdown |

### Responses (`Response`)

Tagged with `"status"` (`snake_case`):

- `{"status": "ok", "status_info": <StatusSnapshot>}`
- `{"status": "stopping"}`
- `{"status": "err", "message": "<reason>"}`

`StatusSnapshot` includes `pid`, `socket`, `path`, `title`, `kind`, `variant`, `available_variants`, `override_state` (`none` | `sticky` | `manual_set` | `{"mode":"ttl","remaining_ms":...}`), `speed`, `blend`, `variant_blend`, `paused`, `phase`, `fps_cap`, `transitioning`, and `next_schedule` (`variant`, `at`, `secs_until`).

See [crates/cycl-ipc/src/protocol.rs](../../crates/cycl-ipc/src/protocol.rs) for the authoritative Rust definitions.

---

## 2. Building a New Wallpaper Host

To add support for another platform or desktop environment (such as macOS or another Wayland/X11 compositor), create a dedicated workspace crate (following `crates/cyclpaper-wayland` and `crates/cyclpaper-windows`) that depends on `cycl-core` and `cycl-ipc`.

### Using `DaemonEngine` + `IpcListener`

`cycl-ipc` already implements the full playback state machine, override handling, hot-reload, and RPC dispatch in `DaemonEngine`:

1. Construct a `DaemonEngine::new(DaemonConfig { .. })` with your target `PixelFormat` (`PixelFormat::Rgba8` or `PixelFormat::Argb32`).
2. Bind an `IpcListener::bind(&socket_path, on_wake)` and forward incoming `Request`s to `engine.handle(req)` via `listener.drain(&mut engine)`.
3. On each frame tick:
   - Call `engine.advance(dt_secs)` and `engine.render()` to get the packed pixel buffer + dimensions.
   - Blit/upload the buffer to your platform surface (e.g. `wl_shm` in `cyclpaper-wayland`, top-down 32bpp DIBs in `cyclpaper-windows`, or Qt `QSGTexture` in `cyclpaper-kde`; `cycl_core::render::blit_cover_argb32` provides shared aspect-fill cover scaling).
4. Respect `engine.fps_cap()`, `engine.is_paused()`, and `engine.should_stop()` in your event loop.

### Exposing a C ABI (like `cyclpaper-kde`)

When the host environment is C/C++/Swift/Objective-C (such as KDE Plasma's `QQuickItem`), wrap `DaemonEngine` + `IpcListener` in an opaque Rust `cdylib` struct. See [crates/cyclpaper-kde/include/cyclpaper_kde.h](../../crates/cyclpaper-kde/include/cyclpaper_kde.h) and [crates/cyclpaper-kde/src/ffi.rs](../../crates/cyclpaper-kde/src/ffi.rs) for a minimal, zero-copy frame pointer pattern.

---

## 3. Writing a Dynamic CLI Subcommand Plugin (`cyclpaper-<name>`)

Platform-specific setup or management commands (like `cyclpaper kde install`) should **not** be compiled into `cyclpaper`. Instead, ship an executable named `cyclpaper-<name>` (lowercase ASCII letters, digits, `-`, or `_`).

### Discovery Contract

When `cyclpaper` starts, it scans:

1. Directories in `CYCLPAPER_PLUGIN_PATH` (colon-separated)
2. The directory containing the `cyclpaper` executable
3. `$PATH`

For each executable matching `cyclpaper-<name>`, `cyclpaper` runs:

```sh
cyclpaper-<name> --cyclpaper-plugin-meta
```

The plugin must exit `0` and print a single JSON object matching `cycl_ipc::PluginMeta` on `stdout`:

```json
{
  "name": "kde",
  "about": "Manage the native KDE Plasma 6 wallpaper plugin",
  "active": true
}
```

- `name`: subcommand registered under `cyclpaper <name>` (cannot collide with built-in subcommands: `daemon`, `apply`, `set`, `clock`, `status`, `reload`, `stop`, `help`).
- `about`: one-line help text shown in `cyclpaper --help`.
- `active`: return `true` only when the plugin applies to the current desktop/OS environment (users and CI can override this with `CYCLPAPER_SHOW_ALL_PLUGINS=1`).

### Execution & Forwarded Environment

When the user invokes `cyclpaper <name> [ARGS...]`, `cyclpaper` executes `cyclpaper-<name> [ARGS...]` and forwards global CLI context via environment variables defined in [crates/cycl-ipc/src/plugin.rs](../../crates/cycl-ipc/src/plugin.rs):

| Constant | Environment Variable | Value |
| --- | --- | --- |
| `ENV_JSON` | `CYCLPAPER_JSON` | `"1"` when `--json` is set |
| `ENV_QUIET` | `CYCLPAPER_QUIET` | `"1"` when `--quiet` is set |
| `ENV_VERBOSE` | `CYCLPAPER_VERBOSE` | `"1"` when `--verbose` is set |
| `ENV_SOCKET` | `CYCLPAPER_SOCKET` | Resolved IPC socket path (from `--socket` or `config.json`) |

Use [crates/cyclpaper-kde/src/main.rs](../../crates/cyclpaper-kde/src/main.rs) as a complete reference implementation.
