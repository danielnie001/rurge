//! `GET /v1/modules`, `GET /v1/modules/detail` and `POST /v1/modules`
//! (`phase 5 M1 design 11.1` to `11.3`): the modules a load found, the text of
//! one of them, and the stored `enabled` of each. And rurge's own
//! `POST /v1/rurge/modules/{install,update,remove,arguments}` (`phase 5 M1
//! design 11.4`): the four changes of the modules of the data directory.

use crate::App;
use crate::error::{ApiError, ApiResult, query_params};
use crate::routes::profiles::ReloadJson;
use crate::routes::resources::UPDATE_LIMIT;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{Query, State};
use rurge_config::module::{MAX_MODULE_BYTES, ModuleInfo, ModuleKind};
use rurge_engine::modules::{ModuleError, ModuleStore};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

/// What a change this API cannot make answers: the daemon keeps no modules.
const NO_STORE: &str = "this rurge cannot change modules";

/// What a body that is not names to booleans answers. Fixed: nothing the
/// caller sent comes back in it.
const BAD_BODY: &str = "the body must be a JSON object that maps module names to true or false";

/// What a body of the arguments endpoint that is not a name and arguments
/// answers. Fixed as well (`phase 5 M1 design 11.4`).
const BAD_ARGUMENTS_BODY: &str = "the body must be a JSON object with a string \"name\" and an object \"arguments\" that maps argument names to a string or null";

/// The bytes a load drops first from a module file (`phase 5 M1 design 4.1`).
const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// The longest value of an argument the endpoint keeps (phase 5 M1 design 11.4).
pub const MAX_ARGUMENT_BYTES: usize = 4096;

/// The modules the running configuration found, in the order of
/// `Config::modules`, with the names in `enabled` and `available` sorted
/// (`phase 5 M1 design 11.1`).
pub async fn list(State(app): State<App>) -> Json<Value> {
    // one generation for the whole answer: `available` and the items come
    // from the same load
    let runtime = app.engine.runtime();
    Json(modules_json(&runtime.config.modules))
}

/// The answer of the list: one generation's modules.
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

/// The store of the data directory, or the 501 that says this rurge keeps
/// none (`phase 5 M1 design 11.4`). It is looked at before the body is read.
fn store_of(app: &App) -> ApiResult<Arc<ModuleStore>> {
    app.modules
        .clone()
        .ok_or_else(|| ApiError::not_implemented(NO_STORE))
}

/// Updates, in the background, the external resources that only the module
/// `name` uses: those whose `fromModule` is its name. A resource the profile
/// uses too has `null` there and is left to the profile
/// (`phase 5 M1 design 13`). The answer does not wait for the downloads.
fn refresh_module_resources(app: &App, name: &str) {
    let keys: Vec<String> = app
        .engine
        .external_resources(app.sources.as_deref())
        .into_iter()
        .filter(|resource| resource.from_module.as_deref() == Some(name))
        .map(|resource| resource.key)
        .collect();
    for key in keys {
        let engine = app.engine.clone();
        let sources = app.sources.clone();
        tokio::spawn(async move {
            // what came of it is in the listing, as for any other update
            let _ = engine
                .update_external_resources(sources.as_ref(), Some(&key), UPDATE_LIMIT)
                .await;
        });
    }
}

/// The one string field a body of these endpoints carries, read here and not
/// by an extractor that answers for itself: the text such an extractor gives
/// for a body of the wrong shape quotes what was sent. The answer is fixed
/// (`phase 5 M1 design 11.4`).
fn requested_string(body: Result<Bytes, BytesRejection>, field: &str) -> ApiResult<String> {
    let bad = || {
        ApiError::bad_request(format!(
            "the body must be a JSON object with a string \"{field}\""
        ))
    };
    let body = body.map_err(|_| bad())?;
    match serde_json::from_slice::<Value>(&body) {
        Ok(Value::Object(mut fields)) => match fields.remove(field) {
            Some(Value::String(wanted)) => Ok(wanted),
            _ => Err(bad()),
        },
        _ => Err(bad()),
    }
}

/// The body of `POST /v1/rurge/modules/arguments`: the name of a module and the
/// arguments to store or, on `null`, to forget. The text of a body of another
/// shape is fixed (`phase 5 M1 design 11.4`).
fn requested_arguments(
    body: Result<Bytes, BytesRejection>,
) -> ApiResult<(String, BTreeMap<String, Option<String>>)> {
    let bad = || ApiError::bad_request(BAD_ARGUMENTS_BODY);
    let body = body.map_err(|_| bad())?;
    let Ok(Value::Object(mut fields)) = serde_json::from_slice::<Value>(&body) else {
        return Err(bad());
    };
    let Some(Value::String(name)) = fields.remove("name") else {
        return Err(bad());
    };
    let Some(Value::Object(arguments)) = fields.remove("arguments") else {
        return Err(bad());
    };
    if arguments.is_empty() {
        return Err(bad());
    }
    let mut changes = BTreeMap::new();
    for (argument, value) in arguments {
        let value = match value {
            Value::String(value) => Some(value),
            Value::Null => None,
            _ => return Err(bad()),
        };
        changes.insert(argument, value);
    }
    Ok((name, changes))
}

/// `POST /v1/rurge/modules/install`: downloads a module into the data
/// directory, installed disabled, then reloads (`phase 5 M1 design 11.4`).
pub async fn install(
    State(app): State<App>,
    body: Result<Bytes, BytesRejection>,
) -> ApiResult<Json<Value>> {
    let store = store_of(&app)?;
    let url = requested_string(body, "url")?;
    let installed = store.install(&url).await.map_err(module_error)?;
    let report = app.control.reload().await;
    if installed.replaced {
        // the same URL installed again is an update of that module
        refresh_module_resources(&app, &installed.name);
    }
    let mut out = Map::new();
    out.insert("name".into(), json!(installed.name));
    out.insert("reload".into(), json!(ReloadJson::from(report)));
    Ok(Json(Value::Object(out)))
}

/// `POST /v1/rurge/modules/update`: downloads an installed module again from
/// the URL it was installed from, then reloads (`phase 5 M1 design 11.4`).
pub async fn update(
    State(app): State<App>,
    body: Result<Bytes, BytesRejection>,
) -> ApiResult<Json<Value>> {
    let store = store_of(&app)?;
    let name = requested_string(body, "name")?;
    let installed = store.update(&name).await.map_err(module_error)?;
    let report = app.control.reload().await;
    refresh_module_resources(&app, &installed.name);
    let mut out = Map::new();
    out.insert("name".into(), json!(installed.name));
    out.insert("reload".into(), json!(ReloadJson::from(report)));
    Ok(Json(Value::Object(out)))
}

/// `POST /v1/rurge/modules/remove`: removes an installed module with its file
/// and, unless a local module of the same name uses it, its setting, then
/// reloads (`phase 5 M1 design 11.4`).
pub async fn remove(
    State(app): State<App>,
    body: Result<Bytes, BytesRejection>,
) -> ApiResult<Json<Value>> {
    let store = store_of(&app)?;
    let name = requested_string(body, "name")?;
    // A local module of the same name is the user's file and stays: the
    // setting of the name is what it uses, so the store keeps it.
    let keep_setting = {
        let runtime = app.engine.runtime();
        runtime
            .config
            .modules
            .iter()
            .any(|module| module.kind == ModuleKind::Local && module.name == name)
    };
    store
        .remove(&name, keep_setting)
        .await
        .map_err(module_error)?;
    let report = app.control.reload().await;
    let mut out = Map::new();
    out.insert("reload".into(), json!(ReloadJson::from(report)));
    Ok(Json(Value::Object(out)))
}

/// `POST /v1/rurge/modules/arguments`: stores or forgets values of the
/// arguments of a module, then reloads (`phase 5 M1 design 11.4`).
pub async fn arguments(
    State(app): State<App>,
    body: Result<Bytes, BytesRejection>,
) -> ApiResult<Json<Value>> {
    let store = store_of(&app)?;
    let (name, changes) = requested_arguments(body)?;
    // The arguments the module of the running configuration declares. A name
    // the load did not find is a 400, before any value is looked at.
    let declared: Vec<String> = {
        let runtime = app.engine.runtime();
        runtime
            .config
            .modules
            .iter()
            .find(|module| module.name == name)
            .ok_or_else(|| ApiError::bad_request(format!("no module is named `{name}`")))?
            .arguments
            .clone()
    };
    // By name, and the first one that does not fit answers: nothing is written
    // for any of them. The texts quote the names and never a value.
    for (argument, value) in &changes {
        if !declared.iter().any(|declared| declared == argument) {
            return Err(ApiError::bad_request(format!(
                "module `{name}` declares no argument `{argument}`"
            )));
        }
        let Some(value) = value else { continue };
        if value.contains('\n') || value.contains('\r') {
            return Err(ApiError::bad_request(format!(
                "the value of `{argument}` has a line break"
            )));
        }
        if value.len() > MAX_ARGUMENT_BYTES {
            return Err(ApiError::bad_request(format!(
                "the value of `{argument}` is longer than {MAX_ARGUMENT_BYTES} bytes"
            )));
        }
    }
    store
        .set_arguments(&name, &changes)
        .await
        .map_err(module_error)?;
    let report = app.control.reload().await;
    let mut out = Map::new();
    out.insert("reload".into(), json!(ReloadJson::from(report)));
    Ok(Json(Value::Object(out)))
}
