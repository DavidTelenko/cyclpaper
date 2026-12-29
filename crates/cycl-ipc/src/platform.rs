//! Small OS-specific helpers shared by `cyclpaper` CLI without introducing `#[cfg]` branches
//! into `cyclpaper` itself.

use std::path::Path;
use std::process::Command;

/// Default wallpaper host binary name for the current platform.
pub fn default_host_binary() -> &'static str {
    #[cfg(windows)]
    {
        "cyclpaper-windows.exe"
    }
    #[cfg(not(windows))]
    {
        "cyclpaper-wayland"
    }
}

/// Configures a spawned background daemon command so it detaches cleanly from the caller's
/// console session where applicable (e.g. `CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW` on
/// Windows).
pub fn configure_detached_daemon(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Extracts the plugin `<name>` suffix from a candidate `cyclpaper-<name>` executable filename.
pub fn plugin_filename_suffix(fname: &str) -> Option<&str> {
    let rest = fname.strip_prefix("cyclpaper-")?;
    #[cfg(windows)]
    {
        for ext in [".exe", ".cmd", ".bat"] {
            if rest.len() > ext.len() && rest[rest.len() - ext.len()..].eq_ignore_ascii_case(ext) {
                return Some(&rest[..rest.len() - ext.len()]);
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        Some(rest)
    }
}

/// Returns whether `path` refers to an executable file on the current OS.
pub fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_host_binary_matches_os() {
        let bin = default_host_binary();
        #[cfg(windows)]
        assert_eq!(bin, "cyclpaper-windows.exe");
        #[cfg(not(windows))]
        assert_eq!(bin, "cyclpaper-wayland");
    }

    #[test]
    fn plugin_suffix_extracts_valid_names() {
        #[cfg(windows)]
        {
            assert_eq!(plugin_filename_suffix("cyclpaper-kde.exe"), Some("kde"));
            assert_eq!(plugin_filename_suffix("cyclpaper-mock.CMD"), Some("mock"));
            assert_eq!(plugin_filename_suffix("cyclpaper-kde.pdb"), None);
            assert_eq!(plugin_filename_suffix("cyclpaper-kde"), None);
        }
        #[cfg(not(windows))]
        {
            assert_eq!(plugin_filename_suffix("cyclpaper-kde"), Some("kde"));
            assert_eq!(plugin_filename_suffix("other-kde"), None);
        }
    }
}
