//! Dynamic subcommand plugin discovery and execution (`cyclpaper-<name>`).

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result};
use cycl_ipc::{
    ENV_JSON, ENV_QUIET, ENV_SOCKET, ENV_VERBOSE, PLUGIN_META_FLAG, PLUGIN_PATH_ENV, PluginMeta,
    SHOW_ALL_PLUGINS_ENV,
};

use crate::out::GlobalArgs;

const BUILTIN_SUBCOMMANDS: &[&str] = &[
    "daemon", "apply", "set", "clock", "status", "reload", "stop", "help",
];

#[derive(Debug, Clone)]
pub struct DiscoveredPlugin {
    pub meta: PluginMeta,
    pub binary: PathBuf,
}

fn is_valid_suffix(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
}

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(custom) = std::env::var_os(PLUGIN_PATH_ENV) {
        dirs.extend(std::env::split_paths(&custom).filter(|p| !p.as_os_str().is_empty()));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        dirs.push(dir.to_path_buf());
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var).filter(|p| !p.as_os_str().is_empty()));
    }
    dirs
}

fn probe_plugin(binary: &Path) -> Option<PluginMeta> {
    let out = Command::new(binary)
        .arg(PLUGIN_META_FLAG)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let meta: PluginMeta = serde_json::from_slice(&out.stdout).ok()?;
    if !is_valid_suffix(&meta.name) || BUILTIN_SUBCOMMANDS.contains(&meta.name.as_str()) {
        return None;
    }
    Some(meta)
}

/// Discovers active `cyclpaper-*` subcommand plugins across `CYCLPAPER_PLUGIN_PATH`, the
/// executable directory, and `$PATH`.
pub fn discover_active() -> Vec<DiscoveredPlugin> {
    let show_all = std::env::var(SHOW_ALL_PLUGINS_ENV)
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    let mut seen_files = HashSet::new();
    let mut seen_names = HashSet::new();
    let mut plugins = Vec::new();

    for dir in search_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let fname = entry.file_name();
            let Some(fname_str) = fname.to_str() else {
                continue;
            };
            let Some(suffix) = fname_str.strip_prefix("cyclpaper-") else {
                continue;
            };
            if !is_valid_suffix(suffix) || !seen_files.insert(fname_str.to_owned()) {
                continue;
            }
            let path = entry.path();
            if !is_executable_file(&path) {
                continue;
            }
            let Some(meta) = probe_plugin(&path) else {
                continue;
            };
            if (meta.active || show_all) && seen_names.insert(meta.name.clone()) {
                plugins.push(DiscoveredPlugin { meta, binary: path });
            }
        }
    }

    plugins.sort_by(|a, b| a.meta.name.cmp(&b.meta.name));
    plugins
}

/// Runs a discovered plugin binary, forwarding global `cyclpaper` flags via `CYCLPAPER_*` env vars.
pub fn exec_plugin(
    plugin: &DiscoveredPlugin,
    global: &GlobalArgs,
    socket: Option<&Path>,
    args: &[OsString],
) -> Result<ExitCode> {
    let mut cmd = Command::new(&plugin.binary);
    cmd.args(args);
    if global.json {
        cmd.env(ENV_JSON, "1");
    }
    if global.quiet {
        cmd.env(ENV_QUIET, "1");
    }
    if global.verbose {
        cmd.env(ENV_VERBOSE, "1");
    }
    if let Some(sock) = socket {
        cmd.env(ENV_SOCKET, sock);
    }
    let status = cmd
        .status()
        .with_context(|| format!("failed to launch plugin `{}`", plugin.binary.display()))?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(status.code().unwrap_or(1) as u8)
    })
}
