use super::control::{self, ControlArgs};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::process::ExitCode;

#[derive(Subcommand)]
pub enum FeatureCommand {
    /// Show whether a runtime feature is currently on or off
    Get(FeatureArgs),
    /// Request a state change. Use 'rurge feature get NAME' to check the current state
    Set {
        #[command(flatten)]
        args: FeatureArgs,
        /// Desired state, case insensitive
        #[arg(value_enum, ignore_case = true)]
        state: State,
    },
}

#[derive(Args)]
pub struct FeatureArgs {
    /// Feature name. The capture switch controls HTTP capture. Underscores can replace hyphens
    #[arg(value_enum, ignore_case = true)]
    name: Feature,
    #[command(flatten)]
    control: ControlArgs,
    /// Print the result as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum State {
    On,
    Off,
}

#[derive(Clone, Copy, ValueEnum)]
enum Feature {
    Mitm,
    Capture,
    Rewrite,
    Scripting,
    #[value(alias = "system_proxy")]
    SystemProxy,
    #[value(alias = "enhanced_mode")]
    EnhancedMode,
}

impl Feature {
    fn path(self) -> &'static str {
        match self {
            Self::Mitm => "/v1/features/mitm",
            Self::Capture => "/v1/features/capture",
            Self::Rewrite => "/v1/features/rewrite",
            Self::Scripting => "/v1/features/scripting",
            Self::SystemProxy => "/v1/features/system_proxy",
            Self::EnhancedMode => "/v1/features/enhanced_mode",
        }
    }
}

pub fn run(cmd: FeatureCommand) -> anyhow::Result<ExitCode> {
    match cmd {
        FeatureCommand::Get(args) => {
            let client = control::client(&args.control)?;
            let reply = control::block_on(client.get(args.name.path()))?;
            Ok(control::finish_request(
                reply,
                "feature",
                None,
                |body| current_state(&body, args.json),
                |_, _| "cannot read feature state",
            ))
        }
        FeatureCommand::Set { args, state } => {
            let client = control::client(&args.control)?;
            let body = json!({ "enabled": matches!(state, State::On) });
            let reply = control::block_on(client.post(args.name.path(), body))?;
            Ok(control::finish_request(
                reply,
                "feature",
                Some("The result is unknown. Run 'rurge feature get NAME' before retrying."),
                |body| {
                    let ok = if args.json { r#"{"ok":true}"# } else { "ok" };
                    body.as_object()?.is_empty().then(|| ok.to_owned())
                },
                |_, _| "cannot set feature state",
            ))
        }
    }
}

fn current_state(body: &Value, json: bool) -> Option<String> {
    let enabled = body.get("enabled")?.as_bool()?;
    if json {
        return Some(json!({ "enabled": enabled }).to_string());
    }
    Some(if enabled { "on" } else { "off" }.into())
}
