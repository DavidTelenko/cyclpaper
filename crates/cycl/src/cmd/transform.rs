//! Legacy source conversion. v1 scope: `canvascycle` scene exports (`*.LBM.json`).
//!
//! Those files are JavaScript object literals (unquoted keys, single quoted strings) holding a
//! palette, per-slot cycle definitions and one palette index per pixel.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args as ClapArgs, ValueEnum};
use cycl_core::{Cycle, CycleManifest, CycleMode, IndexedImage};
use serde::{Deserialize, Serialize};

use crate::out::Output;

/// canvascycle `Palette.CYCLE_SPEED`: cycle `rate` units per palette step per second.
const CYCLE_RATE_UNITS: f64 = 280.0;

#[derive(Clone, Copy, ValueEnum)]
enum From {
    Auto,
    Canvascycle,
}

#[derive(ClapArgs)]
pub struct Args {
    input: PathBuf,
    /// Output directory (created when missing).
    #[arg(long)]
    out: PathBuf,
    #[arg(long, value_enum, default_value = "auto")]
    from: From,
    /// Output base name [default: input file name without extensions].
    #[arg(long)]
    name: Option<String>,
    /// Manifest title.
    #[arg(long)]
    title: Option<String>,
    /// Replace existing output files.
    #[arg(long)]
    overwrite: bool,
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
        r => bail!("unsupported canvascycle cycle type {r} (sine waves are not part of the format)"),
    })
}

/// Converts the source text into an image and manifest (without title/image name).
fn convert_canvascycle(src: &str) -> Result<(IndexedImage, Vec<Cycle>)> {
    let raw: RawScene = serde_json::from_str(&js_to_json(src)).context("not a canvascycle scene")?;
    ensure!(!raw.colors.is_empty() && raw.colors.len() <= 256, "palette must hold 1..=256 colors");
    if let Some(&max) = raw.pixels.iter().max() {
        ensure!(usize::from(max) < raw.colors.len(), "pixel index {max} outside the {} color palette", raw.colors.len());
    }
    let mut cycles = Vec::new();
    for (i, c) in raw.cycles.iter().enumerate() {
        // Inactive or degenerate (single slot) cycles do nothing.
        if c.rate == 0 || c.low >= c.high {
            continue;
        }
        let (start, end) = (u8::try_from(c.low), u8::try_from(c.high));
        let (Ok(start), Ok(end)) = (start, end) else {
            bail!("cycle {i}: range {}..={} exceeds 255", c.low, c.high);
        };
        ensure!(usize::from(end) < raw.colors.len(), "cycle {i}: range {start}..={end} outside the palette");
        cycles.push(Cycle {
            name: Some(format!("range_{start}_{end}")),
            start,
            end,
            rate_hz: f64::from(c.rate) / CYCLE_RATE_UNITS,
            mode: mode_of(c.reverse).with_context(|| format!("cycle {i}"))?,
        });
    }
    let palette = raw.colors.iter().map(|&[r, g, b]| [r, g, b, 255]).collect();
    Ok((IndexedImage::new(raw.width, raw.height, palette, raw.pixels)?, cycles))
}

#[derive(Serialize)]
struct Converted {
    manifest: PathBuf,
    image: PathBuf,
    cycles: usize,
}

fn default_name(input: &Path) -> String {
    let stem = input.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    stem.split('.').next().unwrap_or("scene").to_owned()
}

pub fn run(out: &Output, args: Args) -> Result<ExitCode> {
    let src = std::fs::read_to_string(&args.input).with_context(|| args.input.display().to_string())?;
    match args.from {
        From::Auto | From::Canvascycle => {}
    }
    let (image, cycles) = convert_canvascycle(&src).with_context(|| args.input.display().to_string())?;
    let name = args.name.unwrap_or_else(|| default_name(&args.input));
    let image_file = format!("{name}.png");
    let manifest_path = args.out.join(format!("{name}.cycle.json"));
    let image_path = args.out.join(&image_file);
    super::check_overwrite(&manifest_path, args.overwrite)?;
    super::check_overwrite(&image_path, args.overwrite)?;

    let mut manifest = CycleManifest::new(cycles);
    manifest.title = args.title;
    manifest.image = image_file;
    std::fs::create_dir_all(&args.out).with_context(|| args.out.display().to_string())?;
    std::fs::write(&image_path, image.encode()?).with_context(|| image_path.display().to_string())?;
    std::fs::write(&manifest_path, manifest.to_json()).with_context(|| manifest_path.display().to_string())?;
    let converted = Converted { manifest: manifest_path, image: image_path, cycles: manifest.cycles.len() };
    out.emit(&converted, || {
        format!("wrote {} and {} ({} cycles)", converted.manifest.display(), converted.image.display(), converted.cycles)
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
        assert_eq!((cycles[0].start, cycles[0].end, cycles[0].rate_hz, cycles[0].mode), (1, 3, 2.0, CycleMode::Reverse));
        assert_eq!((cycles[1].rate_hz, cycles[1].mode), (1.0, CycleMode::Pingpong));
    }

    #[test]
    fn rejects_bad_input() {
        let e = |s: &str| format!("{:#}", convert_canvascycle(s).err().unwrap());
        assert!(e("nope").contains("not a canvascycle scene"));
        assert!(e(&SAMPLE.replace("pixels:[0,1,2,3]", "pixels:[0,1,2,9]")).contains("pixel index 9"));
        assert!(e(&SAMPLE.replace("high:3", "high:7")).contains("outside the palette"));
        assert!(e(&SAMPLE.replace("reverse:2", "reverse:4")).contains("unsupported canvascycle cycle type 4"));
    }

    #[test]
    fn names_strip_all_extensions() {
        assert_eq!(default_name(Path::new("dir/V08AM.LBM.json")), "V08AM");
    }
}
