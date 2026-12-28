//! `cyclpaper-kde`: dynamic `cyclpaper kde` plugin CLI for managing the native KDE Plasma 6
//! wallpaper plugin (`libcyclpaper_kde.so` + Qt6/QML `org.cyclpaper.kde` + `org.cyclpaper.wallpaper`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use cycl_ipc::{
    ENV_JSON, ENV_QUIET, ENV_SOCKET, ENV_VERBOSE, PLUGIN_META_FLAG, PluginMeta, Request,
    default_socket_path, send_with_timeout,
};
use serde::Serialize;

const PACKAGE_ID: &str = "org.cyclpaper.wallpaper";
const LIB_FILENAME: &str = "libcyclpaper_kde.so";

const EMBED_HEADER: &str = include_str!("../include/cyclpaper_kde.h");
const EMBED_CMAKE: &str = include_str!("../plasma/CMakeLists.txt");
const EMBED_ITEM_H: &str = include_str!("../plasma/src/cyclpaper_item.h");
const EMBED_ITEM_CPP: &str = include_str!("../plasma/src/cyclpaper_item.cpp");
const EMBED_METADATA: &str = include_str!("../plasma/package/metadata.json");
const EMBED_MAIN_XML: &str = include_str!("../plasma/package/contents/config/main.xml");
const EMBED_MAIN_QML: &str = include_str!("../plasma/package/contents/ui/main.qml");
const EMBED_CONFIG_QML: &str = include_str!("../plasma/package/contents/ui/config.qml");

#[derive(Parser)]
#[command(
    name = "cyclpaper kde",
    version,
    about = "Manage the native KDE Plasma 6 Cycle Paper wallpaper plugin."
)]
struct Cli {
    /// Emit machine-readable JSON on stdout.
    #[arg(long, global = true)]
    json: bool,
    /// Suppress non-error output.
    #[arg(long, global = true, conflicts_with = "verbose")]
    quiet: bool,
    /// Print debug details on stderr.
    #[arg(long, global = true)]
    verbose: bool,
    /// Override IPC socket path.
    #[arg(long, global = true)]
    socket: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Build and install the Qt6/QML plugin and Plasma 6 wallpaper package.
    Install(InstallArgs),
    /// Remove the Plasma 6 wallpaper package and installed Qt6/QML plugin.
    Uninstall(UninstallArgs),
    /// Check KDE Plasma plugin installation and live IPC status.
    Status(StatusArgs),
}

#[derive(Args)]
struct InstallArgs {
    /// Install QML plugin to ~/.local/lib/qt6/qml instead of the system Qt6 QML directory.
    #[arg(long)]
    user: bool,
    /// Override the Qt6 QML plugin installation directory.
    #[arg(long)]
    qml_dir: Option<PathBuf>,
    /// Directory containing `libcyclpaper_kde.so` (defaults to executable/target/system search).
    #[arg(long)]
    lib_dir: Option<PathBuf>,
    /// Use an existing `crates/cyclpaper-kde` checkout instead of embedded plugin sources.
    #[arg(long)]
    source_dir: Option<PathBuf>,
    /// Install only the Plasma wallpaper package into this directory (skips CMake/Qt6 build).
    #[arg(long)]
    package_dir: Option<PathBuf>,
    /// Never invoke `sudo` even when installing into a non-writable system QML directory.
    #[arg(long)]
    no_sudo: bool,
}

#[derive(Args)]
struct UninstallArgs {
    /// Uninstall from ~/.local/lib/qt6/qml instead of the system Qt6 QML directory.
    #[arg(long)]
    user: bool,
    /// Override the Qt6 QML plugin installation directory.
    #[arg(long)]
    qml_dir: Option<PathBuf>,
    /// Override the Plasma wallpaper package directory.
    #[arg(long)]
    package_dir: Option<PathBuf>,
    /// Never invoke `sudo` when removing system QML files.
    #[arg(long)]
    no_sudo: bool,
}

#[derive(Args)]
struct StatusArgs {
    /// Override the Qt6 QML plugin directory to check.
    #[arg(long)]
    qml_dir: Option<PathBuf>,
    /// Override the Plasma wallpaper package directory to check.
    #[arg(long)]
    package_dir: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
struct KdeStatus {
    kde_environment: bool,
    plasma_package_installed: bool,
    plasma_package_path: PathBuf,
    qml_plugin_installed: bool,
    qml_plugin_path: Option<PathBuf>,
    rust_library_found: bool,
    rust_library_path: Option<PathBuf>,
    ipc_socket: PathBuf,
    ipc_connected: bool,
}

/// Returns `true` when running inside a KDE Plasma desktop session.
fn is_kde_environment() -> bool {
    is_kde_env_values(
        std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref(),
        std::env::var("KDE_FULL_SESSION").ok().as_deref(),
    )
}

fn is_kde_env_values(xdg_current_desktop: Option<&str>, kde_full_session: Option<&str>) -> bool {
    if let Some(desktop) = xdg_current_desktop
        && desktop
            .split(':')
            .any(|part| part.trim().eq_ignore_ascii_case("kde"))
    {
        return true;
    }
    matches!(kde_full_session, Some(v) if !v.trim().is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"))
}

fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn home_dir() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .context("HOME environment variable is not set")
}

fn default_user_qml_dir() -> Result<PathBuf> {
    Ok(home_dir()?.join(".local/lib/qt6/qml"))
}

fn default_plasma_wallpapers_dir() -> Result<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
        && !xdg.is_empty()
    {
        return Ok(PathBuf::from(xdg).join("plasma/wallpapers"));
    }
    Ok(home_dir()?.join(".local/share/plasma/wallpapers"))
}

fn query_system_qml_dir() -> Option<PathBuf> {
    let out = Command::new("qtpaths6")
        .args(["--query", "QT_INSTALL_QML"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

fn find_rust_library(explicit_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = explicit_dir {
        let candidate = dir.join(LIB_FILENAME);
        return candidate
            .is_file()
            .then(|| fs::canonicalize(&candidate).unwrap_or(candidate));
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join(LIB_FILENAME));
        if let Some(parent) = dir.parent() {
            candidates.push(parent.join("lib").join(LIB_FILENAME));
            candidates.push(parent.join("lib64").join(LIB_FILENAME));
        }
    }
    candidates.push(PathBuf::from("target/release").join(LIB_FILENAME));
    candidates.push(PathBuf::from("target/debug").join(LIB_FILENAME));
    candidates.push(PathBuf::from("/usr/local/lib").join(LIB_FILENAME));
    candidates.push(PathBuf::from("/usr/lib").join(LIB_FILENAME));
    candidates.push(PathBuf::from("/usr/lib/x86_64-linux-gnu").join(LIB_FILENAME));

    candidates
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| fs::canonicalize(&p).unwrap_or(p))
}

fn write_file(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory `{}`", parent.display()))?;
    }
    fs::write(path, content).with_context(|| format!("failed to write `{}`", path.display()))
}

fn stage_embedded_sources(root: &Path) -> Result<()> {
    write_file(&root.join("include/cyclpaper_kde.h"), EMBED_HEADER)?;
    write_file(&root.join("plasma/CMakeLists.txt"), EMBED_CMAKE)?;
    write_file(&root.join("plasma/src/cyclpaper_item.h"), EMBED_ITEM_H)?;
    write_file(&root.join("plasma/src/cyclpaper_item.cpp"), EMBED_ITEM_CPP)?;
    stage_plasma_package(&root.join("plasma/package"))?;
    Ok(())
}

fn stage_plasma_package(pkg_dir: &Path) -> Result<()> {
    write_file(&pkg_dir.join("metadata.json"), EMBED_METADATA)?;
    write_file(&pkg_dir.join("contents/config/main.xml"), EMBED_MAIN_XML)?;
    write_file(&pkg_dir.join("contents/ui/main.qml"), EMBED_MAIN_QML)?;
    write_file(&pkg_dir.join("contents/ui/config.qml"), EMBED_CONFIG_QML)?;
    Ok(())
}

fn has_command(name: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
        .status()
        .is_ok_and(|s| s.success())
}

fn dir_is_writable(path: &Path) -> bool {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if p.exists() {
            return fs::metadata(p)
                .map(|m| !m.permissions().readonly())
                .unwrap_or(false)
                && tempfile::tempfile_in(p).is_ok();
        }
        cur = p.parent();
    }
    false
}

fn run_checked(cmd: &mut Command, label: &str) -> Result<()> {
    let status = cmd
        .status()
        .with_context(|| format!("failed to execute `{label}`"))?;
    if !status.success() {
        bail!("`{label}` failed with status {status}");
    }
    Ok(())
}

fn install_plasma_package(
    package_src: &Path,
    custom_dir: Option<&Path>,
    quiet: bool,
) -> Result<PathBuf> {
    if let Some(dir) = custom_dir {
        let dest = dir.join(PACKAGE_ID);
        stage_plasma_package(&dest)?;
        if !quiet {
            println!("Installed Plasma 6 wallpaper package to {}", dest.display());
        }
        return Ok(dest);
    }

    let dest = default_plasma_wallpapers_dir()?.join(PACKAGE_ID);
    if has_command("kpackagetool6") {
        let already = Command::new("kpackagetool6")
            .args(["--type", "Plasma/Wallpaper", "--show", PACKAGE_ID])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let flag = if already { "--upgrade" } else { "--install" };
        run_checked(
            Command::new("kpackagetool6").args([
                "--type",
                "Plasma/Wallpaper",
                flag,
                &package_src.to_string_lossy(),
            ]),
            "kpackagetool6",
        )?;
    } else {
        stage_plasma_package(&dest)?;
    }
    Ok(dest)
}

fn cmd_install(args: InstallArgs, json: bool, quiet: bool) -> Result<ExitCode> {
    // Package-only install mode (no CMake/Qt6 build needed; useful for testing or pre-installed QML).
    if let Some(pkg_dir) = args.package_dir.as_deref() {
        let installed_pkg = install_plasma_package(pkg_dir, Some(pkg_dir), quiet || json)?;
        if json {
            println!(
                "{}",
                serde_json::json!({
                    "installed": true,
                    "plasma_package": installed_pkg,
                    "qml_plugin_installed": false,
                })
            );
        }
        return Ok(ExitCode::SUCCESS);
    }

    if !has_command("cmake") {
        bail!(
            "`cmake` not found in PATH. Install Qt6 build dependencies first:\n  \
             Debian/Ubuntu/KDE neon: sudo apt install cmake g++ qt6-base-dev qt6-declarative-dev\n  \
             Arch Linux:             sudo pacman -S cmake qt6-base qt6-declarative\n  \
             Fedora:                 sudo dnf install cmake gcc-c++ qt6-qtbase-devel qt6-qtdeclarative-devel"
        );
    }

    let lib_path = find_rust_library(args.lib_dir.as_deref()).with_context(|| {
        format!(
            "could not find `{LIB_FILENAME}`. Run `cargo build --release -p cyclpaper-kde` first or pass `--lib-dir <DIR>`."
        )
    })?;
    let lib_dir = lib_path
        .parent()
        .context("invalid library path")?
        .to_path_buf();

    let tmp_stage = tempfile::tempdir().context("failed to create temporary build directory")?;
    let source_root = if let Some(dir) = args.source_dir {
        dir
    } else {
        stage_embedded_sources(tmp_stage.path())?;
        tmp_stage.path().to_path_buf()
    };

    let plasma_src = source_root.join("plasma");
    let build_dir = tmp_stage.path().join("cmake-build");

    let qml_dir = if let Some(d) = args.qml_dir {
        d
    } else if args.user {
        default_user_qml_dir()?
    } else {
        query_system_qml_dir().unwrap_or_else(|| PathBuf::from("/usr/lib/qt6/qml"))
    };

    if !quiet && !json {
        println!(
            "==> Building Qt6/QML plugin against {}...",
            lib_path.display()
        );
    }

    let mut configure = Command::new("cmake");
    configure
        .arg("-S")
        .arg(&plasma_src)
        .arg("-B")
        .arg(&build_dir)
        .arg("-DCMAKE_BUILD_TYPE=Release")
        .arg(format!("-DCYCLPAPER_RUST_TARGET_DIR={}", lib_dir.display()))
        .arg(format!("-DKDE_INSTALL_QMLDIR={}", qml_dir.display()));
    if let Err(e) = run_checked(&mut configure, "cmake configure") {
        bail!(
            "{e}\n\nMake sure Qt6 development headers are installed:\n  \
             Debian/Ubuntu/KDE neon: sudo apt install cmake g++ qt6-base-dev qt6-declarative-dev\n  \
             Arch Linux:             sudo pacman -S cmake qt6-base qt6-declarative\n  \
             Fedora:                 sudo dnf install cmake gcc-c++ qt6-qtbase-devel qt6-qtdeclarative-devel"
        );
    }

    run_checked(
        Command::new("cmake")
            .arg("--build")
            .arg(&build_dir)
            .arg("--parallel"),
        "cmake --build",
    )?;

    if !quiet && !json {
        println!("==> Installing Qt6/QML plugin to {}...", qml_dir.display());
    }
    let need_sudo = !args.user && !args.no_sudo && !dir_is_writable(&qml_dir);
    if need_sudo {
        run_checked(
            Command::new("sudo")
                .arg("cmake")
                .arg("--install")
                .arg(&build_dir),
            "sudo cmake --install",
        )?;
    } else {
        run_checked(
            Command::new("cmake").arg("--install").arg(&build_dir),
            "cmake --install",
        )?;
    }

    if !quiet && !json {
        println!("==> Installing Plasma 6 wallpaper package ({PACKAGE_ID})...");
    }
    let installed_pkg = install_plasma_package(&plasma_src.join("package"), None, quiet || json)?;

    if json {
        println!(
            "{}",
            serde_json::json!({
                "installed": true,
                "qml_dir": qml_dir,
                "plasma_package": installed_pkg,
                "user_only": args.user,
            })
        );
    } else if !quiet {
        println!("\nInstalled Cycle Paper Plasma 6 wallpaper plugin.");
        if args.user {
            println!(
                "NOTE: Because you used --user, ensure Plasma sees your user QML import path by adding:"
            );
            println!("  QML_IMPORT_PATH={}", qml_dir.display());
            println!(
                "to ~/.config/environment.d/cyclpaper.conf and restarting your Plasma session."
            );
        } else {
            println!(
                "Restart plasmashell (e.g. `systemctl --user restart plasma-plasmashell`) and select"
            );
            println!("'Cycle Paper' under Desktop and Wallpaper settings.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_uninstall(args: UninstallArgs, json: bool, quiet: bool) -> Result<ExitCode> {
    let mut removed_pkg = false;
    if let Some(dir) = args.package_dir.as_deref() {
        let dest = dir.join(PACKAGE_ID);
        if dest.exists() {
            fs::remove_dir_all(&dest)
                .with_context(|| format!("failed to remove `{}`", dest.display()))?;
            removed_pkg = true;
        }
    } else if has_command("kpackagetool6") {
        let status = Command::new("kpackagetool6")
            .args(["--type", "Plasma/Wallpaper", "--remove", PACKAGE_ID])
            .status();
        removed_pkg = status.is_ok_and(|s| s.success());
    } else {
        let dest = default_plasma_wallpapers_dir()?.join(PACKAGE_ID);
        if dest.exists() {
            fs::remove_dir_all(&dest)?;
            removed_pkg = true;
        }
    }

    let qml_dir = if let Some(d) = args.qml_dir {
        Some(d)
    } else if args.user {
        Some(default_user_qml_dir()?)
    } else {
        query_system_qml_dir()
    };

    let mut removed_qml = false;
    if let Some(dir) = qml_dir {
        let mod_dir = dir.join("org/cyclpaper/kde");
        if mod_dir.exists() {
            if !args.user && !args.no_sudo && !dir_is_writable(&mod_dir) {
                run_checked(
                    Command::new("sudo").arg("rm").arg("-rf").arg(&mod_dir),
                    "sudo rm -rf",
                )?;
            } else {
                fs::remove_dir_all(&mod_dir)
                    .with_context(|| format!("failed to remove `{}`", mod_dir.display()))?;
            }
            removed_qml = true;
        }
    }

    if json {
        println!(
            "{}",
            serde_json::json!({
                "removed_plasma_package": removed_pkg,
                "removed_qml_plugin": removed_qml,
            })
        );
    } else if !quiet {
        println!(
            "Uninstalled Cycle Paper KDE plugin (package removed: {removed_pkg}, QML module removed: {removed_qml})."
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_status(args: StatusArgs, socket: &Path, json: bool, quiet: bool) -> Result<ExitCode> {
    let pkg_base = match args.package_dir {
        Some(d) => d,
        None => default_plasma_wallpapers_dir()?,
    };
    let pkg_path = pkg_base.join(PACKAGE_ID);
    let pkg_installed = pkg_path.join("metadata.json").is_file();

    let mut qml_candidates = Vec::new();
    if let Some(d) = args.qml_dir {
        qml_candidates.push(d);
    } else {
        if let Some(sys) = query_system_qml_dir() {
            qml_candidates.push(sys);
        }
        if let Ok(user) = default_user_qml_dir() {
            qml_candidates.push(user);
        }
    }
    let qml_found = qml_candidates
        .into_iter()
        .map(|d| d.join("org/cyclpaper/kde"))
        .find(|d| d.join("qmldir").is_file());

    let rust_lib = find_rust_library(None);
    let ipc_connected =
        send_with_timeout(socket, Request::Status, Duration::from_millis(200)).is_ok();

    let status = KdeStatus {
        kde_environment: is_kde_environment(),
        plasma_package_installed: pkg_installed,
        plasma_package_path: pkg_path,
        qml_plugin_installed: qml_found.is_some(),
        qml_plugin_path: qml_found,
        rust_library_found: rust_lib.is_some(),
        rust_library_path: rust_lib,
        ipc_socket: socket.to_path_buf(),
        ipc_connected,
    };

    if json {
        println!("{}", serde_json::to_string(&status)?);
    } else if !quiet {
        println!("kde_environment: {}", status.kde_environment);
        println!(
            "plasma_package:  {} ({})",
            if status.plasma_package_installed {
                "installed"
            } else {
                "not installed"
            },
            status.plasma_package_path.display()
        );
        println!(
            "qml_plugin:      {}",
            match &status.qml_plugin_path {
                Some(p) => format!("installed ({})", p.display()),
                None => "not installed".into(),
            }
        );
        println!(
            "rust_library:    {}",
            match &status.rust_library_path {
                Some(p) => format!("found ({})", p.display()),
                None => "not found".into(),
            }
        );
        println!(
            "ipc_socket:      {} ({})",
            status.ipc_socket.display(),
            if status.ipc_connected {
                "connected"
            } else {
                "not listening"
            }
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some(PLUGIN_META_FLAG) {
        let meta = PluginMeta {
            name: "kde".into(),
            about: "Manage the native KDE Plasma 6 wallpaper plugin".into(),
            active: is_kde_environment(),
        };
        if let Ok(json) = serde_json::to_string(&meta) {
            println!("{json}");
            return ExitCode::SUCCESS;
        }
        return ExitCode::FAILURE;
    }

    let cli = Cli::parse();
    let json = cli.json || env_flag(ENV_JSON);
    let quiet = cli.quiet || env_flag(ENV_QUIET);
    let _verbose = cli.verbose || env_flag(ENV_VERBOSE);
    let socket = cli
        .socket
        .or_else(|| std::env::var_os(ENV_SOCKET).map(PathBuf::from))
        .unwrap_or_else(default_socket_path);

    let res = match cli.command {
        Cmd::Install(a) => cmd_install(a, json, quiet),
        Cmd::Uninstall(a) => cmd_uninstall(a, json, quiet),
        Cmd::Status(a) => cmd_status(a, &socket, json, quiet),
    };

    match res {
        Ok(code) => code,
        Err(e) => {
            if json {
                println!("{}", serde_json::json!({ "error": format!("{e:#}") }));
            } else {
                eprintln!("error: {e:#}");
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_kde_environment_accurately() {
        assert!(is_kde_env_values(Some("KDE"), None));
        assert!(is_kde_env_values(Some("ubuntu:KDE"), None));
        assert!(is_kde_env_values(Some("kde"), None));
        assert!(is_kde_env_values(None, Some("true")));
        assert!(!is_kde_env_values(Some("sway"), None));
        assert!(!is_kde_env_values(Some("Hyprland"), Some("false")));
        assert!(!is_kde_env_values(None, Some("0")));
        assert!(!is_kde_env_values(None, None));
    }

    #[test]
    fn stages_embedded_sources_with_all_files() {
        let tmp = tempfile::tempdir().unwrap();
        stage_embedded_sources(tmp.path()).unwrap();
        for rel in [
            "include/cyclpaper_kde.h",
            "plasma/CMakeLists.txt",
            "plasma/src/cyclpaper_item.h",
            "plasma/src/cyclpaper_item.cpp",
            "plasma/package/metadata.json",
            "plasma/package/contents/config/main.xml",
            "plasma/package/contents/ui/main.qml",
            "plasma/package/contents/ui/config.qml",
        ] {
            assert!(tmp.path().join(rel).is_file(), "missing staged file {rel}");
        }
    }
}
