//! Authenticated manual script triggers. Request content, script logs and
//! arbitrary $done values must never end up in an API error or response.
use crate::App;
use crate::error::{ApiError, ApiResult};
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use rurge_engine::{EvaluationError, ScriptEvaluation, ScriptOutcome};
use serde::Deserialize;
use serde_json::{Value, json};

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
