# Agent & Contributor Guidelines

## Scripts

- **Only Python 3 is allowed for repository scripts** (use `#!/usr/bin/env python3` and the Python standard library only; do not add `.sh` / bash scripts).

## Architecture & Code Standards

- **Platform boundaries:** Keep OS, windowing, and compositor specifics strictly at the crate boundary (`cyclpaper-wayland`, `cyclpaper-kde`, `cyclpaper-windows`, future platform crates) — never behind `#[cfg]` branches inside `cycl-core` or `cyclpaper`.
- **Strict lints:** Workspace enforces `warnings = "deny"`, `clippy::all = "deny"`, and `unsafe_code = "forbid"` (overridden only in `cyclpaper-kde` for the C-ABI boundary and `cyclpaper-windows` for the Win32 FFI boundary).
- **Verification:** Run `cargo test --workspace` and `cargo clippy --workspace --all-targets` before committing.

## Documentation & GitHub Wiki

- `README.md`, `CLI.md`, `TODO.md`, and `docs/` are the single source of truth for documentation.
- Do not edit the GitHub Wiki manually; pushes to `main` automatically sync docs to the Wiki via `.github/workflows/sync-wiki.yml` and `scripts/sync-wiki.py`.
