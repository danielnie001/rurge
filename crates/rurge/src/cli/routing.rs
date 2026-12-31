use super::api_client::{ApiClient, ClientError};
use super::control::{self, ControlArgs, escaped};
use clap::{Args, Subcommand};
use rurge_engine::Mode;
use serde::Serialize;
use serde_json::{Value, json};
use std::process::ExitCode;

const MODE: &str = "/v1/outbound";
const GLOBAL: &str = "/v1/outbound/global";
const GROUPS: &str = "/v1/policy_groups";
const SELECTION: &str = "/v1/policy_groups/select";

#[derive(Args)]
pub struct Options {
    #[command(flatten)]
    control: ControlArgs,
    /// Print the result as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
pub struct ModeArgs {
    /// Switch to rule, direct or proxy. Omit to show the current mode
    #[arg(value_parser = parse_mode)]
    mode: Option<Mode>,
    #[command(flatten)]
    options: Options,
}

#[derive(Args)]
pub struct GlobalArgs {
    /// Set the global policy by exact name. Omit to show the current policy
    #[arg(value_parser = parse_name)]
    policy: Option<String>,
    /// Clear the global policy after leaving proxy mode
    #[arg(long, conflicts_with = "policy")]
    clear: bool,
    #[command(flatten)]
    options: Options,
}

#[derive(Args)]
pub struct GroupArgs {
    /// Exact policy group name
    #[arg(value_parser = parse_name)]
    group: String,
    #[command(flatten)]
    options: Options,
}

#[derive(Subcommand)]
pub enum GroupCommand {
    /// List groups by name and show each group's members in configured order
    List(Options),
    /// Show the group's current member
    Get(GroupArgs),
    /// Select a member or temporarily override an automatic or subnet group
    Select {
        #[command(flatten)]
        target: GroupArgs,
        /// Exact member name
        #[arg(value_parser = parse_name)]
        policy: String,
    },
    /// Remove the temporary override of an automatic or subnet group
    Clear(GroupArgs),
}

fn parse_mode(raw: &str) -> Result<Mode, &'static str> {
    Mode::parse(raw).ok_or("expected rule, direct or proxy")
}

fn parse_name(raw: &str) -> Result<String, &'static str> {
    nonblank(raw)
        .map(str::to_owned)
        .ok_or("name must not be blank")
}

fn nonblank(name: &str) -> Option<&str> {
    (!name.trim().is_empty()).then_some(name)
}

enum Operation {
    Mode,
    Global,
    Groups,
    Selection(String),
    Write(Change),
}

enum Change {
    Mode(Mode),
    Global(Option<String>),
    Selection {
        group: String,
        policy: Option<String>,
    },
}

pub fn mode(args: ModeArgs) -> anyhow::Result<ExitCode> {
    let op = match args.mode {
        None => Operation::Mode,
        Some(mode) => Operation::Write(Change::Mode(mode)),
    };
    args.options.run(op)
}

pub fn global(args: GlobalArgs) -> anyhow::Result<ExitCode> {
    let op = match args.policy {
        None if !args.clear => Operation::Global,
        policy => Operation::Write(Change::Global(policy)),
    };
    args.options.run(op)
}

pub fn group(cmd: GroupCommand) -> anyhow::Result<ExitCode> {
    let (target, policy) = match cmd {
        GroupCommand::List(options) => return options.run(Operation::Groups),
        GroupCommand::Get(target) => return target.options.run(Operation::Selection(target.group)),
        GroupCommand::Select { target, policy } => (target, Some(policy)),
        GroupCommand::Clear(target) => (target, None),
    };
    target.options.run(Operation::Write(Change::Selection {
        group: target.group,
        policy,
    }))
}

impl Options {
    fn run(self, op: Operation) -> anyhow::Result<ExitCode> {
        let client = control::client(&self.control)?;
        let reply = control::block_on(op.send(&client))?;
        let unknown = matches!(op, Operation::Write(_))
            .then_some("The result is unknown. Check the current setting before retrying.");
        Ok(control::finish_request(
            reply,
            "routing",
            unknown,
            |body| op.output(&body, self.json),
            |status, _| op.rejection(status),
        ))
    }
}

impl Operation {
    async fn send(&self, client: &ApiClient) -> Result<(u16, Value), ClientError> {
        match self {
            Self::Mode => client.get(MODE).await,
            Self::Global => client.get(GLOBAL).await,
            Self::Groups => client.get(GROUPS).await,
            Self::Selection(group) => {
                let query = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("group_name", group)
                    .finish();
                client.get(&format!("{SELECTION}?{query}")).await
            }
            Self::Write(change) => {
                let (path, body) = match change {
                    Change::Mode(mode) => (MODE, json!({ "mode": mode.as_str() })),
                    Change::Global(policy) => (
                        GLOBAL,
                        json!({ "policy": policy.as_deref().unwrap_or_default() }),
                    ),
                    Change::Selection { group, policy } => (
                        SELECTION,
                        json!({ "group_name": group, "policy": policy.as_deref().unwrap_or_default() }),
                    ),
                };
                client.post(path, body).await
            }
        }
    }

    fn rejection(&self, status: u16) -> &'static str {
        match (status, self) {
            (400, Self::Write(Change::Mode(Mode::Proxy))) => {
                "cannot switch to proxy mode. Set a global policy with 'rurge global-policy POLICY' first"
            }
            (400, Self::Write(Change::Global(None))) => {
                "cannot clear the global policy in proxy mode. Switch to rule or direct first"
            }
            (400, Self::Write(Change::Global(Some(_)))) => "check the global policy name",
            (400, Self::Write(Change::Selection { policy: None, .. })) => {
                "cannot clear the override. Check that the group is automatic or subnet"
            }
            (400, Self::Write(Change::Selection { .. })) => "check the group and member names",
            (404, Self::Selection(_)) => "policy group or endpoint not found",
            _ => "routing request failed",
        }
    }

    fn output(&self, body: &Value, json: bool) -> Option<String> {
        match self {
            Self::Mode => {
                let mode = Mode::parse(body.get("mode")?.as_str()?)?.as_str();
                Some(if json {
                    json!({ "mode": mode }).to_string()
                } else {
                    mode.to_owned()
                })
            }
            Self::Global | Self::Selection(_) => {
                let policy = body.get("policy")?;
                let text = match (self, policy) {
                    (Self::Global, Value::Null) => "(none)",
                    (Self::Selection(_), Value::String(name)) if name.is_empty() => "(none)",
                    (_, Value::String(name)) => nonblank(name)?,
                    _ => return None,
                };
                Some(if json {
                    json!({ "policy": policy }).to_string()
                } else {
                    escaped(text, false)
                })
            }
            Self::Groups => group_list(body, json),
            Self::Write(_) => {
                if !body.as_object()?.is_empty() {
                    return None;
                }
                Some(if json { r#"{"ok":true}"# } else { "ok" }.into())
            }
        }
    }
}

#[derive(Serialize)]
struct GroupList<'a> {
    groups: Vec<Group<'a>>,
}

#[derive(Serialize)]
struct Group<'a> {
    name: &'a str,
    members: Vec<&'a str>,
}

fn group_list(body: &Value, json: bool) -> Option<String> {
    let map = body.as_object()?;
    let mut groups = Vec::with_capacity(map.len());
    for (name, rows) in map {
        let name = nonblank(name)?;
        let rows = rows.as_array()?;
        let mut members = Vec::with_capacity(rows.len());
        for row in rows {
            members.push(nonblank(row.get("name")?.as_str()?)?);
        }
        groups.push(Group { name, members });
    }
    groups.sort_unstable_by_key(|group| group.name);
    if json {
        return serde_json::to_string(&GroupList { groups }).ok();
    }
    if groups.is_empty() {
        return Some("No policy groups.".into());
    }
    let mut lines = Vec::with_capacity(groups.len());
    for group in groups {
        let mut line = escaped(group.name, false);
        for member in group.members {
            line.push('\t');
            line.push_str(&escaped(member, false));
        }
        lines.push(line);
    }
    Some(lines.join("\n"))
}
