use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args as ClapArgs, ValueEnum};
use cycl_core::Bundle;
use cycl_core::render::{PixelFormat, Renderer};
use serde::Serialize;

use super::Blend;
use crate::out::Output;

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Apng,
}

#[derive(ClapArgs)]
pub struct Args {
    path: PathBuf,
    #[arg(long)]
    out: PathBuf,
    /// Output container [default: inferred from the extension].
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// Pack variant to bake [default: the pack's default variant].
    #[arg(long)]
    variant: Option<String>,
    /// Length of the baked animation, e.g. `10s` or `500ms`.
    #[arg(long, default_value = "10s", value_parser = humantime::parse_duration)]
    duration: Duration,
    #[arg(long, default_value_t = 60)]
    fps: u32,
    #[arg(long, default_value_t = 1.0)]
    speed: f64,
    #[arg(long, value_enum)]
    blend: Option<Blend>,
    /// Number of plays; 0 loops forever.
    #[arg(long, default_value_t = 0)]
    loop_count: u32,
    #[arg(long)]
    overwrite: bool,
}

#[derive(Serialize)]
struct Rendered {
    out: PathBuf,
    frames: u32,
    width: u32,
    height: u32,
}

fn format_of(args: &Args) -> Result<Format> {
    if let Some(f) = args.format {
        return Ok(f);
    }
    match args
        .out
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("apng" | "png") => Ok(Format::Apng),
        Some("webm") => bail!("webm output is not supported yet; use .apng"),
        _ => bail!(
            "cannot infer the output format from {}; pass --format",
            args.out.display()
        ),
    }
}

pub fn run(out: &Output, args: Args) -> Result<ExitCode> {
    let Format::Apng = format_of(&args)?;
    ensure!(args.fps > 0, "--fps must be positive");
    ensure!(
        args.speed.is_finite() && args.speed > 0.0,
        "--speed must be positive"
    );
    let frames = (args.duration.as_secs_f64() * f64::from(args.fps)).round() as u32;
    ensure!(
        frames > 0,
        "--duration is shorter than one frame at {} fps",
        args.fps
    );
    super::check_overwrite(&args.out, args.overwrite)?;

    let bundle = Bundle::load(&args.path)?;
    let (variant, scene) = bundle.scene(args.variant.as_deref())?;
    out.debug(|| {
        format!(
            "rendering {:?} variant {variant:?}: {frames} frames",
            scene.location
        )
    });
    let mut animator = scene.animator();
    animator.set_speed(args.speed);
    if let Some(blend) = args.blend {
        animator.set_blend(blend.into());
    }
    let mut renderer = Renderer::new(&scene.image, &animator, PixelFormat::Rgba8);

    let file = File::create(&args.out).with_context(|| args.out.display().to_string())?;
    let mut encoder =
        png::Encoder::new(BufWriter::new(file), scene.image.width, scene.image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_animated(frames, args.loop_count)?;
    encoder.set_frame_delay(
        1,
        u16::try_from(args.fps).context("--fps is too large for APNG (max 65535)")?,
    )?;
    let mut writer = encoder.write_header()?;
    let dt = 1.0 / f64::from(args.fps);
    for _ in 0..frames {
        renderer.render(&animator);
        writer.write_image_data(renderer.frame_bytes())?;
        animator.advance(dt);
    }
    writer.finish()?;

    let rendered = Rendered {
        out: args.out,
        frames,
        width: scene.image.width,
        height: scene.image.height,
    };
    out.emit(&rendered, || {
        format!(
            "wrote {} ({frames} frames, {}x{})",
            rendered.out.display(),
            rendered.width,
            rendered.height
        )
    });
    Ok(ExitCode::SUCCESS)
}
