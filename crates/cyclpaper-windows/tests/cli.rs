//! CLI tests for `cyclpaper-windows`.

use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cyclpaper-windows"))
}

#[test]
fn help_lists_expected_daemon_flags() {
    let out = bin().arg("--help").output().unwrap();
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let help = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--pack",
        "--scene",
        "--variant",
        "--socket",
        "--fps-cap",
        "--pause-on-fullscreen",
        "--quiet",
        "--verbose",
    ] {
        assert!(help.contains(flag), "missing `{flag}` in --help:\n{help}");
    }
}

#[test]
fn rejects_conflicting_pack_and_scene_flags() {
    let out = bin()
        .args(["--pack", "a", "--scene", "b"])
        .output()
        .unwrap();
    assert!(!out.status.success());
}

#[test]
fn rejects_conflicting_quiet_and_verbose_flags() {
    let out = bin().args(["--quiet", "--verbose"]).output().unwrap();
    assert!(!out.status.success());
}

#[test]
fn rejects_missing_initial_pack_before_attaching_desktop() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("does-not-exist");
    let sock = tmp.path().join("test.sock");
    let out = bin()
        .args([
            "--pack",
            missing.to_str().unwrap(),
            "--socket",
            sock.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
}
