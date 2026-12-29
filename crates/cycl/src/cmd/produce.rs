//! Mask-guided image-to-color-cycle scene producer (`cycl produce`).
//!
//! Decodes a base artwork image and semantic mask (PNG, JPEG, WebP), normalizes EXIF
//! orientation, downscales to pixel-art resolution (nearest-neighbor only for the mask),
//! partitions the 256-color CLUT, and writes `scene.png`, `manifest.json`, and an optional
//! `--preview-ramp` PNG debug strip.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use clap::Args as ClapArgs;
use cycl_core::manifest::{DEFAULT_IMAGE, DEFAULT_MANIFEST};
use cycl_core::produce::{
    ProduceConfig, ProduceOptions, ProduceWarning, build_preview_ramp_rgba, produce_scene,
    resize_nearest_rgb,
};
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageReader};
use serde::Serialize;

use crate::out::Output;

use super::Blend;

/// Default maximum width (Mark Ferrari pixel-art scale) when `--size` is omitted.
const DEFAULT_PIXEL_ART_MAX_WIDTH: u32 = 640;

/// Parsed `--size` argument: either exact `WxH` or single target width `W` (preserving aspect).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetSize {
    Exact(u32, u32),
    Width(u32),
}

fn parse_size(s: &str) -> Result<TargetSize, String> {
    let trimmed = s.trim();
    if let Some((w_str, h_str)) = trimmed.split_once(['x', 'X']) {
        let w: u32 = w_str
            .parse()
            .map_err(|_| format!("invalid width `{w_str}` in --size `{s}`"))?;
        let h: u32 = h_str
            .parse()
            .map_err(|_| format!("invalid height `{h_str}` in --size `{s}`"))?;
        if w == 0 || h == 0 {
            return Err(format!("--size dimensions must be > 0, got `{s}`"));
        }
        Ok(TargetSize::Exact(w, h))
    } else {
        let w: u32 = trimmed
            .parse()
            .map_err(|_| format!("invalid --size `{s}` (expected WxH or W)"))?;
        if w == 0 {
            return Err(format!("--size width must be > 0, got `{s}`"));
        }
        Ok(TargetSize::Width(w))
    }
}

/// Resolves output dimensions: explicit `WxH`, aspect-preserving width `W`, or automatic
/// aspect-preserving downscale to 640 px wide for high-res inputs.
pub fn resolve_target_size(src_w: u32, src_h: u32, requested: Option<TargetSize>) -> (u32, u32) {
    let scale_width = |w: u32| -> (u32, u32) {
        let h = ((u64::from(src_h) * u64::from(w) + u64::from(src_w) / 2) / u64::from(src_w))
            .max(1) as u32;
        (w, h)
    };
    match requested {
        Some(TargetSize::Exact(w, h)) => (w, h),
        Some(TargetSize::Width(w)) => scale_width(w),
        None if src_w > DEFAULT_PIXEL_ART_MAX_WIDTH => scale_width(DEFAULT_PIXEL_ART_MAX_WIDTH),
        None => (src_w, src_h),
    }
}

#[derive(ClapArgs)]
pub struct Args {
    /// Base artwork image path (PNG, JPEG, WebP).
    #[arg(long)]
    image: PathBuf,
    /// Semantic mask image path (PNG, JPEG, WebP; resized with nearest-neighbor only).
    #[arg(long)]
    mask: PathBuf,
    /// Optional `mask-effects.toml` config (uses built-in 6-color semantic defaults if omitted).
    #[arg(long)]
    config: Option<PathBuf>,
    /// Output resolution (`WxH` or target width `W` preserving aspect; defaults to <= 640px wide).
    #[arg(long, value_parser = parse_size)]
    size: Option<TargetSize>,
    /// Output directory (emits `scene.png` and `manifest.json`).
    #[arg(long)]
    out: PathBuf,
    /// Fail on unmapped mask colors or palette slot overflow.
    #[arg(long)]
    strict: bool,
    /// Optional debug PNG path showing the `PLTE` palette strip and `[start..=end]` brackets.
    #[arg(long)]
    preview_ramp: Option<PathBuf>,
    /// Optional manifest title.
    #[arg(long)]
    title: Option<String>,
    /// Override emitted manifest `blend_mode`.
    #[arg(long, value_enum)]
    blend: Option<Blend>,
    /// Replace existing output files.
    #[arg(long)]
    overwrite: bool,
}

#[derive(Serialize)]
struct ProducedCycleSummary {
    name: String,
    start: u8,
    end: u8,
    slots: usize,
    pixels: usize,
}

#[derive(Serialize)]
struct ProducedReport {
    manifest: PathBuf,
    image: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview_ramp: Option<PathBuf>,
    width: u32,
    height: u32,
    palette_colors: usize,
    static_slots: usize,
    cycles: Vec<ProducedCycleSummary>,
    warnings: Vec<ProduceWarning>,
}

/// Decodes an image file and applies EXIF orientation so pixel grids stay aligned.
fn decode_oriented(path: &Path) -> Result<DynamicImage> {
    let reader = ImageReader::open(path)
        .with_context(|| path.display().to_string())?
        .with_guessed_format()
        .with_context(|| format!("{}: unable to detect image format", path.display()))?;
    let mut decoder = reader
        .into_decoder()
        .with_context(|| format!("{}: failed to initialize decoder", path.display()))?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)
        .with_context(|| format!("{}: failed to decode image", path.display()))?;
    img.apply_orientation(orientation);
    Ok(img)
}

/// Loads `mask-effects.toml` if provided, or returns built-in 6-color semantic defaults.
pub fn load_config(path: Option<&Path>) -> Result<ProduceConfig> {
    match path {
        Some(p) => {
            let text = std::fs::read_to_string(p).with_context(|| p.display().to_string())?;
            let cfg: ProduceConfig =
                toml::from_str(&text).with_context(|| format!("{}: invalid TOML", p.display()))?;
            cfg.validate(&p.display().to_string())?;
            Ok(cfg)
        }
        None => {
            let cfg = ProduceConfig::default();
            cfg.validate("<defaults>")?;
            Ok(cfg)
        }
    }
}

/// Encodes an RGBA8 image buffer to PNG bytes.
fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::High);
        let mut writer = enc.write_header().context("preview ramp PNG header")?;
        writer
            .write_image_data(rgba)
            .context("preview ramp PNG data")?;
        writer.finish().context("preview ramp PNG finish")?;
    }
    Ok(out)
}

pub fn run(out: &Output, args: Args) -> Result<ExitCode> {
    let config = load_config(args.config.as_deref())?;

    let manifest_path = args.out.join(DEFAULT_MANIFEST);
    let image_path = args.out.join(DEFAULT_IMAGE);
    super::check_overwrite(&manifest_path, args.overwrite)?;
    super::check_overwrite(&image_path, args.overwrite)?;
    if let Some(preview) = &args.preview_ramp {
        super::check_overwrite(preview, args.overwrite)?;
    }

    let base_img = decode_oriented(&args.image)?;
    let mask_img = decode_oriented(&args.mask)?;
    ensure!(
        base_img.width() > 0 && base_img.height() > 0,
        "{}: empty image",
        args.image.display()
    );
    ensure!(
        mask_img.width() > 0 && mask_img.height() > 0,
        "{}: empty mask",
        args.mask.display()
    );

    let (target_w, target_h) = resolve_target_size(base_img.width(), base_img.height(), args.size);
    out.debug(|| {
        format!(
            "base {}x{}, mask {}x{} -> target {}x{}",
            base_img.width(),
            base_img.height(),
            mask_img.width(),
            mask_img.height(),
            target_w,
            target_h
        )
    });

    // Base image: crisp pixel-art resize preserving silhouette sharpness.
    let resized_base = if (base_img.width(), base_img.height()) == (target_w, target_h) {
        base_img.to_rgba8()
    } else {
        base_img
            .resize_exact(target_w, target_h, FilterType::CatmullRom)
            .to_rgba8()
    };
    let image_rgba: Vec<[u8; 4]> = resized_base
        .pixels()
        .map(|p| [p[0], p[1], p[2], p[3]])
        .collect();

    // Mask image: strictly nearest-neighbor resize (never interpolated).
    let mask_rgb_src = mask_img.to_rgb8();
    let mask_raw: Vec<[u8; 3]> = mask_rgb_src.pixels().map(|p| [p[0], p[1], p[2]]).collect();
    let mask_rgb = resize_nearest_rgb(
        &mask_raw,
        mask_rgb_src.width(),
        mask_rgb_src.height(),
        target_w,
        target_h,
    );

    let options = ProduceOptions {
        title: args.title,
        blend_mode: args.blend.map(Into::into),
        strict: args.strict,
    };

    let produced = produce_scene(
        target_w,
        target_h,
        &image_rgba,
        &mask_rgb,
        &config,
        &options,
    )?;

    std::fs::create_dir_all(&args.out).with_context(|| args.out.display().to_string())?;
    std::fs::write(&image_path, produced.image.encode()?)
        .with_context(|| image_path.display().to_string())?;
    std::fs::write(&manifest_path, produced.manifest.to_json())
        .with_context(|| manifest_path.display().to_string())?;

    if let Some(preview_path) = &args.preview_ramp {
        if let Some(parent) = preview_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).with_context(|| parent.display().to_string())?;
        }
        let (pw, ph, rgba) = build_preview_ramp_rgba(&produced);
        let bytes = encode_rgba_png(pw, ph, &rgba)?;
        std::fs::write(preview_path, bytes).with_context(|| preview_path.display().to_string())?;
    }

    if !out.json && !out.quiet {
        for w in &produced.warnings {
            eprintln!("warning [{}]: {}", w.code, w.message);
        }
    }

    let cycles: Vec<ProducedCycleSummary> = produced
        .layout
        .effects
        .iter()
        .zip(&produced.effect_pixels)
        .map(|(eff, (_, px))| ProducedCycleSummary {
            name: eff.name.clone(),
            start: eff.start,
            end: eff.end,
            slots: eff.slots(),
            pixels: *px,
        })
        .collect();

    if produced.image.palette.is_empty() {
        bail!("internal error: produced empty palette");
    }

    let report = ProducedReport {
        manifest: manifest_path,
        image: image_path,
        preview_ramp: args.preview_ramp,
        width: target_w,
        height: target_h,
        palette_colors: produced.image.palette.len(),
        static_slots: produced.layout.static_budget,
        cycles,
        warnings: produced.warnings,
    };

    out.emit(&report, || {
        let cycle_desc = if report.cycles.is_empty() {
            "0 cycles".to_owned()
        } else {
            let list = report
                .cycles
                .iter()
                .map(|c| format!("{} [{}..={}]", c.name, c.start, c.end))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{} cycles ({list})", report.cycles.len())
        };
        format!(
            "wrote {} and {} ({}x{}, {} colors, {cycle_desc})",
            report.manifest.display(),
            report.image.display(),
            report.width,
            report.height,
            report.palette_colors
        )
    });

    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_size_exact_and_width() {
        assert_eq!(parse_size("640x360").unwrap(), TargetSize::Exact(640, 360));
        assert_eq!(parse_size("320X240").unwrap(), TargetSize::Exact(320, 240));
        assert_eq!(parse_size("640").unwrap(), TargetSize::Width(640));
        assert!(parse_size("0x100").is_err());
        assert!(parse_size("abc").is_err());
    }

    #[test]
    fn resolves_aspect_preserving_default_size() {
        // 16:9 2688x1512 automatically pixelates to 640x360.
        assert_eq!(resolve_target_size(2688, 1512, None), (640, 360));
        // Small images keep native dimensions when --size is omitted.
        assert_eq!(resolve_target_size(320, 200, None), (320, 200));
        // Explicit width preserves aspect ratio.
        assert_eq!(
            resolve_target_size(2688, 1512, Some(TargetSize::Width(960))),
            (960, 540)
        );
    }

    #[test]
    fn parses_mask_effects_toml() {
        let toml_src = r##"
[defaults]
tolerance = 32
dither = "bayer4"
erode_border = 1
min_static_slots = 32
blend_mode = "blend"

[prepass]
denoise = 0.1
saturation = 1.1
flatten = 0.0

[[effects]]
color = "#00A8FF"
name = "waterfalls"
slots = 16
rate_hz = 10.0
mode = "forward"
ramp_sort = "flow_y"

[[effects]]
color = [27, 59, 111]
name = "pools"
slots = 12
rate_hz = 4.0
mode = "pingpong"
ramp_sort = "luminance"
dither = "atkinson"
"##;
        let cfg: ProduceConfig = toml::from_str(toml_src).unwrap();
        cfg.validate("mask-effects.toml").unwrap();
        assert_eq!(cfg.defaults.tolerance, 32);
        assert_eq!(cfg.effects.len(), 2);
        assert_eq!(cfg.effects[0].name, "waterfalls");
        assert_eq!(cfg.effects[1].color.rgb(), [27, 59, 111]);
    }
}
