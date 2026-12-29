//! In-process JSON calls. No listener, credentials, host or redirect support.
use crate::{ApiContext, App, script_routes, shared};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use futures_util::future::BoxFuture;
use rurge_engine::control::{ApiRequest, ScriptApi};
use serde_json::Value;
use std::sync::Arc;
use tower_service::Service;
use url::form_urlencoded;

const MAX_URI: usize = 8192;
const MAX_JSON: usize = 1024 * 1024;
const INVALID: &str = "invalid API request";
const UNAVAILABLE: &str = "API route unavailable";

struct Dispatcher(Router);

/// Keep the returned dispatcher alive when the daemon has no API listener.
/// With a listener, its server future owns the dispatcher instead.
pub fn attach_script_api(ctx: ApiContext) -> Arc<dyn ScriptApi> {
    attach(shared(ctx))
}

pub(super) fn attach(app: App) -> Arc<dyn ScriptApi> {
    let api: Arc<dyn ScriptApi> = Arc::new(Dispatcher(script_routes().with_state(app.clone())));
    app.engine.attach_script_api(&api);
    api
}

impl ScriptApi for Dispatcher {
    fn call(&self, input: ApiRequest) -> BoxFuture<'_, Result<String, &'static str>> {
        Box::pin(async move {
            let request = request(input)?;
            let response = self
                .0
                .clone()
                .call(request)
                .await
                .expect("router is infallible");
            // Handler errors may contain a user's query or serde's raw input.
            match response.status() {
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => return Err(UNAVAILABLE),
                status if !status.is_success() => return Err("API request failed"),
                _ => {}
            }
            let bytes = to_bytes(response.into_body(), MAX_JSON)
                .await
                .map_err(|_| "API response too large")?;
            String::from_utf8(bytes.to_vec()).map_err(|_| "invalid API response")
        })
    }
}

fn request(input: ApiRequest) -> Result<Request<Body>, &'static str> {
    let ApiRequest {
        method,
        path,
        body,
        local,
    } = input;
    if path.len() > MAX_URI || body.len() > MAX_JSON || path.contains('#') {
        return Err(INVALID);
    }
    let route = path
        .split_once('?')
        .map_or(path.as_str(), |(route, _)| route);
    // Check exactly the same spelling we dispatch. In particular, never let
    // percent-encoded feature names bypass the restrictions on writes.
    if !route.starts_with("/v1/")
        || !route
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-'))
    {
        return Err(INVALID);
    }
    let verb = if method.eq_ignore_ascii_case("GET") {
        Method::GET
    } else if method.eq_ignore_ascii_case("POST") {
        Method::POST
    } else {
        return Err(INVALID);
    };
    if !allowed(local, &verb, route) {
        return Err(UNAVAILABLE);
    }
    let Value::Object(fields) = serde_json::from_str(&body).map_err(|_| INVALID)? else {
        return Err(INVALID);
    };
    let builder = Request::builder().method(&verb);
    if verb == Method::GET {
        let mut pairs = form_urlencoded::Serializer::new(String::new());
        for (key, value) in fields {
            let text = match value {
                Value::String(s) => s,
                Value::Bool(_) | Value::Number(_) => value.to_string(),
                Value::Null => continue,
                _ => return Err(INVALID),
            };
            pairs.append_pair(&key, &text);
        }
        let added = pairs.finish();
        let mut uri = path;
        if !added.is_empty() {
            // Only the first '?' starts the query. Later ones are data.
            match uri.split_once('?') {
                None => uri.push('?'),
                Some((_, query)) if !query.is_empty() && !query.ends_with('&') => uri.push('&'),
                Some(_) => {}
            }
            uri.push_str(&added);
        }
        if uri.len() > MAX_URI {
            return Err(INVALID);
        }
        builder.uri(uri).body(Body::empty()).map_err(|_| INVALID)
    } else {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .uri(path)
            .body(Body::from(body))
            .map_err(|_| INVALID)
    }
}

// URL scripts and inline evaluations have only the common operations. In
// particular a request log may contain URL tokens, script and module lists
// include local paths, and policy details contain configuration lines.
fn allowed(local: bool, method: &Method, path: &str) -> bool {
    if method == Method::GET {
        return local
            || matches!(
                path,
                "/v1/outbound"
                    | "/v1/outbound/global"
                    | "/v1/policies"
                    | "/v1/policy_groups"
                    | "/v1/policy_groups/select"
                    | "/v1/policy_groups/test_results"
                    | "/v1/traffic"
                    | "/v1/geoip"
                    | "/v1/events"
            )
            || path.starts_with("/v1/features/");
    }
    matches!(
        path,
        "/v1/outbound"
            | "/v1/policy_groups/select"
            | "/v1/policy_groups/test"
            | "/v1/features/rewrite"
            | "/v1/features/capture"
    ) || (local
        && matches!(
            path,
            "/v1/outbound/global" | "/v1/requests/kill" | "/v1/dns/flush" | "/v1/policies/test"
        ))
}
