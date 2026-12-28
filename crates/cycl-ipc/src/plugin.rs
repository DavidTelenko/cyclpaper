//! Shared metadata contract for dynamic `cyclpaper-<name>` CLI subcommand plugins.

use serde::{Deserialize, Serialize};

/// Flag passed by `cyclpaper` when probing a candidate `cyclpaper-<name>` plugin binary.
pub const PLUGIN_META_FLAG: &str = "--cyclpaper-plugin-meta";

/// Environment variable that forces `cyclpaper` to expose inactive plugins (for CI/testing).
pub const SHOW_ALL_PLUGINS_ENV: &str = "CYCLPAPER_SHOW_ALL_PLUGINS";

/// Optional colon-separated directory list searched for `cyclpaper-*` plugins before `$PATH`.
pub const PLUGIN_PATH_ENV: &str = "CYCLPAPER_PLUGIN_PATH";

/// Forwarded global CLI context environment variables set by `cyclpaper` when invoking plugins.
pub const ENV_JSON: &str = "CYCLPAPER_JSON";
pub const ENV_QUIET: &str = "CYCLPAPER_QUIET";
pub const ENV_VERBOSE: &str = "CYCLPAPER_VERBOSE";
pub const ENV_SOCKET: &str = "CYCLPAPER_SOCKET";

/// Metadata returned on `stdout` as JSON when a plugin is invoked with [`PLUGIN_META_FLAG`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginMeta {
    /// Subcommand name registered under `cyclpaper <name>` (e.g. `"kde"`).
    pub name: String,
    /// Short one-line description shown in `cyclpaper --help`.
    pub about: String,
    /// Whether this plugin is applicable in the current desktop/OS environment.
    pub active: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_meta_roundtrips_json() {
        let meta = PluginMeta {
            name: "kde".into(),
            about: "Manage the native KDE Plasma 6 wallpaper plugin".into(),
            active: true,
        };
        let json = serde_json::to_string(&meta).unwrap();
        let parsed: PluginMeta = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, meta);
    }
}
