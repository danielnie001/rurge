//! Authenticated script triggers and execution logs. Only an explicit log
//! query can return script output.
use crate::App;
use crate::error::{ApiError, ApiResult};
use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use rurge_engine::{EvaluationError, ScriptEvaluation, ScriptOutcome};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogQuery {
    script_name: String,
    session_id: Option<String>,
    #[serde(rename = "x-key")]
    _key: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptLog {
    pub name: String,
    pub session_id: String,
    pub text: String,
    pub truncated: bool,
}

impl ScriptLog {
    pub fn valid_session_id(id: &str) -> bool {
        id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

pub async fn log(
    State(app): State<App>,
    query: Result<Query<LogQuery>, QueryRejection>,
) -> ApiResult<impl axum::response::IntoResponse> {
    let Query(query) = query.map_err(|_| ApiError::bad_request("invalid script log query"))?;
    let name = query.script_name;
    if name.trim().is_empty() {
        return Err(ApiError::bad_request("script_name is required"));
    }
    let session = query.session_id.map(|id| id.to_ascii_lowercase());
    if session
        .as_deref()
        .is_some_and(|id| !ScriptLog::valid_session_id(id))
    {
        return Err(ApiError::bad_request("invalid session_id"));
    }
    let log = app
        .engine
        .script_log(&name, session.as_deref())
        .ok_or_else(|| ApiError::not_found("no such script execution"))?;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(ScriptLog {
            name,
            session_id: log.session_id.to_string(),
            text: log.text,
            truncated: log.truncated,
        }),
    ))
}

#[derive(Deserialize)]
pub struct Mock {
    script_text: String,
    argument: Option<String>,
    #[serde(default = "default_kind")]
    mock_type: String,
    #[serde(default = "default_timeout")]
    timeout: u32,
}

fn default_kind() -> String {
    "cron".into()
}

fn default_timeout() -> u32 {
    5
}

#[derive(Deserialize)]
pub struct Named {
    script_name: String,
}

// A serde rejection can include the offending value. Do not forward it.
fn read<T>(body: Result<Json<T>, JsonRejection>) -> ApiResult<T> {
    body.map(|Json(value)| value)
        .map_err(|_| ApiError::bad_request("invalid script request"))
}

pub async fn evaluate(
    State(app): State<App>,
    body: Result<Json<Mock>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let body = read(body)?;
    execute(
        &app,
        ScriptEvaluation::Mock {
            text: &body.script_text,
            argument: body.argument.as_deref(),
            kind: &body.mock_type,
            timeout: body.timeout,
        },
    )
    .await
}

pub async fn cron(
    State(app): State<App>,
    body: Result<Json<Named>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let body = read(body)?;
    execute(&app, ScriptEvaluation::Cron(&body.script_name)).await
}

pub async fn run(
    State(app): State<App>,
    body: Result<Json<Named>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let body = read(body)?;
    execute(&app, ScriptEvaluation::Run(&body.script_name)).await
}

async fn execute(app: &App, request: ScriptEvaluation<'_>) -> ApiResult<Json<Value>> {
    let outcome = app
        .engine
        .evaluate_script(request)
        .await
        .map_err(|err| match err {
            EvaluationError::InvalidText => ApiError::bad_request("invalid script_text"),
            EvaluationError::InvalidType => ApiError::bad_request("unknown mock_type"),
            EvaluationError::InvalidTimeout => {
                ApiError::bad_request("timeout must be 1 to 60 seconds")
            }
            EvaluationError::EmptyName => ApiError::bad_request("script_name is required"),
            EvaluationError::NotFound => ApiError::not_found("no such script"),
            EvaluationError::WrongType => {
                ApiError::bad_request("wrong script type for this endpoint")
            }
            EvaluationError::Busy => ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "too many pending evaluations",
            ),
            EvaluationError::Unavailable => {
                ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "scripting unavailable")
            }
        })?;
    if outcome == ScriptOutcome::Done {
        return Ok(Json(json!({"outcome": outcome.name()})));
    }
    Err(ApiError::new(outcome_status(outcome), outcome.name()))
}

pub(super) fn outcome_status(outcome: ScriptOutcome) -> StatusCode {
    match outcome {
        ScriptOutcome::Done => StatusCode::OK,
        ScriptOutcome::Skipped | ScriptOutcome::Disabled => StatusCode::CONFLICT,
        ScriptOutcome::Timeout => StatusCode::GATEWAY_TIMEOUT,
        ScriptOutcome::Missing | ScriptOutcome::Cancelled => StatusCode::SERVICE_UNAVAILABLE,
        ScriptOutcome::Exception | ScriptOutcome::NoDone | ScriptOutcome::OutOfMemory => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        ScriptOutcome::Failed => StatusCode::INTERNAL_SERVER_ERROR,
    }
}
