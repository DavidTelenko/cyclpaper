use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::Args as ClapArgs;
use cycl_core::validate::{Options, validate};

use crate::out::Output;

#[derive(ClapArgs)]
pub struct Args {
    path: PathBuf,
    /// Fail on warnings too.
    #[arg(long)]
    strict: bool,
    /// Fully decode images and verify indices, unused spans and variant parity.
    #[arg(long)]
    check_images: bool,
}

pub fn run(out: &Output, args: Args) -> Result<ExitCode> {
    let report = validate(
        &args.path,
        Options {
            check_images: args.check_images,
        },
    );
    let passed = report.passed(args.strict);
    out.emit(&report, || {
        let mut text = String::new();
        for issue in &report.issues {
            text += &format!(
                "{:?}: {}: {}\n",
                issue.severity, issue.location, issue.message
            );
        }
        let verdict = if passed { "ok" } else { "FAILED" };
        text + &format!(
            "{}: {verdict} ({} errors, {} warnings)",
            report.target,
            report.errors(),
            report.warnings()
        )
    });
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
