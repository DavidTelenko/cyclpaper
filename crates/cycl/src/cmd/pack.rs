use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Args as ClapArgs, ValueEnum};
use cycl_core::archive::{BuildOptions, Compression, build};
use serde::Serialize;

use crate::out::Output;

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    Store,
    Deflate,
}

#[derive(ClapArgs)]
pub struct Args {
    dir: PathBuf,
    #[arg(long)]
    out: PathBuf,
    #[arg(long, value_enum, default_value = "deflate")]
    compression: Mode,
    /// Bundle schema metadata if present.
    #[arg(long)]
    include_schema: bool,
    #[arg(long)]
    overwrite: bool,
}

#[derive(Serialize)]
struct Packed<'a> {
    out: &'a std::path::Path,
    entries: &'a [String],
    bytes: usize,
}

pub fn run(out: &Output, args: Args) -> Result<ExitCode> {
    super::check_overwrite(&args.out, args.overwrite)?;
    let built = build(
        &args.dir,
        BuildOptions {
            compression: match args.compression {
                Mode::Store => Compression::Store,
                Mode::Deflate => Compression::Deflate,
            },
            include_schema: args.include_schema,
        },
    )?;
    std::fs::write(&args.out, &built.bytes).with_context(|| args.out.display().to_string())?;
    out.emit(
        &Packed {
            out: &args.out,
            entries: &built.entries,
            bytes: built.bytes.len(),
        },
        || {
            format!(
                "wrote {} ({} entries, {} bytes)",
                args.out.display(),
                built.entries.len(),
                built.bytes.len()
            )
        },
    );
    Ok(ExitCode::SUCCESS)
}
