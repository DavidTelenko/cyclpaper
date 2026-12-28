//! Legacy source conversion. Supports `canvascycle` scene exports (`*.LBM.json`) and
//! `effectgames/worlds` prebuilt scene caches (`CanvasCycle.initScene(...)`).
//!
//! Those files are JavaScript object literals (unquoted keys, single quoted strings) holding a
//! palette, per-slot cycle definitions and one palette index per pixel.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args as ClapArgs, ValueEnum};
use cycl_core::manifest::{DEFAULT_IMAGE, DEFAULT_MANIFEST};
use cycl_core::pack::{
    ClockTime, DEFAULT_VARIANTS_DIR, PACK_FILE, PACK_SCHEMA_URL, PackManifest, ScheduleHints,
    Transitions, VariantEntry,
};
use cycl_core::{Cycle, CycleManifest, CycleMode, IndexedImage};
use serde::{Deserialize, Serialize};

use crate::out::Output;

/// canvascycle `Palette.CYCLE_SPEED`: cycle `rate` units per palette step per second.
const CYCLE_RATE_UNITS: f64 = 280.0;

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum From {
    Auto,
    Canvascycle,
    Worlds,
}

#[derive(ClapArgs)]
pub struct Args {
    input: PathBuf,
    /// Output directory (created when missing).
    #[arg(long)]
    out: PathBuf,
    #[arg(long, value_enum, default_value = "auto")]
    from: From,
    /// Manifest or pack title.
    #[arg(long)]
    title: Option<String>,
    /// Pack identifier slug (worlds packs; defaults to output directory name).
    #[arg(long)]
    pack: Option<String>,
    /// Remap a palette index across all worlds timeline stops (`INDEX=R,G,B`, repeatable).
    #[arg(long, value_parser = parse_remap)]
    remap: Vec<(u8, [u8; 3])>,
    /// Replace existing output files.
    #[arg(long)]
    overwrite: bool,
}

fn parse_remap(s: &str) -> Result<(u8, [u8; 3]), String> {
    let (idx, rgb) = s
        .split_once('=')
        .ok_or_else(|| format!("invalid remap `{s}` (expected INDEX=R,G,B)"))?;
    let idx: u8 = idx
        .parse()
        .map_err(|_| format!("invalid palette index `{idx}`"))?;
    let parts: Vec<&str> = rgb.split(',').collect();
    if parts.len() != 3 {
        return Err(format!("invalid RGB `{rgb}` (expected R,G,B)"));
    }
    let r: u8 = parts[0]
        .parse()
        .map_err(|_| format!("invalid red `{}`", parts[0]))?;
    let g: u8 = parts[1]
        .parse()
        .map_err(|_| format!("invalid green `{}`", parts[1]))?;
    let b: u8 = parts[2]
        .parse()
        .map_err(|_| format!("invalid blue `{}`", parts[2]))?;
    Ok((idx, [r, g, b]))
}

#[derive(Deserialize)]
struct RawCycle {
    reverse: u8,
    rate: u32,
    low: u16,
    high: u16,
}

#[derive(Deserialize)]
struct RawScene {
    width: u32,
    height: u32,
    colors: Vec<[u8; 3]>,
    cycles: Vec<RawCycle>,
    pixels: Vec<u8>,
}

/// Rewrites a JS object literal into JSON: quotes bare keys and converts `'` strings.
fn js_to_json(src: &str) -> String {
    let mut out = String::with_capacity(src.len() + src.len() / 8);
    let mut chars = src.chars().peekable();
    let mut in_string: Option<char> = None;
    let mut prev = ' ';
    while let Some(c) = chars.next() {
        match in_string {
            Some(q) if c == q => {
                out.push('"');
                in_string = None;
            }
            Some(_) => out.push(if c == '"' { '\'' } else { c }),
            None if c == '\'' || c == '"' => {
                out.push('"');
                in_string = Some(c);
            }
            None if (prev == '{' || prev == ',') && (c.is_ascii_alphabetic() || c == '_') => {
                out.push('"');
                out.push(c);
                while let Some(&n) = chars.peek() {
                    if n.is_ascii_alphanumeric() || n == '_' {
                        out.push(n);
                        chars.next();
                    } else {
                        break;
                    }
                }
                out.push('"');
            }
            None => out.push(c),
        }
        if !c.is_whitespace() {
            prev = c;
        }
    }
    out
}

fn mode_of(reverse: u8) -> Result<CycleMode> {
    Ok(match reverse {
        0 | 1 => CycleMode::Forward,
        2 => CycleMode::Reverse,
        3 => CycleMode::Pingpong,
        r => {
            bail!("unsupported canvascycle cycle type {r} (sine waves are not part of the format)")
        }
    })
}

#[derive(Deserialize)]
struct RawPalette {
    colors: Vec<[u8; 3]>,
}

#[derive(Deserialize)]
struct RawWorldsScene {
    base: RawScene,
    palettes: BTreeMap<String, RawPalette>,
    timeline: BTreeMap<String, String>,
}

/// Strips a `CanvasCycle.initScene(...);` JSONP wrapper when present.
fn strip_worlds_wrapper(src: &str) -> Option<&str> {
    let trimmed = src.trim();
    let rest = trimmed.strip_prefix("CanvasCycle.initScene(")?;
    let rest = rest.trim_end().trim_end_matches(';').trim_end();
    rest.strip_suffix(')')
}

fn convert_cycles(raw_cycles: &[RawCycle], palette_len: usize) -> Result<Vec<Cycle>> {
    let mut cycles = Vec::new();
    for (i, c) in raw_cycles.iter().enumerate() {
        // Inactive or degenerate (single slot) cycles do nothing.
        if c.rate == 0 || c.low >= c.high {
            continue;
        }
        let (start, end) = (u8::try_from(c.low), u8::try_from(c.high));
        let (Ok(start), Ok(end)) = (start, end) else {
            bail!("cycle {i}: range {}..={} exceeds 255", c.low, c.high);
        };
        ensure!(
            usize::from(end) < palette_len,
            "cycle {i}: range {start}..={end} outside the palette"
        );
        cycles.push(Cycle {
            name: Some(format!("range_{start}_{end}")),
            start,
            end,
            rate_hz: f64::from(c.rate) / CYCLE_RATE_UNITS,
            mode: mode_of(c.reverse).with_context(|| format!("cycle {i}"))?,
        });
    }
    Ok(cycles)
}

/// Converts the source text into an image and manifest (without title/image name).
fn convert_canvascycle(src: &str) -> Result<(IndexedImage, Vec<Cycle>)> {
    let raw: RawScene =
        serde_json::from_str(&js_to_json(src)).context("not a canvascycle scene")?;
    ensure!(
        !raw.colors.is_empty() && raw.colors.len() <= 256,
        "palette must hold 1..=256 colors"
    );
    if let Some(&max) = raw.pixels.iter().max() {
        ensure!(
            usize::from(max) < raw.colors.len(),
            "pixel index {max} outside the {} color palette",
            raw.colors.len()
        );
    }
    let cycles = convert_cycles(&raw.cycles, raw.colors.len())?;
    let palette = raw.colors.iter().map(|&[r, g, b]| [r, g, b, 255]).collect();
    Ok((
        IndexedImage::new(raw.width, raw.height, palette, raw.pixels)?,
        cycles,
    ))
}

struct WorldsPack {
    image: IndexedImage,
    cycles: Vec<Cycle>,
    /// `(variant_name, clock_time, palette_rgb)` sorted by clock time.
    stops: Vec<(String, ClockTime, Vec<[u8; 3]>)>,
}

fn convert_worlds(src: &str, remaps: &[(u8, [u8; 3])]) -> Result<WorldsPack> {
    let inner = strip_worlds_wrapper(src).unwrap_or(src);
    let raw: RawWorldsScene =
        serde_json::from_str(&js_to_json(inner)).context("not a worlds scene")?;
    ensure!(
        !raw.base.colors.is_empty() && raw.base.colors.len() <= 256,
        "base palette must hold 1..=256 colors"
    );
    if let Some(&max) = raw.base.pixels.iter().max() {
        ensure!(
            usize::from(max) < raw.base.colors.len(),
            "pixel index {max} outside the {} color palette",
            raw.base.colors.len()
        );
    }
    let cycles = convert_cycles(&raw.base.cycles, raw.base.colors.len())?;
    let mut base_colors = raw.base.colors;
    for &(idx, rgb) in remaps {
        if let Some(slot) = base_colors.get_mut(usize::from(idx)) {
            *slot = rgb;
        }
    }
    let base_palette = base_colors
        .iter()
        .map(|&[r, g, b]| [r, g, b, 255])
        .collect();
    let image = IndexedImage::new(
        raw.base.width,
        raw.base.height,
        base_palette,
        raw.base.pixels,
    )?;

    let mut parsed_stops: Vec<(u32, String)> = Vec::with_capacity(raw.timeline.len());
    for (offset_str, pal_key) in &raw.timeline {
        let secs: u32 = offset_str
            .parse()
            .with_context(|| format!("invalid timeline offset `{offset_str}`"))?;
        parsed_stops.push((secs % ClockTime::SECONDS_PER_DAY, pal_key.clone()));
    }
    parsed_stops.sort_by_key(|(s, _)| *s);
    ensure!(
        !parsed_stops.is_empty(),
        "worlds scene has an empty timeline"
    );

    let mut stops = Vec::with_capacity(parsed_stops.len());
    for (secs, pal_key) in parsed_stops {
        let pal = raw
            .palettes
            .get(&pal_key)
            .with_context(|| format!("timeline references missing palette `{pal_key}`"))?;
        ensure!(
            !pal.colors.is_empty() && pal.colors.len() <= 256,
            "palette `{pal_key}` must hold 1..=256 colors"
        );
        let mut colors = pal.colors.clone();
        for &(idx, rgb) in remaps {
            if let Some(slot) = colors.get_mut(usize::from(idx)) {
                *slot = rgb;
            }
        }
        let clock = ClockTime::from_seconds(secs);
        let name = format!("t_{}", clock.to_string().replace(':', "_"));
        stops.push((name, clock, colors));
    }
    Ok(WorldsPack {
        image,
        cycles,
        stops,
    })
}

#[derive(Serialize)]
struct Converted {
    manifest: PathBuf,
    image: PathBuf,
    cycles: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    variants: Option<usize>,
}

pub fn run(out: &Output, args: Args) -> Result<ExitCode> {
    let src =
        std::fs::read_to_string(&args.input).with_context(|| args.input.display().to_string())?;
    let is_worlds = match args.from {
        From::Worlds => true,
        From::Canvascycle => false,
        From::Auto => strip_worlds_wrapper(&src).is_some(),
    };
    if is_worlds {
        return run_worlds(out, &args, &src);
    }
    let (image, cycles) =
        convert_canvascycle(&src).with_context(|| args.input.display().to_string())?;
    let manifest_path = args.out.join(DEFAULT_MANIFEST);
    let image_path = args.out.join(DEFAULT_IMAGE);
    super::check_overwrite(&manifest_path, args.overwrite)?;
    super::check_overwrite(&image_path, args.overwrite)?;

    let mut manifest = CycleManifest::new(cycles);
    manifest.title = args.title;
    std::fs::create_dir_all(&args.out).with_context(|| args.out.display().to_string())?;
    std::fs::write(&image_path, image.encode()?)
        .with_context(|| image_path.display().to_string())?;
    std::fs::write(&manifest_path, manifest.to_json())
        .with_context(|| manifest_path.display().to_string())?;
    let converted = Converted {
        manifest: manifest_path,
        image: image_path,
        cycles: manifest.cycles.len(),
        variants: None,
    };
    out.emit(&converted, || {
        format!(
            "wrote {} and {} ({} cycles)",
            converted.manifest.display(),
            converted.image.display(),
            converted.cycles
        )
    });
    Ok(ExitCode::SUCCESS)
}

fn run_worlds(out: &Output, args: &Args, src: &str) -> Result<ExitCode> {
    let worlds =
        convert_worlds(src, &args.remap).with_context(|| args.input.display().to_string())?;
    let pack_path = args.out.join(PACK_FILE);
    let image_path = args.out.join(DEFAULT_IMAGE);
    super::check_overwrite(&pack_path, args.overwrite)?;
    super::check_overwrite(&image_path, args.overwrite)?;

    let pack_slug = args.pack.clone().unwrap_or_else(|| {
        args.out
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("pack")
            .to_owned()
    });
    let mut variants = BTreeMap::new();
    let mut clock = BTreeMap::new();
    // Pick the stop closest to midday (12:00) as default_variant so static previews look bright.
    let default_variant = worlds
        .stops
        .iter()
        .min_by_key(|(_, t, _)| t.seconds().abs_diff(12 * 3600))
        .map(|(n, _, _)| n.clone())
        .unwrap_or_else(|| worlds.stops[0].0.clone());

    std::fs::create_dir_all(&args.out).with_context(|| args.out.display().to_string())?;
    std::fs::write(&image_path, worlds.image.encode()?)
        .with_context(|| image_path.display().to_string())?;

    for (name, time, palette) in &worlds.stops {
        let vdir = args.out.join(DEFAULT_VARIANTS_DIR).join(name);
        let vmanifest_path = vdir.join(DEFAULT_MANIFEST);
        super::check_overwrite(&vmanifest_path, args.overwrite)?;
        std::fs::create_dir_all(&vdir).with_context(|| vdir.display().to_string())?;
        let mut m = CycleManifest::new(worlds.cycles.clone());
        m.title = args.title.as_ref().map(|t| format!("{t} - {time}"));
        m.palette = Some(palette.clone());
        std::fs::write(&vmanifest_path, m.to_json())
            .with_context(|| vmanifest_path.display().to_string())?;
        variants.insert(name.clone(), VariantEntry::default());
        clock.insert(name.clone(), *time);
    }

    let pack = PackManifest {
        schema: Some(PACK_SCHEMA_URL.to_owned()),
        version: cycl_core::manifest::Version,
        pack: pack_slug,
        title: args.title.clone(),
        default_variant,
        image: Some(DEFAULT_IMAGE.to_owned()),
        variants_dir: DEFAULT_VARIANTS_DIR.to_owned(),
        variants,
        transitions: Transitions::default(),
        schedule_hints: ScheduleHints { clock },
    };
    std::fs::write(&pack_path, pack.to_json()).with_context(|| pack_path.display().to_string())?;
    let converted = Converted {
        manifest: pack_path,
        image: image_path,
        cycles: worlds.cycles.len(),
        variants: Some(worlds.stops.len()),
    };
    out.emit(&converted, || {
        format!(
            "wrote {} and {} ({} variants, {} cycles)",
            converted.manifest.display(),
            converted.image.display(),
            worlds.stops.len(),
            converted.cycles
        )
    });
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "{filename:'T.LBM',width:2,height:2,colors:[[0,0,0],[255,0,0],[0,255,0],[0,0,255]],\
        cycles:[{reverse:0,rate:0,low:0,high:0},{reverse:2,rate:560,low:1,high:3},{reverse:3,rate:280,low:0,high:1},{reverse:0,rate:9,low:2,high:2}],\
        pixels:[0,1,2,3]}";

    #[test]
    fn js_literal_becomes_json() {
        let json = js_to_json("{a:'x:y,z',b:[{c_1:2}]}");
        assert_eq!(json, r#"{"a":"x:y,z","b":[{"c_1":2}]}"#);
    }

    #[test]
    fn converts_palette_cycles_and_pixels() {
        let (image, cycles) = convert_canvascycle(SAMPLE).unwrap();
        assert_eq!((image.width, image.height), (2, 2));
        assert_eq!(image.palette[1], [255, 0, 0, 255]);
        assert_eq!(image.pixels, [0, 1, 2, 3]);
        // Inactive and single-slot cycles are dropped; rate is units / 280.
        assert_eq!(cycles.len(), 2);
        assert_eq!(
            (
                cycles[0].start,
                cycles[0].end,
                cycles[0].rate_hz,
                cycles[0].mode
            ),
            (1, 3, 2.0, CycleMode::Reverse)
        );
        assert_eq!(
            (cycles[1].rate_hz, cycles[1].mode),
            (1.0, CycleMode::Pingpong)
        );
    }

    #[test]
    fn rejects_bad_input() {
        let e = |s: &str| format!("{:#}", convert_canvascycle(s).err().unwrap());
        assert!(e("nope").contains("not a canvascycle scene"));
        assert!(
            e(&SAMPLE.replace("pixels:[0,1,2,3]", "pixels:[0,1,2,9]")).contains("pixel index 9")
        );
        assert!(e(&SAMPLE.replace("high:3", "high:7")).contains("outside the palette"));
        assert!(
            e(&SAMPLE.replace("reverse:2", "reverse:4"))
                .contains("unsupported canvascycle cycle type 4")
        );
    }

    #[test]
    fn converts_worlds_scene_with_remaps() {
        let src = format!(
            "CanvasCycle.initScene({{base:{SAMPLE},palettes:{{\"p1\":{{colors:[[1,2,3],[4,5,6],[7,8,9],[10,11,12]]}},\"p2\":{{colors:[[20,21,22],[23,24,25],[26,27,28],[29,30,31]]}}}},timeline:{{\"21600\":\"p1\",\"64800\":\"p2\"}}}});"
        );
        let worlds = convert_worlds(&src, &[(0, [99, 98, 97])]).unwrap();
        assert_eq!(worlds.stops.len(), 2);
        assert_eq!(worlds.stops[0].0, "t_06_00");
        assert_eq!(worlds.stops[0].1.to_string(), "06:00");
        assert_eq!(worlds.stops[0].2[0], [99, 98, 97]);
        assert_eq!(worlds.stops[1].0, "t_18_00");
        assert_eq!(worlds.stops[1].2[1], [23, 24, 25]);
    }
}
