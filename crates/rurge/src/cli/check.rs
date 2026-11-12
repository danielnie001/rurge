use crate::capabilities;
use clap::Args;
use rurge_config::config::{LoadOptions, Platform};
use rurge_config::diagnostic::Severity;
use rurge_config::module::render_effective;
use rurge_engine::modules::disk_modules;
use rurge_engine::profile::disk_remote;
use serde::Serialize;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Args)]
pub struct CheckArgs {
    /// Profile to validate
    #[arg(short = 'c', long = "config", value_name = "FILE")]
    pub config: PathBuf,
    /// Print diagnostics as JSON
    #[arg(long)]
    pub json: bool,
    /// Print the profile in effect, with the enabled modules applied, to
    /// stdout; the diagnostics go to stderr
    #[arg(long, conflicts_with = "json")]
    pub effective: bool,
    /// Exit with code 1 when there are warnings
    #[arg(long)]
    pub strict: bool,
    /// Evaluate the profile as if running on this platform (windows, linux, macos)
    #[arg(long, value_parser = parse_platform)]
    pub platform: Option<Platform>,
    /// Override the CORE_VERSION reported to requirement expressions
    #[arg(long)]
    pub core_version: Option<u64>,
    /// Data directory whose cached subscriptions, downloaded profile sources
    /// and module state are checked too (default: the platform data dir);
    /// nothing is downloaded
    #[arg(long, env = "RURGE_DATA_DIR", value_name = "DIR")]
    pub data_dir: Option<PathBuf>,
}

pub(crate) fn parse_platform(s: &str) -> Result<Platform, String> {
    Platform::parse(s)
        .ok_or_else(|| format!("unknown platform `{s}` (expected windows, linux or macos)"))
}

#[derive(Serialize)]
struct Report<'a> {
    file: String,
    ok: bool,
    errors: usize,
    warnings: usize,
    infos: usize,
    diagnostics: Vec<&'a rurge_config::Diagnostic>,
}

pub fn run(args: CheckArgs) -> anyhow::Result<ExitCode> {
    let platform = args.platform.unwrap_or_else(Platform::current);
    let data_dir = args
        .data_dir
        .clone()
        .unwrap_or_else(rurge_platform::dirs::data_dir);
    let opts = LoadOptions {
        environment: super::environment(
            platform,
            args.core_version.unwrap_or(capabilities::CORE_VERSION),
        ),
        platform,
        capabilities: capabilities::current(),
        // what an earlier run downloaded, as the daemon reads it
        remote: Some(disk_remote(&data_dir)),
        // the modules the data directory enables, and the local ones
        // beside the profile
        modules: Some(disk_modules(&data_dir)),
    };
    let loaded = rurge_engine::check_profile(&args.config, &opts, &data_dir)?;
    let diags = loaded.diagnostics.sorted();
    let count = |s: Severity| diags.iter().filter(|d| d.severity == s).count();
    let (errors, warnings, infos) = (
        count(Severity::Error),
        count(Severity::Warning),
        count(Severity::Info),
    );

    if args.effective {
        // The profile in effect is what standard output is for; what says how
        // it came about is standard error's, so that the output is a profile
        // a load can read again (phase 5 M1 design 9).
        for d in diags.iter() {
            eprintln!("{d}");
        }
        eprintln!(
            "{}: {errors} error(s), {warnings} warning(s), {infos} note(s)",
            args.config.display()
        );
        // A profile of its own errors has no profile in effect to print.
        if errors == 0 {
            print!(
                "{}",
                render_effective(
                    &loaded.effective,
                    &loaded.config.modules,
                    &args.config.display().to_string()
                )
            );
        }
    } else if args.json {
        let report = Report {
            file: args.config.display().to_string(),
            ok: errors == 0,
            errors,
            warnings,
            infos,
            diagnostics: diags.iter().collect(),
        };
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        for d in diags.iter() {
            println!("{d}");
        }
        println!(
            "{}: {errors} error(s), {warnings} warning(s), {infos} note(s)",
            args.config.display()
        );
    }

    Ok(if errors > 0 {
        ExitCode::from(2)
    } else if warnings > 0 && args.strict {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}
