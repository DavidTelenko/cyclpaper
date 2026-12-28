//! End-to-end pipeline: transform -> validate -> pack -> render.

use std::path::Path;
use std::process::{Command, Output};

const SCENE: &str = "{filename:'T.LBM',width:4,height:2,colors:[[0,0,0],[255,0,0],[0,255,0],[0,0,255]],\
    cycles:[{reverse:0,rate:280,low:1,high:3}],pixels:[0,1,2,3,3,2,1,0]}";

fn cycl(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cycl"))
        .args(args)
        .output()
        .unwrap()
}

fn ok(args: &[&str]) -> String {
    let out = cycl(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn transform_validate_pack_render() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("T.LBM.json");
    std::fs::write(&src, SCENE).unwrap();
    let scene = dir.path().join("scene");
    ok(&["transform", s(&src), "--out", s(&scene), "--title", "Test"]);
    assert!(scene.join("manifest.json").is_file() && scene.join("scene.png").is_file());

    // Refuses to clobber without --overwrite.
    assert!(
        !cycl(&["transform", s(&src), "--out", s(&scene)])
            .status
            .success()
    );
    ok(&["transform", s(&src), "--out", s(&scene), "--overwrite"]);

    ok(&["validate", "--strict", "--check-images", s(&scene)]);
    let archive = dir.path().join("t.cycl");
    ok(&["pack", s(&scene), "--out", s(&archive)]);
    let report = ok(&["--json", "validate", s(&archive)]);
    assert!(report.contains("\"archived\":true"), "{report}");

    let apng = dir.path().join("t.apng");
    ok(&[
        "render",
        s(&archive),
        "--out",
        s(&apng),
        "--duration",
        "1s",
        "--fps",
        "10",
    ]);
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&apng).unwrap()));
    let reader = decoder.read_info().unwrap();
    assert_eq!(reader.info().animation_control().unwrap().num_frames, 10);
}

#[test]
fn failures_exit_nonzero() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        !cycl(&["validate", s(&dir.path().join("missing"))])
            .status
            .success()
    );
    let out = cycl(&["render", s(dir.path()), "--out", "x.webm"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("webm"));
}
