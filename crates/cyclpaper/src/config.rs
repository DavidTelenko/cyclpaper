//! Optional user configuration file (`$XDG_CONFIG_HOME/cyclpaper/config.json` or
//! `%APPDATA%\cyclpaper\config.json`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub socket: Option<PathBuf>,
    pub pack: Option<PathBuf>,
    pub scene: Option<PathBuf>,
    pub variant: Option<String>,
    pub fps_cap: Option<u32>,
    pub pause_on_fullscreen: Option<bool>,
}

impl Config {
    /// Loads config from an explicit `--config` path (erroring if missing) or the default XDG
    /// location if present.
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let (path, required) = match explicit {
            Some(p) => (p.to_path_buf(), true),
            None => (cycl_ipc::default_config_path(), false),
        };
        if !path.exists() {
            if required {
                anyhow::bail!("config file `{}` not found", path.display());
            }
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read config `{}`", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("invalid config `{}`", path.display()))
    }
}
