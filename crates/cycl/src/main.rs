//! `cycl`: authoring, conversion, validation, packaging, baking and preview CLI.

mod cmd;
mod out;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "cycl", version, about)]
struct Cli {
    #[command(flatten)]
    out: out::Output,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Open a window and play a scene, pack or `.cycl` archive.
    Play(cmd::play::Args),
    /// Produce an indexed scene + manifest from a base image and semantic color mask.
    Produce(cmd::produce::Args),
    /// Convert legacy sources (canvascycle JSON) into indexed PNG + `*.cycle.json`.
    Transform(cmd::transform::Args),
    /// Bake a scene or pack variant into an APNG.
    Render(cmd::render::Args),
    /// Package a scene or pack directory into a `.cycl` archive.
    Pack(cmd::pack::Args),
    /// Validate a directory, manifest or `.cycl` archive.
    Validate(cmd::validate::Args),
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let out = cli.out;
    let result = match cli.command {
        Command::Play(a) => cmd::play::run(&out, a),
        Command::Produce(a) => cmd::produce::run(&out, a),
        Command::Transform(a) => cmd::transform::run(&out, a),
        Command::Render(a) => cmd::render::run(&out, a),
        Command::Pack(a) => cmd::pack::run(&out, a),
        Command::Validate(a) => cmd::validate::run(&out, a),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            out.error(&e);
            std::process::ExitCode::FAILURE
        }
    }
}
