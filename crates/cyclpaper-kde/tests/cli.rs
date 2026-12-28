//! Integration tests for the `cyclpaper-kde` plugin CLI binary.

use std::process::Command;

use cycl_ipc::{PLUGIN_META_FLAG, PluginMeta};

fn kde_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cyclpaper-kde"))
}

#[test]
fn plugin_meta_tracks_kde_environment() {
    let out_kde = kde_bin()
        .env("XDG_CURRENT_DESKTOP", "KDE")
        .env_remove("KDE_FULL_SESSION")
        .arg(PLUGIN_META_FLAG)
        .output()
        .unwrap();
    assert!(out_kde.status.success());
    let meta_kde: PluginMeta = serde_json::from_slice(&out_kde.stdout).unwrap();
    assert_eq!(meta_kde.name, "kde");
    assert!(meta_kde.active);

    let out_sway = kde_bin()
        .env("XDG_CURRENT_DESKTOP", "sway")
        .env_remove("KDE_FULL_SESSION")
        .arg(PLUGIN_META_FLAG)
        .output()
        .unwrap();
    assert!(out_sway.status.success());
    let meta_sway: PluginMeta = serde_json::from_slice(&out_sway.stdout).unwrap();
    assert_eq!(meta_sway.name, "kde");
    assert!(!meta_sway.active);
}

#[test]
fn package_install_status_and_uninstall_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let pkg_dir = tmp.path().join("wallpapers");
    let qml_dir = tmp.path().join("qml");
    let sock = tmp.path().join("nope.sock");

    // Install Plasma package into temp dir.
    let install = kde_bin()
        .args([
            "--json",
            "install",
            "--package-dir",
            pkg_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        install.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&install.stderr)
    );
    assert!(
        pkg_dir
            .join("org.cyclpaper.wallpaper/metadata.json")
            .is_file()
    );
    assert!(
        pkg_dir
            .join("org.cyclpaper.wallpaper/contents/ui/main.qml")
            .is_file()
    );

    // Status reports package installed.
    let status = kde_bin()
        .args([
            "--json",
            "--socket",
            sock.to_str().unwrap(),
            "status",
            "--package-dir",
            pkg_dir.to_str().unwrap(),
            "--qml-dir",
            qml_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(status.status.success());
    let v: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(v["plasma_package_installed"], true);
    assert_eq!(v["qml_plugin_installed"], false);
    assert_eq!(v["ipc_connected"], false);

    // Uninstall removes package cleanly.
    let uninstall = kde_bin()
        .args([
            "--json",
            "uninstall",
            "--package-dir",
            pkg_dir.to_str().unwrap(),
            "--qml-dir",
            qml_dir.to_str().unwrap(),
            "--no-sudo",
        ])
        .output()
        .unwrap();
    assert!(uninstall.status.success());
    assert!(!pkg_dir.join("org.cyclpaper.wallpaper").exists());
}
