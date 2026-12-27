//! Global output flags shared by every subcommand.

use clap::Args;
use serde::Serialize;

#[derive(Args, Clone, Copy)]
pub struct Output {
    /// Emit machine-readable JSON on stdout.
    #[arg(long, global = true)]
    pub json: bool,
    /// Suppress non-error output.
    #[arg(long, global = true, conflicts_with = "verbose")]
    pub quiet: bool,
    /// Print debug details on stderr.
    #[arg(long, global = true)]
    pub verbose: bool,
}

impl Output {
    /// Prints `value` as JSON in `--json` mode, otherwise `text` (unless `--quiet`).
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
