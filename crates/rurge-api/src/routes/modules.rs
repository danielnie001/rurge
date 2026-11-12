//! `GET /v1/modules`, `GET /v1/modules/detail` and `POST /v1/modules`
//! (`phase 5 M1 design 11.1` to `11.3`): the modules a load found, the text of
//! one of them, and the stored `enabled` of each.

use crate::App;
use crate::error::{ApiError, ApiResult, query_params};
use crate::routes::profiles::ReloadJson;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{Query, State};
use rurge_config::module::{MAX_MODULE_BYTES, ModuleInfo, ModuleKind};
use rurge_engine::modules::ModuleError;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::UNIX_EPOCH;

/// What a change this API cannot make answers: the daemon keeps no modules.
const NO_STORE: &str = "this rurge cannot change modules";

/// What a body that is not names to booleans answers. Fixed: nothing the
/// caller sent comes back in it.
const BAD_BODY: &str = "the body must be a JSON object that maps module names to true or false";

/// The bytes a load drops first from a module file (`phase 5 M1 design 4.1`).
const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// The modules the running configuration found, in the order of
/// `Config::modules`, with the names in `enabled` and `available` sorted
/// (`phase 5 M1 design 11.1`).
pub async fn list(State(app): State<App>) -> Json<Value> {
    // one generation for the whole answer: `available` and the items come
    // from the same load
    let runtime = app.engine.runtime();
    Json(modules_json(&runtime.config.modules))
}

/// The answer of both the list and the detail: one generation's modules.
fn modules_json(modules: &[ModuleInfo]) -> Value {
    let enabled: BTreeSet<&str> = modules
        .iter()
        .filter(|module| module.enabled)
        .map(|module| module.name.as_str())
        .collect();
    let available: BTreeSet<&str> = modules.iter().map(|module| module.name.as_str()).collect();
    json!({
        "enabled": enabled.into_iter().collect::<Vec<&str>>(),
        "available": available.into_iter().collect::<Vec<&str>>(),
        "modules": modules.iter().map(item).collect::<Vec<_>>(),
    })
}

/// One module as the API shows it. Its sections or, instead, why the load did
/// not apply it; `applied` itself is not shown.
fn item(info: &ModuleInfo) -> Map<String, Value> {
    let mut one = Map::new();
    one.insert("name".into(), json!(info.name));
    one.insert("enabled".into(), json!(info.enabled));
    one.insert(
        "type".into(),
        json!(match info.kind {
            ModuleKind::Local => "local",
            ModuleKind::Installed => "installed",
        }),
    );
    one.insert("path".into(), json!(info.path.display().to_string()));
    one.insert("description".into(), json!(info.description));
    one.insert("category".into(), json!(info.category));
    one.insert("header".into(), json!(info.header));
    one.insert("arguments".into(), json!(info.arguments));
    one.insert("updated-at".into(), json!(modified(info.modified)));
    match &info.outcome {
        Ok(sections) => {
            one.insert("sections".into(), json!(sections));
        }
        Err(said) => {
            one.insert("load-error".into(), json!(said));
        }
    }
    one
}

/// The file's modification time in whole seconds since the Unix epoch, or
/// `null` when there is none to read (`phase 5 M1 design 11.1`).
fn modified(time: Option<std::time::SystemTime>) -> Option<u64> {
    time.and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|since| since.as_secs())
}

#[derive(Deserialize)]
pub struct DetailQuery {
    pub name: String,
    pub sensitive: Option<u8>,
}

/// One module of the running configuration, with its text: the file read
/// when the answer is made, redacted unless `sensitive` is set
/// (`phase 5 M1 design 11.2`).
pub async fn detail(
    State(app): State<App>,
    q: Result<Query<DetailQuery>, QueryRejection>,
) -> ApiResult<Json<Value>> {
    let q = query_params(q)?;
    let sensitive = q.sensitive.unwrap_or(0) != 0;
    let runtime = app.engine.runtime();
    let info = runtime
        .config
        .modules
        .iter()
        .find(|module| module.name == q.name)
        .ok_or_else(|| ApiError::not_found(format!("no module is named `{}`", q.name)))?;
    let mut one = item(info);
    let text = module_text(&info.path).await.map(|text| {
        if sensitive {
            text
        } else {
            rurge_config::redact::redact_profile(&text)
        }
    });
    one.insert("text".into(), json!(text));
    Ok(Json(Value::Object(one)))
}

/// The text of the module file at `path`, read as a load reads it: `None`
/// when it is larger than a module may be, cannot be read, or is not UTF-8.
/// The size is taken before the whole file is (the order `read_file` uses).
async fn module_text(path: &Path) -> Option<String> {
    if tokio::fs::metadata(path).await.ok()?.len() > MAX_MODULE_BYTES {
        return None;
    }
    let bytes = tokio::fs::read(path).await.ok()?;
    if bytes.len() as u64 > MAX_MODULE_BYTES {
        return None;
    }
    let text = bytes.strip_prefix(&BOM).unwrap_or(&bytes);
    String::from_utf8(text.to_vec()).ok()
}

/// Stores `enabled` for each name of the body, then reloads: the answer is the
/// reload's result, as `POST /v1/profiles/reload` gives it
/// (`phase 5 M1 design 11.3`). A refusal changes nothing and does not reload.
pub async fn set_enabled(
    State(app): State<App>,
    body: Result<Bytes, BytesRejection>,
) -> ApiResult<Json<ReloadJson>> {
    let store = app
        .modules
        .clone()
        .ok_or_else(|| ApiError::not_implemented(NO_STORE))?;
    let changes = requested_changes(body)?;
    // the names the running configuration found: one the load did not is a
    // 400, and the first of them in the order of their names
    let runtime = app.engine.runtime();
    let available: BTreeSet<&str> = runtime
        .config
        .modules
        .iter()
        .map(|module| module.name.as_str())
        .collect();
    if let Some(name) = changes
        .keys()
        .find(|name| !available.contains(name.as_str()))
    {
        return Err(ApiError::bad_request(format!(
            "no module is named `{name}`"
        )));
    }
    store.set_enabled(&changes).await.map_err(module_error)?;
    let report = app.control.reload().await;
    Ok(Json(ReloadJson::from(report)))
}

/// The names and the `enabled` of a change request, by name. The body is read
/// here and not by an extractor that answers for itself: the text such an
/// extractor gives for a body of the wrong shape quotes what was sent.
fn requested_changes(body: Result<Bytes, BytesRejection>) -> ApiResult<BTreeMap<String, bool>> {
    let bad = || ApiError::bad_request(BAD_BODY);
    let body = body.map_err(|_| bad())?;
    match serde_json::from_slice::<Value>(&body) {
        Ok(Value::Object(fields)) if !fields.is_empty() => {
            let mut changes = BTreeMap::new();
            for (name, value) in fields {
                let Value::Bool(enabled) = value else {
                    return Err(bad());
                };
                changes.insert(name, enabled);
            }
            Ok(changes)
        }
        _ => Err(bad()),
    }
}

/// A change the store refused: what was asked is a 400, the state that cannot
/// be read or written a 500 (`phase 5 M1 design 11.4`).
fn module_error(what: ModuleError) -> ApiError {
    match what {
        ModuleError::Refused(said) => ApiError::bad_request(said),
        ModuleError::State(said) => ApiError::internal(said),
    }
}
