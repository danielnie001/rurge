//! Manual HTTP evaluations use the same runner, limits and generation as
//! automatic triggers. The API receives an outcome only.
use super::{ScriptRuntime, resolve_job_text};
use crate::{Engine, Runtime};
use rurge_config::rule::{Pattern, ProtocolKind};
use rurge_config::types::HostName;
use rurge_config::{
    HttpScript, MaxSize, Reach, Script, ScriptKind, ScriptSource, SessionInfo, Span,
};
use rurge_rules::RuleScriptInput;
use rurge_script::engine::{Input, Report, ScriptJob};
use rurge_script::runner::{Outcome, RunHandle, Submission};
use rurge_script::value::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub(super) const MAX_PENDING: usize = 16;
const DOMAIN: &str = "example.test";
const URL: &str = "https://example.test/";

/// Never format the caller's text, argument or script name for diagnostics.
pub enum ScriptEvaluation<'a> {
    Mock {
        text: &'a str,
        argument: Option<&'a str>,
        kind: &'a str,
        timeout: u32,
    },
    Cron(&'a str),
    Run(&'a str),
}

#[derive(Debug, PartialEq, Eq)]
pub enum EvaluationError {
    Unavailable,
    Busy,
    InvalidText,
    InvalidType,
    InvalidTimeout,
    EmptyName,
    NotFound,
    WrongType,
}

impl Engine {
    pub async fn evaluate_script(
        &self,
        request: ScriptEvaluation<'_>,
    ) -> Result<Outcome, EvaluationError> {
        let sr = self
            .shared
            .scripts
            .get()
            .ok_or(EvaluationError::Unavailable)?;
        let slot = sr
            .manual_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| EvaluationError::Busy)?;
        let handle = match request {
            ScriptEvaluation::Mock {
                text,
                argument,
                kind,
                timeout,
            } => sr
                .runner
                .submit(mock_submission(text, argument, kind, timeout)?),
            ScriptEvaluation::Cron(name) | ScriptEvaluation::Run(name) => {
                if name.trim().is_empty() {
                    return Err(EvaluationError::EmptyName);
                }
                let runtime = self.runtime();
                let script = runtime
                    .config
                    .scripts
                    .iter()
                    .find(|s| s.name == name)
                    .ok_or(EvaluationError::NotFound)?;
                let input = match (&request, &script.kind) {
                    (ScriptEvaluation::Cron(_), ScriptKind::Cron(spec)) => Input::Cron {
                        cronexp: spec.source.clone(),
                    },
                    (ScriptEvaluation::Run(_), ScriptKind::Event(_)) => manual_event(),
                    (ScriptEvaluation::Run(_), ScriptKind::Generic) => Input::Generic,
                    _ => return Err(EvaluationError::WrongType),
                };
                sr.submit_declaration(&runtime, script, Input::HttpApi(Box::new(input)))
            }
        };
        // Dropping an HTTP request does not cancel a queued job. Hold its
        // admission slot until the runner has actually finished with it.
        tokio::spawn(async move {
            let _slot = slot;
            handle.await
        })
        .await
        .map_err(|_| EvaluationError::Unavailable)
    }
}

impl ScriptRuntime {
    pub(super) fn submit_declaration(
        &self,
        runtime: &Runtime,
        script: &Script,
        input: Input,
    ) -> RunHandle {
        let submission = submission(script.clone(), resolve_job_text(runtime, script), input);
        if matches!(script.kind, ScriptKind::Cron(_)) {
            self.runner.submit_exclusive(submission)
        } else {
            self.runner.submit(submission)
        }
    }
}

pub(super) fn submission(
    script: Script,
    text: Option<Arc<str>>,
    input: Input,
) -> Submission<ScriptJob> {
    Submission {
        name: Arc::from(script.name.as_str()),
        kind: script.kind.name(),
        timeout: script.timeout,
        job: ScriptJob {
            script: Arc::new(script),
            text,
            input,
            report: Arc::new(Report::default()),
        },
    }
}

fn manual_event() -> Input {
    Input::Event {
        name: "manually".into(),
    }
}

fn mock_submission(
    text: &str,
    argument: Option<&str>,
    kind: &str,
    timeout: u32,
) -> Result<Submission<ScriptJob>, EvaluationError> {
    if !(1..=60).contains(&timeout) {
        return Err(EvaluationError::InvalidTimeout);
    }
    let text = rurge_config::script::script_text(text.as_bytes())
        .map_err(|_| EvaluationError::InvalidText)?;
    if text.as_str().trim().is_empty() {
        return Err(EvaluationError::InvalidText);
    }
    let (kind, input) = mock_input(kind)?;
    let script = Script {
        // Empty names are rejected by the profile parser. All mocks share
        // this one fixed identity and never shadow a configured cron job.
        name: String::new(),
        kind,
        source: ScriptSource::Local {
            written: String::new(),
            path: PathBuf::new(),
        },
        timeout: Duration::from_secs(timeout.into()),
        argument: argument.map(Into::into),
        debug: false,
        reach: Reach::Nowhere,
        span: Span::new(Arc::from(Path::new("<http-api>")), 1),
    };
    Ok(submission(
        script,
        Some(Arc::clone(text.as_arc())),
        Input::HttpApi(Box::new(input)),
    ))
}

fn mock_input(kind: &str) -> Result<(ScriptKind, Input), EvaluationError> {
    Ok(match kind {
        "cron" => {
            let spec = rurge_config::cron::parse("0 0 * * *").expect("fixed daily schedule");
            let cronexp = spec.source.clone();
            (ScriptKind::Cron(spec), Input::Cron { cronexp })
        }
        "event" => (ScriptKind::Event(None), manual_event()),
        "generic" => (ScriptKind::Generic, Input::Generic),
        "dns" => (
            ScriptKind::Dns,
            Input::Dns {
                domain: DOMAIN.into(),
            },
        ),
        "rule" => {
            let mut session = SessionInfo::tcp(HostName::parse(DOMAIN), 443);
            session.protocol = Some(ProtocolKind::Https);
            session.url = Some(URL.into());
            let request = crate::script_hooks::encode_rule_request(&RuleScriptInput {
                session: &session,
                process: None,
                resolved: None,
            });
            (ScriptKind::Rule, Input::Rule { request })
        }
        "http-request" | "http-response" => {
            let http = HttpScript {
                pattern: Pattern::new(".").expect("constant pattern"),
                requires_body: false,
                max_size: MaxSize::Bytes(10_485_760),
                binary_body_mode: false,
                full_header_mode: false,
            };
            let request = Value::Object(vec![
                ("id".into(), Value::String("0".into())),
                ("url".into(), Value::String(URL.into())),
                ("method".into(), Value::String("GET".into())),
                ("headers".into(), Value::Object(Vec::new())),
            ]);
            if kind == "http-request" {
                (
                    ScriptKind::HttpRequest(http),
                    Input::HttpRequest { request },
                )
            } else {
                let response = Value::Object(vec![
                    ("status".into(), Value::Number(200.0)),
                    ("headers".into(), Value::Object(Vec::new())),
                ]);
                (
                    ScriptKind::HttpResponse(http),
                    Input::HttpResponse { request, response },
                )
            }
        }
        _ => return Err(EvaluationError::InvalidType),
    })
}
