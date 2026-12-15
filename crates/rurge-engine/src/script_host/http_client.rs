//! `$httpClient` (`phase 5 M4 design 7.1` – 7.7): one HTTP request a script
//! asks rurge to make, on rurge's own routing, with its own request record.
//!
//! The three routes of design 7.4 share everything after the dial: a written
//! out policy, a named one, or the profile's rules; then — for `https` — the
//! origin's certificate, hyper's HTTP/1.1 or HTTP/2 client, the bounded body,
//! the trailers, the redirects and the cookie jar.
//!
//! A request lives inside one future. Dropping it drops the budget permit,
//! aborts the connection driver and lets the `FinishGuard` record the session
//! as failed; nothing is spawned off the caller's stack.

use crate::engine::{Engine, REFUSED_STRICT, Refused, Way, pin_local_host_for_proxy};
use crate::script_host::IN_SCRIPT_HTTP;
use crate::script_host::policy::{self, EphemeralPolicy};
use http::{HeaderName, HeaderValue, Request};
use http_body_util::BodyExt;
use http_body_util::Full;
use hyper::body::Body as _;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rurge_config::HostName;
use rurge_config::rule::{PolicyRef, ProtocolKind};
use rurge_config::session::{ListenerKind, SessionInfo, Transport};
use rurge_inbound::{SessionHandle, SessionOutcome};
use rurge_net::connector::{BoxedStream, Target};
use rurge_policy::auto::SelectCtx;
use rurge_policy::{PolicyRegistry, Resolution, TerminalKind};
use rurge_proto::OutboundRef;
use rurge_script::host::{
    HTTP_MAX_REDIRECTS, HttpBody, HttpError, HttpMethod, HttpRequest, HttpResponse, HttpRunBudget,
    ScriptCaller,
};
use std::sync::Arc;
use tokio::time::Instant;
use url::Url;

/// A `$httpClient` request (`phase 5 M4 design 7.1`). `body_limit` is the cap
/// of both bodies; the engine gives `HTTP_BODY_MAX` and the tests bring a
/// small one.
pub(crate) async fn execute(
    engine: &Arc<Engine>,
    caller: &ScriptCaller,
    budget: &HttpRunBudget,
    request: HttpRequest,
    body_limit: usize,
) -> Result<HttpResponse, HttpError> {
    let timeout = HttpRequest::validate_timeout(request.timeout)?;
    if request.body.len() > body_limit {
        return Err(HttpError::RequestBodyTooLarge);
    }
    let url = parse_target(&request.url)?;
    check_headers(request.headers.as_deref())?;
    // The permit is held by this stack frame and given back when the future
    // ends, however it ends (design 7.2): a request over the limit fails at
    // once instead of queueing.
    let _permit = budget.try_acquire()?;
    let deadline = Instant::now() + timeout;
    // Every route below runs inside the marker a `SCRIPT` rule and a
    // `[Host] script:` lookup read, so neither can wait on this request
    // (design 7.4).
    IN_SCRIPT_HTTP
        .scope(
            true,
            run(engine, caller, &request, url, deadline, body_limit),
        )
        .await
}

/// Why this hop did not end the request: the next one to make.
enum Hop {
    Answer(HttpResponse),
    Redirect { next: Url, status: u16 },
}

/// The request's own loop over its hops (design 7.6): each one a session of
/// the request log of its own.
async fn run(
    engine: &Arc<Engine>,
    caller: &ScriptCaller,
    request: &HttpRequest,
    mut url: Url,
    deadline: Instant,
    body_limit: usize,
) -> Result<HttpResponse, HttpError> {
    let mut method = request.method;
    let mut body = request.body.clone();
    // the caller's own header table as this hop sees it: a cross-origin
    // redirect takes the credentials out of it
    let mut headers: Vec<(String, Vec<u8>)> = request.headers.clone().unwrap_or_default();
    let explicit_headers = request.headers.is_some();
    for hop in 0..=HTTP_MAX_REDIRECTS {
        if deadline.saturating_duration_since(Instant::now()).is_zero() {
            return Err(HttpError::Timeout);
        }
        // The user name and the password of a URL are not part of the request:
        // they go as `Authorization: Basic`, and only to their own origin
        // (design 7.3).
        let user = url.username().to_string();
        let password = url.password().map(str::to_string);
        let basic = rurge_net::http::take_basic_authorization(&mut url);
        let handle = new_hop_handle(engine, &url, method, &headers, explicit_headers, caller);
        if hop > 0 {
            // N2: every hop after the first says so in its record
            handle.add_note("redirect");
        }
        let _guard = FinishGuard::new(handle.clone());
        // the dial and the exchange run inside the session's trail, so the far
        // end and the name lookups land on its record (design 7.7)
        let trail = handle.trail().clone();
        let happening = trail.follow(async {
            let (stream, forward) = dial(engine, caller, request, &url, &handle, deadline).await?;
            hop_once(
                stream,
                forward,
                engine,
                caller,
                request,
                &handle,
                method,
                &body,
                &headers,
                explicit_headers,
                &url,
                basic,
                deadline,
                hop,
                body_limit,
            )
            .await
        });
        match happening.await? {
            Hop::Answer(answer) => return Ok(answer),
            Hop::Redirect { mut next, status } => {
                let cross_origin = next.scheme() != url.scheme()
                    || next.host_str() != url.host_str()
                    || next.port_or_known_default() != url.port_or_known_default();
                // 303, and 301 / 302 for a POST, become a GET with no body;
                // 307 and 308 keep both (design 7.6)
                let becomes_get = status == 303 && method != HttpMethod::Head
                    || matches!(status, 301 | 302) && method == HttpMethod::Post;
                if becomes_get {
                    method = HttpMethod::Get;
                    body = HttpBody::Empty;
                    headers.retain(|(name, _)| {
                        !name.eq_ignore_ascii_case("content-type")
                            && !name.eq_ignore_ascii_case("content-length")
                    });
                }
                if cross_origin {
                    headers.retain(|(name, _)| {
                        !name.eq_ignore_ascii_case("authorization")
                            && !name.eq_ignore_ascii_case("proxy-authorization")
                            && !name.eq_ignore_ascii_case("cookie")
                            && !name.eq_ignore_ascii_case("host")
                    });
                } else if !user.is_empty() || password.is_some() {
                    // same origin: the URL's own credentials go on to the next
                    // hop, as `rurge_net`'s downloader keeps them
                    let _ = next.set_username(&user);
                    let _ = next.set_password(password.as_deref());
                }
                url = next;
            }
        }
    }
    Err(HttpError::TooManyRedirects)
}

fn parse_target(text: &str) -> Result<Url, HttpError> {
    let url = Url::parse(text).map_err(|_| HttpError::InvalidUrl)?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(HttpError::InvalidUrl);
    }
    Ok(url)
}

/// Every header the caller wrote must be one an HTTP request may carry
/// (design 7.1): a pseudo header, a control character in a value and a name
/// that is no token all fail, and the words say nothing of it.
fn check_headers(headers: Option<&[(String, Vec<u8>)]>) -> Result<(), HttpError> {
    let Some(headers) = headers else {
        return Ok(());
    };
    for (name, value) in headers {
        if name.starts_with(':') || HeaderName::from_bytes(name.as_bytes()).is_err() {
            return Err(HttpError::InvalidHeader);
        }
        if value.iter().any(|b| *b == b'\r' || *b == b'\n')
            || HeaderValue::from_bytes(value).is_err()
        {
            return Err(HttpError::InvalidHeader);
        }
    }
    Ok(())
}

/// The routing and the dial of one hop (design 7.4): `policy-descriptor`,
/// then `policy`, then the profile's rules.
async fn dial(
    engine: &Arc<Engine>,
    caller: &ScriptCaller,
    request: &HttpRequest,
    url: &Url,
    handle: &Arc<SessionHandle>,
    deadline: Instant,
) -> Result<(BoxedStream, Option<Vec<(String, String)>>), HttpError> {
    let (rt, registry) = engine.snapshot();
    // `strict` and suspended refuses every route, an out-written `direct`
    // included (design 7.4)
    if engine.is_suspended() {
        handle.finish(SessionOutcome::Failed(REFUSED_STRICT.to_string()));
        return Err(HttpError::Suspended);
    }
    let dst = handle.session().dst_host.clone();
    let port = handle.session().dst_port;
    let https = url.scheme() == "https";
    // only a plain request may go to an HTTP proxy in absolute form
    let forwardable = !https;
    let way = if let Some(descriptor) = &request.policy_descriptor {
        handle.set_rule(Some("script policy-descriptor".to_string()));
        handle.set_policy_chain(vec!["policy-descriptor".to_string()]);
        match policy::build_descriptor(&rt, &registry, caller, descriptor) {
            Err(e) => {
                handle.finish(SessionOutcome::Failed(e.to_string()));
                return Err(e);
            }
            Ok(EphemeralPolicy::Reject(kind)) => {
                let kind = rurge_proto::RejectKind::from_builtin(kind)
                    .unwrap_or(rurge_proto::RejectKind::Reject);
                handle.finish(SessionOutcome::Rejected(kind));
                return Err(HttpError::Policy("rejected".to_string()));
            }
            Ok(EphemeralPolicy::Outbound { outbound, is_proxy }) => {
                single_way(&rt, &registry, dst, port, outbound, is_proxy, forwardable)
            }
        }
    } else if let Some(name) = &request.policy {
        if !crate::engine::policy_known(&registry, name) {
            handle.finish(SessionOutcome::Failed("unknown policy".to_string()));
            return Err(HttpError::Policy("unknown policy".to_string()));
        }
        handle.set_rule(Some("script policy".to_string()));
        let ctx = SelectCtx {
            host: Some(dst.to_string()),
        };
        // a group that waits for its first round, or a name a resolver is slow
        // with, is still bound by the request's deadline and its stop signal
        let resolution = within(
            deadline,
            handle,
            crate::auto::resolve_ready(&registry, &PolicyRef::parse(name), &ctx),
        )
        .await?
        .map_err(|chain| {
            handle.set_policy_chain(chain);
            handle.finish(SessionOutcome::Failed(
                crate::auto::EVALUATION_FAILED.to_string(),
            ));
            HttpError::Policy(crate::auto::EVALUATION_FAILED.to_string())
        })?;
        handle.set_policy_chain(resolution.chain.clone());
        if let Some(note) = &resolution.note {
            handle.set_error(note.to_string());
        }
        resolved_way(&rt, &registry, dst, port, resolution, forwardable)
    } else {
        match within(
            deadline,
            handle,
            engine.route_session(&rt, &registry, handle, forwardable),
        )
        .await?
        {
            Ok(way) => way,
            Err(refused) => return Err(finish_refused(handle, refused)),
        }
    };
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        handle.finish(SessionOutcome::Failed("the request timed out".to_string()));
        return Err(HttpError::Timeout);
    }
    within(
        deadline,
        handle,
        engine.dial_route_with_timeout(handle, way, remaining),
    )
    .await?
    .map_err(|refused| finish_refused(handle, refused))
}

/// A plan of one attempt: the out-written policy (or the one a name resolved
/// to), with `[Host]`'s pinned address for a proxy-bound target and the
/// `smart` group's list of other members.
fn single_way(
    rt: &crate::runtime::Runtime,
    registry: &Arc<PolicyRegistry>,
    dst: HostName,
    port: u16,
    outbound: OutboundRef,
    is_proxy: bool,
    forwardable: bool,
) -> Way {
    let chain = vec!["policy-descriptor".to_string()];
    let terminal = if is_proxy {
        TerminalKind::Proxy
    } else {
        TerminalKind::Direct
    };
    pinned(
        Way {
            target: Target::new(dst, port),
            may_forward: forwardable,
            attempts: vec![Resolution {
                chain,
                outbound,
                terminal,
                note: None,
                pending: None,
                smart: None,
            }],
            book: registry.auto().smart.clone(),
        },
        rt,
        is_proxy,
        port,
    )
}

/// `single_way` for a name the registry resolved: the `smart` group's list
/// of other members goes with it, as `route_session` sends it.
fn resolved_way(
    rt: &crate::runtime::Runtime,
    registry: &Arc<PolicyRegistry>,
    dst: HostName,
    port: u16,
    resolution: Resolution,
    forwardable: bool,
) -> Way {
    let is_proxy = resolution.terminal == TerminalKind::Proxy;
    pinned(
        Way {
            target: Target::new(dst, port),
            may_forward: forwardable,
            attempts: crate::smart::attempts(registry, resolution),
            book: registry.auto().smart.clone(),
        },
        rt,
        is_proxy,
        port,
    )
}

/// A plan with `[Host]`'s pinned address for a proxy-bound target, the way
/// `route_session` pins it (FR-DNS-07).
fn pinned(mut way: Way, rt: &crate::runtime::Runtime, is_proxy: bool, port: u16) -> Way {
    if let Some(ip) = pin_local_host_for_proxy(rt, &way.target, is_proxy) {
        way.target = Target::new(HostName::Ip(ip), port);
        // a pinned address only reaches the proxy through a tunnel: in
        // absolute form the request URI carries the name
        way.may_forward = false;
    }
    way
}

/// The record of a refused dial, finished the way `route_session`'s callers
/// finish it, and the fixed words the script gets.
fn finish_refused(handle: &Arc<SessionHandle>, refused: Refused) -> HttpError {
    match refused {
        Refused::Reject(kind) => {
            handle.finish(SessionOutcome::Rejected(kind));
            HttpError::Policy("rejected".to_string())
        }
        Refused::Fail { kind, message } => {
            handle.finish(SessionOutcome::Failed(message));
            match kind {
                rurge_inbound::FailKind::Timeout => HttpError::Timeout,
                rurge_inbound::FailKind::Dns => {
                    HttpError::Network("the name lookup failed".to_string())
                }
                _ => HttpError::Network("the connection failed".to_string()),
            }
        }
    }
}

/// One hop's session: internal, no process, no device, the URL without its
/// userinfo (design 7.7).
fn new_hop_handle(
    engine: &Arc<Engine>,
    url: &Url,
    method: HttpMethod,
    headers: &[(String, Vec<u8>)],
    explicit_headers: bool,
    caller: &ScriptCaller,
) -> Arc<SessionHandle> {
    let host = url.host_str().unwrap_or_default();
    let host_name = HostName::parse(host);
    let https = url.scheme() == "https";
    let mut session = SessionInfo::tcp(host_name.clone(), url.port_or_known_default().unwrap_or(0));
    session.listener = ListenerKind::Internal;
    session.in_port = 0;
    session.local = None;
    session.transport = Transport::Tcp;
    session.protocol = Some(if https {
        ProtocolKind::Https
    } else {
        ProtocolKind::Http
    });
    // an IP literal is verified as one and sends no SNI
    session.sni = (https && host_name.as_ip().is_none()).then(|| host.to_string());
    session.http_host = Some(authority_of(url, explicit_host(headers)));
    session.user_agent = caller_user_agent(headers, explicit_headers);
    session.url = Some(url.as_str().to_string());
    session.process = None;
    session.device = None;
    let handle = engine.new_handle(session);
    handle.set_method(method.as_str());
    handle.add_note(script_note(caller));
    handle
}

/// What a record says of the script that made the request: its name when it
/// has one, `script` otherwise (`the phase 5 / M4a plan's N1`).
fn script_note(caller: &ScriptCaller) -> String {
    if !caller.name.is_empty() && rurge_config::policy::is_name(&caller.name) {
        format!("script: {}", caller.name)
    } else {
        "script".to_string()
    }
}

fn explicit_host(headers: &[(String, Vec<u8>)]) -> Option<&str> {
    headers.iter().find_map(|(name, value)| {
        if name.eq_ignore_ascii_case("host") {
            std::str::from_utf8(value).ok()
        } else {
            None
        }
    })
}

/// What a record says of a user agent: the caller's own, or the default one
/// the request goes out with (design 7.1).
fn caller_user_agent(headers: &[(String, Vec<u8>)], explicit_headers: bool) -> Option<String> {
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("user-agent") {
            return std::str::from_utf8(value).ok().map(str::to_string);
        }
    }
    (!explicit_headers).then(default_user_agent)
}

fn default_user_agent() -> String {
    format!("rurge/{}", env!("CARGO_PKG_VERSION"))
}

/// The authority a request names: the caller's `Host` when it wrote one, else
/// the URL's, with the default port left out (RFC 9110 §7.2).
fn authority_of(url: &Url, explicit: Option<&str>) -> String {
    if let Some(host) = explicit {
        return host.to_string();
    }
    match (url.host_str(), url.port_or_known_default()) {
        (Some(host), Some(port)) => {
            if Some(port) == url.port() {
                format!("{host}:{port}")
            } else {
                host.to_string()
            }
        }
        (Some(host), None) => host.to_string(),
        _ => String::new(),
    }
}

/// Finishes the hop's session when the hop ends without doing it: a dropped
/// future, a cancelled token, a return that forgot it (design 7.7).
struct FinishGuard {
    handle: Arc<SessionHandle>,
}

impl FinishGuard {
    fn new(handle: Arc<SessionHandle>) -> FinishGuard {
        FinishGuard { handle }
    }
}

impl Drop for FinishGuard {
    fn drop(&mut self) {
        if !self.handle.is_finished() {
            self.handle
                .finish(SessionOutcome::Failed("cancelled".to_string()));
        }
    }
}

/// One hop: the connection up to the answer's body, and what the answer says
/// of the next one (design 7.6).
#[allow(clippy::too_many_arguments)]
async fn hop_once(
    stream: BoxedStream,
    forward: Option<Vec<(String, String)>>,
    engine: &Arc<Engine>,
    caller: &ScriptCaller,
    request: &HttpRequest,
    handle: &Arc<SessionHandle>,
    method: HttpMethod,
    body: &HttpBody,
    headers: &[(String, Vec<u8>)],
    explicit_headers: bool,
    url: &Url,
    basic: Option<HeaderValue>,
    deadline: Instant,
    hop: usize,
    body_limit: usize,
) -> Result<Hop, HttpError> {
    let https = url.scheme() == "https";
    let counted = rurge_inbound::Counting::new(stream, handle.clone());
    // TLS first, so that ALPN decides the version of the request (design 7.6)
    let (io, h2): (BoxedStream, bool) = if https {
        let shared = engine.shared();
        let roots = match &shared.roots {
            Some(roots) => roots.clone(),
            None => shared
                .http_client_roots
                .get_or_init(rurge_net::tls::union_root_store)
                .clone(),
        };
        let config = rurge_proto::transport::tls::origin_client_config(
            roots,
            request.insecure,
            &[b"h2", b"http/1.1"],
        )
        .map_err(|_| {
            handle.finish(SessionOutcome::Failed(
                "the origin's TLS cannot be set up".to_string(),
            ));
            HttpError::Network("the origin's TLS cannot be set up".to_string())
        })?;
        let name = server_name(url)?;
        let connector = tokio_rustls::TlsConnector::from(config);
        let tls = within(deadline, handle, connector.connect(name, counted))
            .await?
            .map_err(|_| {
                handle.finish(SessionOutcome::Failed(
                    "the TLS handshake failed".to_string(),
                ));
                HttpError::Network("the TLS handshake failed".to_string())
            })?;
        let h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2");
        (Box::new(tls), h2)
    } else {
        (Box::new(counted), false)
    };
    let (mut sender, _driver) = if h2 {
        let (sender, conn) = within(
            deadline,
            handle,
            hyper::client::conn::http2::Builder::new(TokioExecutor::new())
                .handshake(TokioIo::new(io)),
        )
        .await?
        .map_err(|_| {
            handle.finish(SessionOutcome::Failed("the handshake failed".to_string()));
            HttpError::Network("the handshake failed".to_string())
        })?;
        (
            Sender::Http2(sender),
            tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
                let _ = conn.await;
            })),
        )
    } else {
        let (sender, conn) = within(
            deadline,
            handle,
            hyper::client::conn::http1::Builder::new()
                .preserve_header_case(true)
                .handshake(TokioIo::new(io)),
        )
        .await?
        .map_err(|_| {
            handle.finish(SessionOutcome::Failed("the handshake failed".to_string()));
            HttpError::Network("the handshake failed".to_string())
        })?;
        (
            Sender::Http1(sender),
            tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
                let _ = conn.await;
            })),
        )
    };
    // what the jar of this script has for this origin, before the request
    let jar_cookie = if request.auto_cookie {
        engine
            .shared()
            .script_cookies
            .header_for_now(&caller.name, url)
    } else {
        None
    };
    let built = build_request(
        forward.as_deref(),
        h2,
        method,
        body,
        headers,
        explicit_headers,
        url,
        basic,
        jar_cookie.as_deref(),
    )?;
    handle.add_request_body(built.body_len as u64);
    let (status, answer_headers, trailers, answer_body) =
        exchange(&mut sender, built, handle, deadline, body_limit, method).await?;
    // the cookies of this hop are kept before the next one is decided, so a
    // redirect leaves with them (design 7.6)
    if request.auto_cookie {
        let set: Vec<&[u8]> = answer_headers
            .iter()
            .filter(|(name, _)| name == "set-cookie")
            .map(|(_, value)| value.as_slice())
            .collect();
        if !set.is_empty() {
            engine
                .shared()
                .script_cookies
                .store_from_headers_now(&caller.name, url, &set);
        }
    }
    if request.auto_redirect
        && matches!(status, 301 | 302 | 303 | 307 | 308)
        && let Some(location) = answer_headers
            .iter()
            .find(|(name, _)| name == "location")
            .map(|(_, value)| String::from_utf8_lossy(value).into_owned())
    {
        let next = url.join(&location).map_err(|_| {
            handle.finish(SessionOutcome::Failed("invalid redirect URL".to_string()));
            HttpError::InvalidUrl
        })?;
        if !matches!(next.scheme(), "http" | "https") || next.host().is_none() {
            handle.finish(SessionOutcome::Failed("invalid redirect URL".to_string()));
            return Err(HttpError::InvalidUrl);
        }
        if hop == HTTP_MAX_REDIRECTS {
            handle.finish(SessionOutcome::Failed("too many redirects".to_string()));
            return Err(HttpError::TooManyRedirects);
        }
        handle.finish(SessionOutcome::Completed);
        return Ok(Hop::Redirect { next, status });
    }
    handle.finish(SessionOutcome::Completed);
    Ok(Hop::Answer(HttpResponse {
        status,
        headers: answer_headers,
        trailers,
        body: answer_body,
    }))
}

/// The name an origin's certificate is verified as: an IP literal as itself
/// (no SNI), a name as the ASCII `url` already made of it (design 7.6).
fn server_name(url: &Url) -> Result<rustls::pki_types::ServerName<'static>, HttpError> {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => Ok(rustls::pki_types::ServerName::IpAddress(ip.into())),
        Some(url::Host::Ipv6(ip)) => Ok(rustls::pki_types::ServerName::IpAddress(ip.into())),
        Some(url::Host::Domain(name)) => rustls::pki_types::ServerName::try_from(name.to_string())
            .map_err(|_| HttpError::InvalidUrl),
        None => Err(HttpError::InvalidUrl),
    }
}

/// Runs one step of the hop, bounded by the request's deadline and raced
/// against the engine's stop signal (design 7.6).
async fn within<F: std::future::Future>(
    deadline: Instant,
    handle: &Arc<SessionHandle>,
    step: F,
) -> Result<F::Output, HttpError> {
    if handle.token().is_cancelled() {
        return Err(HttpError::Cancelled);
    }
    tokio::select! {
        done = step => Ok(done),
        _ = tokio::time::sleep_until(deadline) => {
            // the record says what ran out of time, not that it was dropped
            handle.finish(SessionOutcome::Failed("the request timed out".to_string()));
            Err(HttpError::Timeout)
        }
        _ = handle.token().cancelled() => {
            handle.finish(SessionOutcome::Failed("cancelled".to_string()));
            Err(HttpError::Cancelled)
        }
    }
}

/// What sends one hop's request: hyper's HTTP/1.1 client, and — for a `https`
/// answer that negotiated it — its HTTP/2 client (design 7.6).
enum Sender {
    Http1(hyper::client::conn::http1::SendRequest<Full<bytes::Bytes>>),
    Http2(hyper::client::conn::http2::SendRequest<Full<bytes::Bytes>>),
}

impl Sender {
    async fn send(
        &mut self,
        request: Request<Full<bytes::Bytes>>,
    ) -> Result<http::Response<hyper::body::Incoming>, HttpError> {
        match self {
            Sender::Http1(sender) => sender.send_request(request).await,
            Sender::Http2(sender) => sender.send_request(request).await,
        }
        .map_err(|_| HttpError::Network("the request failed".to_string()))
    }
}

/// The `hyper` request of one hop (design 7.1, 7.5, 7.6): the caller's own
/// table when it wrote one, the defaults of the manual when it did not.
struct Built {
    request: Request<Full<bytes::Bytes>>,
    body_len: usize,
}

/// Headers a request may not carry, whatever the caller wrote (design 7.1):
/// hyper frames the body again, and a connection's own headers belong to the
/// connection. `te` stays — a gRPC peer asks for trailers with it.
const HOP_BY_HOP: [&str; 6] = [
    "transfer-encoding",
    "content-length",
    "connection",
    "keep-alive",
    "proxy-connection",
    "upgrade",
];

/// Builds the request this hop sends: the target in the form the connection
/// takes it in, the caller's headers with the framing ones taken out, and the
/// defaults of the manual where the caller wrote none (design 7.1).
#[allow(clippy::too_many_arguments)]
fn build_request(
    forward: Option<&[(String, String)]>,
    h2: bool,
    method: HttpMethod,
    body: &HttpBody,
    headers: &[(String, Vec<u8>)],
    explicit_headers: bool,
    url: &Url,
    basic: Option<HeaderValue>,
    jar_cookie: Option<&str>,
) -> Result<Built, HttpError> {
    let (body_bytes, json) = match body {
        HttpBody::Empty => (Vec::new(), false),
        HttpBody::Bytes(bytes) => (bytes.clone(), false),
        HttpBody::Json(bytes) => (bytes.clone(), true),
    };
    let path = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_string(),
    };
    let has = |name: &str| {
        headers
            .iter()
            .any(|(written, _)| written.eq_ignore_ascii_case(name))
    };
    // the authority this request names: the caller's `Host`, else the URL's
    // (RFC 9110 §7.2)
    let explicit = explicit_host(headers);
    let authority = authority_of(url, explicit);
    let target = if h2 {
        // HTTP/2 carries the authority in the URI, and no `Host` field
        // (RFC 9113 §8.3.1)
        if explicit.is_some() && authority.parse::<http::uri::Authority>().is_err() {
            return Err(HttpError::InvalidHeader);
        }
        format!("https://{authority}{path}")
    } else {
        match forward {
            // a plain request to an HTTP proxy goes in absolute form
            Some(_) => url.as_str().to_string(),
            None => path,
        }
    };
    let mut request = Request::builder()
        .method(method.as_str())
        .uri(target)
        .body(Full::new(bytes::Bytes::from(body_bytes.clone())))
        .map_err(|_| HttpError::InvalidHeader)?;
    let head = request.headers_mut();
    if !h2
        && !has("host")
        && let Ok(value) = HeaderValue::from_str(&authority)
    {
        head.append(http::header::HOST, value);
    }
    for (name, value) in headers {
        if HOP_BY_HOP.iter().any(|hop| name.eq_ignore_ascii_case(hop)) {
            continue;
        }
        // the caller's own `Cookie` fields are read by the merge below, so
        // exactly one field goes out (design 7.5)
        if jar_cookie.is_some() && name.eq_ignore_ascii_case("cookie") {
            continue;
        }
        // HTTP/2 takes `te: trailers` and nothing else of it; it carries no
        // `Host` (`phase 4 M2 design 10.3`)
        if h2 {
            if name.eq_ignore_ascii_case("host") || name.eq_ignore_ascii_case("content-length") {
                continue;
            }
            // RFC 9113 §8.2.2: `te` may be exactly `trailers`
            if name.eq_ignore_ascii_case("te") {
                if asks_for_trailers(value) {
                    head.append(http::header::TE, HeaderValue::from_static("trailers"));
                }
                continue;
            }
        }
        let Ok(name) = HeaderName::from_bytes(name.as_bytes()) else {
            continue;
        };
        let Ok(value) = HeaderValue::from_bytes(value) else {
            continue;
        };
        head.append(name, value);
    }
    // `headers: Some(..)` replaces every default: only the protocol's own
    // fields are added then (design 7.1)
    if !explicit_headers {
        head.append(
            http::header::USER_AGENT,
            HeaderValue::from_str(&default_user_agent()).expect("a user agent"),
        );
    }
    // a JSON body says so, unless the caller said it itself (design 7.1)
    if json && !has("content-type") {
        head.append(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
    }
    // what a URL's own user name and password go as (design 7.3)
    if let Some(value) = basic
        && !has("authorization")
    {
        head.append(http::header::AUTHORIZATION, value);
    }
    // the cookies of the jar, ahead of the caller's own — which the loop
    // above left out, so that one field goes out and none twice (design 7.5)
    if let Some(jar) = jar_cookie {
        let manual = explicit_cookie(headers);
        let named: Vec<&str> = manual
            .as_deref()
            .map(|manual| {
                manual
                    .split(';')
                    .filter_map(|pair| pair.split('=').next())
                    .map(str::trim)
                    .collect()
            })
            .unwrap_or_default();
        let from_jar: Vec<&str> = jar
            .split(';')
            .filter(|pair| {
                let name = pair.split('=').next().unwrap_or_default().trim();
                !named.contains(&name)
            })
            .collect();
        let mut joined = from_jar.join("; ");
        if let Some(manual) = &manual {
            if !joined.is_empty() {
                joined.push_str("; ");
            }
            joined.push_str(manual);
        }
        if !joined.is_empty()
            && let Ok(value) = HeaderValue::from_str(&joined)
        {
            head.append(http::header::COOKIE, value);
        }
    }
    // the proxy's own headers, when the dial went through one in absolute
    // form (design 7.6)
    if let Some(proxy_headers) = forward {
        for (name, value) in proxy_headers {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                head.append(name, value);
            }
        }
    }
    Ok(Built {
        request,
        body_len: body_bytes.len(),
    })
}

/// Every `Cookie` field the caller wrote, joined the way one field spells
/// several pairs (design 7.5).
fn explicit_cookie(headers: &[(String, Vec<u8>)]) -> Option<String> {
    let fields: Vec<&str> = headers
        .iter()
        .filter_map(|(name, value)| {
            if name.eq_ignore_ascii_case("cookie") {
                std::str::from_utf8(value).ok()
            } else {
                None
            }
        })
        .collect();
    (!fields.is_empty()).then(|| fields.join("; "))
}

/// Whether a `TE` field asks for trailers, in any case (RFC 9110 §10.1.4).
fn asks_for_trailers(value: &[u8]) -> bool {
    String::from_utf8_lossy(value)
        .split(',')
        .any(|item| item.trim().eq_ignore_ascii_case("trailers"))
}

/// Sends the request on `sender` and reads the answer: the status and the
/// headers up front, the body to its end within `body_limit`, the trailers it
/// ended with (design 7.1). Every step is bounded by the deadline and raced
/// against the stop signal.
async fn exchange(
    sender: &mut Sender,
    built: Built,
    handle: &Arc<SessionHandle>,
    deadline: Instant,
    body_limit: usize,
    method: HttpMethod,
) -> Result<
    (
        u16,
        Vec<(String, Vec<u8>)>,
        Option<Vec<(String, Vec<u8>)>>,
        Vec<u8>,
    ),
    HttpError,
> {
    let response = within(deadline, handle, sender.send(built.request))
        .await?
        .inspect_err(|_| {
            handle.finish(SessionOutcome::Failed("the request failed".to_string()));
        })?;
    let status = response.status().as_u16();
    // the status is known before the body is read: a body cut short leaves it
    // in the record (design 7.7)
    handle.set_status(status);
    let mut headers = Vec::new();
    for (name, value) in response.headers() {
        headers.push((name.as_str().to_string(), value.as_bytes().to_vec()));
    }
    let mut body = Vec::new();
    let mut trailers: Option<Vec<(String, Vec<u8>)>> = None;
    // a HEAD, a 204 and a 304 have no body to read (design 7.6)
    let bodyless = method == HttpMethod::Head || matches!(status, 204 | 304);
    let mut incoming = response.into_body();
    if bodyless {
        return Ok((status, headers, trailers, body));
    }
    if incoming.size_hint().lower() > body_limit as u64 {
        handle.finish(SessionOutcome::Failed(
            "the answer's body is too large".to_string(),
        ));
        return Err(HttpError::ResponseBodyTooLarge);
    }
    loop {
        let frame = within(deadline, handle, incoming.frame()).await?;
        let frame = match frame {
            Some(Ok(frame)) => frame,
            Some(Err(_)) => {
                handle.finish(SessionOutcome::Failed(
                    "the answer could not be read".to_string(),
                ));
                return Err(HttpError::Network(
                    "the answer could not be read".to_string(),
                ));
            }
            None => break,
        };
        match frame.into_data() {
            Ok(data) => {
                if body.len() + data.len() > body_limit {
                    handle.finish(SessionOutcome::Failed(
                        "the answer's body is too large".to_string(),
                    ));
                    return Err(HttpError::ResponseBodyTooLarge);
                }
                body.extend_from_slice(&data);
                handle.add_response_body(data.len() as u64);
            }
            // not a data frame: the trailer section, when it has one
            Err(frame) => {
                if let Ok(found_trailers) = frame.into_trailers() {
                    let mut found = Vec::new();
                    for (name, value) in &found_trailers {
                        found.push((name.as_str().to_string(), value.as_bytes().to_vec()));
                    }
                    if !found.is_empty() {
                        trailers = Some(found);
                    }
                }
            }
        }
    }
    Ok((status, headers, trailers, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observe::RecordStatus;
    use crate::script_host::refusals::m5;
    use crate::script_host::testing::LogCapture;
    use crate::script_host::testing::{
        caller, engine_of, http_proxy, origin, profile, raw_origin, reply, reply_with_trailers,
        socks5_proxy,
    };
    use rurge_config::Reach;
    use rurge_script::host::{HTTP_BODY_MAX, HttpRunBudget};
    use std::time::Duration;

    fn get(url: String) -> HttpRequest {
        HttpRequest::new(HttpMethod::Get, url)
    }

    fn budget() -> HttpRunBudget {
        HttpRunBudget::new()
    }

    /// `policy-descriptor` with `direct`, `reject` and the two proxy kinds a
    /// script may write: each reaches its own target through rurge's dial of
    /// that protocol (design 7.4).
    #[tokio::test]
    async fn policy_descriptor_direct_reject_and_fake_http_and_socks5_proxies() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let origin = origin(|_| reply(200, &[], b"ok")).await;
        let proxy = http_proxy().await;
        let socks = socks5_proxy().await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let url = format!("http://127.0.0.1:{}/a?b=1", origin.addr.port());

        // DIRECT: rurge's own socket to the origin
        let mut request = get(url.clone());
        request.policy_descriptor = Some("direct".to_string());
        let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("the direct answer");
        assert_eq!(answer.status, 200);
        assert_eq!(answer.body, b"ok");
        assert_eq!(origin.seen.lock().unwrap()[0].target, "/a?b=1");

        // REJECT: a refusal, recorded as one
        let mut request = get(url.clone());
        request.policy_descriptor = Some("reject".to_string());
        let error = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect_err("a refusal");
        assert_eq!(error, HttpError::Policy("rejected".to_string()));
        let record = &engine.request_log().recent(1)[0];
        assert_eq!(record.status, RecordStatus::Rejected("REJECT".to_string()));

        // an HTTP proxy of the descriptor: the target goes in absolute form
        let mut request = get(url.clone());
        request.policy_descriptor = Some(format!("http, 127.0.0.1, {}", proxy.addr.port()));
        let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("the answer through an HTTP proxy");
        assert_eq!(
            (answer.status, answer.body.as_slice()),
            (200, b"ok".as_slice())
        );
        let asked = proxy.seen.lock().unwrap().clone();
        assert!(
            asked
                .iter()
                .any(|target| target.starts_with("http://127.0.0.1:")),
            "{asked:?}"
        );
        let record = &engine.request_log().recent(1)[0];
        assert_eq!(record.policy, ["policy-descriptor".to_string()]);
        assert_eq!(record.rule.as_deref(), Some("script policy-descriptor"));

        // a SOCKS5 proxy of the descriptor: `CONNECT` to the target
        let mut request = get(url.clone());
        request.policy_descriptor = Some(format!("socks5, 127.0.0.1, {}", socks.addr.port()));
        let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("the answer through a SOCKS5 proxy");
        assert_eq!(
            (answer.status, answer.body.as_slice()),
            (200, b"ok".as_slice())
        );
        let asked = socks.seen.lock().unwrap().clone();
        assert_eq!(asked, [format!("127.0.0.1:{}", origin.addr.port())]);
    }

    /// The user's own script may chain its descriptor through a relay the
    /// profile defines: the live `PolicyRegistry` resolves the group, and the
    /// dial reaches the origin through the two proxies (design 7.4).
    #[tokio::test]
    async fn policy_descriptor_allows_anywhere_underlying_proxy_via_live_registry() {
        let dir = tempfile::tempdir().unwrap();
        let inner = http_proxy().await;
        let outer = http_proxy().await;
        let origin = origin(|_| reply(200, &[], b"ok")).await;
        // the descriptor's own server is `outer`; reaching it goes through
        // the group `G`, whose member `P` is `inner`
        let text = profile(
            "",
            &format!("P = http, 127.0.0.1, {}", inner.addr.port()),
            "G = select, P",
            "FINAL,DIRECT",
        );
        let engine = engine_of(dir.path(), &text, Default::default()).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let url = format!("http://127.0.0.1:{}/", origin.addr.port());
        let mut request = get(url);
        request.policy_descriptor = Some(format!(
            "http, 127.0.0.1, {}, underlying-proxy = G",
            outer.addr.port()
        ));
        let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("the answer through the chain");
        assert_eq!(
            (answer.status, answer.body.as_slice()),
            (200, b"ok".as_slice())
        );
        // the chain went inside first: `inner` was asked for `outer`'s
        // address, and `outer` for the origin
        let asked_inner = inner.seen.lock().unwrap().clone();
        assert_eq!(asked_inner, [format!("127.0.0.1:{}", outer.addr.port())]);
        let asked_outer = outer.seen.lock().unwrap().clone();
        assert!(
            asked_outer
                .iter()
                .any(|target| target.starts_with("http://127.0.0.1:")),
            "{asked_outer:?}"
        );
        let record = &engine.request_log().recent(1)[0];
        assert_eq!(record.policy, ["policy-descriptor".to_string()]);
    }

    /// A `strict` managed profile that is suspended refuses every route,
    /// `policy-descriptor: direct` included (design 7.4).
    #[tokio::test]
    async fn strict_suspended_profile_blocks_all_three_http_client_routes() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let origin = origin(|_| reply(200, &[], b"ok")).await;
        engine.suspend(Some("the managed profile is out of date".to_string()));
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let url = format!("http://127.0.0.1:{}/", origin.addr.port());

        let mut written = get(url.clone());
        written.policy_descriptor = Some("direct".to_string());
        let mut named = get(url.clone());
        named.policy = Some("DIRECT".to_string());
        for request in [written, named, get(url)] {
            let error = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
                .await
                .expect_err("a refusal");
            assert_eq!(error, HttpError::Suspended);
        }
        assert!(
            origin.seen.lock().unwrap().is_empty(),
            "nothing was dialled"
        );
        let records = engine.request_log().recent(3);
        assert_eq!(records.len(), 3);
        for record in records {
            assert_eq!(record.status, RecordStatus::Failed);
        }
    }

    /// `policy`: a name the registry knows is resolved and dialled; a name it
    /// does not is refused in fixed words and its record fails (design 7.4,
    /// M5).
    #[tokio::test]
    async fn explicit_policy_routes_known_and_rejects_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let proxy = http_proxy().await;
        let origin = origin(|_| reply(200, &[], b"ok")).await;
        let text = profile(
            "",
            &format!("P = http, 127.0.0.1, {}", proxy.addr.port()),
            "",
            "FINAL,DIRECT",
        );
        let engine = engine_of(dir.path(), &text, Default::default()).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let url = format!("http://127.0.0.1:{}/", origin.addr.port());

        let mut request = get(url.clone());
        request.policy = Some("P".to_string());
        let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("the answer through the named policy");
        assert_eq!(
            (answer.status, answer.body.as_slice()),
            (200, b"ok".as_slice())
        );
        let record = &engine.request_log().recent(1)[0];
        assert_eq!(record.rule.as_deref(), Some("script policy"));
        assert_eq!(record.policy, ["P".to_string()]);

        let mut request = get(url);
        request.policy = Some("Gone".to_string());
        let error = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect_err("a refusal");
        assert_eq!(error, m5());
        assert_eq!(error.to_string(), "unknown policy");
        let record = &engine.request_log().recent(1)[0];
        assert_eq!(record.status, RecordStatus::Failed);
        assert_eq!(record.error.as_deref(), Some("unknown policy"));
    }

    /// Neither a written out policy nor a name: the profile's rules choose,
    /// and the record says which rule did. The request runs inside the marker
    /// that keeps a `SCRIPT` rule off it (design 7.4).
    #[tokio::test]
    async fn rule_routing_follows_rules_and_sets_in_script_http_task_local() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "IP-CIDR,127.0.0.1/32,DIRECT\nFINAL,REJECT"),
            Default::default(),
        )
        .await;
        let origin = origin(|_| reply(200, &[], b"ok")).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        assert!(!crate::script_host::in_script_http(), "outside any request");
        let answer = execute(
            &engine,
            &mine,
            &run,
            get(format!("http://127.0.0.1:{}/", origin.addr.port())),
            HTTP_BODY_MAX,
        )
        .await
        .expect("the answer the rules chose");
        assert_eq!(answer.status, 200);
        let record = &engine.request_log().recent(1)[0];
        assert_eq!(record.rule.as_deref(), Some("IP-CIDR,127.0.0.1/32,DIRECT"));
        assert!(!crate::script_host::in_script_http(), "after the request");
        // the marker itself: the whole request runs in it, so what reads it
        // from inside sees it, and nothing else does
        crate::script_host::IN_SCRIPT_HTTP
            .scope(true, async {
                assert!(crate::script_host::in_script_http());
            })
            .await;
    }

    /// The seven methods of design 7.1 go out as they are written, and the
    /// answer comes back whole.
    #[tokio::test]
    async fn http_client_supports_all_seven_methods() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let origin = origin(|served| reply(200, &[], served.method.as_bytes())).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let url = format!("http://127.0.0.1:{}/m", origin.addr.port());
        for method in [
            HttpMethod::Get,
            HttpMethod::Post,
            HttpMethod::Put,
            HttpMethod::Delete,
            HttpMethod::Head,
            HttpMethod::Options,
            HttpMethod::Patch,
        ] {
            let answer = execute(
                &engine,
                &mine,
                &run,
                HttpRequest::new(method, url.clone()),
                HTTP_BODY_MAX,
            )
            .await
            .expect("an answer");
            assert_eq!(answer.status, 200, "{method:?}");
            if method == HttpMethod::Head {
                assert!(answer.body.is_empty(), "a HEAD has no body");
            } else {
                assert_eq!(answer.body, method.as_str().as_bytes(), "{method:?}");
            }
        }
        let seen = origin.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 7);
        assert_eq!(seen[0].method, "GET");
    }

    /// `headers: Some(..)` replaces every default — the user agent included;
    /// `None` sends the manual's default (`design 7.1`). A JSON body says so
    /// unless the caller said something else.
    #[tokio::test]
    async fn http_client_explicit_headers_overwrite_defaults_and_json_body_adds_content_type() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let origin = origin(|_| reply(200, &[], b"ok")).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let url = format!("http://127.0.0.1:{}/", origin.addr.port());

        execute(&engine, &mine, &run, get(url.clone()), HTTP_BODY_MAX)
            .await
            .expect("an answer");
        let seen = origin.seen.lock().unwrap()[0].clone();
        let default_agent = format!("rurge/{}", env!("CARGO_PKG_VERSION"));
        assert_eq!(seen.header("user-agent"), Some(default_agent.as_str()));

        let mut request = get(url.clone());
        request.headers = Some(vec![("x-a".to_string(), b"1".to_vec())]);
        execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("an answer");
        let seen = origin.seen.lock().unwrap()[1].clone();
        assert_eq!(seen.header("x-a"), Some("1"));
        assert_eq!(seen.header("user-agent"), None, "no default was added");

        let mut request = get(url.clone());
        request.body = HttpBody::Json(b"{\"a\":1}".to_vec());
        execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("an answer");
        let seen = origin.seen.lock().unwrap()[2].clone();
        assert_eq!(seen.header("content-type"), Some("application/json"));
        assert_eq!(seen.body, b"{\"a\":1}".to_vec());

        let mut request = get(url);
        request.body = HttpBody::Json(b"[1]".to_vec());
        request.headers = Some(vec![("content-type".to_string(), b"text/plain".to_vec())]);
        execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("an answer");
        let seen = origin.seen.lock().unwrap()[3].clone();
        assert_eq!(seen.header("content-type"), Some("text/plain"));
    }

    /// A header that is no header fails at once in fixed words; the framing
    /// and connection fields are the connection's, not the caller's, and go
    /// — except `TE: trailers`, which a gRPC peer needs (`design 7.1`).
    #[tokio::test]
    async fn http_client_rejects_invalid_headers_and_strips_hop_by_hop_while_keeping_te_trailers() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let origin = origin(|_| reply(200, &[], b"ok")).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let url = format!("http://127.0.0.1:{}/", origin.addr.port());
        for bad in [(":path", "/x"), ("x-a", "a\r\nb: c"), ("bad name", "v")] {
            let mut request = get(url.clone());
            request.headers = Some(vec![(bad.0.to_string(), bad.1.as_bytes().to_vec())]);
            let error = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
                .await
                .expect_err("a refusal");
            assert_eq!(error, HttpError::InvalidHeader, "{}", bad.0);
        }
        assert!(origin.seen.lock().unwrap().is_empty(), "nothing went out");

        let mut request = get(url);
        request.headers = Some(vec![
            ("connection".to_string(), b"close".to_vec()),
            ("transfer-encoding".to_string(), b"chunked".to_vec()),
            ("content-length".to_string(), b"3".to_vec()),
            ("keep-alive".to_string(), b"timeout=5".to_vec()),
            ("proxy-connection".to_string(), b"keep-alive".to_vec()),
            ("upgrade".to_string(), b"h2c".to_vec()),
            ("te".to_string(), b"trailers".to_vec()),
            ("x-kept".to_string(), b"1".to_vec()),
        ]);
        request.body = HttpBody::Bytes(b"abc".to_vec());
        execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("an answer");
        let seen = origin.seen.lock().unwrap()[0].clone();
        for gone in ["keep-alive", "proxy-connection", "upgrade"] {
            assert_eq!(seen.header(gone), None, "{gone}");
        }
        assert_eq!(seen.header("te"), Some("trailers"));
        assert_eq!(seen.header("x-kept"), Some("1"));
        assert_eq!(seen.body, b"abc".to_vec());
    }

    /// An explicit `Host` reaches the origin on HTTP/1.1 and, as
    /// `:authority`, on HTTP/2; a cross-origin redirect leaves it behind
    /// (`design 7.6`).
    #[tokio::test]
    async fn http_client_explicit_host_works_on_http1_and_http2_and_strips_on_cross_origin_redirect()
     {
        let dir = tempfile::tempdir().unwrap();
        let fixture = rurge_proto::testing::TlsFixture::new(&["127.0.0.1"]);
        let shared = crate::shared::EngineShared {
            roots: Some(fixture.roots()),
            ..Default::default()
        };
        let engine = engine_of(dir.path(), &profile("", "", "", "FINAL,DIRECT"), shared).await;
        let plain = origin(|_| reply(200, &[], b"plain")).await;
        let h2 =
            crate::script_host::testing::tls_origin(&fixture, &[b"h2"], |_| reply(200, &[], b"h2"))
                .await;
        let other = origin(|_| reply(200, &[], b"other")).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();

        let mut request = get(format!("http://127.0.0.1:{}/h", plain.addr.port()));
        request.headers = Some(vec![("host".to_string(), b"custom.test".to_vec())]);
        execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("an answer");
        assert_eq!(
            plain.seen.lock().unwrap()[0].header("host"),
            Some("custom.test")
        );

        let mut request = get(format!("https://127.0.0.1:{}/h2", h2.addr.port()));
        request.headers = Some(vec![("host".to_string(), b"custom.test".to_vec())]);
        let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("an answer");
        assert_eq!(answer.body, b"h2");
        let seen = h2.seen.lock().unwrap()[0].clone();
        assert!(
            seen.target.contains("custom.test"),
            "the authority went as it was given: {}",
            seen.target
        );
        assert_eq!(seen.header("host"), None, "h2 carries no `host`");

        // a redirect to another origin leaves the explicit `host` behind
        let after = other.addr.port();
        let location = format!("http://127.0.0.1:{after}/after");
        let redirect = origin(move |_| reply(302, &[("location", location.as_str())], b"")).await;
        let mut request = get(format!("http://127.0.0.1:{}/start", redirect.addr.port()));
        request.headers = Some(vec![("host".to_string(), b"custom.test".to_vec())]);
        let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("the answer of the other origin");
        assert_eq!(answer.body, b"other");
        let seen = other.seen.lock().unwrap()[0].clone();
        let new_authority = format!("127.0.0.1:{after}");
        assert_eq!(
            seen.header("host"),
            Some(new_authority.as_str()),
            "the new origin's own authority, not the old `Host`"
        );
    }

    /// `https` verifies the origin's chain against the engine's trust
    /// anchors; `insecure` skips the chain and the name but still handshakes
    /// (`design 7.6`).
    #[tokio::test]
    async fn http_client_https_verifies_ca_rejects_untrusted_and_allows_insecure() {
        let trusted = rurge_proto::testing::TlsFixture::new(&["127.0.0.1"]);
        let origin = crate::script_host::testing::tls_origin(&trusted, &[b"http/1.1"], |_| {
            reply(200, &[], b"secure")
        })
        .await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let url = format!("https://127.0.0.1:{}/", origin.addr.port());

        // the fixture's own CA: the chain and the name are verified
        let dir = tempfile::tempdir().unwrap();
        let shared = crate::shared::EngineShared {
            roots: Some(trusted.roots()),
            ..Default::default()
        };
        let engine = engine_of(dir.path(), &profile("", "", "", "FINAL,DIRECT"), shared).await;
        let answer = execute(&engine, &mine, &run, get(url.clone()), HTTP_BODY_MAX)
            .await
            .expect("a verified answer");
        assert_eq!(
            (answer.status, answer.body.as_slice()),
            (200, b"secure".as_slice())
        );

        // another CA: a self-signed chain is refused
        let other = rurge_proto::testing::TlsFixture::new(&["127.0.0.1"]);
        let dir = tempfile::tempdir().unwrap();
        let shared = crate::shared::EngineShared {
            roots: Some(other.roots()),
            ..Default::default()
        };
        let engine = engine_of(dir.path(), &profile("", "", "", "FINAL,DIRECT"), shared).await;
        let error = execute(&engine, &mine, &run, get(url.clone()), HTTP_BODY_MAX)
            .await
            .expect_err("a refusal");
        assert!(!error.to_string().contains("S3CR3T"), "{error}");
        let record = &engine.request_log().recent(1)[0];
        assert_eq!(record.status, RecordStatus::Failed);

        // `insecure`: no chain, no name, the handshake only
        let mut request = get(url);
        request.insecure = true;
        let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("an insecure answer");
        assert_eq!(
            (answer.status, answer.body.as_slice()),
            (200, b"secure".as_slice())
        );
    }

    /// A trailer section comes back on a chunked HTTP/1.1 answer and on
    /// HTTP/2; an answer without one has `None` (`design 7.1`, M4-D21).
    #[tokio::test]
    async fn http_client_collects_trailers_on_chunked_http1_and_http2() {
        let dir = tempfile::tempdir().unwrap();
        let plain =
            origin(|_| reply_with_trailers(200, &[], b"x", &[("grpc-status", "0")], true)).await;
        let fixture = rurge_proto::testing::TlsFixture::new(&["127.0.0.1"]);
        let shared = crate::shared::EngineShared {
            roots: Some(fixture.roots()),
            ..Default::default()
        };
        let engine = engine_of(dir.path(), &profile("", "", "", "FINAL,DIRECT"), shared).await;
        let h2 = crate::script_host::testing::tls_origin(&fixture, &[b"h2"], |_| {
            reply_with_trailers(200, &[], b"x", &[("grpc-status", "0")], false)
        })
        .await;
        let bare = origin(|_| reply(200, &[], b"x")).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();

        for url in [
            format!("http://127.0.0.1:{}/", plain.addr.port()),
            format!("https://127.0.0.1:{}/", h2.addr.port()),
        ] {
            // a peer that may answer with trailers says it takes them
            let mut request = get(url.clone());
            request.headers = Some(vec![("te".to_string(), b"trailers".to_vec())]);
            let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
                .await
                .expect("an answer");
            assert_eq!(answer.body, b"x", "{url}");
            assert_eq!(
                answer.trailers,
                Some(vec![("grpc-status".to_string(), b"0".to_vec())]),
                "{url}"
            );
        }
        let answer = execute(
            &engine,
            &mine,
            &run,
            get(format!("http://127.0.0.1:{}/", bare.addr.port())),
            HTTP_BODY_MAX,
        )
        .await
        .expect("an answer");
        assert_eq!(answer.trailers, None);
    }

    /// The five redirect statuses, relative locations, and what each does to
    /// the method and the body (`design 7.6`).
    #[tokio::test]
    async fn http_client_follows_301_302_303_307_308_and_relative_locations() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let origin = origin(|served| match served.target.as_str() {
            "/r301" => reply(301, &[("location", "/final")], b""),
            "/r302" => reply(302, &[("location", "/final")], b""),
            "/r303" => reply(303, &[("location", "/final")], b""),
            "/r307" => reply(307, &[("location", "/final")], b""),
            "/r308" => reply(308, &[("location", "/final")], b""),
            "/dir/start" => reply(302, &[("location", "final")], b""),
            "/dir/final" => reply(200, &[], b"dir"),
            _ => reply(200, &[], b"final"),
        })
        .await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let base = format!("http://127.0.0.1:{}", origin.addr.port());

        for path in ["/r301", "/r303"] {
            let mut request = HttpRequest::new(HttpMethod::Post, format!("{base}{path}"));
            request.body = HttpBody::Bytes(b"gone".to_vec());
            let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
                .await
                .expect("the final answer");
            assert_eq!(answer.body, b"final", "{path}");
            let seen = origin.seen.lock().unwrap().clone();
            let last = seen.last().unwrap();
            assert_eq!(last.method, "GET", "{path}");
            assert!(last.body.is_empty(), "{path}");
            assert_eq!(last.header("content-type"), None, "{path}");
        }
        for path in ["/r307", "/r308"] {
            let mut request = HttpRequest::new(HttpMethod::Post, format!("{base}{path}"));
            request.body = HttpBody::Bytes(b"kept".to_vec());
            let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
                .await
                .expect("the final answer");
            assert_eq!(answer.body, b"final", "{path}");
            let seen = origin.seen.lock().unwrap().clone();
            let last = seen.last().unwrap();
            assert_eq!(last.method, "POST", "{path}");
            assert_eq!(last.body, b"kept".to_vec(), "{path}");
        }
        // 302 for a POST becomes a GET
        let mut request = HttpRequest::new(HttpMethod::Post, format!("{base}/r302"));
        request.body = HttpBody::Bytes(b"gone".to_vec());
        execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("the final answer");
        assert_eq!(origin.seen.lock().unwrap().last().unwrap().method, "GET");

        // a relative location is resolved against the current path
        let answer = execute(
            &engine,
            &mine,
            &run,
            get(format!("{base}/dir/start")),
            HTTP_BODY_MAX,
        )
        .await
        .expect("the relative answer");
        assert_eq!(answer.body, b"dir");
    }

    /// A URL's user name and password go as `Basic`, and a cross-origin
    /// redirect leaves them, the caller's `Proxy-Authorization` and the
    /// `Cookie` behind (`design 7.3`, 7.6).
    #[tokio::test]
    async fn http_client_strips_auth_and_cookie_on_cross_origin_redirect_and_handles_url_basic_auth()
     {
        let dir = tempfile::tempdir().unwrap();
        let second = origin(|_| reply(200, &[], b"second")).await;
        let after = second.addr.port();
        let location = format!("http://127.0.0.1:{after}/after");
        let first = origin(move |_| reply(302, &[("location", location.as_str())], b"")).await;
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let mut request = get(format!(
            "http://user:S3CR3T@127.0.0.1:{}/start",
            first.addr.port()
        ));
        request.headers = Some(vec![
            (
                "proxy-authorization".to_string(),
                b"Basic cHJveHk=".to_vec(),
            ),
            ("cookie".to_string(), b"a=b".to_vec()),
        ]);
        let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("the second answer");
        assert_eq!(answer.body, b"second");
        let one = first.seen.lock().unwrap()[0].clone();
        let authorization = one.header("authorization").unwrap_or_default();
        assert!(
            authorization.starts_with("Basic ") && authorization != "Basic cHJveHk=",
            "{authorization}"
        );
        assert_eq!(one.header("cookie"), Some("a=b"));
        // the second origin is another origin: none of the three go there
        let two = second.seen.lock().unwrap()[0].clone();
        for gone in ["authorization", "proxy-authorization", "cookie"] {
            assert_eq!(two.header(gone), None, "{gone}");
        }
        // the record of the first hop says nothing of the user name
        let records = engine.request_log().recent(2);
        let first_hop = records
            .iter()
            .find(|record| record.status_code == Some(302))
            .expect("the first hop's record");
        assert!(
            !first_hop
                .url
                .as_deref()
                .unwrap_or_default()
                .contains("S3CR3T"),
            "{:?}",
            first_hop.url
        );
        assert!(
            !first_hop
                .url
                .as_deref()
                .unwrap_or_default()
                .contains("user@"),
            "{:?}",
            first_hop.url
        );
    }

    /// Eleven redirects in a row are too many, and `auto_redirect = false`
    /// hands the 302 back as it came (`design 7.6`).
    #[tokio::test]
    async fn http_client_redirect_limit_10_and_auto_redirect_false() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let origin = origin(|served| {
            let hop = served
                .target
                .trim_start_matches("/hop/")
                .parse::<u32>()
                .unwrap_or(0);
            if hop < 80 {
                let location = format!("/hop/{}", hop + 1);
                reply(302, &[("location", location.as_str())], b"")
            } else {
                reply(200, &[], b"end")
            }
        })
        .await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let url = format!("http://127.0.0.1:{}/hop/0", origin.addr.port());
        let error = execute(&engine, &mine, &run, get(url.clone()), HTTP_BODY_MAX)
            .await
            .expect_err("a refusal");
        assert_eq!(error, HttpError::TooManyRedirects);
        // the first hop and the ten that followed it were requested
        assert_eq!(origin.seen.lock().unwrap().len(), 11);

        let mut request = get(url);
        request.auto_redirect = false;
        let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("the redirect as it came");
        assert_eq!(answer.status, 302);
        assert!(
            answer.headers.iter().any(|(name, _)| name == "location"),
            "{:?}",
            answer.headers
        );
    }

    /// `auto_cookie` keeps a script's cookies across a redirect and sends
    /// them next time; `false` neither stores nor reads one (`design 7.5`).
    #[tokio::test]
    async fn http_client_auto_cookie_true_stores_across_redirects_and_false_bypasses_jar() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let origin = origin(|served| match served.target.as_str() {
            "/set" => reply(
                302,
                &[("location", "/check"), ("set-cookie", "k=v; Path=/")],
                b"",
            ),
            _ => reply(
                200,
                &[],
                served.header("cookie").unwrap_or("none").as_bytes(),
            ),
        })
        .await;
        let run = budget();
        let base = format!("http://127.0.0.1:{}", origin.addr.port());

        let mine = caller("mine", Reach::Anywhere);
        let answer = execute(
            &engine,
            &mine,
            &run,
            get(format!("{base}/set")),
            HTTP_BODY_MAX,
        )
        .await
        .expect("the redirect");
        assert_eq!(answer.body, b"k=v", "the cookie went on to the next hop");
        assert_eq!(engine.shared().script_cookies.len_for("mine"), 1);

        // a script that turned the jar off does not get it
        let other = caller("other", Reach::Anywhere);
        let mut request = get(format!("{base}/set"));
        request.auto_cookie = false;
        let answer = execute(&engine, &other, &run, request, HTTP_BODY_MAX)
            .await
            .expect("the redirect");
        assert_eq!(answer.body, b"none");
        assert_eq!(engine.shared().script_cookies.len_for("other"), 0);
        let mut request = get(format!("{base}/check"));
        request.auto_cookie = false;
        let answer = execute(&engine, &other, &run, request, HTTP_BODY_MAX)
            .await
            .expect("an answer");
        assert_eq!(answer.body, b"none");
        // while the jar of the first script still holds its own
        let answer = execute(
            &engine,
            &mine,
            &run,
            get(format!("{base}/check")),
            HTTP_BODY_MAX,
        )
        .await
        .expect("an answer");
        assert_eq!(answer.body, b"k=v");

        // a jar entry the caller does not override goes first, and the whole
        // thing is one `Cookie` field — the caller's own header is not sent a
        // second time (design 7.5)
        let merge = caller("merge", Reach::Anywhere);
        let seed = url::Url::parse(&format!("{base}/check")).unwrap();
        engine.shared().script_cookies.store_from_headers_now(
            "merge",
            &seed,
            &[b"a=1; Path=/", b"b=2; Path=/"],
        );
        let mut request = get(format!("{base}/check"));
        request.headers = Some(vec![("cookie".to_string(), b"b=override; c=3".to_vec())]);
        execute(&engine, &merge, &run, request, HTTP_BODY_MAX)
            .await
            .expect("an answer");
        let seen = origin.seen.lock().unwrap().last().unwrap().clone();
        let cookies: Vec<&str> = seen
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("cookie"))
            .map(|(_, value)| value.as_str())
            .collect();
        assert_eq!(
            cookies,
            ["a=1; b=override; c=3"],
            "exactly one merged field"
        );
    }

    /// A run's budget is spent, not queued: the request over the limit fails
    /// at once, and a permit comes back when its request ends (design 7.2).
    #[tokio::test]
    async fn http_client_budget_rejects_over_limit_and_recovers_after_completion() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let slow = raw_origin(Duration::from_millis(300), b"slow", true).await;
        let fast = origin(|_| reply(200, &[], b"fast")).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = HttpRunBudget::with_limit(2);
        let slow_url = format!("http://127.0.0.1:{}/", slow.addr.port());

        let one = {
            let engine = engine.clone();
            let mine = mine.clone();
            let run = run.clone();
            let url = slow_url.clone();
            tokio::spawn(
                async move { execute(&engine, &mine, &run, get(url), HTTP_BODY_MAX).await },
            )
        };
        let two = {
            let engine = engine.clone();
            let mine = mine.clone();
            let run = run.clone();
            let url = slow_url.clone();
            tokio::spawn(
                async move { execute(&engine, &mine, &run, get(url), HTTP_BODY_MAX).await },
            )
        };
        // both are on the wire before the third one asks
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while slow.seen.lock().unwrap().len() < 2 {
            assert!(tokio::time::Instant::now() < deadline, "two went out");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let third = execute(
            &engine,
            &mine,
            &run,
            get(format!("http://127.0.0.1:{}/", fast.addr.port())),
            HTTP_BODY_MAX,
        )
        .await
        .expect_err("a refusal");
        assert_eq!(third, HttpError::TooManyConcurrent);
        assert_eq!(run.available(), 0);

        assert!(one.await.unwrap().is_ok());
        assert!(two.await.unwrap().is_ok());
        assert_eq!(run.available(), 2);
        let answer = execute(
            &engine,
            &mine,
            &run,
            get(format!("http://127.0.0.1:{}/", fast.addr.port())),
            HTTP_BODY_MAX,
        )
        .await
        .expect("the answer after the budget came back");
        assert_eq!(answer.body, b"fast");
    }

    /// Both bodies have the same cap (design 7.2): a request body over it
    /// fails before anything is dialled, and an answer's — announced or
    /// streamed — is stopped as it grows.
    #[tokio::test]
    async fn http_client_enforces_request_and_response_body_limits() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let announced = raw_origin(Duration::ZERO, b"0123456789", true).await;
        let streamed = raw_origin(Duration::ZERO, b"0123456789", false).await;
        let fast = origin(|_| reply(200, &[], b"ok")).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let small = 4;

        let mut request = get(format!("http://127.0.0.1:{}/", fast.addr.port()));
        request.body = HttpBody::Bytes(b"12345".to_vec());
        let error = execute(&engine, &mine, &run, request, small)
            .await
            .expect_err("a refusal");
        assert_eq!(error, HttpError::RequestBodyTooLarge);
        assert!(fast.seen.lock().unwrap().is_empty(), "nothing was dialled");

        for origin in [&announced, &streamed] {
            let error = execute(
                &engine,
                &mine,
                &run,
                get(format!("http://127.0.0.1:{}/", origin.addr.port())),
                small,
            )
            .await
            .expect_err("a refusal");
            assert_eq!(error, HttpError::ResponseBodyTooLarge);
            let record = &engine.request_log().recent(1)[0];
            assert_eq!(record.status, RecordStatus::Failed);
            // the answer began: its status is in the record even though its
            // body was cut short (design 7.7)
            assert_eq!(record.status_code, Some(200));
        }

        // a body under the cap goes through, and what it weighs is counted
        let answer = execute(
            &engine,
            &mine,
            &run,
            get(format!("http://127.0.0.1:{}/", streamed.addr.port())),
            10,
        )
        .await
        .expect("an answer");
        assert_eq!(answer.body, b"0123456789");
        let record = &engine.request_log().recent(1)[0];
        assert_eq!(record.response_body_bytes, Some(10));
    }

    /// A request that runs out of time fails in fixed words, releases the
    /// permit and says so in its record (design 7.2, 7.6).
    #[tokio::test]
    async fn http_client_timeout_returns_timeout_error_and_releases_budget() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let slow = raw_origin(Duration::from_secs(5), b"late", true).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = HttpRunBudget::with_limit(1);
        let mut request = get(format!("http://127.0.0.1:{}/", slow.addr.port()));
        request.timeout = Duration::from_millis(100);
        let error = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect_err("a refusal");
        assert_eq!(error, HttpError::Timeout);
        assert_eq!(run.available(), 1, "the permit is back");
        let record = &engine.request_log().recent(1)[0];
        assert_eq!(record.status, RecordStatus::Failed);
        // what ran out of time says so, not that it was cancelled
        assert_eq!(record.error.as_deref(), Some("the request timed out"));
    }

    /// Dropping the future cancels the request: the permit comes back at
    /// once, the connection driver is aborted and the record ends as failed
    /// (design 7.6).
    #[tokio::test]
    async fn http_client_drop_cancels_in_flight_request_releases_budget_and_finishes_record() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let slow = raw_origin(Duration::from_secs(10), b"never", true).await;
        let fast = origin(|_| reply(200, &[], b"ok")).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = HttpRunBudget::with_limit(1);
        let mut request = get(format!("http://127.0.0.1:{}/", slow.addr.port()));
        request.timeout = Duration::from_secs(30);
        let mut pending = Box::pin(execute(&engine, &mine, &run, request, HTTP_BODY_MAX));
        tokio::select! {
            _ = &mut pending => panic!("the slow origin answered"),
            _ = tokio::time::sleep(Duration::from_millis(150)) => {}
        }
        // the request is on the wire, the permit is spent
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while slow.seen.lock().unwrap().is_empty() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the request went out"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(run.available(), 0);
        drop(pending);
        assert_eq!(run.available(), 1, "the permit is back at once");
        let record = &engine.request_log().recent(1)[0];
        assert_eq!(record.status, RecordStatus::Failed);
        assert_eq!(record.error.as_deref(), Some("cancelled"));
        // the budget works again
        let answer = execute(
            &engine,
            &mine,
            &run,
            get(format!("http://127.0.0.1:{}/", fast.addr.port())),
            HTTP_BODY_MAX,
        )
        .await
        .expect("an answer");
        assert_eq!(answer.body, b"ok");
    }

    /// Every hop has its own record: the internal listener, the method, the
    /// URL without its userinfo, the status, both body counts, the far end,
    /// the script's note and — from the second hop on — `redirect` (design
    /// 7.7, `the phase 5 / M4a plan's N1`, `N2`).
    #[tokio::test]
    async fn http_client_records_each_hop_with_internal_listener_notes_and_body_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let origin = origin(|served| {
            if served.target == "/start" {
                reply(302, &[("location", "/final")], b"go")
            } else {
                reply(200, &[], b"ok")
            }
        })
        .await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let mut request = HttpRequest::new(
            HttpMethod::Post,
            format!("http://user:S3CR3T@127.0.0.1:{}/start", origin.addr.port()),
        );
        request.body = HttpBody::Bytes(b"abc".to_vec());
        execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("the final answer");

        let records = engine.request_log().recent(2);
        assert_eq!(records.len(), 2, "one record for each hop");
        let last = &records[0];
        let first = &records[1];
        assert_eq!(last.status_code, Some(200));
        assert_eq!(last.method.as_deref(), Some("GET"));
        assert!(last.url.as_deref().unwrap_or_default().ends_with("/final"));
        assert_eq!(last.listener, rurge_config::session::ListenerKind::Internal);
        assert_eq!(last.listen_port, 0);
        assert_eq!(last.response_body_bytes, Some(2));
        assert_eq!(last.request_body_bytes, Some(0));
        assert_eq!(
            last.remote_addr,
            Some(std::net::SocketAddr::from((
                [127, 0, 0, 1],
                origin.addr.port()
            )))
        );
        assert_eq!(last.notes, ["script: mine", "redirect"]);

        assert_eq!(first.status_code, Some(302));
        assert_eq!(first.method.as_deref(), Some("POST"));
        assert_eq!(first.request_body_bytes, Some(3));
        assert_eq!(first.notes, ["script: mine"]);
        // no user name, no password: only the URL the origin was asked for
        assert!(
            !first.url.as_deref().unwrap_or_default().contains("S3CR3T"),
            "{:?}",
            first.url
        );
        assert_eq!(first.status, RecordStatus::Completed);
    }

    /// Nothing of a credential the script wrote reaches an error, a log line,
    /// a `Debug` or a record (design 11).
    #[tokio::test]
    async fn http_client_secrets_never_leak_in_errors_logs_debug_or_records() {
        let dir = tempfile::tempdir().unwrap();
        let proxy = http_proxy().await;
        let engine = engine_of(
            dir.path(),
            &profile("", "", "", "FINAL,DIRECT"),
            Default::default(),
        )
        .await;
        let origin = origin(|_| reply(200, &[], b"ok")).await;
        let mine = caller("mine", Reach::Anywhere);
        let run = budget();
        let log = LogCapture::start();
        let mut errors = Vec::new();
        let mut debugs = Vec::new();

        // a descriptor that is refused, and one that is not
        for descriptor in [
            "external, /tmp/S3CR3T".to_string(),
            format!("http, 127.0.0.1, {}, S3CR3T, S3CR3T", proxy.addr.port()),
        ] {
            let mut request = get(format!("http://127.0.0.1:{}/s", origin.addr.port()));
            request.policy_descriptor = Some(descriptor);
            debugs.push(format!("{request:?}"));
            match execute(&engine, &mine, &run, request, HTTP_BODY_MAX).await {
                Ok(answer) => debugs.push(format!("{answer:?}")),
                Err(error) => errors.push(error.to_string()),
            }
        }

        // a URL with a user name and a password, a header, a body and a
        // cookie
        let mut request = get(format!(
            "http://user:S3CR3T@127.0.0.1:{}/x?token=S3CR3T",
            origin.addr.port()
        ));
        request.headers = Some(vec![
            ("x-token".to_string(), b"S3CR3T".to_vec()),
            ("cookie".to_string(), b"c=S3CR3T".to_vec()),
        ]);
        request.body = HttpBody::Bytes(b"S3CR3T".to_vec());
        debugs.push(format!("{request:?}"));
        let answer = execute(&engine, &mine, &run, request, HTTP_BODY_MAX)
            .await
            .expect("an answer");
        debugs.push(format!("{answer:?}"));

        let said = log.lines();
        let mut all: Vec<String> = said.clone();
        all.extend(errors);
        all.extend(debugs);
        let records = engine.request_log().recent(8);
        for record in &records {
            // the URL is the one the origin was asked for, path and query
            // included: it is checked apart, for the user name only
            let mut without_url = record.clone();
            without_url.url = None;
            all.push(format!("{without_url:?}"));
            all.push(record.error.clone().unwrap_or_default());
        }
        for text in &all {
            assert!(!text.contains("S3CR3T"), "{text}");
        }
        // The record keeps the URL the origin was asked for — path and query
        // included, as every request of the proxy's own log does (design 7.7)
        // — and never its user name. Where a token sits in the query, the
        // record is the one place it stays.
        for record in &records {
            let url = record.url.as_deref().unwrap_or_default();
            assert!(
                !url.contains("S3CR3T@") && !url.contains("user@"),
                "the userinfo was stripped: {url}"
            );
        }
        // the origin was asked for the path and the query, but not with the
        // user name
        let seen = origin.seen.lock().unwrap().clone();
        assert!(seen.iter().any(|served| served.target == "/x?token=S3CR3T"));
        assert_eq!(
            seen.last().and_then(|served| served.header("x-token")),
            Some("S3CR3T")
        );
    }
}
