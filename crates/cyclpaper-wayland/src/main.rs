//! `cyclpaper-wayland`: Linux Wayland (`wlr-layer-shell` + `wl_shm`) wallpaper daemon host.

mod scale;
mod wayland;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::Parser;
use cycl_core::render::PixelFormat;
use cycl_ipc::{DaemonConfig, default_socket_path};

#[derive(Parser)]
#[command(name = "cyclpaper-wayland", version, about)]
struct Cli {
    /// Initial pack directory or `.cycl` archive.
    #[arg(long, conflicts_with = "scene")]
    pack: Option<PathBuf>,
    /// Initial standalone `*.cycle.json` manifest.
    #[arg(long, conflicts_with = "pack")]
    scene: Option<PathBuf>,
    /// Initial variant override.
    #[arg(long)]
    variant: Option<String>,
    /// IPC Unix socket path [default: $XDG_RUNTIME_DIR/cyclpaper.sock].
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Maximum presentation FPS.
    #[arg(long, default_value_t = 60)]
    fps_cap: u32,
    /// Suspend cycling ticks when compositor withholds frame callbacks (e.g. fullscreen occlusion).
    #[arg(long)]
    pause_on_fullscreen: bool,
    /// Suppress non-error logs.
    #[arg(long, conflicts_with = "verbose")]
    quiet: bool,
    /// Print debug diagnostics on stderr.
    #[arg(long)]
    verbose: bool,
}

fn run(cli: Cli) -> Result<()> {
    let socket_path = cli.socket.unwrap_or_else(default_socket_path);
    let initial_path = cli.pack.or(cli.scene);
    let cfg = DaemonConfig {
        socket_path,
        initial_path,
        initial_variant: cli.variant,
        fps_cap: cli.fps_cap.max(1),
        pause_on_fullscreen: cli.pause_on_fullscreen,
        pixel_format: PixelFormat::Argb32,
    };
    wayland::run(cfg, cli.verbose, cli.quiet)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
