use super::api_client::{ApiClient, TIMEOUT};
use super::control::{self, ControlArgs};
use anyhow::Context;
use clap::{Args, Subcommand};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::process::ExitCode;

#[derive(Args)]
pub struct Options {
    #[command(flatten)]
    control: ControlArgs,
    /// Print the result as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
pub enum ResourceCommand {
    /// Show resource keys, types and current status
    List(Options),
    /// Download a remote resource, reread a local file or update all remote resources
    Update {
        /// Resource key from 'rurge external-resource list' or 'all' for remote resources
        #[arg(value_name = "KEY_OR_ALL")]
        target: String,
        #[command(flatten)]
        options: Options,
    },
}

#[derive(Subcommand)]
pub enum ManagedCommand {
    /// Update the managed profile if the daemon lists exactly one profile and it is remote
    Update(Options),
}

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct ResourceKey(String);

impl ResourceKey {
    fn parse(text: &str) -> Option<Self> {
        (matches!(text.len(), 32 | 64)
            && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .then(|| Self(text.to_owned()))
    }
}

enum Target {
    Key(ResourceKey),
    All,
}

pub fn resource(cmd: ResourceCommand) -> anyhow::Result<ExitCode> {
    match cmd {
        ResourceCommand::List(options) => {
            let client = control::client(&options.control)?;
            Ok(match control::block_on(list(&client))? {
                Ok(rows) => {
                    control::print_output("external-resource list", &rows.output(options.json))
                }
                Err(code) => code,
            })
        }
        ResourceCommand::Update { target, options } => {
            let target = match target.as_str() {
                "all" => Target::All,
                key => Target::Key(ResourceKey::parse(key).context(
                    "expected a resource key of 32 or 64 lowercase hexadecimal digits or 'all'",
                )?),
            };
            let client = control::client(&options.control)?;
            control::block_on(update(&client, target, options.json))
        }
    }
}

pub fn managed(cmd: ManagedCommand) -> anyhow::Result<ExitCode> {
    let ManagedCommand::Update(options) = cmd;
    let client = control::client(&options.control)?;
    control::block_on(async {
        let rows = match list(&client).await {
            Ok(rows) => rows,
            Err(code) => return code,
        };
        let Some(key) = rows.managed_key() else {
            eprintln!(
                "error: expected exactly one profile and it must be remote. \
                 Run 'rurge external-resource list'."
            );
            return ExitCode::FAILURE;
        };
        update(&client, Target::Key(key), options.json).await
    })
}

#[derive(Serialize)]
struct ResourceList {
    defines: Vec<Resource>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Resource {
    key: ResourceKey,
    #[serde(rename = "type")]
    kind: &'static str,
    local: bool,
    ready: bool,
    updating: bool,
    updated_at: Option<u64>,
    suspended: bool,
    has_error: bool,
}

impl Resource {
    fn decode(row: &Value) -> Option<Self> {
        const KINDS: [&str; 8] = [
            "ruleset",
            "domainset",
            "policy-group",
            "geoip",
            "profile",
            "include",
            "data",
            "script",
        ];
        let kind = row.get("type")?.as_str()?;
        let local = row.get("local")?.as_bool()?;
        Some(Self {
            key: ResourceKey::parse(row.get("key")?.as_str()?)?,
            kind: KINDS.into_iter().find(|&k| k == kind)?,
            local,
            ready: row.get("ready")?.as_bool()?,
            updating: row.get("updating")?.as_bool()?,
            updated_at: match (local, row.get("updatedAt")) {
                (true, None) => None,
                (false, Some(time)) => Some(time.as_u64()?),
                _ => return None,
            },
            suspended: row.get("suspended").map_or(Some(false), Value::as_bool)?,
            has_error: match row.get("error") {
                None => false,
                Some(Value::String(_)) => true,
                _ => return None,
            },
        })
    }

    fn line(&self) -> String {
        let location = if self.local { "local" } else { "remote" };
        let time = self
            .updated_at
            .map_or_else(|| "-".into(), |t| t.to_string());
        format!(
            "{} {} {location} ready={} updating={} updatedAt={time} suspended={} hasError={}",
            self.key.0, self.kind, self.ready, self.updating, self.suspended, self.has_error
        )
    }
}

impl ResourceList {
    fn decode(body: Value) -> Option<Self> {
        let rows = body.get("defines")?.as_array()?;
        Some(Self {
            defines: rows.iter().map(Resource::decode).collect::<Option<_>>()?,
        })
    }

    fn managed_key(self) -> Option<ResourceKey> {
        let mut profiles = self.defines.into_iter().filter(|r| r.kind == "profile");
        let profile = profiles.next()?;
        (!profile.local && profiles.next().is_none()).then_some(profile.key)
    }

    fn output(&self, json: bool) -> String {
        if json {
            serde_json::to_string(self).expect("resource list")
        } else if self.defines.is_empty() {
            "no external resources".into()
        } else {
            self.defines
                .iter()
                .map(Resource::line)
                .collect::<Vec<_>>()
                .join("\n")
        }
    }
}

async fn list(client: &ApiClient) -> Result<ResourceList, ExitCode> {
    control::request_result(
        client.get("/v1/external_resources").await,
        "external-resource list",
        None,
        ResourceList::decode,
        |_, _| "cannot list external resources",
    )
}

#[derive(Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Success,
    Failed,
}

type Results = BTreeMap<ResourceKey, Outcome>;

fn decode_results(body: Value, target: &Target) -> Option<Results> {
    let entries = body.as_object()?;
    if let Target::Key(key) = target
        && (entries.len() != 1 || !entries.contains_key(&key.0))
    {
        return None;
    }
    let mut results = Results::new();
    for (key, value) in entries {
        let outcome = match value.as_str()? {
            "" => return None,
            "success" => Outcome::Success,
            _ => Outcome::Failed,
        };
        results.insert(ResourceKey::parse(key)?, outcome);
    }
    Some(results)
}

fn results_output(results: &Results, json: bool) -> String {
    if json {
        return serde_json::to_string(results).expect("resource update results");
    }
    if results.is_empty() {
        return "no remote resources".into();
    }
    results
        .iter()
        .map(|(key, outcome)| {
            let status = match outcome {
                Outcome::Success => "success",
                Outcome::Failed => "failed",
            };
            format!("{} {status}", key.0)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn update(client: &ApiClient, target: Target, json: bool) -> ExitCode {
    let key = match &target {
        Target::Key(key) => key.0.as_str(),
        Target::All => "all",
    };
    let reply = client
        .post_within(
            "/v1/external_resources/update",
            json!({ "key": key }),
            rurge_api::EXTERNAL_RESOURCE_UPDATE_LIMIT + TIMEOUT,
        )
        .await;
    let kind = "external-resource update";
    let results = match control::request_result(
        reply,
        kind,
        Some("The update result is unknown. Run 'rurge external-resource list' before retrying."),
        |body| decode_results(body, &target),
        |_, _| "cannot update external resources",
    ) {
        Ok(results) => results,
        Err(code) => return code,
    };
    let code = control::print_output(kind, &results_output(&results, json));
    if results.values().any(|outcome| *outcome == Outcome::Failed) {
        ExitCode::FAILURE
    } else {
        code
    }
}
