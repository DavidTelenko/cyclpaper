//! Global output formatting flags for `cyclpaper`.

use std::path::PathBuf;

use clap::Args;
use cycl_ipc::{OverrideState, StatusSnapshot};
use serde::Serialize;

#[derive(Args, Clone)]
pub struct GlobalArgs {
    /// Emit machine-readable JSON on stdout.
    #[arg(long, global = true)]
    pub json: bool,
    /// Suppress non-error output.
    #[arg(long, global = true, conflicts_with = "verbose")]
    pub quiet: bool,
    /// Print debug details on stderr.
    #[arg(long, global = true)]
    pub verbose: bool,
    /// Override config path (defaults to XDG / AppData config).
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,
    /// Override IPC socket path (defaults to platform runtime socket).
    #[arg(long, global = true)]
    pub socket: Option<PathBuf>,
}

impl GlobalArgs {
    pub fn emit(&self, value: &impl Serialize, text: impl FnOnce() -> String) {
        if self.json {
            println!("{}", serde_json::to_string(value).unwrap_or_default());
        } else if !self.quiet {
            println!("{}", text());
        }
    }

    pub fn debug(&self, message: impl FnOnce() -> String) {
        if self.verbose {
            eprintln!("debug: {}", message());
        }
    }

    pub fn error(&self, error: &anyhow::Error) {
        if self.json {
            let value = serde_json::json!({ "error": format!("{error:#}") });
            println!("{value}");
        } else {
            eprintln!("error: {error:#}");
        }
    }
}

pub fn format_override(state: &OverrideState) -> String {
    match state {
        OverrideState::None => "none".into(),
        OverrideState::Sticky => "sticky".into(),
        OverrideState::ManualSet => "manual_set".into(),
        OverrideState::Ttl { remaining_ms } => format!("ttl ({}s remaining)", remaining_ms / 1000),
    }
}

pub fn format_status(s: &StatusSnapshot) -> String {
    let mut lines = Vec::new();
    lines.push(format!("pid:      {}", s.pid));
    lines.push(format!("socket:   {}", s.socket.display()));
    if let Some(title) = &s.title {
        lines.push(format!("title:    {title}"));
    }
    if let Some(path) = &s.path {
        lines.push(format!("path:     {}", path.display()));
    }
    if let Some(variant) = &s.variant {
        lines.push(format!("variant:  {variant}"));
    }
    lines.push(format!("override: {}", format_override(&s.override_state)));
    lines.push(format!(
        "playback: speed={:.2} blend={} paused={} phase={:.3} fps_cap={}",
        s.speed, s.blend, s.paused, s.phase, s.fps_cap
    ));
    if let Some(next) = &s.next_schedule {
        lines.push(format!(
            "next:     {} at {} (in {}s)",
            next.variant, next.at, next.secs_until
        ));
    }
    lines.join("\n")
}
