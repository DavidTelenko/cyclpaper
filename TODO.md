# Roadmap & TODO

This file tracks remaining work for **cyclpaper**. For current usage, format specifications, and architecture, see:

- [README.md](README.md) — project overview and quick start
- [CLI.md](CLI.md) — full CLI reference (`cycl`, `cyclpaper`, plugins)
- [docs/user/getting-started.md](docs/user/getting-started.md) — installing with Cargo and previewing example scenes
- [docs/user/linux.md](docs/user/linux.md) — Linux setup and autostart (Wayland, KDE Plasma 6, `systemd --user`)
- [docs/user/windows.md](docs/user/windows.md) — Windows 10/11 setup and autostart (Task Scheduler, Startup folder)
- [docs/user/authoring-scenes.md](docs/user/authoring-scenes.md) — scene/pack format, conversion, validation, packaging
- [docs/dev/architecture.md](docs/dev/architecture.md) — workspace architecture, rendering pipeline, invariants
- [docs/dev/extending.md](docs/dev/extending.md) — IPC protocol, writing hosts and CLI plugins

---

## Completed

- [x] `cycl-core`: indexed PNG (`PLTE`/`tRNS`) codec, palette rotation (`forward`/`reverse`/`pingpong`, `standard` & `blend`), variant crossfading (`PackPlayer` with palette-space fast path and pixel-space fallback), incremental animated-run `Renderer`, clock scheduling (`ResolvedPlan`), in-memory `.cycl` archive reader/builder with path-traversal and symlink-escape protection, structural validator, JSON Schemas (`schemas/`), and Criterion frame benchmarks.
- [x] `cycl`: `play` (interactive window + overlay UI + keyboard shortcuts), `transform` (`canvascycle` & `worlds` with `--remap`), `render` (APNG), `pack` (including nested `.cycl` flattening), and `validate` (`--strict`, `--check-images`).
- [x] `cycl-ipc`: versioned newline-delimited JSON wire protocol over `AF_UNIX`, `DaemonEngine`, `WallpaperHost` trait, and `PluginMeta` dynamic plugin contract.
- [x] `cyclpaper`: IPC controller CLI (`daemon`, `apply`, `set`, `clock`, `status`, `reload`, `stop`), `$XDG_CONFIG_HOME/cyclpaper/config.json`, and dynamic `cyclpaper-<name>` plugin discovery.
- [x] `cyclpaper-wayland`: Linux `wlr-layer-shell` + `wl_shm` multi-output wallpaper daemon host and example `systemd --user` unit (`examples/systemd/cyclpaper.service`).
- [x] `cyclpaper-kde`: native KDE Plasma 6 wallpaper plugin (`libcyclpaper_kde.so`, Qt6/QML `org.cyclpaper.kde` with window visibility/occlusion tracking and optional Qt6 C++ regression tests, `org.cyclpaper.wallpaper` Plasma package + configuration UI) and `cyclpaper kde install|uninstall|status` plugin CLI.
- [x] `cyclpaper-windows`: Windows 10/11 desktop wallpaper host (`Progman`/`WorkerW` + Windows 11 24H2+ `RaisedDesktop` support, per-monitor DIB blitting, fullscreen occlusion detection, and cross-platform `cyclpaper daemon` + `AF_UNIX` IPC).
- [x] Tooling, docs & CI: Python 3 Canvas Cycle & Worlds fetch/convert script (`examples/fetch-canvascycle.py`), user & developer guides (`docs/`), GitHub Actions CI (`.github/workflows/ci.yml`: `rustfmt`, `clippy`, workspace & doc tests, `cargo doc`), and automated GitHub Wiki sync (`.github/workflows/sync-wiki.yml` + `scripts/sync-wiki.py`).

---

## Planned / Open

### Authoring & Formats (`cycl`)

- [ ] **IFF/LBM input for `cycl transform`**: parse classic Deluxe Paint / Amiga `ILBM` (`CRNG`, `CCRT`, `DRNG`) files directly into indexed PNG + `manifest.json`.
- [ ] **WebM output for `cycl render`**: support `--format webm` alongside APNG.
- [ ] **Schema v1 stabilization**: finalize `$id` URLs in `schemas/` before dropping alpha status (keep `version: 1` during alpha iteration and rely on `cycl validate` for strict structural checks).

### Wallpaper Hosts

- [ ] **GPU LUT / shader presentation (`cyclpaper-wayland`)**: optional GPU-backed palette lookup to reduce CPU/memory bandwidth on high-DPI multi-monitor setups while keeping `wl_shm` as a fallback.
- [ ] **Multi-monitor IPC synchronization (`cyclpaper-kde`)**: broadcast IPC commands (`apply`, `clock`, `set`, `reload`) across all Plasma outputs instead of only the primary instance owning the socket.
- [ ] **Resume / timezone-change hooks**: ship an example `systemd` timer and sleep/resume trigger pairing with `cyclpaper clock` for automatic wall-clock resync.

### CI & Testing

- [ ] **KDE Plasma Qt6 C++ tests in CI**: run `cyclpaper-kde`'s optional `CYCLPAPER_BUILD_TESTS` CTest suite in GitHub Actions alongside the Rust workspace checks.
