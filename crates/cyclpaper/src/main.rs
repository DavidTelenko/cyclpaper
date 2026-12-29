//! `cyclpaper`: wallpaper daemon controller CLI (IPC client only; no compositor/OS windowing crates).

mod config;
mod out;
mod plugin;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use clap::{Arg, Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use cycl_core::{BlendMode, Bundle, schedule};
use cycl_ipc::{
    ApplyRequest, ClockTickRequest, ReloadRequest, Request, Response, SetRequest, StatusSnapshot,
    configure_detached_daemon, default_host_binary, local_clock_now, parse_clock_or_iso8601, send,
    send_with_timeout, socket_exists,
};

use crate::config::Config;
use crate::out::{GlobalArgs, format_status};

/// Minimum safe `--watch` polling interval in milliseconds (prevents tight sub-second loops).
const MIN_WATCH_MS: u64 = 1000;

#[derive(Parser)]
#[command(name = "cyclpaper", version, about)]
struct Cli {
    #[command(flatten)]
    global: GlobalArgs,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Spawn or attach to the platform wallpaper daemon (`cyclpaper-wayland` or `cyclpaper-windows`).
    Daemon(DaemonArgs),
    /// Switch active pack/scene or variant with optional transition and override policy.
    Apply(ApplyArgs),
    /// Pin playback position or parameters explicitly and engage a manual override.
    Set(SetArgs),
    /// Resolve wall-clock time to a variant (one-shot, `--dry-run`, or `--watch <ms>`).
    Clock(ClockArgs),
    /// Query current daemon status.
    Status,
    /// Re-read manifests and PNGs from disk, re-verifying bounds.
    Reload(ReloadArgs),
    /// Gracefully shut down the running daemon.
    Stop(StopArgs),
}

#[derive(Args)]
struct DaemonArgs {
    /// Initial pack directory or `.cycl` archive.
    #[arg(long, conflicts_with = "scene")]
    pack: Option<PathBuf>,
    /// Initial standalone `*.cycle.json` manifest.
    #[arg(long, conflicts_with = "pack")]
    scene: Option<PathBuf>,
    /// Initial variant override.
    #[arg(long)]
    variant: Option<String>,
    /// Maximum LUT presentation FPS.
    #[arg(long)]
    fps_cap: Option<u32>,
    /// Suspend cycling ticks when occluded.
    #[arg(long)]
    pause_on_fullscreen: bool,
    /// Keep attached to terminal (useful for systemd, Task Scheduler, or debugging).
    #[arg(long)]
    foreground: bool,
}

#[derive(Args)]
struct ApplyArgs {
    /// Optional pack directory, `.cycl` archive, or standalone scene manifest.
    path: Option<PathBuf>,
    /// Target variant inside active or given pack.
    #[arg(long)]
    variant: Option<String>,
    /// Crossfade length (e.g. `4s`, `500ms`) [default: pack default].
    #[arg(long, value_parser = parse_duration_ms)]
    transition: Option<u64>,
    /// Hold manual override until `apply` or `reload`/reset.
    #[arg(long, conflicts_with = "ttl")]
    sticky: bool,
    /// Temporary override TTL before returning to schedule (e.g. `30m`, `2h`).
    #[arg(long = "for", value_parser = parse_duration_ms)]
    ttl: Option<u64>,
}

#[derive(Clone, Copy, ValueEnum)]
enum BlendArg {
    Standard,
    Blend,
}

impl From<BlendArg> for BlendMode {
    fn from(b: BlendArg) -> Self {
        match b {
            BlendArg::Standard => Self::Standard,
            BlendArg::Blend => Self::Blend,
        }
    }
}

#[derive(Args)]
struct SetArgs {
    /// Target frame index (at active scene's `fps_hint`).
    #[arg(long)]
    frame: Option<u64>,
    /// Normalized cycle phase in `[0.0, 1.0)`.
    #[arg(long)]
    phase: Option<f64>,
    /// Relative cycle-step offset.
    #[arg(long, allow_hyphen_values = true)]
    step: Option<i64>,
    /// Optional speed multiplier update.
    #[arg(long)]
    speed: Option<f64>,
    /// Optional blend mode update.
    #[arg(long, value_enum)]
    blend: Option<BlendArg>,
    /// Freeze accumulators after applying.
    #[arg(long, conflicts_with = "resume")]
    pause: bool,
    /// Unfreeze accumulators after applying.
    #[arg(long, conflicts_with = "pause")]
    resume: bool,
}

#[derive(Args)]
struct ClockArgs {
    /// Pack to evaluate (defaults to daemon's active pack).
    #[arg(long)]
    pack: Option<PathBuf>,
    /// Evaluate against explicit timestamp (`HH:MM[:SS]` or ISO-8601).
    #[arg(long)]
    at: Option<String>,
    /// Poll/tick interval in milliseconds (minimum 1000ms; e.g. 60000).
    #[arg(long)]
    watch: Option<u64>,
    /// Crossfade duration on variant change (e.g. `4s`, `500ms`).
    #[arg(long, value_parser = parse_duration_ms)]
    transition: Option<u64>,
    /// Print resolved variant & plan without sending IPC requests.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Args)]
struct ReloadArgs {
    /// Preserve active cycle phase counters across reload.
    #[arg(long)]
    hot: bool,
}

#[derive(Args)]
struct StopArgs {
    /// Wait before reporting failure [default: 5s].
    #[arg(long, default_value = "5s", value_parser = humantime::parse_duration)]
    timeout: Duration,
}

fn parse_duration_ms(s: &str) -> std::result::Result<u64, String> {
    let d = humantime::parse_duration(s).map_err(|e| e.to_string())?;
    Ok(d.as_millis() as u64)
}

fn expect_ok(resp: Response) -> Result<StatusSnapshot> {
    match resp {
        Response::Ok { status_info } => Ok(status_info),
        Response::Err { message } => bail!("{message}"),
        Response::Stopping => bail!("daemon is shutting down"),
    }
}

fn resolve_host_binary() -> PathBuf {
    if let Ok(custom) = std::env::var("CYCLPAPER_HOST")
        && !custom.is_empty()
    {
        return PathBuf::from(custom);
    }
    let default_bin = default_host_binary();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(default_bin);
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from(default_bin)
}

fn run_daemon(
    global: &GlobalArgs,
    cfg: &Config,
    args: DaemonArgs,
    socket: &Path,
) -> Result<ExitCode> {
    let host_bin = resolve_host_binary();
    global.debug(|| format!("spawning host `{}`", host_bin.display()));

    let mut cmd = Command::new(&host_bin);
    let pack = args.pack.or_else(|| cfg.pack.clone());
    let scene = if pack.is_none() {
        args.scene.or_else(|| cfg.scene.clone())
    } else {
        None
    };
    if let Some(p) = pack {
        cmd.arg("--pack").arg(p);
    } else if let Some(s) = scene {
        cmd.arg("--scene").arg(s);
    }
    if let Some(v) = args.variant.or_else(|| cfg.variant.clone()) {
        cmd.arg("--variant").arg(v);
    }
    cmd.arg("--socket").arg(socket);
    let fps_cap = args.fps_cap.or(cfg.fps_cap).unwrap_or(60);
    cmd.arg("--fps-cap").arg(fps_cap.to_string());
    if args.pause_on_fullscreen || cfg.pause_on_fullscreen.unwrap_or(false) {
        cmd.arg("--pause-on-fullscreen");
    }
    if global.quiet {
        cmd.arg("--quiet");
    } else if global.verbose {
        cmd.arg("--verbose");
    }

    if args.foreground {
        let status = cmd
            .status()
            .with_context(|| format!("failed to launch `{}`", host_bin.display()))?;
        return Ok(if status.success() {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(status.code().unwrap_or(1) as u8)
        });
    }

    cmd.stdin(Stdio::null());
    if !global.verbose {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }
    configure_detached_daemon(&mut cmd);
    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn `{}`", host_bin.display()))?;

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(exit) = child.try_wait()? {
            bail!(
                "`{}` exited early with status {exit} (run with --foreground for logs)",
                host_bin.display()
            );
        }
        if let Ok(resp) = send_with_timeout(socket, Request::Status, Duration::from_millis(200)) {
            let info = expect_ok(resp)?;
            global.emit(&info, || format_status(&info));
            return Ok(ExitCode::SUCCESS);
        }
        if Instant::now() >= deadline {
            bail!(
                "timed out waiting for daemon socket `{}` to become ready",
                socket.display()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn run_apply(global: &GlobalArgs, socket: &Path, args: ApplyArgs) -> Result<ExitCode> {
    let path = args.path.map(|p| std::fs::canonicalize(&p).unwrap_or(p));
    let req = Request::Apply(ApplyRequest {
        path,
        variant: args.variant,
        transition_ms: args.transition,
        sticky: args.sticky,
        ttl_ms: args.ttl,
    });
    let info = expect_ok(send(socket, req)?)?;
    global.emit(&info, || format_status(&info));
    Ok(ExitCode::SUCCESS)
}

fn run_set(global: &GlobalArgs, socket: &Path, args: SetArgs) -> Result<ExitCode> {
    let pause = if args.pause {
        Some(true)
    } else if args.resume {
        Some(false)
    } else {
        None
    };
    ensure!(
        args.frame.is_some()
            || args.phase.is_some()
            || args.step.is_some()
            || args.speed.is_some()
            || args.blend.is_some()
            || pause.is_some(),
        "specify at least one of --frame, --phase, --step, --speed, --blend, --pause, or --resume"
    );
    let req = Request::Set(SetRequest {
        frame: args.frame,
        phase: args.phase,
        step: args.step,
        speed: args.speed,
        blend: args.blend.map(Into::into),
        pause,
    });
    let info = expect_ok(send(socket, req)?)?;
    global.emit(&info, || format_status(&info));
    Ok(ExitCode::SUCCESS)
}

fn run_clock(global: &GlobalArgs, socket: &Path, args: ClockArgs) -> Result<ExitCode> {
    let explicit_time = match &args.at {
        Some(s) => Some(parse_clock_or_iso8601(s).map_err(|e| anyhow::anyhow!("{e}"))?),
        None => None,
    };

    if args.dry_run {
        let pack_path = match args.pack {
            Some(p) => p,
            None => {
                let info = expect_ok(send(socket, Request::Status)?)?;
                info.path
                    .context("daemon has no active pack; pass --pack")?
            }
        };
        let bundle = Bundle::load(&pack_path)?;
        let Bundle::Pack(pack) = bundle else {
            bail!(
                "`{}` is a single scene without schedule_hints.clock",
                pack_path.display()
            );
        };
        let now = explicit_time.unwrap_or_else(local_clock_now);
        let plan =
            schedule::resolve(&pack.manifest.schedule_hints.clock, now).with_context(|| {
                format!("pack `{}` has no schedule_hints.clock", pack.manifest.pack)
            })?;
        global.emit(&plan, || {
            format!(
                "variant={} (since {}, next={} at {} in {}s)",
                plan.variant,
                plan.since,
                plan.next_variant,
                plan.next_boundary,
                plan.secs_until_next
            )
        });
        return Ok(ExitCode::SUCCESS);
    }

    if let Some(interval_ms) = args.watch {
        ensure!(
            interval_ms >= MIN_WATCH_MS,
            "--watch interval must be at least {MIN_WATCH_MS}ms (e.g. 60000) to avoid tight polling loops"
        );
        let interval = Duration::from_millis(interval_ms);
        loop {
            // Re-evaluate against current local wall time every tick so suspend/resume and TZ
            // changes snap immediately to the right variant.
            let resp = send(
                socket,
                Request::ClockTick(ClockTickRequest {
                    time: None,
                    transition_ms: args.transition,
                    force: false,
                }),
            )?;
            let info = expect_ok(resp)?;
            global.debug(|| {
                format!(
                    "clock tick -> variant={:?} next={:?}",
                    info.variant, info.next_schedule
                )
            });
            std::thread::sleep(interval);
        }
    }

    if let Some(pack_path) = args.pack {
        let canonical = std::fs::canonicalize(&pack_path).unwrap_or(pack_path);
        let bundle = Bundle::load(&canonical)?;
        let Bundle::Pack(pack) = bundle else {
            bail!(
                "`{}` is a single scene without schedule_hints.clock",
                canonical.display()
            );
        };
        let now = explicit_time.unwrap_or_else(local_clock_now);
        let plan =
            schedule::resolve(&pack.manifest.schedule_hints.clock, now).with_context(|| {
                format!("pack `{}` has no schedule_hints.clock", pack.manifest.pack)
            })?;
        let info = expect_ok(send(
            socket,
            Request::Apply(ApplyRequest {
                path: Some(canonical),
                variant: Some(plan.variant),
                transition_ms: args.transition,
                sticky: false,
                ttl_ms: None,
            }),
        )?)?;
        global.emit(&info, || format_status(&info));
        return Ok(ExitCode::SUCCESS);
    }

    let info = expect_ok(send(
        socket,
        Request::ClockTick(ClockTickRequest {
            time: explicit_time,
            transition_ms: args.transition,
            force: false,
        }),
    )?)?;
    global.emit(&info, || format_status(&info));
    Ok(ExitCode::SUCCESS)
}

fn run_status(global: &GlobalArgs, socket: &Path) -> Result<ExitCode> {
    let info = expect_ok(send(socket, Request::Status)?)?;
    global.emit(&info, || format_status(&info));
    Ok(ExitCode::SUCCESS)
}

fn run_reload(global: &GlobalArgs, socket: &Path, args: ReloadArgs) -> Result<ExitCode> {
    let info = expect_ok(send(
        socket,
        Request::Reload(ReloadRequest { hot: args.hot }),
    )?)?;
    global.emit(&info, || format_status(&info));
    Ok(ExitCode::SUCCESS)
}

fn run_stop(global: &GlobalArgs, socket: &Path, args: StopArgs) -> Result<ExitCode> {
    let resp = send_with_timeout(socket, Request::Stop, args.timeout)?;
    match resp {
        Response::Stopping => {}
        Response::Err { message } => bail!("{message}"),
        Response::Ok { .. } => {}
    }

    let deadline = Instant::now() + args.timeout;
    while socket_exists(socket) && Instant::now() < deadline {
        let _ = send_with_timeout(socket, Request::Status, Duration::from_millis(100));
        if !socket_exists(socket) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    global.emit(&serde_json::json!({ "stopped": true }), || {
        "stopped".to_owned()
    });
    Ok(ExitCode::SUCCESS)
}

fn run(cli: Cli) -> Result<ExitCode> {
    let cfg = Config::load(cli.global.config.as_deref())?;
    let socket = cli
        .global
        .socket
        .clone()
        .or_else(|| cfg.socket.clone())
        .unwrap_or_else(cycl_ipc::default_socket_path);
    cli.global
        .debug(|| format!("using IPC socket `{}`", socket.display()));

    match cli.command {
        Cmd::Daemon(a) => run_daemon(&cli.global, &cfg, a, &socket),
        Cmd::Apply(a) => run_apply(&cli.global, &socket, a),
        Cmd::Set(a) => run_set(&cli.global, &socket, a),
        Cmd::Clock(a) => run_clock(&cli.global, &socket, a),
        Cmd::Status => run_status(&cli.global, &socket),
        Cmd::Reload(a) => run_reload(&cli.global, &socket, a),
        Cmd::Stop(a) => run_stop(&cli.global, &socket, a),
    }
}

fn main() -> ExitCode {
    let plugins = plugin::discover_active();
    let mut cmd = Cli::command();
    for p in &plugins {
        cmd = cmd.subcommand(
            clap::Command::new(p.meta.name.clone())
                .about(p.meta.about.clone())
                .disable_help_flag(true)
                .disable_help_subcommand(true)
                .arg(
                    Arg::new("args")
                        .num_args(0..)
                        .trailing_var_arg(true)
                        .allow_hyphen_values(true)
                        .value_parser(clap::value_parser!(OsString)),
                ),
        );
    }

    let matches = cmd.get_matches();

    if let Some((sub_name, sub_matches)) = matches.subcommand()
        && let Some(found) = plugins.iter().find(|p| p.meta.name == sub_name)
    {
        let global = GlobalArgs {
            json: matches.get_flag("json"),
            quiet: matches.get_flag("quiet"),
            verbose: matches.get_flag("verbose"),
            config: matches.get_one::<PathBuf>("config").cloned(),
            socket: matches.get_one::<PathBuf>("socket").cloned(),
        };
        let args: Vec<OsString> = sub_matches
            .get_many::<OsString>("args")
            .map(|vals| vals.cloned().collect())
            .unwrap_or_default();
        let socket = global.socket.clone().or_else(|| {
            Config::load(global.config.as_deref())
                .ok()
                .and_then(|c| c.socket)
        });
        return match plugin::exec_plugin(found, &global, socket.as_deref(), &args) {
            Ok(code) => code,
            Err(e) => {
                global.error(&e);
                ExitCode::FAILURE
            }
        };
    }

    let cli = match Cli::from_arg_matches(&matches) {
        Ok(c) => c,
        Err(e) => e.exit(),
    };
    let global = cli.global.clone();
    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            global.error(&e);
            ExitCode::FAILURE
        }
    }
}
