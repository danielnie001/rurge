use super::api_client::ClientError;
use super::control::{self, ControlArgs};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::num::NonZeroU32;
use std::process::ExitCode;
use std::time::Duration;

#[derive(Subcommand)]
pub enum ScriptCommand {
    /// List configured scripts and show whether their source text is available
    List {
        #[command(flatten)]
        control: ControlArgs,
        /// Print script metadata and run counts as JSON
        #[arg(long)]
        json: bool,
    },
    /// Run a configured cron script now and wait for the result
    Run {
        /// Exact script name, including spaces and case
        name: String,
        #[command(flatten)]
        control: ControlArgs,
        /// Seconds to wait for a reply. This does not change the script timeout
        #[arg(long, default_value = "60", value_name = "N")]
        wait_seconds: NonZeroU32,
        /// Print the outcome as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Deserialize, Serialize)]
struct Script {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    available: bool,
    timeout: NonZeroU32,
    runs: BTreeMap<String, u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cronexp: Option<String>,
}

fn field(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

fn list(body: &Value, json: bool) -> Option<String> {
    let rows = body["scripts"].as_array()?;
    let mut scripts = Vec::with_capacity(rows.len());
    for row in rows {
        // Serde also accepts positional arrays for structs and null for Option.
        if row.as_object()?.get("cronexp").is_some_and(Value::is_null) {
            return None;
        }
        scripts.push(Script::deserialize(row).ok()?);
    }
    if json {
        return Some(json!({ "scripts": scripts }).to_string());
    }
    if scripts.is_empty() {
        return Some("No scripts configured.".into());
    }
    let mut lines = Vec::with_capacity(scripts.len());
    for script in scripts {
        let state = if script.available {
            "available"
        } else {
            "unavailable"
        };
        lines.push(format!(
            "{}\t{state}\t{}",
            field(&script.kind),
            field(&script.name)
        ));
    }
    Some(lines.join("\n"))
}

fn rejected(status: u16, error: Option<&str>) -> ExitCode {
    let reason = match (status, error) {
        (401, _) => "authentication failed. Check the API key",
        (403, _) => "API access denied",
        (400, Some("wrong script type for this endpoint")) => "wrong script type, expected cron",
        (404, Some("no such script")) => "no such script",
        (404, Some("no such endpoint")) => "scripting endpoint not found",
        (409, Some("skipped")) => "script skipped because it is already queued or running",
        (409, Some("disabled")) => "scripting is disabled",
        (422, Some("exception")) => "script raised an exception",
        (422, Some("no-done")) => "script finished without calling $done",
        (422, Some("out-of-memory")) => "script ran out of memory",
        (429, Some("too many pending evaluations")) => "too many pending evaluations",
        (500, Some("failed")) => "script execution failed",
        (503, Some("cancelled")) => "script was cancelled",
        (503, Some("missing")) => "script text is unavailable",
        (503, Some("scripting unavailable")) => "scripting is unavailable",
        (504, Some("timeout")) => "script timed out",
        _ => "script request failed",
    };
    eprintln!("error: {reason} (HTTP {status})");
    ExitCode::from(if matches!(status, 401 | 403) { 2 } else { 1 })
}

fn print_output(output: &str) -> ExitCode {
    match writeln!(io::stdout().lock(), "{output}") {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: cannot write script output: {e}");
            ExitCode::FAILURE
        }
    }
}

pub fn run(cmd: ScriptCommand) -> anyhow::Result<ExitCode> {
    let reply = match &cmd {
        ScriptCommand::List { control, .. } => {
            let client = control::client(control)?;
            control::block_on(client.get("/v1/scripting"))?
        }
        ScriptCommand::Run {
            control,
            name,
            wait_seconds,
            ..
        } => {
            anyhow::ensure!(!name.trim().is_empty(), "script name must not be blank");
            let client = control::client(control)?;
            let body = json!({ "script_name": name });
            let limit = Duration::from_secs(wait_seconds.get().into());
            control::block_on(client.post_within("/v1/scripting/cron/evaluate", body, limit))?
        }
    };

    match reply {
        Ok((200, body)) => {
            let output = match cmd {
                ScriptCommand::List { json, .. } => list(&body, json),
                ScriptCommand::Run { json, .. } => {
                    let done = if json {
                        r#"{"outcome":"done"}"#
                    } else {
                        "done"
                    };
                    (body["outcome"] == "done").then(|| done.to_owned())
                }
            };
            if let Some(output) = output {
                return Ok(print_output(&output));
            }
            eprintln!("error: invalid script response (HTTP 200)");
        }
        Ok((status @ 201..=299, _)) => eprintln!("error: unexpected HTTP {status}"),
        Err(ClientError::BodyLost {
            status: status @ 200..=299,
        }) => eprintln!("error: incomplete response (HTTP {status})"),
        Ok((status, body)) => return Ok(rejected(status, body["error"].as_str())),
        Err(ClientError::BodyLost { status }) => return Ok(rejected(status, None)),
        Err(ClientError::BadBody(_)) => eprintln!("error: invalid JSON response"),
        Err(ClientError::Unreachable(_)) => eprintln!("error: cannot reach the rurge daemon"),
        Err(e @ ClientError::Timeout(_)) => eprintln!("error: {e}"),
    }
    if matches!(cmd, ScriptCommand::Run { .. }) {
        eprintln!("The run result is unknown. Check the script before retrying.");
    }
    Ok(ExitCode::FAILURE)
}
