mod capabilities;
mod cli;

use clap::{Parser, Subcommand};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "rurge",
    version,
    about = "Cross-platform Surge-compatible network proxy"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print version information
    Version,
    /// Validate a Surge-format profile and print diagnostics
    Check(cli::check::CheckArgs),
    /// Rule engine tools (offline)
    Rule(Box<cli::rule::RuleArgs>),
    /// DNS tools (offline)
    Dns(Box<cli::dns::DnsArgs>),
    /// Look up an IP in the running daemon's GeoIP and ASN databases (needs http-api)
    #[command(name = "geoip")]
    GeoIp(cli::diagnostics::GeoIpArgs),
    /// Clear a cache on the running daemon (needs http-api)
    #[command(subcommand)]
    Flush(cli::diagnostics::FlushCommand),
    /// Run the proxy in the foreground
    Run(Box<cli::run::RunArgs>),
    /// Reload the running daemon's profile (needs http-api)
    Reload(cli::control::ControlArgs),
    /// Stop the running daemon (needs http-api)
    Stop(cli::control::ControlArgs),
    /// Show the running daemon's mode, counts and traffic (needs http-api)
    Status(cli::control::StatusArgs),
    /// Inspect or change a runtime feature (needs http-api)
    #[command(subcommand)]
    Feature(cli::feature::FeatureCommand),
    /// List or update external resources (needs http-api)
    #[command(subcommand)]
    ExternalResource(cli::resources::ResourceCommand),
    /// Update the running daemon's managed profile (needs http-api)
    #[command(subcommand)]
    ManagedProfile(cli::resources::ManagedCommand),
    /// Show or change the outbound mode (needs http-api)
    Mode(cli::routing::ModeArgs),
    /// Show, set or clear the global proxy policy (needs http-api)
    GlobalPolicy(cli::routing::GlobalArgs),
    /// Inspect policy groups and change selections (needs http-api)
    #[command(subcommand)]
    PolicyGroup(cli::routing::GroupCommand),
    /// Watch the running daemon (needs http-api)
    #[command(subcommand)]
    Watch(cli::watch::WatchCommand),
    /// List configured scripts or run a cron script (needs http-api)
    #[command(subcommand)]
    Script(cli::script::ScriptCommand),
    /// Read the log of one script execution (needs http-api)
    ScriptLog(cli::script::LogArgs),
    /// Install or remove the automatic start of rurge
    Service(cli::service::ServiceArgs),
    /// Tools for the CA that MITM signs with
    Mitm(cli::mitm::MitmArgs),
    /// Manage the modules of a running rurge through its HTTP API
    Module(cli::module::ModuleArgs),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Version => {
            println!(
                "rurge {} (config {})",
                env!("CARGO_PKG_VERSION"),
                rurge_config::CRATE_VERSION
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Check(args) => cli::check::run(args),
        Command::Rule(args) => cli::rule::run(*args),
        Command::Dns(args) => cli::dns::run(*args),
        Command::GeoIp(args) => cli::diagnostics::geoip(args),
        Command::Flush(command) => cli::diagnostics::flush(command),
        Command::Run(args) => cli::run::run(*args),
        Command::Reload(args) => cli::control::reload(args),
        Command::Stop(args) => cli::control::stop(args),
        Command::Status(args) => cli::control::status(args),
        Command::Feature(command) => cli::feature::run(command),
        Command::ExternalResource(command) => cli::resources::resource(command),
        Command::ManagedProfile(command) => cli::resources::managed(command),
        Command::Mode(args) => cli::routing::mode(args),
        Command::GlobalPolicy(args) => cli::routing::global(args),
        Command::PolicyGroup(command) => cli::routing::group(command),
        Command::Watch(command) => cli::watch::run(command),
        Command::Script(command) => cli::script::run(command),
        Command::ScriptLog(args) => cli::script::log(args),
        Command::Service(args) => cli::service::run(args),
        Command::Mitm(args) => cli::mitm::run(args),
        Command::Module(args) => cli::module::run(args),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
