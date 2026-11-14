//! `GET/POST /v1/features/{name}` (M4 design §5.2): `system_proxy`,
//! `enhanced_mode`, from phase 4 / M2a `mitm`, from phase 4 / M3a
//! `rewrite`, from phase 4 / M4a `capture` and from phase 5 / M2a `scripting`
//! are live.

use crate::App;
use crate::error::{ApiError, ApiResult, json_body};
use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use rurge_engine::EnhancedStatus;
use serde::Deserialize;
use serde_json::{Value, json};

const FEATURES: [&str; 6] = [
    "system_proxy",
    "enhanced_mode",
    "mitm",
    "capture",
    "rewrite",
    "scripting",
];

fn known(name: &str) -> ApiResult<()> {
    if FEATURES.contains(&name) {
        Ok(())
    } else {
        Err(ApiError::not_found(format!("unknown feature `{name}`")))
    }
}

/// The enhanced mode as the API gives it (M3-D22, P12's key names): whether it
/// is on, what its TUN has dropped for each reason, the packets `[IP Rewrite]`
/// sent back, and the panics of the TCP stacks. All zero while it is off.
fn enhanced_json(status: EnhancedStatus) -> Value {
    let c = status.counters;
    json!({
        "enabled": status.enabled,
        "dropped": {
            "malformed": c.malformed,
            "fragment": c.fragment,
            "martian": c.martian,
            "unsupported": c.unsupported,
            "queueFull": c.queue_full,
            "unknownFake": c.unknown_fake,
            "busy": c.busy,
            "beyondWindow": c.beyond_window,
            "rstLimited": c.rst_limited,
            "icmpLimited": c.icmp_limited,
            "ipRewrite": c.ip_rewrite,
        },
        "stackPanics": c.stack_panics,
        "reflected": c.reflected,
    })
}

pub async fn get_feature(
    State(app): State<App>,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    known(&name)?;
    let body = match name.as_str() {
        "system_proxy" => json!({ "enabled": app.control.system_proxy_enabled() }),
        "enhanced_mode" => enhanced_json(app.control.enhanced_mode()),
        "mitm" => json!({ "enabled": app.engine.mitm_on() }),
        "capture" => json!({ "enabled": app.engine.capture_on() }),
        "rewrite" => json!({ "enabled": app.engine.rewrite_on() }),
        "scripting" => json!({ "enabled": app.engine.scripting_on() }),
        _ => json!({ "enabled": false }),
    };
    Ok(Json(body))
}

#[derive(Deserialize)]
pub struct SetFeature {
    pub enabled: bool,
}

pub async fn set_feature(
    State(app): State<App>,
    Path(name): Path<String>,
    body: Result<Json<SetFeature>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    known(&name)?;
    let body = json_body(body)?;
    match name.as_str() {
        "system_proxy" => {
            app.control
                .set_system_proxy(body.enabled)
                .await
                .map_err(ApiError::internal)?;
            tracing::info!(enabled = body.enabled, "system proxy switched via http-api");
        }
        "enhanced_mode" => {
            app.control
                .set_enhanced_mode(body.enabled)
                .await
                .map_err(ApiError::internal)?;
            tracing::info!(
                enabled = body.enabled,
                "enhanced mode switched via http-api"
            );
        }
        "mitm" => {
            app.engine.set_mitm(body.enabled).await;
            tracing::info!(enabled = body.enabled, "mitm switched via http-api");
        }
        "capture" => {
            app.engine.set_capture(body.enabled).await;
            tracing::info!(enabled = body.enabled, "capture switched via http-api");
        }
        "rewrite" => {
            app.engine.set_rewrite(body.enabled).await;
            tracing::info!(enabled = body.enabled, "rewrite switched via http-api");
        }
        "scripting" => {
            app.engine.set_scripting(body.enabled).await;
            tracing::info!(enabled = body.enabled, "scripting switched via http-api");
        }
        _ => {
            return Err(ApiError::not_implemented(format!(
                "feature `{name}` is not available in this phase"
            )));
        }
    }
    Ok(Json(json!({})))
}
