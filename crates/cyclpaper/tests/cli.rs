//! End-to-end integration tests for `cyclpaper` CLI over a live `cycl-ipc` Unix socket.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use cycl_core::image::IndexedImage;
use cycl_core::manifest::{Cycle, CycleManifest, CycleMode, Version};
use cycl_core::pack::{
    Curve, DEFAULT_VARIANTS_DIR, PackManifest, ScheduleHints, Transitions, VariantEntry,
};
use cycl_core::render::PixelFormat;
use cycl_ipc::{DaemonConfig, DaemonEngine, IpcListener, OverrideState, StatusSnapshot, WallpaperHost};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_cyclpaper"))
}

fn write_test_pack(dir: &Path) {
    let mut variants = BTreeMap::new();
    for (name, color) in [("dawn", [255, 180, 120, 255]), ("night", [10, 20, 40, 255])] {
        let vdir = dir.join("variants").join(name);
        std::fs::create_dir_all(&vdir).unwrap();
        let img = IndexedImage::new(
            2,
            2,
            vec![color, [100, 100, 100, 255], [200, 200, 200, 255]],
            vec![0, 1, 2, 0],
        )
        .unwrap();
        std::fs::write(vdir.join("scene.png"), img.encode().unwrap()).unwrap();
        let manifest = CycleManifest::new(vec![Cycle {
            name: Some("flow".into()),
            start: 1,
            end: 2,
            rate_hz: 2.0,
            mode: CycleMode::Forward,
        }]);
        std::fs::write(vdir.join("manifest.json"), manifest.to_json()).unwrap();
        variants.insert(name.to_owned(), VariantEntry::default());
    }
    let clock = [
        ("dawn".to_owned(), "06:00".parse().unwrap()),
        ("night".to_owned(), "20:00".parse().unwrap()),
    ]
    .into();
    let pack = PackManifest {
        schema: None,
        version: Version,
        pack: "test_pack".into(),
        title: Some("Test Pack".into()),
        default_variant: "dawn".into(),
        image: None,
        variants_dir: DEFAULT_VARIANTS_DIR.into(),
        variants,
        transitions: Transitions {
            default_duration_ms: 1000,
            curve: Curve::Linear,
            preserve_cycle_phase: true,
        },
        schedule_hints: ScheduleHints { clock },
    };
    std::fs::write(dir.join("pack.json"), pack.to_json()).unwrap();
}

fn run_json(socket: &Path, args: &[&str]) -> serde_json::Value {
    let out = bin()
        .arg("--json")
        .arg("--socket")
        .arg(socket)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "command {:?} failed: stdout={} stderr={}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn full_ipc_lifecycle_over_unix_socket() {
    let tmp = tempfile::tempdir().unwrap();
    let pack_dir = tmp.path().join("pack");
    write_test_pack(&pack_dir);
    let sock = tmp.path().join("cyclpaper.sock");

    let (wake_tx, wake_rx) = mpsc::channel();
    let listener = IpcListener::bind(&sock, move || {
        let _ = wake_tx.send(());
    })
    .unwrap();

    let sock_daemon = sock.clone();
    let daemon_thread = std::thread::spawn(move || {
        let mut engine = DaemonEngine::new(DaemonConfig {
            socket_path: sock_daemon,
            initial_path: None,
            initial_variant: None,
            fps_cap: 60,
            pause_on_fullscreen: false,
            pixel_format: PixelFormat::Argb32,
        })
        .unwrap();
        while !engine.should_stop() {
            let _ = wake_rx.recv_timeout(Duration::from_millis(25));
            listener.drain(&mut engine);
        }
        drop(listener);
    });

    // 1. Initial status (no pack loaded yet).
    let st: StatusSnapshot = serde_json::from_value(run_json(&sock, &["status"])).unwrap();
    assert!(st.path.is_none());

    // 2. Apply pack + sticky night variant.
    let pack_str = pack_dir.to_str().unwrap();
    let st: StatusSnapshot = serde_json::from_value(run_json(
        &sock,
        &["apply", pack_str, "--variant", "night", "--sticky", "--transition", "0s"],
    ))
    .unwrap();
    assert_eq!(st.variant.as_deref(), Some("night"));
    assert_eq!(st.override_state, OverrideState::Sticky);

    // 3. Clock tick at 08:00 respects sticky override.
    let st: StatusSnapshot =
        serde_json::from_value(run_json(&sock, &["clock", "--at", "08:00"])).unwrap();
    assert_eq!(st.variant.as_deref(), Some("night"));

    // 4. Dry-run clock resolution works locally without mutating daemon.
    let plan = run_json(&sock, &["clock", "--pack", pack_str, "--at", "21:30", "--dry-run"]);
    assert_eq!(plan["variant"], "night");
    assert_eq!(plan["next_variant"], "dawn");

    // 5. Apply with TTL override.
    let st: StatusSnapshot = serde_json::from_value(run_json(
        &sock,
        &["apply", "--variant", "dawn", "--for", "10s", "--transition", "0s"],
    ))
    .unwrap();
    assert_eq!(st.variant.as_deref(), Some("dawn"));
    assert!(matches!(st.override_state, OverrideState::Ttl { .. }));

    // 6. Set explicit phase, speed, blend, and pause.
    let st: StatusSnapshot = serde_json::from_value(run_json(
        &sock,
        &["set", "--phase", "0.5", "--speed", "2.0", "--blend", "blend", "--pause"],
    ))
    .unwrap();
    assert_eq!(st.override_state, OverrideState::ManualSet);
    assert!(st.paused);
    assert_eq!(st.speed, 2.0);
    assert!((st.phase - 0.5).abs() < 1e-6);

    // 7. Hot reload preserves phase and speed.
    let st: StatusSnapshot =
        serde_json::from_value(run_json(&sock, &["reload", "--hot"])).unwrap();
    assert!((st.phase - 0.5).abs() < 1e-6);
    assert_eq!(st.speed, 2.0);

    // 8. Stop shuts down the daemon cleanly.
    let stopped = run_json(&sock, &["stop", "--timeout", "2s"]);
    assert_eq!(stopped["stopped"], true);

    daemon_thread.join().unwrap();
    assert!(!sock.exists());
}

#[test]
fn cli_validation_and_error_cases() {
    let tmp = tempfile::tempdir().unwrap();
    let missing_sock = tmp.path().join("missing.sock");

    // `set` with no flags fails.
    let out = bin()
        .args(["--socket", missing_sock.to_str().unwrap(), "set"])
        .output()
        .unwrap();
    assert!(!out.status.success());

    // `clock --watch` below safe floor fails.
    let out = bin()
        .args(["--socket", missing_sock.to_str().unwrap(), "clock", "--watch", "100"])
        .output()
        .unwrap();
    assert!(!out.status.success());

    // Missing explicit `--config` fails.
    let out = bin()
        .args(["--config", tmp.path().join("nope.json").to_str().unwrap(), "status"])
        .output()
        .unwrap();
    assert!(!out.status.success());

    // Connecting to nonexistent socket fails.
    let out = bin()
        .args(["--socket", missing_sock.to_str().unwrap(), "status"])
        .output()
        .unwrap();
    assert!(!out.status.success());
}
