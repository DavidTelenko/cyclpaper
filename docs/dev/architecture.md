# Architecture & Internals

This document describes the **cyclpaper** workspace structure, platform boundaries, rendering pipeline, security invariants, and developer workflow.

---

## 1. Workspace & Platform Boundaries

Platform and compositor specifics are kept strictly at the **crate boundary** — never behind `#[cfg]` branches inside `cycl-core` or `cyclpaper`.

```mermaid
flowchart TD
    cycl["cycl (Authoring CLI)"] --> core["cycl-core (Pure Engine)"]
    cyclpaper["cyclpaper (IPC Controller CLI)"] --> ipc["cycl-ipc (Protocol + DaemonEngine)"]
    cyclpaper --> core
    ipc --> core
    wayland["cyclpaper-wayland (Wayland Layer-Shell Host)"] --> ipc
    wayland --> core
    kde["cyclpaper-kde (C-ABI Host + Qt6/QML + CLI Plugin)"] --> ipc
    kde --> core
    windows["cyclpaper-windows (Win32 Desktop Host)"] --> ipc
    windows --> core
```

| Crate | Responsibilities | Non-Responsibilities |
| --- | --- | --- |
| `cycl-core` | Manifest/pack models, indexed PNG codec (`PLTE`/`tRNS`), `Animator`, `PackPlayer`, `Renderer`, `blit_cover_argb32`, `Store` (dir & in-memory ZIP), validator, archive builder, clock scheduling, JSON Schema generation | No OS windowing, no Wayland/KDE/Windows APIs, no sockets/IPC |
| `cycl-ipc` | Versioned wire protocol (`Request`/`Response`), cross-platform `AF_UNIX` transport (`IpcListener`, `send`), reusable `DaemonEngine`, `WallpaperHost` trait, `PluginMeta` contract, platform host helpers | No compositor or GUI toolkits |
| `cycl` | Thin authoring CLI (`play`, `transform`, `render`, `pack`, `validate`) using `winit` + `softbuffer` for `play` | No daemon or IPC code |
| `cyclpaper` | IPC client CLI + config loader + dynamic `cyclpaper-<name>` plugin discovery/dispatch | No Wayland, KDE, Windows, or rendering crates |
| `cyclpaper-wayland` | `smithay-client-toolkit` (`wlr-layer-shell` + `wl_shm`) multi-output wallpaper daemon wrapping `DaemonEngine` + `IpcListener` | No CLI subcommand parsing beyond host startup flags |
| `cyclpaper-kde` | `cdylib` C-ABI host (`libcyclpaper_kde.so`, `include/cyclpaper_kde.h`), Qt6/QML `QQuickItem` (`org.cyclpaper.kde`), Plasma 6 wallpaper package (`org.cyclpaper.wallpaper`), and `cyclpaper-kde` plugin CLI | Does not depend on `wlr-layer-shell` |
| `cyclpaper-windows` | Windows 10/11 (`Progman`/`WorkerW` + per-monitor top-down 32bpp DIBs) wallpaper daemon wrapping `DaemonEngine` + `IpcListener` | No CLI subcommand parsing beyond host startup flags |

Workspace-wide lints in root [Cargo.toml](../../Cargo.toml):

- `warnings = "deny"`
- `unsafe_code = "forbid"` (overridden only in `crates/cyclpaper-kde` for the C-ABI boundary and `crates/cyclpaper-windows` for the Win32 FFI boundary)
- `clippy::all = "deny"`

---

## 2. Core Rendering Pipeline (`cycl-core`)

1. **Loading (`store`, `loader`, `image`)**
   - `Store` abstracts directory trees (`DirStore`) and in-memory `.cycl` ZIP archives (`MemStore`) behind normalized relative paths.
   - `Bundle::load` checks for `pack.json` first, falling back to `manifest.json`.
   - `IndexedImage` decodes indexed PNGs (color type 3, unpacking 1/2/4-bit indices to `Vec<u8>`), preserving `PLTE` and `tRNS` alpha entries.

2. **Palette Animation (`animator`)**
   - `Animator` maintains per-cycle floating-point accumulators and computes a 256-entry RGBA LUT per tick.
   - Supports `Forward`, `Reverse`, and `Pingpong` cycle modes, plus `BlendMode::Standard` (stepped rotation) and `BlendMode::Blend` (Canvas Cycle `BlendShift` fractional interpolation).
   - Cycles with `rate_hz == 0.0` are treated as static and excluded from the animated index set.

3. **Variant Crossfading (`blend::PackPlayer`)**
   - Manages single scenes and multi-variant packs with eased transitions (`linear`, `smoothstep`, `ease_in`, `ease_out`, `ease_in_out`) and optional `preserve_cycle_phase`.
   - **Fast path (palette-space):** When source and target variants share identical pixel indices (e.g. pack-level `scene.png` with per-variant `palette` overrides), palettes are interpolated directly before LUT expansion.
   - **Fallback (pixel-space):** When pixel layouts differ, both frames are rendered and alpha-blended per pixel.

4. **Incremental Pixel Expansion (`render::Renderer`)**
   - Precomputes contiguous runs of pixels whose palette index belongs to an active cycle.
   - On the first frame (or after a full invalidation), all pixels are expanded through the packed `u32` LUT (`PixelFormat::Rgba8` or `PixelFormat::Argb32`).
   - On subsequent frames, only pixels inside animated runs are rewritten — keeping 1080p CPU frame times well under 1 ms (> 1000 fps).

5. **Wall-Clock Scheduling (`schedule`)**
   - `schedule::resolve` maps a `ClockTime` (`HH:MM[:SS]`) against `schedule_hints.clock` (handling midnight wrap-around) to produce a `ResolvedPlan` with the active variant, previous boundary, next variant, next boundary, and seconds remaining.

---

## 3. Security & Validation Invariants

- **Path traversal defense:** `store::normalize_rel` rejects absolute paths, Windows drive prefixes, empty/`.`/`..` escapes, and NUL bytes.
- **Symlink escape defense:** `DirStore` canonicalizes resolved paths and verifies they remain under the canonical bundle root.
- **In-memory archive inspection:** `MemStore` reads `.cycl` ZIP archives directly into memory without extracting untrusted entries to disk; any unsafe entry name fails validation immediately.
- **Strict deserialization:** Manifests and config files use `#[serde(deny_unknown_fields)]` and enforce `version: 1` so typos or breaking alpha changes fail loudly instead of silently mis-decoding.
- **Checked-in schema parity:** `cycl_core::schema::tests::checked_in_schemas_are_current` ensures `schemas/color-cycle-manifest-v1.json` and `schemas/color-cycle-pack-v1.json` stay in sync with the Rust structs.

---

## 4. Development Workflow

### Running Tests & Lints

```sh
# Run all unit and integration tests across the workspace
cargo test --workspace

# Run clippy with workspace-wide deny rules
cargo clippy --workspace --all-targets
```

### Benchmarks

Frame throughput benchmarks live in [crates/cycl-core/benches/frame.rs](../../crates/cycl-core/benches/frame.rs) (testing 640×480 and 1920×1080 in both `Standard` and `Blend` modes):

```sh
cargo bench -p cycl-core --bench frame
```

### Updating JSON Schemas

If you modify `CycleManifest` or `PackManifest` in `cycl-core`, regenerate the checked-in schemas in `schemas/` and verify `cargo test -p cycl-core schema` passes.

### Working on `cyclpaper-kde`

`crates/cyclpaper-kde/src/main.rs` embeds the C header, `CMakeLists.txt`, C++ `QQuickItem`, and Plasma QML package at compile time via `include_str!`. After editing files under `crates/cyclpaper-kde/plasma/` or `include/`, rebuild `cyclpaper-kde` (`cargo build --release -p cyclpaper-kde`) and re-run `cyclpaper kde install` (or pass `--source-dir crates/cyclpaper-kde` while iterating).
