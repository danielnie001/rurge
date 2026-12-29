//! Per-generation script hook host implementing `RuleScripts`, `DnsScripts`,
//! and `HttpScripts` (`phase 5 M3 design 10.4, 5.8, 9.3`, `phase 5 M4 design 7.4`).

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use http::HeaderMap;
use rurge_config::Config;
use rurge_config::rule::ProtocolKind;
use rurge_config::script::{Missing, Script, ScriptKind, ScriptText};
use rurge_config::session::Transport;
use rurge_dns::{DnsAnswer, DnsScripts};
use rurge_http::scripts::{
    Answered, Fields, HttpScripts, Reply, RequestAnswer, RequestInput, ResponseAnswer,
    ResponseInput,
};
use rurge_net::BoxFuture;
use rurge_rules::{RuleAnswer, RuleScriptInput, RuleScripts};
use rurge_script::engine::{Input, Report, ScriptJob};
use rurge_script::runner::{Outcome, Submission};
use rurge_script::value::{Value, decode_latin1};

use crate::runtime::RemoteScript;
use crate::scripting::{ScriptRuntime, resolve_script_text_from};

/// Maximum DNS TTL in seconds (RFC 2181 section 8, `phase 5 M3 design 6.3`).
const DNS_TTL_MAX_SECS: u64 = i32::MAX as u64;

/// Maximum integer magnitude accepted in HTTP header values (`2^53`,
/// `phase 5 M3 design 10.4`).
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_992.0;

/// Default plain DNS port attached to `server` / `servers` entries
/// (`phase 5 M3 design 6.2, 10.4`).
const DNS_PORT: u16 = 53;

/// Per-generation hook host for `SCRIPT` rules, `[Host] script:`, and HTTP
/// request/response scripts (`phase 5 M3 design 10.4`).
pub(crate) struct ScriptHooks {
    rule_scripts: HashMap<String, Arc<Script>>,
    dns_scripts: HashMap<String, Arc<Script>>,
    script_texts: BTreeMap<PathBuf, Result<ScriptText, Missing>>,
    remote_scripts: OnceLock<HashMap<String, RemoteScript>>,
    scripts: Arc<OnceLock<Arc<ScriptRuntime>>>,
    scripting_on: Arc<AtomicBool>,
}

impl ScriptHooks {
    /// Builds a hook host for one config generation, sharing the process-level
    /// runner cell and `scripting` switch (`phase 5 M3 design 10.4`).
    pub(crate) fn new(
        config: &Config,
        scripts: Arc<OnceLock<Arc<ScriptRuntime>>>,
        scripting_on: Arc<AtomicBool>,
    ) -> ScriptHooks {
        let mut rule_scripts = HashMap::new();
        let mut dns_scripts = HashMap::new();
        for script in &config.scripts {
            match script.kind {
                ScriptKind::Rule => {
                    rule_scripts
                        .entry(script.name.clone())
                        .or_insert_with(|| Arc::new(script.clone()));
                }
                ScriptKind::Dns => {
                    dns_scripts
                        .entry(script.name.clone())
                        .or_insert_with(|| Arc::new(script.clone()));
                }
                _ => {}
            }
        }
        ScriptHooks {
            rule_scripts,
            dns_scripts,
            script_texts: config.script_texts.clone(),
            remote_scripts: OnceLock::new(),
            scripts,
            scripting_on,
        }
    }

    /// Populates the generation's remote script resource handles once
    /// `register_scripts` completes (`phase 5 M3 design 10.4`).
    pub(crate) fn set_remote_scripts(&self, remote: HashMap<String, RemoteScript>) {
        let _ = self.remote_scripts.set(remote);
    }

    fn resolve_text(&self, script: &Script) -> Option<Arc<str>> {
        resolve_script_text_from(&self.script_texts, self.remote_scripts.get(), script)
    }

    fn active_runtime(&self) -> Option<&Arc<ScriptRuntime>> {
        if !self.scripting_on.load(Ordering::Relaxed) {
            return None;
        }
        self.scripts.get()
    }
}

impl RuleScripts for ScriptHooks {
    fn run<'a>(&'a self, name: &'a str, input: RuleScriptInput<'a>) -> BoxFuture<'a, RuleAnswer> {
        Box::pin(async move {
            if crate::script_host::in_script_http() {
                return RuleAnswer::NoEffect("skipped inside script request".to_string());
            }
            let Some(runtime) = self.active_runtime() else {
                return RuleAnswer::NoEffect("disabled".to_string());
            };
            let Some(script) = self.rule_scripts.get(name) else {
                return RuleAnswer::NoEffect("missing".to_string());
            };

            let report = Arc::new(Report::default());
            let handle = runtime.runner().submit(Submission {
                name: Arc::from(script.name.as_str()),
                kind: script.kind.name(),
                timeout: script.timeout,
                job: ScriptJob {
                    script: Arc::clone(script),
                    text: self.resolve_text(script),
                    input: Input::Rule {
                        request: encode_rule_request(&input),
                    },
                    report: Arc::clone(&report),
                },
            });
            let outcome = handle.await;
            if outcome != Outcome::Done {
                return RuleAnswer::NoEffect(outcome.name().to_string());
            }
            parse_rule_result(take_result(&report))
        })
    }
}

impl DnsScripts for ScriptHooks {
    fn skip_reason(&self) -> Option<&'static str> {
        crate::script_host::in_script_http().then_some("skipped inside script request")
    }

    fn run<'a>(&'a self, name: &'a str, domain: &'a str) -> BoxFuture<'a, DnsAnswer> {
        Box::pin(async move {
            if let Some(why) = self.skip_reason() {
                return DnsAnswer::Standard(why.to_string());
            }
            let Some(runtime) = self.active_runtime() else {
                return DnsAnswer::Standard("disabled".to_string());
            };
            let Some(script) = self.dns_scripts.get(name) else {
                return DnsAnswer::Standard("missing".to_string());
            };

            let report = Arc::new(Report::default());
            let handle = runtime.runner().submit(Submission {
                name: Arc::from(script.name.as_str()),
                kind: script.kind.name(),
                timeout: script.timeout,
                job: ScriptJob {
                    script: Arc::clone(script),
                    text: self.resolve_text(script),
                    input: Input::Dns {
                        domain: domain.to_string(),
                    },
                    report: Arc::clone(&report),
                },
            });
            let outcome = handle.await;
            if outcome != Outcome::Done {
                return DnsAnswer::Standard(outcome.name().to_string());
            }
            parse_dns_result(take_result(&report))
        })
    }
}

impl HttpScripts for ScriptHooks {
    fn request<'a>(
        &'a self,
        script: &'a Arc<Script>,
        input: RequestInput,
    ) -> BoxFuture<'a, Answered<RequestAnswer>> {
        Box::pin(async move {
            let Some(runtime) = self.active_runtime() else {
                return Answered {
                    answer: RequestAnswer::NoEffect("disabled".to_string()),
                    log: Vec::new(),
                    dropped: 0,
                };
            };
            let ScriptKind::HttpRequest(http) = &script.kind else {
                return Answered {
                    answer: RequestAnswer::NoEffect("missing".to_string()),
                    log: Vec::new(),
                    dropped: 0,
                };
            };

            let mut req_entries = vec![
                ("id".to_string(), Value::String(input.id.to_string())),
                ("url".to_string(), Value::String(input.url)),
                (
                    "method".to_string(),
                    Value::String(input.method.as_str().to_string()),
                ),
                (
                    "headers".to_string(),
                    encode_headers(&input.headers, http.full_header_mode),
                ),
            ];
            if let Some(body) = encode_body(input.body, http.binary_body_mode) {
                req_entries.push(("body".to_string(), body));
            }

            let report = Arc::new(Report::default());
            let handle = runtime.runner().submit(Submission {
                name: Arc::from(script.name.as_str()),
                kind: script.kind.name(),
                timeout: script.timeout,
                job: ScriptJob {
                    script: Arc::clone(script),
                    text: self.resolve_text(script),
                    input: Input::HttpRequest {
                        request: Value::Object(req_entries),
                    },
                    report: Arc::clone(&report),
                },
            });
            let outcome = handle.await;
            let (log, dropped) = take_log(&report);
            let answer = if outcome != Outcome::Done {
                RequestAnswer::NoEffect(outcome.name().to_string())
            } else {
                parse_http_request_result(take_result(&report))
            };
            Answered {
                answer,
                log,
                dropped,
            }
        })
    }

    fn response<'a>(
        &'a self,
        script: &'a Arc<Script>,
        input: ResponseInput,
    ) -> BoxFuture<'a, Answered<ResponseAnswer>> {
        Box::pin(async move {
            let Some(runtime) = self.active_runtime() else {
                return Answered {
                    answer: ResponseAnswer::NoEffect("disabled".to_string()),
                    log: Vec::new(),
                    dropped: 0,
                };
            };
            let ScriptKind::HttpResponse(http) = &script.kind else {
                return Answered {
                    answer: ResponseAnswer::NoEffect("missing".to_string()),
                    log: Vec::new(),
                    dropped: 0,
                };
            };

            let req_entries = vec![
                ("id".to_string(), Value::String(input.id.to_string())),
                ("url".to_string(), Value::String(input.url)),
                (
                    "method".to_string(),
                    Value::String(input.method.as_str().to_string()),
                ),
                (
                    "headers".to_string(),
                    encode_headers(&input.request_headers, http.full_header_mode),
                ),
            ];
            let mut resp_entries = vec![
                (
                    "status".to_string(),
                    Value::Number(f64::from(input.status.as_u16())),
                ),
                (
                    "headers".to_string(),
                    encode_headers(&input.headers, http.full_header_mode),
                ),
            ];
            if http.requires_body
                && let Some(trailers) = &input.trailers
            {
                resp_entries.push((
                    "trailers".to_string(),
                    encode_headers(trailers, http.full_header_mode),
                ));
            }
            if let Some(body) = encode_body(input.body, http.binary_body_mode) {
                resp_entries.push(("body".to_string(), body));
            }

            let report = Arc::new(Report::default());
            let handle = runtime.runner().submit(Submission {
                name: Arc::from(script.name.as_str()),
                kind: script.kind.name(),
                timeout: script.timeout,
                job: ScriptJob {
                    script: Arc::clone(script),
                    text: self.resolve_text(script),
                    input: Input::HttpResponse {
                        request: Value::Object(req_entries),
                        response: Value::Object(resp_entries),
                    },
                    report: Arc::clone(&report),
                },
            });
            let outcome = handle.await;
            let (log, dropped) = take_log(&report);
            let answer = if outcome != Outcome::Done {
                ResponseAnswer::NoEffect(outcome.name().to_string())
            } else {
                parse_http_response_result(take_result(&report), http.requires_body)
            };
            Answered {
                answer,
                log,
                dropped,
            }
        })
    }
}

pub(crate) fn take_result(report: &Report) -> Option<Result<Value, String>> {
    report
        .result
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

fn take_log(report: &Report) -> (Vec<String>, usize) {
    report
        .log
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

/// Encodes `$request` for a `SCRIPT` rule (`phase 5 M3 design 5.8`).
pub(crate) fn encode_rule_request(input: &RuleScriptInput<'_>) -> Value {
    let session = input.session;
    let protocol = match session.protocol {
        Some(ProtocolKind::Http) => "HTTP",
        Some(ProtocolKind::Https) => "HTTPS",
        Some(ProtocolKind::Quic) => "QUIC",
        Some(ProtocolKind::Stun) => "STUN",
        _ => match session.transport {
            Transport::Tcp => "TCP",
            Transport::Udp => "UDP",
        },
    };
    let process_path = match input.process.and_then(|p| p.path.as_deref()) {
        Some(path) => Value::String(path.to_string()),
        None => Value::Null,
    };
    let user_agent = match session.user_agent.as_deref() {
        Some(ua) => Value::String(ua.to_string()),
        None => Value::Null,
    };
    let url = match session.url.as_deref() {
        Some(url) => Value::String(url.to_string()),
        None => Value::Null,
    };
    let dns_result = match input.resolved {
        Some(addrs) => Value::Object(vec![
            (
                "v4Addresses".to_string(),
                Value::Array(
                    addrs
                        .v4
                        .iter()
                        .map(|ip| Value::String(ip.to_string()))
                        .collect(),
                ),
            ),
            (
                "v6Addresses".to_string(),
                Value::Array(
                    addrs
                        .v6
                        .iter()
                        .map(|ip| Value::String(ip.to_string()))
                        .collect(),
                ),
            ),
        ]),
        None => Value::Null,
    };

    Value::Object(vec![
        (
            "hostname".to_string(),
            Value::String(session.dst_host.to_string()),
        ),
        (
            "destPort".to_string(),
            Value::Number(f64::from(session.dst_port)),
        ),
        (
            "sourcePort".to_string(),
            Value::Number(f64::from(session.src.port())),
        ),
        (
            "sourceIP".to_string(),
            Value::String(session.src.ip().to_string()),
        ),
        ("protocol".to_string(), Value::String(protocol.to_string())),
        ("processPath".to_string(), process_path),
        ("userAgent".to_string(), user_agent),
        ("url".to_string(), url),
        (
            "listenPort".to_string(),
            Value::Number(f64::from(session.in_port)),
        ),
        ("dnsResult".to_string(), dns_result),
    ])
}

/// Parses a `rule` script result (`phase 5 M3 design 10.4`).
fn parse_rule_result(result: Option<Result<Value, String>>) -> RuleAnswer {
    if let Some(Ok(Value::Object(entries))) = result
        && let Some((_, Value::Bool(matched))) = entries.iter().rev().find(|(k, _)| k == "matched")
    {
        return RuleAnswer::Matched(*matched);
    }
    RuleAnswer::NoEffect("the result has no boolean matched".to_string())
}

/// Parses a `dns` script result (`phase 5 M3 design 6.3, 10.4`).
fn parse_dns_result(result: Option<Result<Value, String>>) -> DnsAnswer {
    let entries = match result {
        Some(Ok(Value::Object(entries))) => entries,
        Some(Ok(_)) => {
            return DnsAnswer::Standard(
                "the result is not usable: result must be an object".to_string(),
            );
        }
        Some(Err(why)) => {
            return DnsAnswer::Standard(format!("the result is not usable: {why}"));
        }
        None => {
            return DnsAnswer::Standard("the result is not usable: no result value".to_string());
        }
    };

    let mut addresses = None;
    let mut address = None;
    let mut ttl = None;
    let mut servers = None;
    let mut server = None;
    for (key, value) in entries {
        let slot = match key.as_str() {
            "addresses" => &mut addresses,
            "address" => &mut address,
            "ttl" => &mut ttl,
            "servers" => &mut servers,
            "server" => &mut server,
            _ => continue,
        };
        *slot = if matches!(value, Value::Null) {
            None
        } else {
            Some(value)
        };
    }

    if let Some(val) = addresses {
        let addrs = match parse_ip_array(val, "addresses") {
            Ok(addrs) => addrs,
            Err(why) => return DnsAnswer::Standard(format!("the result is not usable: {why}")),
        };
        let ttl = match parse_optional_dns_ttl(ttl.as_ref()) {
            Ok(ttl) => ttl,
            Err(why) => return DnsAnswer::Standard(format!("the result is not usable: {why}")),
        };
        return DnsAnswer::Addresses { addrs, ttl };
    }
    if let Some(val) = address {
        let ip = match parse_ip_string(&val, "address") {
            Ok(ip) => ip,
            Err(why) => return DnsAnswer::Standard(format!("the result is not usable: {why}")),
        };
        let ttl = match parse_optional_dns_ttl(ttl.as_ref()) {
            Ok(ttl) => ttl,
            Err(why) => return DnsAnswer::Standard(format!("the result is not usable: {why}")),
        };
        return DnsAnswer::Addresses {
            addrs: vec![ip],
            ttl,
        };
    }
    if let Some(val) = servers {
        let ips = match parse_ip_array(val, "servers") {
            Ok(ips) => ips,
            Err(why) => return DnsAnswer::Standard(format!("the result is not usable: {why}")),
        };
        return DnsAnswer::Servers(
            ips.into_iter()
                .map(|ip| SocketAddr::new(ip, DNS_PORT))
                .collect(),
        );
    }
    if let Some(val) = server {
        let ip = match parse_ip_string(&val, "server") {
            Ok(ip) => ip,
            Err(why) => return DnsAnswer::Standard(format!("the result is not usable: {why}")),
        };
        return DnsAnswer::Servers(vec![SocketAddr::new(ip, DNS_PORT)]);
    }

    DnsAnswer::Standard("no address".to_string())
}

fn parse_ip_array(val: Value, field: &'static str) -> Result<Vec<IpAddr>, String> {
    let Value::Array(items) = val else {
        return Err(format!("{field} must be a non-empty array of IP addresses"));
    };
    if items.is_empty() {
        return Err(format!("{field} must be a non-empty array of IP addresses"));
    }
    let mut ips = Vec::with_capacity(items.len());
    for item in items {
        let ip = parse_ip_string(&item, field)?;
        ips.push(ip);
    }
    Ok(ips)
}

fn parse_ip_string(val: &Value, field: &'static str) -> Result<IpAddr, String> {
    let Value::String(text) = val else {
        return Err(format!("{field} must be a valid IP address string"));
    };
    text.parse::<IpAddr>()
        .map_err(|_| format!("{field} must be a valid IP address string"))
}

fn parse_optional_dns_ttl(ttl: Option<&Value>) -> Result<Option<Duration>, &'static str> {
    match ttl {
        None => Ok(None),
        Some(val) => parse_dns_ttl(val),
    }
}

fn parse_dns_ttl(val: &Value) -> Result<Option<Duration>, &'static str> {
    let Value::Number(n) = val else {
        return Err("ttl must be a non-negative finite number");
    };
    if !n.is_finite() || *n < 0.0 {
        return Err("ttl must be a non-negative finite number");
    }
    let floored = n.floor();
    let secs = if floored >= DNS_TTL_MAX_SECS as f64 {
        DNS_TTL_MAX_SECS
    } else {
        floored as u64
    };
    if secs == 0 {
        Ok(None)
    } else {
        Ok(Some(Duration::from_secs(secs)))
    }
}

/// Encodes HTTP headers into either `{field, value}` array (`full_header_mode`)
/// or lowercase-keyed folded object (`phase 5 M3 design 9.3`).
fn encode_headers(headers: &HeaderMap, full_header_mode: bool) -> Value {
    rurge_script::value::encode_headers(
        headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_bytes())),
        full_header_mode,
    )
}

/// Encodes an optional HTTP body (`phase 5 M3 design 7.4, 8.3, 9.4`).
fn encode_body(body: Option<Bytes>, binary_body_mode: bool) -> Option<Value> {
    let bytes = body?;
    if binary_body_mode {
        Some(Value::Bytes(bytes))
    } else {
        std::str::from_utf8(&bytes)
            .ok()
            .map(|text| Value::String(text.to_string()))
    }
}

/// Parses an `http-request` script result (`phase 5 M3 design 4.3, 10.4`).
fn parse_http_request_result(result: Option<Result<Value, String>>) -> RequestAnswer {
    let entries = match result {
        Some(Ok(Value::Object(entries))) => entries,
        Some(Ok(_)) => return RequestAnswer::Invalid("the result is not an object".to_string()),
        Some(Err(why)) => return RequestAnswer::Invalid(why),
        None => return RequestAnswer::Invalid("no result value".to_string()),
    };

    let mut abort = None;
    let mut response = None;
    let mut url = None;
    let mut headers = None;
    let mut body = None;
    for (key, value) in entries {
        let slot = match key.as_str() {
            "abort" => &mut abort,
            "response" => &mut response,
            "url" => &mut url,
            "headers" => &mut headers,
            "body" => &mut body,
            _ => continue,
        };
        *slot = if matches!(value, Value::Null) {
            None
        } else {
            Some(value)
        };
    }

    if let Some(val) = abort {
        match val {
            Value::Bool(true) => return RequestAnswer::Abort,
            Value::Bool(false) => {}
            _ => return RequestAnswer::Invalid("abort must be a boolean".to_string()),
        }
    }

    if let Some(val) = response {
        let Value::Object(resp_entries) = val else {
            return RequestAnswer::Invalid("response must be an object".to_string());
        };
        return match parse_reply(resp_entries, true) {
            Ok(reply) => RequestAnswer::Respond(reply),
            Err(why) => RequestAnswer::Invalid(why.to_string()),
        };
    }

    let url = match url {
        None => None,
        Some(Value::String(s)) => Some(s),
        Some(_) => return RequestAnswer::Invalid("url must be a string".to_string()),
    };
    let headers = match headers {
        None => None,
        Some(val) => match parse_headers(val) {
            Ok(fields) => Some(fields),
            Err(why) => return RequestAnswer::Invalid(why.to_string()),
        },
    };
    let body = match body {
        None => None,
        Some(val) => match parse_body(val) {
            Ok(bytes) => Some(bytes),
            Err(why) => return RequestAnswer::Invalid(why.to_string()),
        },
    };

    RequestAnswer::Change { url, headers, body }
}

/// Parses an `http-response` script result (`phase 5 M3 design 4.3, 10.4`).
fn parse_http_response_result(
    result: Option<Result<Value, String>>,
    requires_body: bool,
) -> ResponseAnswer {
    let entries = match result {
        Some(Ok(Value::Object(entries))) => entries,
        Some(Ok(_)) => return ResponseAnswer::Invalid("the result is not an object".to_string()),
        Some(Err(why)) => return ResponseAnswer::Invalid(why),
        None => return ResponseAnswer::Invalid("no result value".to_string()),
    };

    match entries
        .iter()
        .rev()
        .find(|(key, _)| key == "abort")
        .map(|(_, value)| value)
    {
        Some(Value::Bool(true)) => return ResponseAnswer::Abort,
        Some(Value::Bool(false) | Value::Null) | None => {}
        _ => return ResponseAnswer::Invalid("abort must be a boolean".to_string()),
    }
    match parse_reply(entries, requires_body) {
        Ok(Reply {
            status,
            headers,
            trailers,
            body,
        }) => ResponseAnswer::Change {
            status,
            headers,
            trailers,
            body,
        },
        Err(why) => ResponseAnswer::Invalid(why.to_string()),
    }
}

fn parse_reply(entries: Vec<(String, Value)>, allow_trailers: bool) -> Result<Reply, &'static str> {
    let mut status = None;
    let mut headers = None;
    let mut trailers = None;
    let mut body = None;
    for (key, value) in entries {
        let slot = match key.as_str() {
            "status" => &mut status,
            "headers" => &mut headers,
            "trailers" => &mut trailers,
            "body" => &mut body,
            _ => continue,
        };
        *slot = if matches!(value, Value::Null) {
            None
        } else {
            Some(value)
        };
    }
    let status = status.map(parse_status).transpose()?;
    let headers = headers.map(parse_headers).transpose()?;
    let trailers = match trailers {
        None => None,
        // Keep the write attempt for the request note, ignoring even malformed
        // fields when the script did not opt into the body.
        Some(_) if !allow_trailers => Some(Vec::new()),
        Some(value) => Some(parse_headers(value).map_err(|_| "invalid trailer fields")?),
    };
    let body = body.map(parse_body).transpose()?;
    Ok(Reply {
        status,
        headers,
        trailers,
        body,
    })
}

fn parse_status(val: Value) -> Result<u16, &'static str> {
    let Value::Number(n) = val else {
        return Err("status must be an integer between 0 and 65535");
    };
    if !n.is_finite() || n.fract() != 0.0 || !(0.0..=65535.0).contains(&n) {
        return Err("status must be an integer between 0 and 65535");
    }
    Ok(n as u16)
}

fn parse_body(val: Value) -> Result<Bytes, &'static str> {
    match val {
        Value::String(s) => Ok(Bytes::from(s.into_bytes())),
        Value::Bytes(b) => Ok(b),
        _ => Err("body must be a string or binary buffer"),
    }
}

fn parse_headers(val: Value) -> Result<Fields, &'static str> {
    match val {
        Value::Object(entries) => {
            let mut out: Fields = Vec::with_capacity(entries.len());
            let mut index: HashMap<String, usize> = HashMap::with_capacity(entries.len());
            for (name, value) in entries {
                let bytes = parse_header_value(value)?;
                let lower = name.to_ascii_lowercase();
                if let Some(&pos) = index.get(&lower) {
                    out[pos] = (name, bytes);
                } else {
                    index.insert(lower, out.len());
                    out.push((name, bytes));
                }
            }
            Ok(out)
        }
        Value::Array(items) => {
            let mut out: Fields = Vec::with_capacity(items.len());
            for item in items {
                let Value::Object(entries) = item else {
                    return Err("header entry must be an object");
                };
                let mut field_name = None;
                let mut field_value = None;
                for (key, value) in entries {
                    match key.as_str() {
                        "field" => field_name = Some(value),
                        "value" => field_value = Some(value),
                        _ => {}
                    }
                }
                let Some(Value::String(name)) = field_name else {
                    return Err("header entry field must be a string");
                };
                let Some(value) = field_value else {
                    return Err("header entry must have a value");
                };
                let bytes = parse_header_value(value)?;
                out.push((name, bytes));
            }
            Ok(out)
        }
        _ => Err("headers must be an object or array of field/value objects"),
    }
}

fn parse_header_value(val: Value) -> Result<Vec<u8>, &'static str> {
    match val {
        Value::String(text) => {
            decode_latin1(&text).ok_or("header value contains a character above U+00FF")
        }
        Value::Number(n) => {
            if !n.is_finite() || n.fract() != 0.0 || n.abs() > MAX_SAFE_INTEGER {
                return Err("header value must be a latin1 string or safe integer");
            }
            let int = if n == 0.0 { 0i64 } else { n as i64 };
            Ok(int.to_string().into_bytes())
        }
        _ => Err("header value must be a latin1 string or safe integer"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    use std::num::NonZeroUsize;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use bytes::Bytes;
    use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
    use rurge_config::config::{LoadOptions, from_text};
    use rurge_config::rule::ProtocolKind;
    use rurge_config::session::{ProcessInfo, SessionInfo, Transport};
    use rurge_config::types::HostName;
    use rurge_http::scripts::Reply;
    use rurge_rules::matcher::ResolvedAddrs;
    use rurge_script::engine::{Environment, QuickJs, ScriptJob};
    use rurge_script::logs::Logs;
    use rurge_script::runner::{Executor, Runner};
    use rurge_script::store::Store;

    use crate::script_host::IN_SCRIPT_HTTP;

    const MARKER: &str = "S3CR3T";

    struct TestRig {
        _dir: tempfile::TempDir,
        config: Config,
        runner: Arc<Runner<ScriptJob>>,
        scripting_on: Arc<AtomicBool>,
        hooks: ScriptHooks,
    }

    impl TestRig {
        fn new(files: &[(&str, &str)], profile: &str) -> TestRig {
            let dir = tempfile::tempdir().unwrap();
            for (name, body) in files {
                std::fs::write(dir.path().join(name), body).unwrap();
            }
            let full_profile = format!("{profile}\n[Rule]\nFINAL,DIRECT\n");
            let conf = dir.path().join("profile.conf");
            std::fs::write(&conf, &full_profile).unwrap();
            let mut loaded = from_text(&full_profile, &conf, &LoadOptions::for_tests());
            assert!(
                !loaded.diagnostics.has_errors(),
                "profile diagnostics: {:?}",
                loaded
                    .diagnostics
                    .iter()
                    .map(|d| d.to_string())
                    .collect::<Vec<_>>()
            );
            // Keep timeout tests fast while parsing valid profile lines (`timeout=1`).
            for script in &mut loaded.config.scripts {
                if script.name == "slow" {
                    script.timeout = Duration::from_millis(80);
                }
            }

            let store = Arc::new(Store::open(dir.path().join("store")));
            let logs = Arc::new(Logs::open(dir.path().join("logs")));
            let env = Environment {
                system: "Windows".to_string(),
                surge_version: "5.7.0".to_string(),
                surge_build: "5007000".to_string(),
                language: "en-US".to_string(),
                device_model: "x86_64".to_string(),
            };
            let executor: Arc<dyn Executor<ScriptJob>> =
                Arc::new(QuickJs::new(store, logs, env, 16 * 1024 * 1024));
            let scripting_on = Arc::new(AtomicBool::new(true));
            let runner = Arc::new(
                Runner::new(
                    NonZeroUsize::new(2).unwrap(),
                    executor,
                    Arc::clone(&scripting_on),
                )
                .unwrap(),
            );
            let scripts_cell = Arc::new(OnceLock::new());
            let _ = scripts_cell.set(ScriptRuntime::for_tests(Arc::clone(&runner)));
            let hooks = ScriptHooks::new(&loaded.config, scripts_cell, Arc::clone(&scripting_on));
            TestRig {
                _dir: dir,
                config: loaded.config,
                runner,
                scripting_on,
                hooks,
            }
        }

        fn script(&self, name: &str) -> Arc<Script> {
            Arc::new(
                self.config
                    .scripts
                    .iter()
                    .find(|s| s.name == name)
                    .unwrap_or_else(|| panic!("script `{name}` not found"))
                    .clone(),
            )
        }

        fn close(self) {
            self.runner.close(Duration::from_secs(2));
        }
    }

    #[tokio::test]
    async fn rule_host_converts_request_and_reads_matched_or_unusable_results() {
        let rig = TestRig::new(
            &[
                (
                    "inspect.js",
                    r#"
    const r = $request;
    const ok = r.hostname === "api.example.test"
        && r.destPort === 8443
        && r.sourcePort === 54321
        && r.sourceIP === "127.0.0.1"
        && r.protocol === "HTTPS"
        && r.processPath === "/usr/bin/curl"
        && r.userAgent === "rurge-test/1.0"
        && r.url === "https://api.example.test/v1?k=S3CR3T"
        && r.listenPort === 6152
        && r.dnsResult !== null
        && Array.isArray(r.dnsResult.v4Addresses)
        && r.dnsResult.v4Addresses.length === 2
        && r.dnsResult.v4Addresses[0] === "192.0.2.1"
        && r.dnsResult.v4Addresses[1] === "192.0.2.2"
        && Array.isArray(r.dnsResult.v6Addresses)
        && r.dnsResult.v6Addresses.length === 1
        && r.dnsResult.v6Addresses[0] === "2001:db8::1";
    $done({ matched: ok });
"#,
                ),
                (
                    "nulls.js",
                    r#"
    const r = $request;
    const ok = r.hostname === "2001:db8::9"
        && r.processPath === null
        && r.userAgent === null
        && r.url === null
        && r.dnsResult === null;
    $done({ matched: ok });
"#,
                ),
                (
                    "proto.js",
                    r#"
$done({ matched: $request.protocol === $argument });
"#,
                ),
                ("false.js", "$done({ matched: false });"),
                ("empty_obj.js", "$done({});"),
                ("empty_done.js", "$done();"),
                ("str_matched.js", "$done({ matched: 'true' });"),
                ("null_matched.js", "$done({ matched: null });"),
                ("array_res.js", "$done([true]);"),
                ("date_res.js", "$done(new Date());"),
                ("throw.js", "throw new Error('boom S3CR3T');"),
                ("no_done.js", "const x = 1 + 1;"),
                ("loop.js", "while (true) {}"),
                ("dns_only.js", "$done({});"),
            ],
            r#"
[Script]
inspect = type=rule, script-path=inspect.js
nulls = type=rule, script-path=nulls.js
p_http = type=rule, script-path=proto.js, argument=HTTP
p_https = type=rule, script-path=proto.js, argument=HTTPS
p_quic = type=rule, script-path=proto.js, argument=QUIC
p_stun = type=rule, script-path=proto.js, argument=STUN
p_tcp = type=rule, script-path=proto.js, argument=TCP
p_udp = type=rule, script-path=proto.js, argument=UDP
ret_false = type=rule, script-path=false.js
empty_obj = type=rule, script-path=empty_obj.js
empty_done = type=rule, script-path=empty_done.js
str_matched = type=rule, script-path=str_matched.js
null_matched = type=rule, script-path=null_matched.js
array_res = type=rule, script-path=array_res.js
date_res = type=rule, script-path=date_res.js
throws = type=rule, script-path=throw.js
no_done = type=rule, script-path=no_done.js
slow = type=rule, script-path=loop.js, timeout=1
dns_only = type=dns, script-path=dns_only.js
"#,
        );

        let mut session = SessionInfo::tcp(HostName::parse("api.example.test"), 8443);
        session.src = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 54321);
        session.in_port = 6152;
        session.protocol = Some(ProtocolKind::Https);
        session.user_agent = Some("rurge-test/1.0".to_string());
        session.url = Some(format!("https://api.example.test/v1?k={MARKER}"));
        let process = ProcessInfo {
            pid: Some(42),
            name: "curl".to_string(),
            path: Some("/usr/bin/curl".to_string()),
        };
        let resolved = ResolvedAddrs {
            v4: vec![Ipv4Addr::new(192, 0, 2, 1), Ipv4Addr::new(192, 0, 2, 2)],
            v6: vec!["2001:db8::1".parse::<Ipv6Addr>().unwrap()],
        };
        assert_eq!(
            RuleScripts::run(
                &rig.hooks,
                "inspect",
                RuleScriptInput {
                    session: &session,
                    process: Some(&process),
                    resolved: Some(&resolved),
                },
            )
            .await,
            RuleAnswer::Matched(true)
        );

        // Optional fields absent -> null, IPv6 hostname rendered without brackets
        let bare = SessionInfo::tcp(HostName::parse("2001:db8::9"), 443);
        assert_eq!(
            RuleScripts::run(
                &rig.hooks,
                "nulls",
                RuleScriptInput {
                    session: &bare,
                    process: None,
                    resolved: None,
                },
            )
            .await,
            RuleAnswer::Matched(true)
        );

        // All 6 protocol strings, plus non-special protocol falling back to transport
        let proto_cases = [
            ("p_http", Some(ProtocolKind::Http), Transport::Tcp),
            ("p_https", Some(ProtocolKind::Https), Transport::Tcp),
            ("p_quic", Some(ProtocolKind::Quic), Transport::Udp),
            ("p_stun", Some(ProtocolKind::Stun), Transport::Udp),
            ("p_tcp", None, Transport::Tcp),
            ("p_udp", None, Transport::Udp),
            ("p_tcp", Some(ProtocolKind::MtProto), Transport::Tcp),
            ("p_udp", Some(ProtocolKind::Dns), Transport::Udp),
        ];
        for (name, protocol, transport) in proto_cases {
            let mut s = SessionInfo::tcp(HostName::parse("a.test"), 80);
            s.protocol = protocol;
            s.transport = transport;
            assert_eq!(
                RuleScripts::run(
                    &rig.hooks,
                    name,
                    RuleScriptInput {
                        session: &s,
                        process: None,
                        resolved: None,
                    },
                )
                .await,
                RuleAnswer::Matched(true),
                "protocol mapping failed for {name} ({protocol:?}, {transport:?})"
            );
        }

        // matched: false and unusable shapes
        let input = RuleScriptInput {
            session: &bare,
            process: None,
            resolved: None,
        };
        assert_eq!(
            RuleScripts::run(&rig.hooks, "ret_false", input).await,
            RuleAnswer::Matched(false)
        );
        for bad in [
            "empty_obj",
            "empty_done",
            "str_matched",
            "null_matched",
            "array_res",
            "date_res",
        ] {
            let ans = RuleScripts::run(
                &rig.hooks,
                bad,
                RuleScriptInput {
                    session: &bare,
                    process: None,
                    resolved: None,
                },
            )
            .await;
            assert_eq!(
                ans,
                RuleAnswer::NoEffect("the result has no boolean matched".to_string()),
                "unexpected answer for {bad}"
            );
        }

        // Runner outcomes
        for (name, expected) in [
            ("throws", "exception"),
            ("no_done", "no-done"),
            ("slow", "timeout"),
            ("nonexistent", "missing"),
            ("dns_only", "missing"),
        ] {
            let ans = RuleScripts::run(
                &rig.hooks,
                name,
                RuleScriptInput {
                    session: &bare,
                    process: None,
                    resolved: None,
                },
            )
            .await;
            assert_eq!(ans, RuleAnswer::NoEffect(expected.to_string()), "{name}");
            if let RuleAnswer::NoEffect(why) = ans {
                assert!(!why.contains(MARKER), "{why}");
            }
        }

        // Disabled switch
        rig.scripting_on.store(false, Ordering::Relaxed);
        assert_eq!(
            RuleScripts::run(
                &rig.hooks,
                "inspect",
                RuleScriptInput {
                    session: &session,
                    process: Some(&process),
                    resolved: Some(&resolved),
                },
            )
            .await,
            RuleAnswer::NoEffect("disabled".to_string())
        );
        rig.scripting_on.store(true, Ordering::Relaxed);

        // Runner not started yet (empty OnceLock)
        let unstarted = ScriptHooks::new(
            &rig.config,
            Arc::new(OnceLock::new()),
            Arc::new(AtomicBool::new(true)),
        );
        assert_eq!(
            RuleScripts::run(
                &unstarted,
                "inspect",
                RuleScriptInput {
                    session: &session,
                    process: Some(&process),
                    resolved: Some(&resolved),
                },
            )
            .await,
            RuleAnswer::NoEffect("disabled".to_string())
        );

        // Recursion guard: inside IN_SCRIPT_HTTP, never submits to runner
        let before = rig.runner.counts();
        let skipped = IN_SCRIPT_HTTP
            .scope(
                true,
                RuleScripts::run(
                    &rig.hooks,
                    "inspect",
                    RuleScriptInput {
                        session: &session,
                        process: Some(&process),
                        resolved: Some(&resolved),
                    },
                ),
            )
            .await;
        assert_eq!(
            skipped,
            RuleAnswer::NoEffect("skipped inside script request".to_string())
        );
        assert_eq!(
            rig.runner.counts(),
            before,
            "runner must not be touched inside IN_SCRIPT_HTTP"
        );

        rig.close();
    }

    #[tokio::test]
    async fn dns_host_reads_addresses_servers_ttl_and_rejects_unusable_results() {
        let rig = TestRig::new(
            &[
                (
                    "addrs_prio.js",
                    r#"
if ($domain !== "service.example.test") {
    $done({});
} else {
    $done({
        addresses: ["192.0.2.1", "2001:db8::1"],
        address: "198.51.100.9",
        servers: ["8.8.8.8"],
        ttl: 60.9
    });
}
"#,
                ),
                (
                    "addr_nulls.js",
                    "$done({ addresses: null, address: '192.0.2.5', ttl: null });",
                ),
                ("ttl_zero.js", "$done({ address: '2001:db8::2', ttl: 0 });"),
                (
                    "ttl_frac_zero.js",
                    "$done({ address: '192.0.2.6', ttl: 0.9 });",
                ),
                (
                    "ttl_huge.js",
                    "$done({ address: '192.0.2.7', ttl: 999999999999 });",
                ),
                ("ttl_neg.js", "$done({ address: '192.0.2.7', ttl: -1 });"),
                ("ttl_nan.js", "$done({ address: '192.0.2.7', ttl: NaN });"),
                (
                    "ttl_inf.js",
                    "$done({ address: '192.0.2.7', ttl: Infinity });",
                ),
                ("ttl_str.js", "$done({ address: '192.0.2.7', ttl: '60' });"),
                (
                    "servers_prio.js",
                    "$done({ servers: ['1.1.1.1', '2606:4700:4700::1111'], server: '8.8.8.8' });",
                ),
                (
                    "server_single.js",
                    "$done({ servers: null, server: '9.9.9.9' });",
                ),
                ("empty_obj.js", "$done({});"),
                ("empty_done.js", "$done();"),
                (
                    "all_null.js",
                    "$done({ addresses: null, address: null, servers: null, server: null });",
                ),
                ("empty_addrs.js", "$done({ addresses: [] });"),
                (
                    "bad_addrs_ip.js",
                    "$done({ addresses: ['192.0.2.1', 'S3CR3T-not-ip'] });",
                ),
                ("bad_addr_ip.js", "$done({ address: 'S3CR3T-bad' });"),
                ("bad_addrs_type.js", "$done({ addresses: '192.0.2.1' });"),
                ("empty_servers.js", "$done({ servers: [] });"),
                ("bad_server_type.js", "$done({ server: 123 });"),
                ("array_res.js", "$done(['1.2.3.4']);"),
                ("map_res.js", "$done(new Map());"),
                ("throw.js", "throw new Error('dns boom S3CR3T');"),
                ("no_done.js", "const a = 1;"),
                ("loop.js", "while (true) {}"),
                ("rule_only.js", "$done({ matched: true });"),
            ],
            r#"
[Script]
addrs_prio = type=dns, script-path=addrs_prio.js
addr_nulls = type=dns, script-path=addr_nulls.js
ttl_zero = type=dns, script-path=ttl_zero.js
ttl_frac_zero = type=dns, script-path=ttl_frac_zero.js
ttl_huge = type=dns, script-path=ttl_huge.js
ttl_neg = type=dns, script-path=ttl_neg.js
ttl_nan = type=dns, script-path=ttl_nan.js
ttl_inf = type=dns, script-path=ttl_inf.js
ttl_str = type=dns, script-path=ttl_str.js
servers_prio = type=dns, script-path=servers_prio.js
server_single = type=dns, script-path=server_single.js
empty_obj = type=dns, script-path=empty_obj.js
empty_done = type=dns, script-path=empty_done.js
all_null = type=dns, script-path=all_null.js
empty_addrs = type=dns, script-path=empty_addrs.js
bad_addrs_ip = type=dns, script-path=bad_addrs_ip.js
bad_addr_ip = type=dns, script-path=bad_addr_ip.js
bad_addrs_type = type=dns, script-path=bad_addrs_type.js
empty_servers = type=dns, script-path=empty_servers.js
bad_server_type = type=dns, script-path=bad_server_type.js
array_res = type=dns, script-path=array_res.js
map_res = type=dns, script-path=map_res.js
throws = type=dns, script-path=throw.js
no_done = type=dns, script-path=no_done.js
slow = type=dns, script-path=loop.js, timeout=1
rule_only = type=rule, script-path=rule_only.js
"#,
        );

        assert_eq!(
            DnsScripts::run(&rig.hooks, "addrs_prio", "service.example.test").await,
            DnsAnswer::Addresses {
                addrs: vec!["192.0.2.1".parse().unwrap(), "2001:db8::1".parse().unwrap(),],
                ttl: Some(Duration::from_secs(60)),
            }
        );
        assert_eq!(
            DnsScripts::run(&rig.hooks, "addr_nulls", "a.test").await,
            DnsAnswer::Addresses {
                addrs: vec!["192.0.2.5".parse().unwrap()],
                ttl: None,
            }
        );
        assert_eq!(
            DnsScripts::run(&rig.hooks, "ttl_zero", "a.test").await,
            DnsAnswer::Addresses {
                addrs: vec!["2001:db8::2".parse().unwrap()],
                ttl: None,
            }
        );
        assert_eq!(
            DnsScripts::run(&rig.hooks, "ttl_frac_zero", "a.test").await,
            DnsAnswer::Addresses {
                addrs: vec!["192.0.2.6".parse().unwrap()],
                ttl: None,
            }
        );
        assert_eq!(
            DnsScripts::run(&rig.hooks, "ttl_huge", "a.test").await,
            DnsAnswer::Addresses {
                addrs: vec!["192.0.2.7".parse().unwrap()],
                ttl: Some(Duration::from_secs(2_147_483_647)),
            }
        );

        assert_eq!(
            DnsScripts::run(&rig.hooks, "servers_prio", "a.test").await,
            DnsAnswer::Servers(vec![
                SocketAddr::new("1.1.1.1".parse().unwrap(), 53),
                SocketAddr::new("2606:4700:4700::1111".parse().unwrap(), 53),
            ])
        );
        assert_eq!(
            DnsScripts::run(&rig.hooks, "server_single", "a.test").await,
            DnsAnswer::Servers(vec![SocketAddr::new("9.9.9.9".parse().unwrap(), 53)])
        );

        for name in ["empty_obj", "empty_done", "all_null"] {
            assert_eq!(
                DnsScripts::run(&rig.hooks, name, "a.test").await,
                DnsAnswer::Standard("no address".to_string()),
                "{name}"
            );
        }

        for bad in [
            "ttl_neg",
            "ttl_nan",
            "ttl_inf",
            "ttl_str",
            "empty_addrs",
            "bad_addrs_ip",
            "bad_addr_ip",
            "bad_addrs_type",
            "empty_servers",
            "bad_server_type",
            "array_res",
            "map_res",
        ] {
            let ans = DnsScripts::run(&rig.hooks, bad, "a.test").await;
            match ans {
                DnsAnswer::Standard(why) => {
                    assert!(
                        why.starts_with("the result is not usable:"),
                        "{bad}: unexpected reason `{why}`"
                    );
                    assert!(!why.contains(MARKER), "{bad}: leaked marker in `{why}`");
                }
                other => panic!("{bad}: expected Standard, got {other:?}"),
            }
        }

        for (name, expected) in [
            ("throws", "exception"),
            ("no_done", "no-done"),
            ("slow", "timeout"),
            ("nonexistent", "missing"),
            ("rule_only", "missing"),
        ] {
            assert_eq!(
                DnsScripts::run(&rig.hooks, name, "a.test").await,
                DnsAnswer::Standard(expected.to_string()),
                "{name}"
            );
        }

        // Disabled switch
        rig.scripting_on.store(false, Ordering::Relaxed);
        assert_eq!(
            DnsScripts::run(&rig.hooks, "addrs_prio", "service.example.test").await,
            DnsAnswer::Standard("disabled".to_string())
        );
        rig.scripting_on.store(true, Ordering::Relaxed);

        // Unstarted runner
        let unstarted = ScriptHooks::new(
            &rig.config,
            Arc::new(OnceLock::new()),
            Arc::new(AtomicBool::new(true)),
        );
        assert_eq!(
            DnsScripts::run(&unstarted, "addrs_prio", "service.example.test").await,
            DnsAnswer::Standard("disabled".to_string())
        );

        // Recursion guard: never submits to runner
        let before = rig.runner.counts();
        let skipped = IN_SCRIPT_HTTP
            .scope(
                true,
                DnsScripts::run(&rig.hooks, "addrs_prio", "service.example.test"),
            )
            .await;
        assert_eq!(
            skipped,
            DnsAnswer::Standard("skipped inside script request".to_string())
        );
        assert_eq!(rig.runner.counts(), before);

        rig.close();
    }

    #[tokio::test]
    async fn http_request_host_reads_all_answers_and_header_forms() {
        let rig = TestRig::new(
            &[
                (
                    "abort_prio.js",
                    "$done({ abort: true, response: { status: 200 }, url: 123 });",
                ),
                (
                    "respond_prio.js",
                    "$done({ abort: false, response: { status: 201, headers: { 'X-R': 'ok' }, trailers: { 'Grpc-Status': 0 }, body: 'hi' }, url: 123 });",
                ),
                (
                    "respond_nulls.js",
                    "$done({ response: { status: null, headers: null, body: null, extra: 1 } });",
                ),
                (
                    "respond_bounds.js",
                    "$done({ response: { status: Number($argument) } });",
                ),
                ("bad_abort.js", "$done({ abort: 'yes' });"),
                ("bad_resp.js", "$done({ response: 'S3CR3T' });"),
                ("empty_done.js", "$done();"),
                (
                    "null_change.js",
                    "$done({ url: null, headers: null, body: null, unknown: 42 });",
                ),
                (
                    "headers_obj_in.js",
                    r#"
    const h = $request.headers;
    if ($request.id !== "77"
        || $request.url !== "http://a.test/x"
        || $request.method !== "POST"
        || ("body" in $request)
        || h["x-multi"] !== "a, b"
        || h["cookie"] !== "a=1; b=2"
        || h["set-cookie"] !== "first=1"
        || h["x-latin1"] !== "caf\u00e9\u00ff") {
        $done({ abort: true });
    } else {
        $done({
            url: "https://next.test/p",
            headers: {
                "X-Foo": "old",
                "x-keep": h["x-latin1"],
                "x-foo": "new",
                "Content-Length": 42,
                "X-Zero": -0,
                "X-Neg": -7,
                "X-Max": 9007199254740992,
                "X-Min": -9007199254740992
            },
            body: "patched"
        });
    }
"#,
                ),
                (
                    "headers_full.js",
                    r#"
    const h = $request.headers;
    if (!Array.isArray(h)) {
        $done({ abort: true });
    } else {
        const cookies = h.filter(e => e.field === "set-cookie").map(e => e.value);
        const latin = h.find(e => e.field === "x-latin1");
        if (cookies.length !== 2
            || cookies[0] !== "first=1"
            || cookies[1] !== "second=2"
            || !latin
            || latin.value !== "caf\u00e9\u00ff") {
            $done({ abort: true });
        } else {
            $done({
                headers: [
                    { field: "set-cookie", value: "c1=1" },
                    { field: "set-cookie", value: "c2=2" },
                    { field: "x-num", value: 10 }
                ]
            });
        }
    }
"#,
                ),
                (
                    "binary_body.js",
                    r#"
    const b = $request.body;
    if (!$script.binaryBodyMode
        || !(b instanceof Uint8Array)
        || b.length !== 4
        || b[0] !== 0x00 || b[1] !== 0x80 || b[2] !== 0xff || b[3] !== 0x41) {
        $done({ abort: true });
    } else {
        $done({ body: b.buffer });
    }
"#,
                ),
                (
                    "non_utf8_text.js",
                    r#"
$done({ url: ("body" in $request) ? "http://bad.test/" : "http://omitted.test/" });
"#,
                ),
                (
                    "bad_hdr_gt_ff.js",
                    "$done({ headers: { 'x-a': 'S3CR3T\\u0100' } });",
                ),
                (
                    "bad_hdr_cjk.js",
                    "$done({ headers: { 'x-a': 'S3CR3T中' } });",
                ),
                (
                    "bad_hdr_unsafe.js",
                    "$done({ headers: { 'x-a': 9007199254740994 } });",
                ),
                ("bad_hdr_float.js", "$done({ headers: { 'x-a': 1.5 } });"),
                ("bad_hdr_null.js", "$done({ headers: { 'x-a': null } });"),
                ("bad_hdr_bool.js", "$done({ headers: { 'x-a': true } });"),
                ("bad_hdr_arr_item.js", "$done({ headers: ['x-a'] });"),
                (
                    "bad_hdr_arr_field.js",
                    "$done({ headers: [{ field: 1, value: 'a' }] });",
                ),
                (
                    "bad_hdr_arr_val.js",
                    "$done({ headers: [{ field: 'x-a' }] });",
                ),
                ("bad_hdr_type.js", "$done({ headers: 'S3CR3T' });"),
                ("bad_url_type.js", "$done({ url: 123 });"),
                ("bad_body_type.js", "$done({ body: 123 });"),
                (
                    "debug_log.js",
                    r#"
console.log("中".repeat(200000));
for (let i = 2; i <= 20; i++) {
    console.log("log " + i);
}
$done({});
"#,
                ),
                (
                    "debug_throw.js",
                    r#"
console.log("before-throw");
throw new Error("boom");
"#,
                ),
            ],
            r#"
[Script]
abort_prio = type=http-request, pattern=., script-path=abort_prio.js
respond_prio = type=http-request, pattern=., script-path=respond_prio.js
respond_nulls = type=http-request, pattern=., script-path=respond_nulls.js
respond_zero = type=http-request, pattern=., script-path=respond_bounds.js, argument=0
respond_max = type=http-request, pattern=., script-path=respond_bounds.js, argument=65535
respond_over = type=http-request, pattern=., script-path=respond_bounds.js, argument=65536
respond_neg = type=http-request, pattern=., script-path=respond_bounds.js, argument=-1
bad_abort = type=http-request, pattern=., script-path=bad_abort.js
bad_resp = type=http-request, pattern=., script-path=bad_resp.js
empty_done = type=http-request, pattern=., script-path=empty_done.js
null_change = type=http-request, pattern=., script-path=null_change.js
headers_obj_in = type=http-request, pattern=., script-path=headers_obj_in.js
headers_full = type=http-request, pattern=., script-path=headers_full.js, full-header-mode=true
binary_body = type=http-request, pattern=., script-path=binary_body.js, requires-body=true, binary-body-mode=true
non_utf8_text = type=http-request, pattern=., script-path=non_utf8_text.js, requires-body=true
bad_hdr_gt_ff = type=http-request, pattern=., script-path=bad_hdr_gt_ff.js
bad_hdr_cjk = type=http-request, pattern=., script-path=bad_hdr_cjk.js
bad_hdr_unsafe = type=http-request, pattern=., script-path=bad_hdr_unsafe.js
bad_hdr_float = type=http-request, pattern=., script-path=bad_hdr_float.js
bad_hdr_null = type=http-request, pattern=., script-path=bad_hdr_null.js
bad_hdr_bool = type=http-request, pattern=., script-path=bad_hdr_bool.js
bad_hdr_arr_item = type=http-request, pattern=., script-path=bad_hdr_arr_item.js
bad_hdr_arr_field = type=http-request, pattern=., script-path=bad_hdr_arr_field.js
bad_hdr_arr_val = type=http-request, pattern=., script-path=bad_hdr_arr_val.js
bad_hdr_type = type=http-request, pattern=., script-path=bad_hdr_type.js
bad_url_type = type=http-request, pattern=., script-path=bad_url_type.js
bad_body_type = type=http-request, pattern=., script-path=bad_body_type.js
debug_log = type=http-request, pattern=., script-path=debug_log.js, debug=true
debug_throw = type=http-request, pattern=., script-path=debug_throw.js, debug=true
"#,
        );

        let base_input = || RequestInput {
            id: 77,
            url: "http://a.test/x".to_string(),
            method: Method::POST,
            headers: HeaderMap::new(),
            body: None,
        };

        // Precedence: abort > response > change
        let ans = rig
            .hooks
            .request(&rig.script("abort_prio"), base_input())
            .await;
        assert!(matches!(ans.answer, RequestAnswer::Abort));

        let ans = rig
            .hooks
            .request(&rig.script("respond_prio"), base_input())
            .await;
        match ans.answer {
            RequestAnswer::Respond(Reply {
                status,
                headers,
                trailers,
                body,
            }) => {
                assert_eq!(status, Some(201));
                assert_eq!(
                    trailers,
                    Some(vec![("Grpc-Status".to_string(), b"0".to_vec())])
                );
                assert_eq!(headers, Some(vec![("X-R".to_string(), b"ok".to_vec())]));
                assert_eq!(body, Some(Bytes::from_static(b"hi")));
            }
            other => panic!("expected Respond, got {other:?}"),
        }

        let ans = rig
            .hooks
            .request(&rig.script("respond_nulls"), base_input())
            .await;
        match ans.answer {
            RequestAnswer::Respond(Reply {
                status,
                headers,
                trailers: None,
                body,
            }) => {
                assert_eq!(status, None);
                assert_eq!(headers, None);
                assert_eq!(body, None);
            }
            other => panic!("expected Respond, got {other:?}"),
        }

        for (name, expected_status) in [("respond_zero", 0u16), ("respond_max", 65535u16)] {
            let ans = rig.hooks.request(&rig.script(name), base_input()).await;
            match ans.answer {
                RequestAnswer::Respond(Reply { status, .. }) => {
                    assert_eq!(status, Some(expected_status));
                }
                other => panic!("{name}: got {other:?}"),
            }
        }

        // Empty / null Change
        for name in ["empty_done", "null_change"] {
            let ans = rig.hooks.request(&rig.script(name), base_input()).await;
            match ans.answer {
                RequestAnswer::Change { url, headers, body } => {
                    assert_eq!(url, None);
                    assert_eq!(headers, None);
                    assert_eq!(body, None);
                }
                other => panic!("{name}: got {other:?}"),
            }
        }

        // Default header object folding + Latin-1 + case-insensitive overwrite + safe integers
        let mut hdrs = HeaderMap::new();
        hdrs.append(
            HeaderName::from_static("x-multi"),
            HeaderValue::from_static("a"),
        );
        hdrs.append(
            HeaderName::from_static("x-multi"),
            HeaderValue::from_static("b"),
        );
        hdrs.append(header::COOKIE, HeaderValue::from_static("a=1"));
        hdrs.append(header::COOKIE, HeaderValue::from_static("b=2"));
        hdrs.append(header::SET_COOKIE, HeaderValue::from_static("first=1"));
        hdrs.append(header::SET_COOKIE, HeaderValue::from_static("second=2"));
        hdrs.insert(
            HeaderName::from_static("x-latin1"),
            HeaderValue::from_bytes(b"caf\xe9\xff").unwrap(),
        );
        let ans = rig
            .hooks
            .request(
                &rig.script("headers_obj_in"),
                RequestInput {
                    headers: hdrs.clone(),
                    ..base_input()
                },
            )
            .await;
        match ans.answer {
            RequestAnswer::Change { url, headers, body } => {
                assert_eq!(url.as_deref(), Some("https://next.test/p"));
                assert_eq!(body, Some(Bytes::from_static(b"patched")));
                let fields = headers.expect("headers");
                let foos: Vec<_> = fields
                    .iter()
                    .filter(|(k, _)| k.eq_ignore_ascii_case("x-foo"))
                    .collect();
                assert_eq!(
                    foos.len(),
                    1,
                    "case-insensitive overwrite leaves no duplicate"
                );
                assert_eq!(foos[0].1, b"new");
                assert!(
                    fields
                        .iter()
                        .any(|(k, v)| k == "x-keep" && v == b"caf\xe9\xff"),
                    "latin1 round-trip preserved: {fields:?}"
                );
                assert!(
                    fields
                        .iter()
                        .any(|(k, v)| k == "Content-Length" && v == b"42")
                );
                assert!(fields.iter().any(|(k, v)| k == "X-Zero" && v == b"0"));
                assert!(fields.iter().any(|(k, v)| k == "X-Neg" && v == b"-7"));
                assert!(
                    fields
                        .iter()
                        .any(|(k, v)| k == "X-Max" && v == b"9007199254740992")
                );
                assert!(
                    fields
                        .iter()
                        .any(|(k, v)| k == "X-Min" && v == b"-9007199254740992")
                );
            }
            other => panic!("expected Change, got {other:?}"),
        }

        // full-header-mode array input & array output preserving duplicates
        let ans = rig
            .hooks
            .request(
                &rig.script("headers_full"),
                RequestInput {
                    headers: hdrs,
                    ..base_input()
                },
            )
            .await;
        match ans.answer {
            RequestAnswer::Change { headers, .. } => {
                assert_eq!(
                    headers,
                    Some(vec![
                        ("set-cookie".to_string(), b"c1=1".to_vec()),
                        ("set-cookie".to_string(), b"c2=2".to_vec()),
                        ("x-num".to_string(), b"10".to_vec()),
                    ])
                );
            }
            other => panic!("expected Change, got {other:?}"),
        }

        // binary-body-mode round trip (Uint8Array -> ArrayBuffer)
        let ans = rig
            .hooks
            .request(
                &rig.script("binary_body"),
                RequestInput {
                    body: Some(Bytes::from_static(&[0x00, 0x80, 0xff, 0x41])),
                    ..base_input()
                },
            )
            .await;
        match ans.answer {
            RequestAnswer::Change { body, .. } => {
                assert_eq!(body, Some(Bytes::from_static(&[0x00, 0x80, 0xff, 0x41])));
            }
            other => panic!("expected binary Change, got {other:?}"),
        }

        // Unexpected non-UTF-8 body in text mode is safely omitted
        let ans = rig
            .hooks
            .request(
                &rig.script("non_utf8_text"),
                RequestInput {
                    body: Some(Bytes::from_static(&[0xff, 0xfe])),
                    ..base_input()
                },
            )
            .await;
        match ans.answer {
            RequestAnswer::Change { url, .. } => {
                assert_eq!(url.as_deref(), Some("http://omitted.test/"));
            }
            other => panic!("expected Change, got {other:?}"),
        }

        // Invalid answers never leak MARKER
        for bad in [
            "respond_over",
            "respond_neg",
            "bad_abort",
            "bad_resp",
            "bad_hdr_gt_ff",
            "bad_hdr_cjk",
            "bad_hdr_unsafe",
            "bad_hdr_float",
            "bad_hdr_null",
            "bad_hdr_bool",
            "bad_hdr_arr_item",
            "bad_hdr_arr_field",
            "bad_hdr_arr_val",
            "bad_hdr_type",
            "bad_url_type",
            "bad_body_type",
        ] {
            let ans = rig.hooks.request(&rig.script(bad), base_input()).await;
            match ans.answer {
                RequestAnswer::Invalid(why) => {
                    assert!(!why.is_empty(), "{bad}");
                    assert!(!why.contains(MARKER), "{bad}: leaked marker in `{why}`");
                }
                other => panic!("{bad}: expected Invalid, got {other:?}"),
            }
        }

        // debug=true log capture: 16 lines + 4 dropped + truncated multibyte first line
        let ans = rig
            .hooks
            .request(&rig.script("debug_log"), base_input())
            .await;
        assert_eq!(ans.log.len(), 16);
        assert_eq!(ans.dropped, 4);
        assert!(ans.log[0].ends_with(" [truncated]"));
        assert_eq!(ans.log[1], "log 2");
        assert_eq!(ans.log[15], "log 16");

        // debug=true log lines are still drained even on non-Done outcome
        let ans = rig
            .hooks
            .request(&rig.script("debug_throw"), base_input())
            .await;
        assert!(matches!(ans.answer, RequestAnswer::NoEffect(ref s) if s == "exception"));
        assert_eq!(ans.log, vec!["before-throw".to_string()]);
        assert_eq!(ans.dropped, 0);

        // Disabled switch
        rig.scripting_on.store(false, Ordering::Relaxed);
        let ans = rig
            .hooks
            .request(&rig.script("empty_done"), base_input())
            .await;
        assert!(matches!(ans.answer, RequestAnswer::NoEffect(ref s) if s == "disabled"));
        assert!(ans.log.is_empty());
        assert_eq!(ans.dropped, 0);
        rig.scripting_on.store(true, Ordering::Relaxed);

        rig.close();
    }

    #[tokio::test]
    async fn http_response_host_reads_all_answers_and_rejects_bad_types() {
        let rig = TestRig::new(
            &[
                (
                    "inspect.js",
                    r#"
if ($request.id !== "99"
    || $request.url !== "https://a.test/res"
    || $request.method !== "GET"
    || $request.headers["x-req"] !== "r1, r2"
    || $response.status !== 200
    || $response.headers["set-cookie"] !== "s1=1"
    || $response.body !== "hello") {
    $done({ abort: true });
} else {
    $done({
        status: 206,
        headers: { "X-Out": "ok", "Content-Length": 7 },
        body: "patched"
    });
}
"#,
                ),
                (
                    "abort_prio.js",
                    "$done({ abort: true, status: 'bad', headers: 123, trailers: 456, body: 456 });",
                ),
                (
                    "nulls.js",
                    "$done({ abort: false, status: null, headers: null, trailers: null, body: null, url: 'ignored', response: 'ignored' });",
                ),
                (
                    "full_trailers.js",
                    "$done({ trailers: $response.trailers });",
                ),
                ("bad_trailers.js", "$done({ trailers: 'S3CR3T' });"),
                (
                    "ignore_trailers.js",
                    "if ('trailers' in $response) $done({abort:true}); else $done({trailers: 123});",
                ),
                ("status_bound.js", "$done({ status: Number($argument) });"),
                (
                    "binary_resp.js",
                    r#"
    const b = $response.body;
    if (!$script.binaryBodyMode || !(b instanceof Uint8Array) || b.length !== 3 || b[0] !== 1 || b[1] !== 255 || b[2] !== 0) {
        $done({ abort: true });
    } else {
        $done({ body: b.buffer });
    }
"#,
                ),
                ("bad_abort.js", "$done({ abort: 1 });"),
                ("bad_status_str.js", "$done({ status: '200' });"),
                ("bad_status_neg.js", "$done({ status: -1 });"),
                ("bad_status_float.js", "$done({ status: 1.5 });"),
                ("bad_status_hi.js", "$done({ status: 70000 });"),
                ("bad_status_nan.js", "$done({ status: NaN });"),
                ("bad_status_inf.js", "$done({ status: Infinity });"),
                ("bad_headers_str.js", "$done({ headers: 'S3CR3T' });"),
                (
                    "bad_headers_cjk.js",
                    "$done({ headers: { 'x-a': 'S3CR3T中' } });",
                ),
                (
                    "bad_headers_null.js",
                    "$done({ headers: { 'x-a': null } });",
                ),
                (
                    "bad_headers_arr.js",
                    "$done({ headers: [{ field: 'x-a' }] });",
                ),
                ("bad_body_num.js", "$done({ body: 123 });"),
                ("bad_body_obj.js", "$done({ body: { secret: 'S3CR3T' } });"),
                ("non_obj.js", "$done('S3CR3T');"),
                ("set_res.js", "$done(new Set());"),
                (
                    "throws.js",
                    "console.log('resp-before-throw'); throw new Error('S3CR3T');",
                ),
                ("no_done.js", "const y = 2;"),
                ("loop.js", "while (true) {}"),
            ],
            r#"
[Script]
inspect = type=http-response, pattern=., script-path=inspect.js, requires-body=true
full_trailers = type=http-response, pattern=., script-path=full_trailers.js, requires-body=true, full-header-mode=true
bad_trailers = type=http-response, pattern=., script-path=bad_trailers.js, requires-body=true
ignore_trailers = type=http-response, pattern=., script-path=ignore_trailers.js
abort_prio = type=http-response, pattern=., script-path=abort_prio.js
nulls = type=http-response, pattern=., script-path=nulls.js
status_zero = type=http-response, pattern=., script-path=status_bound.js, argument=0
status_max = type=http-response, pattern=., script-path=status_bound.js, argument=65535
binary_resp = type=http-response, pattern=., script-path=binary_resp.js, requires-body=true, binary-body-mode=true
bad_abort = type=http-response, pattern=., script-path=bad_abort.js
bad_status_str = type=http-response, pattern=., script-path=bad_status_str.js
bad_status_neg = type=http-response, pattern=., script-path=bad_status_neg.js
bad_status_float = type=http-response, pattern=., script-path=bad_status_float.js
bad_status_hi = type=http-response, pattern=., script-path=bad_status_hi.js
bad_status_nan = type=http-response, pattern=., script-path=bad_status_nan.js
bad_status_inf = type=http-response, pattern=., script-path=bad_status_inf.js
bad_headers_str = type=http-response, pattern=., script-path=bad_headers_str.js
bad_headers_cjk = type=http-response, pattern=., script-path=bad_headers_cjk.js
bad_headers_null = type=http-response, pattern=., script-path=bad_headers_null.js
bad_headers_arr = type=http-response, pattern=., script-path=bad_headers_arr.js
bad_body_num = type=http-response, pattern=., script-path=bad_body_num.js
bad_body_obj = type=http-response, pattern=., script-path=bad_body_obj.js
non_obj = type=http-response, pattern=., script-path=non_obj.js
set_res = type=http-response, pattern=., script-path=set_res.js
throws = type=http-response, pattern=., script-path=throws.js, debug=true
no_done = type=http-response, pattern=., script-path=no_done.js
slow = type=http-response, pattern=., script-path=loop.js, timeout=1
"#,
        );

        let base_input = || {
            let mut req_headers = HeaderMap::new();
            req_headers.append(
                HeaderName::from_static("x-req"),
                HeaderValue::from_static("r1"),
            );
            req_headers.append(
                HeaderName::from_static("x-req"),
                HeaderValue::from_static("r2"),
            );
            let mut resp_headers = HeaderMap::new();
            resp_headers.append(header::SET_COOKIE, HeaderValue::from_static("s1=1"));
            resp_headers.append(header::SET_COOKIE, HeaderValue::from_static("s2=2"));
            ResponseInput {
                id: 99,
                url: "https://a.test/res".to_string(),
                method: Method::GET,
                request_headers: req_headers,
                status: StatusCode::OK,
                headers: resp_headers,
                trailers: None,
                body: Some(Bytes::from_static(b"hello")),
            }
        };

        let ans = rig
            .hooks
            .response(&rig.script("inspect"), base_input())
            .await;
        match ans.answer {
            ResponseAnswer::Change {
                status,
                headers,
                trailers: None,
                body,
            } => {
                assert_eq!(status, Some(206));
                assert_eq!(body, Some(Bytes::from_static(b"patched")));
                let fields = headers.expect("headers");
                assert!(fields.iter().any(|(k, v)| k == "X-Out" && v == b"ok"));
                assert!(
                    fields
                        .iter()
                        .any(|(k, v)| k == "Content-Length" && v == b"7")
                );
            }
            other => panic!("expected Change, got {other:?}"),
        }

        let ans = rig
            .hooks
            .response(&rig.script("abort_prio"), base_input())
            .await;
        assert!(matches!(ans.answer, ResponseAnswer::Abort));

        let ans = rig.hooks.response(&rig.script("nulls"), base_input()).await;
        match ans.answer {
            ResponseAnswer::Change {
                status,
                headers,
                trailers: None,
                body,
            } => {
                assert_eq!(status, None);
                assert_eq!(headers, None);
                assert_eq!(body, None);
            }
            other => panic!("expected empty Change, got {other:?}"),
        }

        for (name, expected_status) in [("status_zero", 0u16), ("status_max", 65535u16)] {
            let ans = rig.hooks.response(&rig.script(name), base_input()).await;
            match ans.answer {
                ResponseAnswer::Change { status, .. } => assert_eq!(status, Some(expected_status)),
                other => panic!("{name}: got {other:?}"),
            }
        }

        let ans = rig
            .hooks
            .response(
                &rig.script("binary_resp"),
                ResponseInput {
                    body: Some(Bytes::from_static(&[1, 255, 0])),
                    ..base_input()
                },
            )
            .await;
        match ans.answer {
            ResponseAnswer::Change { body, .. } => {
                assert_eq!(body, Some(Bytes::from_static(&[1, 255, 0])));
            }
            other => panic!("expected binary Change, got {other:?}"),
        }

        let mut fields = HeaderMap::new();
        fields.append("x-end", HeaderValue::from_static("one"));
        fields.append("x-end", HeaderValue::from_bytes(b"two\xff").unwrap());
        for (name, expected) in [
            (
                "full_trailers",
                vec![
                    ("x-end".to_string(), b"one".to_vec()),
                    ("x-end".to_string(), b"two\xff".to_vec()),
                ],
            ),
            ("ignore_trailers", Vec::new()),
        ] {
            let input = ResponseInput {
                trailers: Some(fields.clone()),
                body: None,
                ..base_input()
            };
            let answer = rig.hooks.response(&rig.script(name), input).await.answer;
            assert!(
                matches!(&answer, ResponseAnswer::Change { trailers: Some(actual), .. } if *actual == expected),
                "{name}: {answer:?}"
            );
        }

        for bad in [
            "bad_trailers",
            "bad_abort",
            "bad_status_str",
            "bad_status_neg",
            "bad_status_float",
            "bad_status_hi",
            "bad_status_nan",
            "bad_status_inf",
            "bad_headers_str",
            "bad_headers_cjk",
            "bad_headers_null",
            "bad_headers_arr",
            "bad_body_num",
            "bad_body_obj",
            "non_obj",
            "set_res",
        ] {
            let ans = rig.hooks.response(&rig.script(bad), base_input()).await;
            match ans.answer {
                ResponseAnswer::Invalid(why) => {
                    assert!(!why.is_empty(), "{bad}");
                    assert!(!why.contains(MARKER), "{bad}: leaked marker in `{why}`");
                }
                other => panic!("{bad}: expected Invalid, got {other:?}"),
            }
        }

        // Non-Done outcomes (and debug log drained on throws)
        let ans = rig
            .hooks
            .response(&rig.script("throws"), base_input())
            .await;
        assert!(matches!(ans.answer, ResponseAnswer::NoEffect(ref s) if s == "exception"));
        assert_eq!(ans.log, vec!["resp-before-throw".to_string()]);
        assert_eq!(ans.dropped, 0);

        for (name, expected) in [("no_done", "no-done"), ("slow", "timeout")] {
            let ans = rig.hooks.response(&rig.script(name), base_input()).await;
            assert!(
                matches!(ans.answer, ResponseAnswer::NoEffect(ref s) if s == expected),
                "{name}: got {:?}",
                ans.answer
            );
        }

        // Disabled switch
        rig.scripting_on.store(false, Ordering::Relaxed);
        let ans = rig.hooks.response(&rig.script("nulls"), base_input()).await;
        assert!(matches!(ans.answer, ResponseAnswer::NoEffect(ref s) if s == "disabled"));
        assert!(ans.log.is_empty());
        assert_eq!(ans.dropped, 0);
        rig.scripting_on.store(true, Ordering::Relaxed);

        // Unstarted runner
        let unstarted = ScriptHooks::new(
            &rig.config,
            Arc::new(OnceLock::new()),
            Arc::new(AtomicBool::new(true)),
        );
        let ans = unstarted.response(&rig.script("nulls"), base_input()).await;
        assert!(matches!(ans.answer, ResponseAnswer::NoEffect(ref s) if s == "disabled"));

        rig.close();
    }

    #[tokio::test]
    async fn runtime_build_wires_first_generation_hooks_before_start_scripts_and_respects_switch() {
        use crate::engine::Engine;
        use crate::runtime::{Runtime, RuntimeOptions};
        use crate::scripting::ScriptOptions;
        use crate::shared::EngineShared;
        use crate::stack::StackOptions;
        use crate::state::Features;
        use rurge_dns::system::StaticSystemDns;
        use rurge_dns::testing::MockDns;
        use rurge_dns::{HostKind, LookupOpts, Source};
        use rurge_net::socket::NoopSocketHook;
        use rurge_rules::engine::NoResolve;
        use rurge_rules::{GeoUrls, OutboundMode, Reason};

        let dir = tempfile::tempdir().unwrap();
        let mock = MockDns::spawn().await;
        mock.set("dyn.test", &["10.0.0.99"], &[], 60);

        std::fs::write(dir.path().join("rule_v1.js"), "$done({ matched: true });").unwrap();
        std::fs::write(
            dir.path().join("dns_v1.js"),
            "$done({ address: \"10.0.0.11\" });",
        )
        .unwrap();
        std::fs::write(dir.path().join("http_v1.js"), "$done({});").unwrap();

        let profile_v1 = format!(
            "[General]\nipv6 = false\ndns-server = {}\n\
             [Proxy]\nP1 = direct\n\
             [Host]\ndyn.test = script:d\n\
             [Rule]\nSCRIPT,r,P1\nFINAL,DIRECT\n\
             [Script]\n\
             r = type=rule, script-path=rule_v1.js\n\
             d = type=dns, script-path=dns_v1.js\n\
             h = type=http-request, pattern=^http://a\\.test/, script-path=http_v1.js\n",
            mock.addr()
        );
        let build_rt = |profile: &str, shared: EngineShared| {
            let path = dir.path().join("profile.conf");
            std::fs::write(&path, profile).unwrap();
            let loaded = from_text(profile, &path, &LoadOptions::for_tests());
            assert!(
                !loaded.diagnostics.has_errors(),
                "profile diagnostics: {:?}",
                loaded
                    .diagnostics
                    .iter()
                    .map(|d| d.to_string())
                    .collect::<Vec<_>>()
            );
            let stack = StackOptions {
                data_dir: dir.path().to_path_buf(),
                no_network: true,
                geo_urls: GeoUrls::default(),
                dns_cache_size: 16,
                system: Arc::new(StaticSystemDns::default()),
                wait: Duration::ZERO,
                dns_connector: None,
                socket_hook: Arc::new(NoopSocketHook),
                resource_resolve: None,
                dns_override: Default::default(),
            };
            Runtime::build(
                loaded.config,
                RuntimeOptions {
                    stack,
                    outbound_mode: OutboundMode::Rule,
                    idle_timeout: Duration::from_secs(60),
                    shared,
                    request_log_size: 32,
                },
            )
        };

        // First generation is built BEFORE `Engine::new` and BEFORE `start_scripts`.
        let rt1 = build_rt(&profile_v1, EngineShared::default())
            .await
            .unwrap();
        assert!(rt1.http_scripts.is_some());
        let engine = Engine::new(rt1);

        let session = rurge_config::session::SessionInfo::tcp(
            rurge_config::HostName::Domain("example.test".to_string()),
            443,
        );

        // Before `start_scripts`, scripts are not yet started (`disabled`).
        let pre_rule = engine
            .runtime()
            .rules
            .evaluate(&session, OutboundMode::Rule, &NoResolve)
            .await;
        assert_eq!(pre_rule.reason, Reason::Final);
        let pre_dns = engine
            .runtime()
            .stack
            .resolver
            .lookup(
                "dyn.test",
                LookupOpts {
                    bypass_cache: true,
                    want_v6: Some(false),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            pre_dns.addrs(),
            vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 99))]
        );

        // Now start the worker pool; first-generation hooks must immediately work
        // without reloading.
        engine
            .start_scripts(ScriptOptions {
                data_dir: dir.path().to_path_buf(),
                environment: Environment {
                    system: "Windows".to_string(),
                    surge_version: "5.7.0".to_string(),
                    surge_build: "5007000".to_string(),
                    language: "en-US".to_string(),
                    device_model: "x86_64".to_string(),
                },
                concurrency: NonZeroUsize::new(2).unwrap(),
                memory_limit: 16 * 1024 * 1024,
            })
            .unwrap();

        let matched = engine
            .runtime()
            .rules
            .evaluate(&session, OutboundMode::Rule, &NoResolve)
            .await;
        assert_eq!(matched.reason, Reason::Rule, "notes: {:?}", matched.notes);
        assert_eq!(matched.matched, Some(0));
        assert_eq!(
            matched.policy().map(ToString::to_string).as_deref(),
            Some("P1")
        );
        assert_eq!(matched.notes, vec!["SCRIPT `r`: matched"]);

        let dns1 = engine
            .runtime()
            .stack
            .resolver
            .lookup(
                "dyn.test",
                LookupOpts {
                    bypass_cache: true,
                    want_v6: Some(false),
                },
            )
            .await
            .unwrap();
        assert_eq!(dns1.addrs(), vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 11))]);
        assert_eq!(dns1.source, Source::Host(HostKind::Script));

        // Toggling `set_scripting(false)` immediately disables both rule and DNS hooks.
        engine.set_scripting(false).await;
        let disabled_rule = engine
            .runtime()
            .rules
            .evaluate(&session, OutboundMode::Rule, &NoResolve)
            .await;
        assert_eq!(disabled_rule.reason, Reason::Final);
        assert_eq!(
            disabled_rule.notes,
            vec!["SCRIPT `r`: ended without effect (disabled), treated as no match"]
        );
        let disabled_dns = engine
            .runtime()
            .stack
            .resolver
            .lookup(
                "dyn.test",
                LookupOpts {
                    bypass_cache: true,
                    want_v6: Some(false),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            disabled_dns.addrs(),
            vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 99))]
        );

        // `restore_switches` updates the same shared flag and re-enables first-gen hooks.
        engine.restore_switches(&Features {
            scripting: Some(true),
            ..Features::default()
        });
        assert!(engine.scripting_on());
        let restored_rule = engine
            .runtime()
            .rules
            .evaluate(&session, OutboundMode::Rule, &NoResolve)
            .await;
        assert_eq!(restored_rule.reason, Reason::Rule);
        let restored_dns = engine
            .runtime()
            .stack
            .resolver
            .lookup(
                "dyn.test",
                LookupOpts {
                    bypass_cache: true,
                    want_v6: Some(false),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            restored_dns.addrs(),
            vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 11))]
        );

        // Reload (`swap_runtime`) installs a new generation's hooks sharing the live switch.
        std::fs::write(dir.path().join("rule_v2.js"), "$done({ matched: false });").unwrap();
        std::fs::write(
            dir.path().join("dns_v2.js"),
            "$done({ address: \"10.0.0.22\" });",
        )
        .unwrap();
        let profile_v2 = format!(
            "[General]\nipv6 = false\ndns-server = {}\n\
             [Proxy]\nP1 = direct\n\
             [Host]\ndyn.test = script:d\n\
             [Rule]\nSCRIPT,r,P1\nFINAL,DIRECT\n\
             [Script]\n\
             r = type=rule, script-path=rule_v2.js\n\
             d = type=dns, script-path=dns_v2.js\n",
            mock.addr()
        );
        let rt2 = build_rt(&profile_v2, engine.shared()).await.unwrap();
        assert!(rt2.http_scripts.is_none());
        engine.swap_runtime(rt2);

        let v2_rule = engine
            .runtime()
            .rules
            .evaluate(&session, OutboundMode::Rule, &NoResolve)
            .await;
        assert_eq!(v2_rule.reason, Reason::Final);
        assert_eq!(v2_rule.notes, vec!["SCRIPT `r`: not matched"]);

        let v2_dns = engine
            .runtime()
            .stack
            .resolver
            .lookup(
                "dyn.test",
                LookupOpts {
                    bypass_cache: true,
                    want_v6: Some(false),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            v2_dns.addrs(),
            vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 22))]
        );
        assert_eq!(v2_dns.source, Source::Host(HostKind::Script));

        engine.set_scripting(false).await;
        let v2_off = engine
            .runtime()
            .stack
            .resolver
            .lookup(
                "dyn.test",
                LookupOpts {
                    bypass_cache: true,
                    want_v6: Some(false),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            v2_off.addrs(),
            vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 99))]
        );

        engine.stop_scripts().await;
    }
}
