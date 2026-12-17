//! Phase-1 empty collections, `GET /v1/scripting`, `POST /v1/stop`, and the 404
//! fallback.
//!
//! `GET /v1/scripting` reads the engine (phase 5 M2 design 10.2): the `[Script]`
//! lines of the generation in use and each script's execution run counts.

use crate::App;
use crate::error::ApiError;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use rurge_config::{MaxSize, ScriptKind};
use rurge_engine::ScriptStatus;
use serde_json::{Value, json};

pub async fn scripting(State(app): State<App>) -> Json<Value> {
    let scripts: Vec<Value> = app.engine.scripts().iter().map(script_json).collect();
    Json(json!({ "scripts": scripts }))
}

/// One script as `GET /v1/scripting` gives it: the keys every type has, then
/// what its type adds. The `argument` is left out whole — neither its value nor
/// whether one was written (phase 5 M2 design 13) — and a URL script is called
/// by the label of its resource, which shows only the origin.
fn script_json(status: &ScriptStatus) -> Value {
    let script = &status.script;
    let mut runs = serde_json::Map::new();
    for (&outcome, &count) in &status.runs.outcomes {
        if count > 0 {
            runs.insert(outcome.to_string(), json!(count));
        }
    }
    runs.insert("queuedMs".to_string(), json!(status.runs.queued_ms));
    runs.insert("ranMs".to_string(), json!(status.runs.ran_ms));
    let mut body = json!({
        "name": script.name,
        "type": script.kind.name(),
        "path": status.path,
        "local": status.local,
        "available": status.available,
        "timeout": script.timeout.as_secs(),
        "debug": script.debug,
        "fromModule": status.from_module,
        "runs": Value::Object(runs),
    });
    match &script.kind {
        ScriptKind::HttpRequest(http) | ScriptKind::HttpResponse(http) => {
            body["pattern"] = json!(http.pattern.source);
            body["requiresBody"] = json!(http.requires_body);
            body["maxSize"] = json!(match http.max_size {
                MaxSize::Bytes(bytes) => i64::try_from(bytes).unwrap_or(i64::MAX),
                MaxSize::Unlimited => -1,
            });
            body["binaryBodyMode"] = json!(http.binary_body_mode);
            body["fullHeaderMode"] = json!(http.full_header_mode);
        }
        ScriptKind::Cron(spec) => body["cronexp"] = json!(spec.source),
        ScriptKind::Event(name) => body["eventName"] = json!(name.map(|name| name.name())),
        ScriptKind::Rule | ScriptKind::Dns | ScriptKind::Generic => {}
    }
    body
}

pub async fn events() -> Json<Value> {
    Json(json!({ "events": [] }))
}

/// Answers `{}` first, then asks the daemon to stop: the stop cancels the
/// API's shutdown token, and a response still being written would race it.
pub async fn stop(State(app): State<App>) -> Json<Value> {
    tracing::info!("stop requested via http-api");
    let control = app.control.clone();
    tokio::spawn(async move { control.stop().await });
    Json(json!({}))
}

pub async fn not_found() -> ApiError {
    ApiError::not_found("no such endpoint")
}

/// A registered path reached with the wrong method: axum's own 405 has an
/// empty body, which would break "every error is `{"error":…}`".
pub async fn method_not_allowed() -> ApiError {
    ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "method not allowed")
}
