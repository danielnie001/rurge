use super::api_client::ClientError;
use super::control::{self, ControlArgs};
use clap::{Args, Subcommand};
use rurge_api::ScriptLog;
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

fn escaped(text: &str, keep_newlines: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() && !(keep_newlines && c == '\n') {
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
            escaped(&script.kind, false),
            escaped(&script.name, false)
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
        (404, Some("no such script execution")) => {
            "no retained execution for this script and session"
        }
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

#[derive(Args)]
pub struct LogArgs {
    /// Exact name of a configured script
    name: String,
    /// Eight hexadecimal digits from $script.sessionID (default: latest start)
    #[arg(long, value_name = "ID")]
    session: Option<String>,
    #[command(flatten)]
    control: ControlArgs,
    /// Print the session ID, log text and truncation flag as JSON
    #[arg(long)]
    json: bool,
}

pub fn log(args: LogArgs) -> anyhow::Result<ExitCode> {
    anyhow::ensure!(
        !args.name.trim().is_empty(),
        "script name must not be blank"
    );
    let mut path = format!(
        "/v1/rurge/scripting/log?script_name={}",
        url::form_urlencoded::byte_serialize(args.name.as_bytes()).collect::<String>()
    );
    let session = args.session.map(|id| id.to_ascii_lowercase());
    if let Some(id) = &session {
        anyhow::ensure!(
            ScriptLog::valid_session_id(id),
            "--session requires eight hexadecimal digits"
        );
        path.push_str("&session_id=");
        path.push_str(id);
    }
    let client = control::client(&args.control)?;
    let reply = control::block_on(client.get(&path))?;
    Ok(finish(
        reply,
        Expected::Log {
            name: args.name,
            session,
        },
        args.json,
    ))
}

pub fn run(cmd: ScriptCommand) -> anyhow::Result<ExitCode> {
    match cmd {
        ScriptCommand::List { control, json } => {
            let client = control::client(&control)?;
            let reply = control::block_on(client.get("/v1/scripting"))?;
            Ok(finish(reply, Expected::List, json))
        }
        ScriptCommand::Run {
            control,
            name,
            wait_seconds,
            json,
        } => {
            anyhow::ensure!(!name.trim().is_empty(), "script name must not be blank");
            let client = control::client(&control)?;
            let body = json!({ "script_name": name });
            let limit = Duration::from_secs(wait_seconds.get().into());
            let reply =
                control::block_on(client.post_within("/v1/scripting/cron/evaluate", body, limit))?;
            Ok(finish(reply, Expected::Run, json))
        }
    }
}

enum Expected {
    List,
    Run,
    Log {
        name: String,
        session: Option<String>,
    },
}

impl Expected {
    fn output(&self, body: Value, json: bool) -> Option<String> {
        match self {
            Self::List => list(&body, json),
            Self::Run => {
                let done = if json {
                    r#"{"outcome":"done"}"#
                } else {
                    "done"
                };
                (body["outcome"] == "done").then(|| done.to_owned())
            }
            Self::Log { name, session } => {
                body.as_object()?;
                let log: ScriptLog = serde_json::from_value(body).ok()?;
                if log.name != *name
                    || !ScriptLog::valid_session_id(&log.session_id)
                    || session.as_ref().is_some_and(|id| *id != log.session_id)
                {
                    return None;
                }
                if json {
                    return serde_json::to_string(&log).ok();
                }
                let mut output = format!("[{}] {}\n", log.session_id, escaped(&log.name, false));
                if log.text.is_empty() {
                    output.push_str("No log output.");
                } else {
                    let text = log.text.strip_suffix('\n').unwrap_or(&log.text);
                    output.push_str(&escaped(text, true));
                }
                if log.truncated {
                    output.push_str("\n[truncated]");
                }
                Some(output)
            }
        }
    }
}

fn finish(reply: Result<(u16, Value), ClientError>, expected: Expected, json: bool) -> ExitCode {
    match reply {
        Ok((200, body)) => {
            if let Some(output) = expected.output(body, json) {
                return print_output(&output);
            }
            eprintln!("error: invalid script response (HTTP 200)");
        }
        Ok((status @ 201..=299, _)) => eprintln!("error: unexpected HTTP {status}"),
        Err(ClientError::BodyLost {
            status: status @ 200..=299,
        }) => eprintln!("error: incomplete response (HTTP {status})"),
        Ok((status, body)) => return rejected(status, body["error"].as_str()),
        Err(ClientError::BodyLost { status }) => return rejected(status, None),
        Err(ClientError::BadBody(_)) => eprintln!("error: invalid JSON response"),
        Err(ClientError::Unreachable(_)) => eprintln!("error: cannot reach the rurge daemon"),
        Err(e @ ClientError::Timeout(_)) => eprintln!("error: {e}"),
    }
    if matches!(expected, Expected::Run) {
        eprintln!("The run result is unknown. Check the script before retrying.");
    }
    ExitCode::FAILURE
}
