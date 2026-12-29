pub mod pack;
pub mod play;
mod play_ui;
pub mod produce;
pub mod render;
pub mod transform;
pub mod validate;

use std::path::Path;

use anyhow::{Result, bail};

/// Refuses to clobber `path` unless `overwrite` is set.
pub fn check_overwrite(path: &Path, overwrite: bool) -> Result<()> {
    if path.exists() && !overwrite {
        bail!(
            "{} already exists (pass --overwrite to replace it)",
            path.display()
        );
    }
    Ok(())
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Blend {
    Standard,
    Blend,
}

impl From<Blend> for cycl_core::BlendMode {
    fn from(b: Blend) -> Self {
        match b {
            Blend::Standard => Self::Standard,
            Blend::Blend => Self::Blend,
        }
    }
}
