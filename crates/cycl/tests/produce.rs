//! End-to-end golden fixture tests for `cycl produce`:
//! - Determinism (byte-identical `scene.png` and `manifest.json`)
//! - Waterfall + pool/rain fixture (`standard` & `blend` APNG render parity + strict validation)
//! - Embers + mist + static rocks + transparency (`tRNS` index 0 lock + error-diffusion isolation)
//! - AI-style JPEG mask with soft anti-aliased edges + `--preview-ramp` + `--strict` enforcement
//! - Palette slot overflow handling (strict failure vs non-strict proportional clamping)

use std::path::Path;
use std::process::{Command, Output};

use cycl_core::{Animator, BlendMode, CycleManifest, IndexedImage};
use image::{ImageBuffer, Rgb, Rgba};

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
        "{args:?} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn write_rgba_png(path: &Path, img: &ImageBuffer<Rgba<u8>, Vec<u8>>) {
    img.save(path).unwrap();
}

fn write_rgb_image(path: &Path, img: &ImageBuffer<Rgb<u8>, Vec<u8>>) {
    img.save(path).unwrap();
}

fn decode_apng_frame_count(path: &Path) -> u32 {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let reader = decoder.read_info().unwrap();
    reader.info().animation_control().unwrap().num_frames
}

/// Fixture 1: Waterfall (`#00A8FF` `flow_y`) + pool/rain (`#1B3B6F` `luminance`) + static rocks.
/// Exercises nearest-neighbor mask downscaling, determinism, validation, packaging, and both
/// `standard` and `blend` rendering.
#[test]
fn fixture_waterfall_and_pool_determinism_and_render_parity() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("base.png");
    let mask_path = dir.path().join("mask.png");

    // Author at 2x resolution (128x96) and produce at 64x48 to test downscaling alignment.
    let (src_w, src_h) = (128u32, 96u32);
    let base = ImageBuffer::from_fn(src_w, src_h, |x, y| {
        if x < 44 {
            // Static stone wall with warm mossy texture.
            let r = (55 + (x * 2 + y / 2) % 45) as u8;
            let g = (75 + (x + y * 2) % 50) as u8;
            let b = (45 + (x / 2 + y) % 30) as u8;
            Rgba([r, g, b, 255])
        } else if y < 60 {
            // Waterfall: vertical blue-to-white foam streaks.
            let streak = ((x * 5 + y * 3) % 70) as u8;
            Rgba([
                40u8.saturating_add(streak * 2),
                140u8.saturating_add(streak),
                210u8.saturating_add(streak / 2),
                255,
            ])
        } else {
            // Pool below waterfall: deep teal ripples.
            let ripple = ((x * 3 + y * 7) % 55) as u8;
            Rgba([20 + ripple / 2, 70 + ripple, 110 + ripple, 255])
        }
    });
    let mask = ImageBuffer::from_fn(src_w, src_h, |x, y| {
        if x < 44 {
            Rgb([0x00, 0x00, 0x00]) // Static
        } else if y < 60 {
            Rgb([0x00, 0xA8, 0xFF]) // Waterfalls
        } else {
            Rgb([0x1B, 0x3B, 0x6F]) // Pools
        }
    });
    write_rgba_png(&base_path, &base);
    write_rgb_image(&mask_path, &mask);

    let out_a = dir.path().join("scene_a");
    let out_b = dir.path().join("scene_b");
    let ramp_path = dir.path().join("preview-ramp.png");

    let json = ok(&[
        "--json",
        "produce",
        "--image",
        s(&base_path),
        "--mask",
        s(&mask_path),
        "--size",
        "64x48",
        "--out",
        s(&out_a),
        "--preview-ramp",
        s(&ramp_path),
        "--title",
        "Waterfall & Pool",
        "--strict",
    ]);
    assert!(json.contains("\"width\":64"), "{json}");
    assert!(json.contains("\"height\":48"), "{json}");

    // Refuses to overwrite without --overwrite.
    assert!(
        !cycl(&[
            "produce",
            "--image",
            s(&base_path),
            "--mask",
            s(&mask_path),
            "--size",
            "64x48",
            "--out",
            s(&out_a),
        ])
        .status
        .success()
    );

    // Second independent run must produce byte-identical scene.png and manifest.json.
    ok(&[
        "produce",
        "--image",
        s(&base_path),
        "--mask",
        s(&mask_path),
        "--size",
        "64x48",
        "--out",
        s(&out_b),
        "--title",
        "Waterfall & Pool",
        "--strict",
    ]);
    assert_eq!(
        std::fs::read(out_a.join("scene.png")).unwrap(),
        std::fs::read(out_b.join("scene.png")).unwrap(),
        "scene.png must be byte-identical across deterministic runs"
    );
    assert_eq!(
        std::fs::read(out_a.join("manifest.json")).unwrap(),
        std::fs::read(out_b.join("manifest.json")).unwrap(),
        "manifest.json must be byte-identical across deterministic runs"
    );

    // Strict image-checking validation passes both on directory and .cycl archive.
    ok(&["validate", "--strict", "--check-images", s(&out_a)]);
    let archive = dir.path().join("scene.cycl");
    ok(&["pack", s(&out_a), "--out", s(&archive)]);
    ok(&["validate", "--strict", "--check-images", s(&archive)]);

    // Verify both `standard` and `blend` modes bake cleanly into APNGs.
    let apng_std = dir.path().join("std.apng");
    let apng_blend = dir.path().join("blend.apng");
    ok(&[
        "render",
        s(&out_a),
        "--out",
        s(&apng_std),
        "--duration",
        "500ms",
        "--fps",
        "10",
        "--blend",
        "standard",
    ]);
    ok(&[
        "render",
        s(&out_a),
        "--out",
        s(&apng_blend),
        "--duration",
        "500ms",
        "--fps",
        "10",
        "--blend",
        "blend",
    ]);
    assert_eq!(decode_apng_frame_count(&apng_std), 5);
    assert_eq!(decode_apng_frame_count(&apng_blend), 5);

    // Verify decoded scene has non-overlapping cycles covering waterfalls + pools sub-bands,
    // all flowing forward smoothly, and static pixels remain invariant.
    let img = IndexedImage::decode("scene.png", &std::fs::read(out_a.join("scene.png")).unwrap())
        .unwrap();
    let manifest =
        CycleManifest::parse("manifest.json", &std::fs::read(out_a.join("manifest.json")).unwrap())
            .unwrap();
    assert!(
        manifest.cycles.len() >= 2,
        "expected waterfall + pool cycles, got {:?}",
        manifest.cycles
    );
    assert_eq!(manifest.cycles[0].name.as_deref(), Some("waterfalls"));
    assert!(
        manifest
            .cycles
            .iter()
            .any(|c| c.name.as_deref().unwrap_or("").starts_with("pools")),
        "expected pools cycles in {:?}",
        manifest.cycles
    );
    for pair in manifest.cycles.windows(2) {
        assert!(
            pair[0].end < pair[1].start,
            "cycles must not overlap: {:?} vs {:?}",
            pair[0],
            pair[1]
        );
    }

    let mut anim = Animator::new(&img.palette, &manifest.cycles, BlendMode::Blend);
    let p0 = anim.palette();
    anim.seek_ms(300.0);
    let p1 = anim.palette();
    // Static slice unchanged.
    let first_anim = usize::from(manifest.cycles[0].start);
    assert_eq!(p0[..first_anim], p1[..first_anim]);
    // Every animated cycle evolved.
    for c in &manifest.cycles {
        assert_ne!(
            p0[usize::from(c.start)..=usize::from(c.end)],
            p1[usize::from(c.start)..=usize::from(c.end)],
            "cycle {:?} did not animate",
            c.name
        );
    }

    // Verify --preview-ramp emitted a valid 1024px-wide RGBA PNG.
    let preview = image::open(&ramp_path).unwrap();
    assert_eq!(preview.width(), 1024);
    assert!(preview.height() >= 64);
}

/// Regression test: high-contrast `pools` and `mist` regions (containing both dark shadows and
/// bright sunlit highlights/splashes) must split into tonally-bounded `forward` closed-wave
/// sub-bands so bright pixels never rotate into dark colors and dark pixels never invert to white.
#[test]
fn high_contrast_pools_and_mist_never_invert_brightness_across_animation() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("base.png");
    let mask_path = dir.path().join("mask.png");

    let (w, h) = (64u32, 48u32);
    // Top half: mist/sunbeam spanning dark shadowed trees (luma ~80) to bright sky/splash (luma ~235).
    // Bottom half: pool spanning dark shoreline shadow (luma ~45) to bright foam ripples (luma ~215).
    let base = ImageBuffer::from_fn(w, h, |x, y| {
        let t = x as f32 / (w - 1) as f32;
        if y < h / 2 {
            let v = (75.0 + t * 165.0) as u8;
            Rgba([v, v.saturating_add(5), v.saturating_sub(15), 255])
        } else {
            let v = (40.0 + t * 175.0) as u8;
            Rgba([v.saturating_sub(15), v.saturating_add(10), v.saturating_add(20), 255])
        }
    });
    let mask = ImageBuffer::from_fn(w, h, |_, y| {
        if y < h / 2 {
            Rgb([0xFF, 0xF2, 0xA6]) // mist / sunbeams
        } else {
            Rgb([0x1B, 0x3B, 0x6F]) // pools
        }
    });
    write_rgba_png(&base_path, &base);
    write_rgb_image(&mask_path, &mask);

    let out_dir = dir.path().join("scene");
    ok(&[
        "produce",
        "--image",
        s(&base_path),
        "--mask",
        s(&mask_path),
        "--out",
        s(&out_dir),
        "--strict",
    ]);
    ok(&["validate", "--strict", "--check-images", s(&out_dir)]);

    let img = IndexedImage::decode("scene.png", &std::fs::read(out_dir.join("scene.png")).unwrap())
        .unwrap();
    let manifest = CycleManifest::parse(
        "manifest.json",
        &std::fs::read(out_dir.join("manifest.json")).unwrap(),
    )
    .unwrap();

    // Every emitted cycle must flow continuously (not Pingpong) and stay tonally bounded.
    assert!(manifest.cycles.len() >= 4, "expected multi-band cycles: {:?}", manifest.cycles);
    for c in &manifest.cycles {
        assert_eq!(
            c.mode,
            cycl_core::CycleMode::Forward,
            "expected continuous forward wave for {:?}, got {:?}",
            c.name,
            c.mode
        );
    }

    // Sample 24 timestamps across a full multi-second loop and verify bright pixels stay bright
    // and dark pixels stay dark!
    let mut anim = Animator::new(&img.palette, &manifest.cycles, BlendMode::Blend);
    let bright_mist_idx = img.pixels[(8 * w + (w - 4)) as usize] as usize;
    let dark_mist_idx = img.pixels[(8 * w + 4) as usize] as usize;
    let bright_pool_idx = img.pixels[((h - 8) * w + (w - 4)) as usize] as usize;
    let dark_pool_idx = img.pixels[((h - 8) * w + 4) as usize] as usize;

    let luma = |rgba: [u8; 4]| {
        0.2126 * f64::from(rgba[0]) + 0.7152 * f64::from(rgba[1]) + 0.0722 * f64::from(rgba[2])
    };

    for step in 0..24 {
        anim.seek_ms(f64::from(step) * 150.0);
        let pal = anim.palette();
        assert!(
            luma(pal[bright_mist_idx]) > 180.0,
            "bright mist dropped too dark at step {step}: {:?}",
            pal[bright_mist_idx]
        );
        assert!(
            luma(pal[dark_mist_idx]) < 150.0,
            "dark mist inverted too bright at step {step}: {:?}",
            pal[dark_mist_idx]
        );
        assert!(
            luma(pal[bright_pool_idx]) > 155.0,
            "bright pool dropped too dark at step {step}: {:?}",
            pal[bright_pool_idx]
        );
        assert!(
            luma(pal[dark_pool_idx]) < 120.0,
            "dark pool inverted too bright at step {step}: {:?}",
            pal[dark_pool_idx]
        );
    }
}

/// Fixture 2: Embers (`#FF6A00` `flow_y` `reverse` + `floyd_steinberg`) + mist (`#FFF2A6`
/// `atkinson`) + static rocks + transparent corner (index `0` lock) + pre-pass options.
#[test]
fn fixture_embers_mist_transparency_and_error_diffusion_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("base.png");
    let mask_path = dir.path().join("mask.png");
    let cfg_path = dir.path().join("mask-effects.toml");

    let (w, h) = (48u32, 36u32);
    let base = ImageBuffer::from_fn(w, h, |x, y| {
        if x < 6 && y < 6 {
            Rgba([0, 0, 0, 0]) // Transparent corner -> must lock index 0
        } else if x < 24 {
            // Static basalt rock.
            let v = (35 + (x * 3 + y * 2) % 35) as u8;
            Rgba([v + 10, v + 5, v, 255])
        } else if y < 18 {
            // Mist / glow above embers.
            let g = (190 + (x + y * 3) % 60) as u8;
            Rgba([g, g.saturating_sub(10), g.saturating_sub(50), 255])
        } else {
            // Fire / embers.
            let f = ((x * 7 + y * 5) % 120) as u8;
            Rgba([220u8.saturating_add(f / 4), 70 + f, 15 + f / 4, 255])
        }
    });
    let mask = ImageBuffer::from_fn(w, h, |x, y| {
        if x < 24 {
            Rgb([0x00, 0x00, 0x00])
        } else if y < 18 {
            Rgb([0xFF, 0xF2, 0xA6])
        } else {
            Rgb([0xFF, 0x6A, 0x00])
        }
    });
    write_rgba_png(&base_path, &base);
    write_rgb_image(&mask_path, &mask);

    std::fs::write(
        &cfg_path,
        r##"
[defaults]
tolerance = 24
dither = "bayer8"
erode_border = 0
min_static_slots = 16
blend_mode = "standard"

[prepass]
denoise = 0.25
saturation = 1.15
flatten = 0.2

[[effects]]
color = [255, 106, 0]
name = "embers"
slots = 12
rate_hz = 9.0
mode = "reverse"
ramp_sort = "flow_y"
dither = "floyd_steinberg"
wavelength = 14.0

[[effects]]
color = "#FFF2A6"
name = "mist"
slots = 10
rate_hz = 3.0
mode = "pingpong"
ramp_sort = "luminance"
dither = "atkinson"
"##,
    )
    .unwrap();

    let out_dir = dir.path().join("scene");
    ok(&[
        "produce",
        "--image",
        s(&base_path),
        "--mask",
        s(&mask_path),
        "--config",
        s(&cfg_path),
        "--out",
        s(&out_dir),
        "--strict",
    ]);
    ok(&["validate", "--strict", "--check-images", s(&out_dir)]);

    let img = IndexedImage::decode("scene.png", &std::fs::read(out_dir.join("scene.png")).unwrap())
        .unwrap();
    let manifest = CycleManifest::parse(
        "manifest.json",
        &std::fs::read(out_dir.join("manifest.json")).unwrap(),
    )
    .unwrap();

    // Index 0 must be locked transparent (`tRNS` alpha == 0) and used by the transparent corner.
    assert_eq!(img.palette[0][3], 0);
    for y in 0..6 {
        for x in 0..6 {
            assert_eq!(img.pixels[(y * w + x) as usize], 0);
        }
    }

    let embers = manifest
        .cycles
        .iter()
        .find(|c| c.name.as_deref() == Some("embers"))
        .unwrap();
    let mist_cycles: Vec<_> = manifest
        .cycles
        .iter()
        .filter(|c| c.name.as_deref().unwrap_or("").starts_with("mist"))
        .collect();
    assert!(!mist_cycles.is_empty());
    let mist_start = mist_cycles.iter().map(|c| c.start).min().unwrap();
    let mist_end = mist_cycles.iter().map(|c| c.end).max().unwrap();

    // Zero cross-region bleeding even with Floyd-Steinberg & Atkinson error diffusion!
    for y in 0..h {
        for x in 0..w {
            if x < 6 && y < 6 {
                continue;
            }
            let idx = img.pixels[(y * w + x) as usize];
            if x < 24 {
                assert!(idx > 0 && idx < embers.start, "static pixel bled: {idx}");
            } else if y < 18 {
                assert!(
                    idx >= mist_start && idx <= mist_end,
                    "mist pixel escaped range: {idx}"
                );
            } else {
                assert!(
                    idx >= embers.start && idx <= embers.end,
                    "embers pixel escaped range: {idx}"
                );
            }
        }
    }
}

/// Fixture 3: AI-style JPEG mask with soft edges, dark-gray static noise (`#181818`), and
/// unmapped-color strict rejection vs non-strict fallback.
#[test]
fn fixture_ai_jpeg_soft_mask_and_strict_unmapped_rejection() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("base.jpg");
    let mask_path = dir.path().join("mask.jpg");
    let bad_mask_path = dir.path().join("bad_mask.png");

    let (w, h) = (64u32, 48u32);
    let base = ImageBuffer::from_fn(w, h, |x, y| {
        Rgb([(40 + x * 2) as u8, (90 + y * 2) as u8, 160])
    });
    // Simulate an AI-generated JPEG mask: dark-gray `#181818` static regions + 1-px soft fringe
    // between waterfall `#00A8FF` and static black.
    let mask = ImageBuffer::from_fn(w, h, |x, y| {
        if (20..44).contains(&x) && (8..40).contains(&y) {
            Rgb([0x00, 0xA8, 0xFF])
        } else if (x == 19 || x == 44) && (8..40).contains(&y) {
            Rgb([0x00, 0x54, 0x80]) // 50% anti-aliased fringe
        } else if y < 20 {
            Rgb([0x18, 0x18, 0x18]) // dark-gray AI static drift
        } else {
            Rgb([0x00, 0x00, 0x00])
        }
    });
    write_rgb_image(&base_path, &base);
    write_rgb_image(&mask_path, &mask);

    // Default tolerance (48) + erode_border (1) absorbs the JPEG fringe and dark-gray static drift.
    let out_ok = dir.path().join("ok_scene");
    ok(&[
        "produce",
        "--image",
        s(&base_path),
        "--mask",
        s(&mask_path),
        "--out",
        s(&out_ok),
        "--strict",
    ]);
    ok(&["validate", "--strict", "--check-images", s(&out_ok)]);

    // Solid unconfigured magenta region (12x12) must fail under --strict, warn in non-strict.
    let bad_mask = ImageBuffer::from_fn(w, h, |x, y| {
        if (10..22).contains(&x) && (10..22).contains(&y) {
            Rgb([0xFF, 0x00, 0xFF])
        } else {
            Rgb([0x00, 0x00, 0x00])
        }
    });
    write_rgb_image(&bad_mask_path, &bad_mask);

    let strict_out = cycl(&[
        "produce",
        "--image",
        s(&base_path),
        "--mask",
        s(&bad_mask_path),
        "--out",
        s(&dir.path().join("strict_fail")),
        "--strict",
    ]);
    assert!(!strict_out.status.success());
    assert!(
        String::from_utf8_lossy(&strict_out.stderr).contains("#FF00FF"),
        "{}",
        String::from_utf8_lossy(&strict_out.stderr)
    );

    let lenient_json = ok(&[
        "--json",
        "produce",
        "--image",
        s(&base_path),
        "--mask",
        s(&bad_mask_path),
        "--out",
        s(&dir.path().join("lenient_ok")),
    ]);
    assert!(lenient_json.contains("unmapped_mask_colors"), "{lenient_json}");
}

/// Slot overflow fails in `--strict` mode and auto-clamps with a warning in non-strict mode.
#[test]
fn slot_overflow_strict_fails_and_nonstrict_clamps_validly() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("base.png");
    let mask_path = dir.path().join("mask.png");
    let cfg_path = dir.path().join("overflow.toml");

    let (w, h) = (32u32, 32u32);
    let base = ImageBuffer::from_fn(w, h, |x, y| {
        Rgba([(x * 7) as u8, (y * 7) as u8, 128, 255])
    });
    let mask = ImageBuffer::from_fn(w, h, |x, _| {
        if x < 10 {
            Rgb([0x00, 0x00, 0x00])
        } else if x < 21 {
            Rgb([0x00, 0xA8, 0xFF])
        } else {
            Rgb([0xFF, 0x6A, 0x00])
        }
    });
    write_rgba_png(&base_path, &base);
    write_rgb_image(&mask_path, &mask);

    std::fs::write(
        &cfg_path,
        r##"
[defaults]
erode_border = 0
min_static_slots = 32

[[effects]]
color = "#00A8FF"
name = "a"
slots = 150
rate_hz = 6.0

[[effects]]
color = "#FF6A00"
name = "b"
slots = 150
rate_hz = 6.0
"##,
    )
    .unwrap();

    // 150 + 150 = 300 > 256 - 32 = 224 -> fails in --strict.
    let strict_out = cycl(&[
        "produce",
        "--image",
        s(&base_path),
        "--mask",
        s(&mask_path),
        "--config",
        s(&cfg_path),
        "--out",
        s(&dir.path().join("overflow_strict")),
        "--strict",
    ]);
    assert!(!strict_out.status.success());

    // Non-strict auto-clamps proportionally and produces a strictly valid scene!
    let clamped_dir = dir.path().join("overflow_clamped");
    let json = ok(&[
        "--json",
        "produce",
        "--image",
        s(&base_path),
        "--mask",
        s(&mask_path),
        "--config",
        s(&cfg_path),
        "--out",
        s(&clamped_dir),
    ]);
    assert!(json.contains("slots_clamped"), "{json}");
    ok(&["validate", "--strict", "--check-images", s(&clamped_dir)]);
}

/// Configurable `angle_deg` in `mask-effects.toml` controls shimmer travel direction cleanly.
#[test]
fn configurable_shimmer_angle_deg_changes_scene_deterministically() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("base.png");
    let mask_path = dir.path().join("mask.png");

    let (w, h) = (48u32, 48u32);
    let base = ImageBuffer::from_fn(w, h, |x, y| {
        let v = (180 + ((x + y) / 3).min(60)) as u8;
        Rgba([v, v, v.saturating_sub(15), 255])
    });
    let mask = ImageBuffer::from_fn(w, h, |_, _| Rgb([0xFF, 0xF2, 0xA6]));
    write_rgba_png(&base_path, &base);
    write_rgb_image(&mask_path, &mask);

    let cfg_0 = dir.path().join("angle_0.toml");
    let cfg_110 = dir.path().join("angle_110.toml");
    let make_toml = |angle: f32| {
        format!(
            r##"
[defaults]
erode_border = 0

[[effects]]
color = "#FFF2A6"
name = "mist"
slots = 24
rate_hz = 3.5
mode = "forward"
ramp_sort = "luminance"
wavelength = 20.0
bands = 4
shimmer = 0.08
angle_deg = {angle}
"##
        )
    };
    std::fs::write(&cfg_0, make_toml(0.0)).unwrap();
    std::fs::write(&cfg_110, make_toml(110.0)).unwrap();

    let out_0 = dir.path().join("scene_0");
    let out_110 = dir.path().join("scene_110");
    ok(&[
        "produce",
        "--image",
        s(&base_path),
        "--mask",
        s(&mask_path),
        "--config",
        s(&cfg_0),
        "--out",
        s(&out_0),
        "--strict",
    ]);
    ok(&[
        "produce",
        "--image",
        s(&base_path),
        "--mask",
        s(&mask_path),
        "--config",
        s(&cfg_110),
        "--out",
        s(&out_110),
        "--strict",
    ]);
    ok(&["validate", "--strict", "--check-images", s(&out_0)]);
    ok(&["validate", "--strict", "--check-images", s(&out_110)]);

    assert_ne!(
        std::fs::read(out_0.join("scene.png")).unwrap(),
        std::fs::read(out_110.join("scene.png")).unwrap(),
        "different angle_deg configs must produce different shimmer projections"
    );
}
