//! Shared transport for $httpClient and fetch. The JS adapter normalizes
//! options, Rust validates them before a request can reach ScriptHost.

use std::rc::Rc;
use std::time::Duration;

use rquickjs::{Ctx, Exception, Function, Null, Object, Result, TypedArray, function::Func};

use super::{Bridge, Operation, Reply};
use crate::host::{HttpBody, HttpError, HttpMethod, HttpRequest, HttpResponse};
use crate::value::{decode_latin1, encode_headers};
use crate::webapi::fetch::{self, FetchRedirect, FetchRequest};

pub(super) fn install<'js>(native: &Object<'js>, bridge: &Rc<Bridge>) -> Result<()> {
    native.set(
        "json",
        Func::from(|ctx: Ctx<'js>, raw: String| {
            let bytes = super::web::bytes(&ctx, &raw)?;
            // Validate the original bytes before QuickJS can replace malformed
            // UTF-8. Parse the original spelling in JS to preserve key order.
            fetch::parse_json(&bytes)
                .map_err(|_| Exception::throw_type(&ctx, "invalid JSON response"))?;
            ctx.json_parse(bytes)
        }),
    )?;
    let b = bridge.clone();
    native.set(
        "request",
        Func::from(
            move |ctx: Ctx<'js>, options: Object<'js>, callback: Function<'js>| -> Result<bool> {
                let request = parse(options)?;
                let host = b.host.clone();
                let caller = b.caller.clone();
                let budget = b.budget.clone();
                Ok(b.spawn(Operation::Request, &ctx, callback, async move {
                    let response = match request {
                        Ok((req, Some(redirect))) => {
                            let req = FetchRequest {
                                url: req.url,
                                method: req.method,
                                body: req.body,
                                headers: req.headers.unwrap_or_default(),
                                timeout: req.timeout,
                                redirect,
                            };
                            fetch::fetch(host.as_ref(), &caller, &budget, req)
                                .await
                                .map(Response::Fetch)
                                .map_err(|e| e.to_string())
                        }
                        Ok((req, None)) => {
                            let binary = req.binary_mode;
                            let full = req.full_header_mode;
                            host.http_request(&caller, &budget, req)
                                .await
                                .map(|response| Response::Client {
                                    response,
                                    binary,
                                    full,
                                })
                                .map_err(|e| e.to_string())
                        }
                        Err(err) => Err(err.to_string()),
                    };
                    Reply::Http(response.unwrap_or_else(Response::Error))
                }))
            },
        ),
    )
}

type Request = std::result::Result<(HttpRequest, Option<FetchRedirect>), HttpError>;

fn parse(o: Object<'_>) -> Result<Request> {
    let method = match o.get::<_, String>("method")?.as_str() {
        "GET" => HttpMethod::Get,
        "POST" => HttpMethod::Post,
        "PUT" => HttpMethod::Put,
        "DELETE" => HttpMethod::Delete,
        "HEAD" => HttpMethod::Head,
        "OPTIONS" => HttpMethod::Options,
        "PATCH" => HttpMethod::Patch,
        _ => return Ok(Err(HttpError::Other("unsupported HTTP method".into()))),
    };
    let redirect = match o.get::<_, Option<String>>("redirect")?.as_deref() {
        None => None,
        Some("follow") => Some(FetchRedirect::Follow),
        Some("manual") => Some(FetchRedirect::Manual),
        Some("error") => Some(FetchRedirect::Error),
        _ => return Ok(Err(HttpError::Other("invalid redirect mode".into()))),
    };
    let mut req = HttpRequest::new(method, o.get::<_, String>("url")?);
    if let Some(secs) = o.get::<_, Option<f64>>("timeout")? {
        let Some(timeout) = Duration::try_from_secs_f64(secs)
            .ok()
            .and_then(|d| HttpRequest::validate_timeout(d).ok())
        else {
            return Ok(Err(HttpError::InvalidTimeout));
        };
        req.timeout = timeout;
    }
    if let Some(entries) = o.get::<_, Option<Vec<Vec<String>>>>("headers")? {
        let mut headers = Vec::with_capacity(entries.len());
        for entry in entries {
            let [key, value] = entry.as_slice() else {
                return Ok(Err(HttpError::InvalidHeader));
            };
            let Some(raw) = decode_latin1(value) else {
                return Ok(Err(HttpError::InvalidHeader));
            };
            headers.push((key.clone(), raw));
        }
        req.headers = Some(headers);
    }
    if let Some(content) = o.get::<_, Option<String>>("body")? {
        req.body = match o.get::<_, String>("kind")?.as_str() {
            "json" => HttpBody::Json(content.into_bytes()),
            "bytes" => HttpBody::Bytes(super::web::bytes(o.ctx(), &content)?),
            _ => HttpBody::Bytes(content.into_bytes()),
        };
    }
    req.policy = o.get("policy")?;
    req.policy_descriptor = o.get("descriptor")?;
    req.insecure = o.get("insecure")?;
    req.auto_redirect = o.get("autoRedirect")?;
    req.auto_cookie = o.get("autoCookie")?;
    req.binary_mode = o.get("binary")?;
    req.full_header_mode = o.get("full")?;
    Ok(Ok((req, redirect)))
}

pub(crate) enum Response {
    Fetch(fetch::FetchResponse),
    Client {
        response: HttpResponse,
        binary: bool,
        full: bool,
    },
    Error(String),
}

impl Response {
    pub(super) fn deliver<'js>(self, ctx: &Ctx<'js>, callback: Function<'js>) -> Result<()> {
        let (resp, binary, full) = match self {
            Self::Error(message) => return callback.call((message, Null, Null)),
            Self::Fetch(response) => {
                let meta = Object::new(ctx.clone())?;
                meta.set("status", response.status())?;
                meta.set("ok", response.ok())?;
                let headers = response
                    .headers()
                    .iter()
                    .map(|(name, value)| vec![name.clone(), fetch::header_text(value)])
                    .collect::<Vec<_>>();
                meta.set("headers", headers)?;
                let bytes = TypedArray::<u8>::new_copy(ctx.clone(), response.bytes())?;
                return callback.call((Null, meta, bytes));
            }
            Self::Client {
                response,
                binary,
                full,
            } => (response, binary, full),
        };
        let fields = |entries: &[(String, Vec<u8>)]| {
            let fields = encode_headers(
                entries.iter().map(|(k, v)| (k.as_str(), v.as_slice())),
                full,
            );
            crate::convert::value_to_js(ctx, &fields)
        };
        let meta = Object::new(ctx.clone())?;
        meta.set("status", resp.status)?;
        meta.set("headers", fields(&resp.headers)?)?;
        if let Some(trailers) = resp.trailers {
            meta.set("trailers", fields(&trailers)?)?;
        }
        if binary {
            let bytes = TypedArray::<u8>::new_copy(ctx.clone(), resp.body)?;
            callback.call((Null, meta, bytes))
        } else {
            callback.call((Null, meta, String::from_utf8_lossy(&resp.body).as_ref()))
        }
    }
}
