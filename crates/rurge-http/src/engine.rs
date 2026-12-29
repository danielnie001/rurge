//! The HTTP/1.1 service of one client connection (`phase 4 M1 design 8`): one
//! hyper server per connection, one request at a time on HTTP/1.1, each with
//! its own session handle, its own route and its own share of the upstream
//! connections the connection keeps between its requests (`super::pool`).
//!
//! The engine stays outside this crate: which policy a request takes, how its
//! outbound connection is made and how an upgraded exchange is relayed are
//! asked through `Upstreams`. So this module never rules, never dials and
//! never opens a socket of its own; what it does own is the framing — the
//! request line and `Host` of a request that goes to an origin or to an HTTP
//! proxy, the hop-by-hop headers both ways, the idle timeouts and the guard
//! that ends a request's record whatever becomes of its future.

use super::exec::Exec;
use super::headers::{self, Keep};
use super::mitm::OriginTls;
use super::pool::{Meter, Metered, Pool, Reusable};
use super::rewrite::{
    Ahead, Buffer, HostChange, MapRule, MapSource, NewUrl, REQUEST, RESPONSE, ReadAhead, Rewrite,
    Undo, UrlOutcome, candidates, layers, read_ahead, redirect, request_buffer, response_buffer,
    retarget_path, retarget_request, undo, write_back_host,
};
use super::scripts::{
    self, HttpScripting, Reply, RequestAnswer, RequestInput, ResponseAnswer, ResponseInput,
};
use super::version::{Form, fit};
use crate::capture::{Capture, CaptureSlot, CaptureTap, Head};
use bytes::Bytes;
use http::{
    HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, Uri, header,
};
use http_body_util::BodyExt;
use http_body_util::combinators::BoxBody;
use hyper::body::{Body, Frame, Incoming, SizeHint};
use hyper::client::conn::http1::SendRequest;
use hyper::client::conn::http2;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use rurge_config::HostName;
use rurge_config::rewrite::Direction;
use rurge_config::rule::ProtocolKind;
use rurge_config::script::Script;
use rurge_config::session::SessionInfo;
use rurge_inbound::responses::{self, BoxError, ResponseBody};
use rurge_inbound::{Close, FailKind, SessionHandle, SessionOutcome};
use rurge_net::BoxFuture;
use rurge_net::connector::{BoxedStream, Target};
use rurge_proto::RejectKind;
use rustls::pki_types::ServerName;
use std::error::Error as StdError;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::Sleep;
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// Where the connection came in (`phase 4 M1 design 8.1`, 9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// Sniffed as HTTP (or forced in, design 6.4): a request's target is the
    /// connection's.
    Sniffed,
    /// The HTTP listener's absolute-form requests: a request's target is its
    /// URL's.
    Listener,
}

/// One client connection the engine serves (`phase 4 M1 design 8.1`).
pub struct Conn {
    /// src, in_port, local, listener, transport and, for `Sniffed`, the target
    /// and the SNI.
    pub session: SessionInfo,
    pub entry: Entry,
    /// `Some` when the connection is decrypted (`phase 4 M2 design 9`): its
    /// requests are named by `https://` URLs and their protocol is `HTTPS`,
    /// and `connect` puts TLS between the dialled stream and hyper.
    pub origin: Option<OriginTls>,
    /// `idle_timeout`: waiting for a response head, and between two frames of
    /// a body (design 8.10). For an HTTP/2 connection it also says how long
    /// the connection may have no request in flight before it is sent a
    /// GOAWAY (`phase 4 M2 design 10.1`, `the phase 4 / M2b plan's P5`).
    pub idle: Duration,
    /// Reading a request head, the keep-alive idle included: `idle` for
    /// `Sniffed`, the listener's `handshake_timeout` for `Listener` (design
    /// 8.10, 9). An HTTP/2 connection does not use it: its requests come in
    /// on streams of a connection that is already open.
    pub head_wait: Duration,
    /// REJECT-DROP (design 8.8).
    pub drop_hold: Duration,
    /// Cancelled by the HTTP engine when the connection has to go at once — a
    /// request killed or stopped, or a client that stopped reading (design
    /// 8.10, 8.11). Whoever serves the connection drops it then. Not a child of
    /// `token`.
    pub abort: CancellationToken,
    /// The connection's token; each request's token is its child (design 8.11).
    pub token: CancellationToken,
    /// The engine's tracker: the upstream connections' hyper tasks and the
    /// relays of upgrades run on it.
    pub tracker: TaskTracker,
    /// The client speaks HTTP/2 on this connection (`phase 4 M2 design 10.1`):
    /// a decrypted connection whose client chose `h2` in ALPN. The engine
    /// serves it with hyper's HTTP/2 server, and `head_wait` is not used for
    /// it.
    pub h2: bool,
}

/// What the engine says the name behind a fake address is (`phase 4 M1 design
/// 9`, R27): the listener asks it before a request is routed.
pub enum Named<L> {
    /// Not an address rurge hands out: the request's target stands.
    No,
    /// The name, and the lease that keeps the address from being handed to
    /// someone else for as long as the request lasts.
    Name(String, L),
    /// An address of rurge's own with no name behind it: the request fails.
    Unknown,
}

/// What `route` worked out (`phase 4 M1 design 8.2`).
pub enum Routed<R, K> {
    /// The rules and the policy: `route` is what `dial` needs, `key` what the
    /// pool keeps upstream connections under (`design 8.5`), and `rewrite` what
    /// the request is rewritten by before it is dialled.
    Go {
        route: R,
        key: K,
        pages: Pages,
        /// The rewrite rules of the generation the request was routed by;
        /// `None` when the switch is off, this generation has no rules, or the
        /// policy the rules chose is one of REJECT's (`phase 4 M3 design 8.4`).
        rewrite: Option<Arc<Rewrite>>,
        /// Where the request is captured, `None` when it is not captured
        /// (`phase 4 M4 design 4.6`).
        capture: Option<Capture>,
        /// The generation's HTTP scripts and their host; `None` when there is
        /// no host, no such script, or the request is one that is not scripted
        /// (`phase 5 M3 design 7.1`).
        scripts: Option<Arc<HttpScripting>>,
    },
    /// A refusal, unanswered: the HTTP engine answers it and finishes the
    /// handle (`P4`).
    Refused {
        refusal: Refusal,
        pages: Pages,
        /// Where the refusal is captured, `None` when it is not captured
        /// (`phase 4 M4 design 5.3`).
        capture: Option<Capture>,
    },
}

/// What answers a refusal or a failure: the generation the request was routed
/// by says (`phase 4 M1 design 8.8`, `P17`).
#[derive(Clone, Copy, Debug)]
pub struct Pages {
    pub error: bool,
    pub reject: bool,
}

/// A request the engine will not carry, and why (`phase 4 M1 design 8.8`).
#[derive(Clone, Debug)]
pub enum Refusal {
    Reject(RejectKind),
    Fail { kind: FailKind, message: String },
}

/// What `dial` brought back (`phase 4 M1 design 8.4`).
pub struct Upstream {
    pub stream: BoxedStream,
    /// `Some` when `stream` leads to an HTTP proxy that takes the request in
    /// absolute form: the headers to put on it (`Dialed::forward`).
    pub forward: Option<Vec<(String, String)>>,
    /// Where the dial connected to (the handle's `Trail`), kept with the
    /// pooled connection for the requests that borrow it (design 8.4, 10.1).
    pub peer: Option<SocketAddr>,
}

/// What the HTTP engine asks of the engine, per client connection (`P4`,
/// `P17`).
pub trait Upstreams: Send + Sync + 'static {
    /// The pool's key (design 8.5): equal keys may share an upstream
    /// connection.
    type Key: PartialEq + Send + Sync + 'static;
    /// What `route` worked out and `dial` needs; opaque here.
    type Route: Send + 'static;
    /// Held while a request whose target was a fake address lasts (design 9,
    /// R27).
    type Lease: Send + 'static;

    /// The name behind a fake address a request names (`Entry::Listener`
    /// only).
    fn named(&self, host: &HostName) -> Named<Self::Lease>;
    /// The request's handle, made before anything is awaited, so that the
    /// request's guard holds it from the start (design 8.11): numbered,
    /// registered, its token a child of `Conn::token`, the connection's
    /// process slot.
    fn open(&self, session: SessionInfo) -> Arc<SessionHandle>;
    /// The rules and the policy (design 8.4, routing). Refusals come back
    /// unfinished: the HTTP engine answers, sets the status and finishes the
    /// handle (`P4`).
    fn route<'a>(
        &'a self,
        handle: &'a Arc<SessionHandle>,
        forwardable: bool,
    ) -> BoxFuture<'a, Routed<Self::Route, Self::Key>>;
    /// Dials what `route` chose (design 8.4, the dial), in the request's own
    /// task.
    fn dial<'a>(
        &'a self,
        handle: &'a Arc<SessionHandle>,
        route: Self::Route,
    ) -> BoxFuture<'a, Result<Upstream, Refusal>>;
    /// What the request's upstream is once a rewrite chose another target
    /// (`phase 4 M3 design 8.2`): the route and the key follow the new target
    /// and the rules are not asked again, because a rewrite retargets a request
    /// without choosing its policy anew. `forwardable` is whether an upstream
    /// HTTP proxy may take the request in absolute form.
    fn retarget(
        &self,
        route: Self::Route,
        key: Self::Key,
        target: Target,
        forwardable: bool,
    ) -> (Self::Route, Self::Key);
    /// The IPv4 gateway that `{{{GATEWAY_ADDRESS}}}` in a `302` / `307`
    /// replacement stands for (`phase 4 M3 design 8.2`), as the network the
    /// engine last saw names it.
    fn gateway(&self) -> Option<Ipv4Addr>;
    /// Relays an upgraded exchange to its end and finishes `handle` (design
    /// 8.9).
    fn relay<'a>(
        &'a self,
        client: BoxedStream,
        upstream: BoxedStream,
        handle: Arc<SessionHandle>,
    ) -> BoxFuture<'a, ()>;
}

/// The body of a request the engine sends upstream: what the client sent,
/// with the idle timeout of `Conn::idle` between its frames.
type ReqBody = BoxBody<Bytes, BoxError>;

/// An upstream connection sitting idle in the pool: its sender, who is lent
/// it, where its dial went and the headers an HTTP proxy takes the request
/// with (`phase 4 M1 design 8.4, 8.5`).
struct Pooled {
    sender: SendRequest<ReqBody>,
    meter: Meter,
    peer: Option<SocketAddr>,
    forward: Option<Vec<(String, String)>>,
}

impl Reusable for Pooled {
    fn is_closed(&self) -> bool {
        self.sender.is_closed()
    }

    fn is_ready(&self) -> bool {
        self.sender.is_ready()
    }
}

/// What one upstream connection of a request's key says about the origin side
/// (`phase 4 M3 design 8.3`, `the phase 4 / M3a plan's P14`): whether the
/// dialled stream carries TLS, and the name it was verified against. The pool
/// and the shared HTTP/2 connections are keyed by `(U::Key, OriginKey)`, so
/// that a plain connection is never lent to a request that needs TLS, nor a
/// connection to one name to a request for another: a rewrite can change the
/// scheme and the name of what it dials (`phase 4 M3 design 8.3`).
///
/// The key holds the name and no configuration: every TLS connection of one
/// client connection is dialled with one configuration — the decrypted
/// connection's, or the generation's `Rewrite` — and `U::Key` tells the
/// generations apart (`M3-D31`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OriginKey {
    /// No TLS between the dialled stream and hyper.
    Plain,
    /// TLS, verified against this name.
    Tls(ServerName<'static>),
}

impl OriginKey {
    /// The key of a request's upstream: `origin` is what `Conn::origin` holds
    /// for a connection the engine decrypted, and what a `https` target a
    /// rewrite chose needs (`phase 4 M3 design 8.3`).
    pub(crate) fn of(origin: Option<&OriginTls>) -> OriginKey {
        match origin {
            None => OriginKey::Plain,
            Some(tls) => OriginKey::Tls(tls.name.clone()),
        }
    }
}

/// What the pool and the shared HTTP/2 connections of one client connection
/// keep their upstream connections under (`the phase 4 / M3a plan's P14`): the
/// key `dial` gave and the origin side the request reached. Both are needed:
/// a rewrite can change the scheme of what is dialled as well as the target,
/// and a connection is only ever lent to a request that dials the same.
type UpstreamKey<U> = (<U as Upstreams>::Key, OriginKey);

/// What one client connection carries between its requests.
struct Shared<U: Upstreams> {
    conn: Conn,
    upstreams: U,
    /// The upstream connections this client connection keeps between its
    /// requests, keyed by what `dial` chose and by the origin side a request
    /// reached (`phase 4 M3 design 8.3`, `the phase 4 / M3a plan's P14`).
    pool: Mutex<Pool<UpstreamKey<U>, Pooled>>,
    /// How many requests reached `route` (`P10`): a connection that reaches no
    /// route gets a record of its own instead (`design 10.2`).
    routed: AtomicU64,
    /// What is in flight on the connection and when it last went quiet
    /// (`phase 4 M2 design 10.1`, `the phase 4 / M2b plan's P4`): an HTTP/2
    /// connection with nothing in flight for `Conn::idle` is sent a GOAWAY. An
    /// HTTP/1.1 connection keeps the count too and never reads it.
    activity: Arc<Activity>,
    /// The HTTP/2 upstream connections this client connection shares between
    /// its requests, one per key at most (`phase 4 M2 design 10.2`, `the phase
    /// 4 / M2b plan's P10`). They are never put back: a request under the key
    /// finds the one that is still open.
    h2: Mutex<Vec<SharedH2<UpstreamKey<U>>>>,
}

/// One shared HTTP/2 upstream connection of a client connection (`phase 4 M2
/// design 10.2`, `the phase 4 / M2b plan's P10`): the key it is shared under,
/// a handle of its streams, and where its dial went.
struct SharedH2<K> {
    key: K,
    sender: http2::SendRequest<ReqBody>,
    peer: Option<SocketAddr>,
}

impl<U: Upstreams> Shared<U> {
    /// A stream of the live HTTP/2 connection under `key`, if there is one
    /// (`the phase 4 / M2b plan's P10`): its sender is cloned, so the request
    /// holds its own stream and not the connection. Items whose connection
    /// went away (a GOAWAY, the origin closing it) are dropped on the way.
    fn borrow_h2(
        &self,
        key: &UpstreamKey<U>,
    ) -> Option<(http2::SendRequest<ReqBody>, Option<SocketAddr>)> {
        let mut h2 = self.h2.lock().expect("h2");
        h2.retain(|shared| !shared.sender.is_closed());
        let shared = h2.iter().find(|shared| &shared.key == key)?;
        Some((shared.sender.clone(), shared.peer))
    }

    /// Puts a freshly dialled HTTP/2 connection under `key`, unless one is
    /// open there already (`the phase 4 / M2b plan's P10`). The key moves into
    /// the item, so the request that dialled this one no longer has one: a
    /// connection of its own is never pooled and never lent.
    fn share(
        &self,
        key: &mut Option<UpstreamKey<U>>,
        sender: http2::SendRequest<ReqBody>,
        peer: Option<SocketAddr>,
    ) {
        let mut h2 = self.h2.lock().expect("h2");
        h2.retain(|shared| !shared.sender.is_closed());
        if h2.iter().any(|shared| key.as_ref() == Some(&shared.key)) {
            return;
        }
        if let Some(key) = key.take() {
            h2.push(SharedH2 { key, sender, peer });
        }
    }
}

/// The flow of every request of one client connection (`phase 4 M1 design
/// 8.2`). Cloned per request; the clones share the connection's pool and
/// `Upstreams`.
pub struct Requests<U: Upstreams> {
    shared: Arc<Shared<U>>,
}

impl<U: Upstreams> Clone for Requests<U> {
    fn clone(&self) -> Requests<U> {
        Requests {
            shared: self.shared.clone(),
        }
    }
}

impl<U: Upstreams> Requests<U> {
    pub fn new(conn: Conn, upstreams: U) -> Requests<U> {
        Requests {
            shared: Arc::new(Shared {
                conn,
                upstreams,
                pool: Mutex::new(Pool::new()),
                routed: AtomicU64::new(0),
                activity: Activity::new(),
                h2: Mutex::new(Vec::new()),
            }),
        }
    }

    /// The connection's token: cancelling it stops every request on it.
    pub fn token(&self) -> &CancellationToken {
        &self.shared.conn.token
    }

    /// How many requests reached `route` so far (`P10`). A `CONNECT` answered
    /// with 501 on an HTTP/2 connection counts too: it has a record of its own
    /// (`the phase 4 / M2b plan's P6`).
    pub fn routed(&self) -> u64 {
        self.shared.routed.load(Ordering::Relaxed)
    }

    pub async fn handle(&self, req: Request<Incoming>) -> Result<Response<ResponseBody>, Close> {
        // One slot per request, told what the rules decided and what came back
        // (`phase 4 M4 design 6`); it stores the entry itself when the record
        // and the answer are both over (the phase 4 / M4a plan's P9).
        let slot = CaptureSlot::new();
        let answer = self.serve(req, &slot).await;
        slot.answered(answer, self.shared.conn.h2)
    }

    async fn serve(
        &self,
        req: Request<Incoming>,
        slot: &CaptureSlot,
    ) -> Result<Response<ResponseBody>, Close> {
        let mut req = req;
        // 0. A `CONNECT` on an HTTP/2 connection is the tunnel of RFC 9113
        // §8.5, which rurge does not carry: answered 501 and recorded, so that
        // the connection does not get a "no request" record of its own for it
        // (`phase 4 M2 design 10.1`, `the phase 4 / M2b plan's P6`). Not routed
        // and not dialled, and no error page: 501 is not a failure.
        if self.shared.conn.h2 && req.method() == http::Method::CONNECT {
            let prepared = self.prepare(&mut req, None);
            let handle = self.shared.upstreams.open(prepared.session);
            // only an HTTP/2 connection reaches here
            let _guard = Guard::new(
                handle.clone(),
                self.shared.conn.token.clone(),
                self.shared.activity.clone(),
                "client cancelled the request",
            );
            handle.set_method(req.method().as_str());
            self.shared.routed.fetch_add(1, Ordering::Relaxed);
            handle.set_status(StatusCode::NOT_IMPLEMENTED.as_u16());
            let response = responses::not_implemented(CONNECT_NOT_SUPPORTED);
            Self::own_body(&handle, &response, self.shared.conn.h2);
            handle.finish(SessionOutcome::Failed(CONNECT_NOT_SUPPORTED.to_string()));
            return Ok(response);
        }
        // 1. what the rules see (design 8.3). A listener request that is not
        // an absolute `http://` one is no request of this engine's (design 9).
        let authority = match self.shared.conn.entry {
            Entry::Sniffed => None,
            // The listener handles `CONNECT` itself (its own tunnel, before a
            // request ever reaches this engine); one that reaches here has an
            // authority-form request line and no URL, and is a bad request,
            // answered before a handle is made (design 8.9).
            Entry::Listener => match req.uri().authority().cloned() {
                None => return Ok(responses::bad_request("absolute URI without a host")),
                Some(_) if req.uri().scheme() != Some(&http::uri::Scheme::HTTP) => {
                    return Ok(responses::bad_request(
                        "only http:// absolute URIs can be forwarded",
                    ));
                }
                Some(authority) => Some(authority),
            },
        };
        // What `:authority` and `Host` become as a request crosses to the
        // other version, and what a request that names no host at all gets:
        // the connection's target (`phase 4 M2 design 10.3`, `the phase 4 /
        // M2b plan's P8`). A decrypted connection's requests are `https` ones,
        // as `prepare` reads them (`phase 4 / M2a plan P13`).
        let scheme = if self.shared.conn.origin.is_some() {
            "https"
        } else {
            "http"
        };
        let fallback = origin_authority(
            &self.shared.conn.session.dst_host,
            self.shared.conn.session.dst_port,
            default_port(scheme),
        );
        let prepared = self.prepare(&mut req, authority);

        // 2. the request's handle, and the guard that ends it whatever
        // happens to the future (design 8.11, P18)
        let handle = self.shared.upstreams.open(prepared.session);
        let guard = Guard::new(
            handle.clone(),
            self.shared.conn.token.clone(),
            self.shared.activity.clone(),
            if self.shared.conn.h2 {
                "client cancelled the request"
            } else {
                "client closed the connection"
            },
        );
        handle.set_method(req.method().as_str());
        if let Some(lease) = prepared.lease {
            handle.on_finish(move |_, _| drop(lease));
        }

        // 3. the rules and the policy. Not raced against the token: `route`
        // holds the handle, and ends it itself in its own time (P1).
        self.shared.routed.fetch_add(1, Ordering::Relaxed);
        let routed = self
            .shared
            .upstreams
            .route(&handle, prepared.forwardable)
            .await;
        // Where this request is captured: `route` decides it (`phase 4 M4
        // design 4.6`, the phase 4 / M4a plan's P9). It is armed before the
        // token is looked at, so that a request killed or stopped while it was
        // routed has its entry as it has its record, and before the match below
        // takes `routed` apart; a request that is not captured makes no head.
        let capture = match &routed {
            Routed::Go { capture, .. } | Routed::Refused { capture, .. } => capture.clone(),
        };
        let sniffed = self.shared.conn.entry == Entry::Sniffed;
        let client_version = req.version();
        slot.arm(capture, &handle, || {
            let mut headers = req.headers().clone();
            headers::strip(
                &mut headers,
                Keep {
                    upgrade: wants_upgrade(&req),
                    proxy_authorization: sniffed,
                },
            );
            Head {
                method: req.method().clone(),
                url: captured_url(handle.session().url.as_deref(), &req),
                version: req.version(),
                headers,
            }
        });
        if handle.token().is_cancelled() {
            return Err(Close);
        }
        let (mut route, mut key, pages, rewrite, scripts) = match routed {
            Routed::Refused { refusal, pages, .. } => {
                return self.answer(&guard, refusal, pages).await;
            }
            Routed::Go {
                route,
                key,
                pages,
                rewrite,
                scripts,
                ..
            } => (route, key, pages, rewrite, scripts),
        };
        if prepared.unknown {
            let refusal = Refusal::Fail {
                kind: FailKind::Other,
                message: "fake address not known".to_string(),
            };
            return self.answer(&guard, refusal, pages).await;
        }

        // An upgrade or a tunnel can cross to no HTTP/2 upstream: it needs a
        // connection that speaks HTTP/1.1 (`phase 4 M2 design 10.4`, `the
        // phase 4 / M2b plan's P12`). Read before the hop-by-hop headers go:
        // `Upgrade` and `Connection` are two of them.
        // A `CONNECT` on a sniffed connection is a tunnel of the client's, and
        // an absolute request line on one is the request it already made:
        // neither is a URL this engine rewrites (`phase 4 M3 design 8.1`,
        // `M3-D29`).
        let mut rewrite = rewrite;
        let mut scripts = scripts;
        if sniffed
            && (req.method() == http::Method::CONNECT
                || (!self.shared.conn.h2 && req.uri().scheme().is_some()))
        {
            rewrite = None;
            // a tunnel of the client's own and a request it already made to
            // its own proxy are no URL of this engine's to script either
            // (`phase 5 M3 design 7.1`)
            scripts = None;
        }
        // The URL the request's rules see, and what they leave of it
        // (`phase 4 M3 design 6.2`): the record keeps the URL the request came
        // with, the rules of the answer compare the one it went to.
        let mut url = handle.session().url.clone();
        // What the request's upstream is on the origin side (`phase 4 M3 design
        // 8.2`): what the connection came with unless a rewrite changed the
        // target.
        let mut origin = self.shared.conn.origin.clone();
        let mut retargeted = false;
        // Whether the request's `Host` is the URL Rewrite's to write back
        // (`phase 5 M3 design 7.5`, the design's nineteenth section, its
        // eleventh item): a `url` a script gave retargets the request without
        // moving `Host`, so the two are not the same question.
        let mut host_replaced = false;
        let mut host_change = HostChange::Same;
        let mut headers_changed = false;
        // 3. the request's headers (`phase 4 M3 design 7`, `the phase 4 / M3a
        // plan's P15`): before the URL rules, so that each sees what the ones
        // before it left, and before the hop-by-hop headers go.
        if let (Some(rules), Some(text)) = (rewrite.as_deref(), url.as_deref()) {
            let mut notes = Vec::new();
            let out = rules.headers(Direction::Request, text, req.headers_mut(), &mut notes);
            note_rewrites(&handle, rules, notes);
            if out.changed {
                headers_changed = true;
                rules.counters().header();
            }
            if out.framing {
                // no rewrite changes how a message is framed (`phase 4 M3
                // design 7.3`): the request is not sent at all
                rules.counters().failed();
                return self.failed(
                    &guard,
                    pages,
                    "Header Rewrite changed Content-Length or Transfer-Encoding".to_string(),
                    "A Header Rewrite rule changed Content-Length or Transfer-Encoding, so the request was not sent."
                        .to_string(),
                );
            }
            host_change = out.host;
        }
        // 4. the URL (`phase 4 M3 design 6`, `the phase 4 / M3a plan's P15`):
        // the first rule that matches answers a redirect or a rejection, or
        // sends the request to the target it names without asking the rules for
        // a policy again (`M3-D15`).
        if let (Some(rules), Some(text)) = (rewrite.as_deref(), url.as_deref()) {
            let session = handle.session();
            let urls = candidates(
                scheme,
                text,
                req.headers().get(header::HOST),
                path_and_query(req.uri()),
                &session.dst_host,
                session.dst_port,
            );
            let mut notes = Vec::new();
            let outcome = rules.url(&urls, &|| self.shared.upstreams.gateway(), &mut notes);
            note_rewrites(&handle, rules, notes);
            match outcome {
                UrlOutcome::Go(Some(new)) => {
                    rules.counters().url();
                    retarget_request(&mut req, &new, self.shared.conn.h2);
                    // only a listener's request may go to an upstream HTTP proxy,
                    // and only a plain target may be forwarded to one
                    let forwardable = self.shared.conn.entry == Entry::Listener && !new.tls();
                    (route, key) =
                        self.shared
                            .upstreams
                            .retarget(route, key, new.target(), forwardable);
                    retargeted = true;
                    host_replaced = true;
                    url = Some(new.url().to_string());
                    // a decrypted connection's TLS is its own, under the new
                    // name; any other request's is the generation's
                    origin = match new.server_name() {
                        Some(name) => {
                            let name = name.clone();
                            match &self.shared.conn.origin {
                                Some(tls) => Some(OriginTls {
                                    name,
                                    ..tls.clone()
                                }),
                                None => Some(rules.origin_tls(name)),
                            }
                        }
                        None => None,
                    };
                }
                UrlOutcome::Redirect { status, location } => {
                    rules.counters().url();
                    handle.set_status(status.as_u16());
                    handle.finish(SessionOutcome::Completed);
                    return Ok(redirect(status, location));
                }
                UrlOutcome::Reject => {
                    rules.counters().url();
                    if pages.reject {
                        let page = self.page(
                            &handle,
                            StatusCode::FORBIDDEN,
                            "Request rejected",
                            "The request was rejected by a URL Rewrite rule.".to_string(),
                        );
                        handle.set_status(StatusCode::FORBIDDEN.as_u16());
                        Self::own_body(&handle, &page, self.shared.conn.h2);
                        handle.finish(SessionOutcome::Rejected(RejectKind::Reject));
                        return Ok(page);
                    }
                    handle.finish(SessionOutcome::Rejected(RejectKind::Reject));
                    return Err(Close);
                }
                UrlOutcome::Go(None) => {}
            }
        }
        // `[Map Local]` (`phase 4 M3 design 10.2`, the phase 4 / M3b plan's P14,
        // its sixth step): a rule that matches answers the request itself, and
        // nothing is dialled. A request that upgrades is asked too — only its
        // headers are looked at — and gets a plain answer.
        if let (Some(rules), Some(text)) = (rewrite.as_deref(), url.as_deref()) {
            let mut notes = Vec::new();
            let matched = rules.map_local(text, &mut notes);
            note_rewrites(&handle, rules, notes);
            if let Some(rule) = matched {
                return self
                    .map_local(guard, pages, rules, rule, req.method())
                    .await;
            }
        }

        // Only an upgrade keeps `Upgrade` and `Connection: upgrade`; every
        // other request drops them (design 8.7, 8.9). Read after the rewrite:
        // a rule that deletes `Upgrade` leaves a plain request.
        let upgrade = wants_upgrade(&req);
        // a `CONNECT` on a sniffed connection, whose 2xx answer becomes a
        // tunnel (design 8.9)
        let tunnel = sniffed && req.method() == http::Method::CONNECT;
        let needs_h1 = upgrade || tunnel;
        // the request's body (`phase 4 M3 design 9.5`, the phase 4 / M3b plan's
        // P14, its seventh step): only when a rule of this direction matches the
        // URL, and only for a body that can be read whole. A body that cannot be
        // — chunked, expected with `100-continue`, of no length over HTTP/2 — is
        // forwarded as it came, with a note and one WARN an hour for every rule
        // that matched it (`phase 4 M3 design 9.2`, `14`).
        let mut body_changed = false;
        // The `http-request` script this request runs, if one of the
        // generation's matches (`phase 5 M3 design 7.2`, the phase 5 / M3a
        // plan's P5, its second step): chosen before the body is read, so that
        // whether the body is buffered for it is settled once (`phase 5 M3
        // design 7.3`).
        let request_script = match (scripts.as_deref(), url.as_deref()) {
            (Some(scripting), Some(text)) if !needs_h1 => {
                // a request a rewrite sent elsewhere compares the URL it goes
                // to alone: the connection's target is no longer where it goes
                // (`the phase 5 / M3a plan's P5`, its second step)
                let urls = if retargeted {
                    vec![text.to_string()]
                } else {
                    let session = handle.session();
                    candidates(
                        scheme,
                        text,
                        req.headers().get(header::HOST),
                        path_and_query(req.uri()),
                        &session.dst_host,
                        session.dst_port,
                    )
                };
                pick_script(&scripting.requests, "http-request", &urls, &handle)
            }
            _ => None,
        };
        let request_body_rules = match (rewrite.as_deref(), url.as_deref()) {
            (Some(rules), Some(text)) if !needs_h1 => {
                let mut notes = Vec::new();
                let matched = rules.body_rules(Direction::Request, text, &mut notes);
                note_rewrites(&handle, rules, notes);
                (!matched.is_empty()).then(|| {
                    (
                        Arc::clone(rewrite.as_ref().expect("the rules are in hand")),
                        matched,
                    )
                })
            }
            _ => None,
        };
        // The body an `http-request` script reads (`phase 5 M3 design 7.3`, the
        // phase 5 / M3a plan's P5, its third step): its `max-size`, and a
        // request's hard limit at most.
        let script_limit = request_script
            .as_ref()
            .map(|(_, http)| scripts::script_limit(http));
        let script_needs_body = request_script
            .as_ref()
            .is_some_and(|(_, http)| http.requires_body);
        // What the script is given as its body, and whether the body was
        // buffered for it: a body that is not buffered is not given, and the
        // body it gives back is then not applied (`phase 5 M3 design 7.3`,
        // 9.4).
        let mut script_body: Option<Bytes> = None;
        let mut script_buffered = false;
        // How long the whole body rurge holds is, when it holds one: a body
        // buffered for a rewrite rule or for a script is what frames the
        // request afterwards (`phase 5 M3 design 9.1`).
        let mut body_whole: Option<usize> = None;
        let mut req = match (request_body_rules, script_needs_body) {
            (None, false) => req.map(ReadAhead::through),
            (rules, reads_a_script) => {
                // one read serves both: a rewrite rule that matched and a
                // script that requires the body share it (`phase 5 M3 design
                // 7.3`), and the read is as long as the longer of the two asks
                let limit = match &rules {
                    Some(_) => REQUEST.bytes,
                    None => script_limit.expect("a script that reads the body has a limit"),
                };
                match request_buffer(&req, self.shared.conn.h2) {
                    Buffer::Skip(reason) => {
                        if let Some((generation, matched)) = &rules {
                            let rules: &Rewrite = generation;
                            let host = handle.session().dst_host.to_string();
                            let now = Instant::now();
                            let mut notes = Vec::new();
                            for &i in matched {
                                let rule = rules.body_rule(i);
                                notes.push(crate::rewrite::Note::Skipped(format!(
                                    "Body Rewrite skipped: {}: {reason}",
                                    rule.source()
                                )));
                                if rule.should_warn(now) {
                                    tracing::warn!(
                                        pattern = rule.source(),
                                        "request body not rewritten: {reason}"
                                    );
                                }
                                tracing::debug!(
                                    host = host.as_str(),
                                    pattern = rule.source(),
                                    "request body not rewritten: {reason}"
                                );
                            }
                            note_rewrites(&handle, rules, notes);
                        }
                        if reads_a_script && let Some((script, _)) = &request_script {
                            handle.add_note(format!(
                                "{}: {reason}, so the body was not given to the script",
                                label("http-request", &script.name)
                            ));
                        }
                        req.map(ReadAhead::through)
                    }
                    Buffer::Yes => {
                        let (mut parts, body) = req.into_parts();
                        let ahead =
                            read_ahead(body, limit, self.shared.conn.idle, handle.token(), None)
                                .await;
                        let body = match ahead {
                            Ahead::Whole { data, trailers } => {
                                let mut data = data;
                                let mut trailers = trailers;
                                if let Some((generation, matched)) = &rules {
                                    let rules: &Rewrite = generation;
                                    let encodings: Vec<HeaderValue> = parts
                                        .headers
                                        .get_all(header::CONTENT_ENCODING)
                                        .iter()
                                        .cloned()
                                        .collect();
                                    // the body is decoded and rewritten off the
                                    // runtime's threads (`M3-D21`), and a stop or a
                                    // kill ends the request while it runs
                                    let job = {
                                        let generation = Arc::clone(generation);
                                        let matched = matched.clone();
                                        let data = data.clone();
                                        tokio::task::spawn_blocking(move || {
                                            let mut notes = Vec::new();
                                            let changed = generation.rewrite_body(
                                                &matched, &encodings, &data, REQUEST, &mut notes,
                                            );
                                            (changed, notes)
                                        })
                                    };
                                    let outcome = tokio::select! {
                                        biased;
                                        _ = handle.token().cancelled() => return Err(Close),
                                        outcome = job => outcome,
                                    };
                                    let changed = match outcome {
                                        Ok((changed, notes)) => {
                                            note_rewrites(&handle, rules, notes);
                                            changed
                                        }
                                        Err(e) => {
                                            // a panic in the blocking task is no
                                            // reason to fail the request: the body
                                            // goes out as it came
                                            tracing::error!("body rewrite task failed: {e}");
                                            None
                                        }
                                    };
                                    if let Some(bytes) = changed {
                                        // a rewritten body is framed by its new
                                        // length, and its trailers go (`phase 4
                                        // M3 design 9.6`, P13)
                                        parts.headers.remove(header::CONTENT_ENCODING);
                                        parts.headers.remove(header::TRANSFER_ENCODING);
                                        parts.headers.insert(
                                            header::CONTENT_LENGTH,
                                            HeaderValue::from(bytes.len()),
                                        );
                                        rules.counters().body();
                                        body_changed = true;
                                        data = bytes;
                                        trailers = None;
                                    }
                                }
                                // the body the script is given: its own limit is
                                // what the request's body may be, once a rewrite
                                // had its say (`phase 5 M3 design 7.3`, its third
                                // step)
                                if let Some((script, http)) = &request_script
                                    && http.requires_body
                                {
                                    let limit = script_limit
                                        .expect("a script that reads the body has a limit");
                                    let label = label("http-request", &script.name);
                                    if data.len() as u64 > limit {
                                        let note = format!(
                                            "{label}: the request body is over {limit} bytes"
                                        );
                                        handle.add_note(note.clone());
                                        handle.finish(SessionOutcome::Failed(note));
                                        return Err(Close);
                                    }
                                    if data.is_empty() {
                                        // an empty body is buffered, but
                                        // `$request.body` is not there
                                        script_buffered = true;
                                    } else if http.binary_body_mode
                                        || std::str::from_utf8(&data).is_ok()
                                    {
                                        script_body = Some(data.clone());
                                        script_buffered = true;
                                    } else {
                                        // a text-mode script is not given a body
                                        // it would have to read as UTF-8:
                                        // reading it anyway would change it
                                        // (`phase 5 M3 design 9.4`)
                                        handle.add_note(format!(
                                            "{label}: the body is not UTF-8, so it was not given to the script"
                                        ));
                                    }
                                }
                                body_whole = Some(data.len());
                                ReadAhead::whole(data, trailers)
                            }
                            Ahead::Over { .. } => {
                                if let Some((generation, matched)) = &rules {
                                    let rules: &Rewrite = generation;
                                    let source = rules.body_rule(matched[0]).source();
                                    let mut notes = Vec::new();
                                    notes.push(crate::rewrite::Note::Failed(format!(
                                        "Body Rewrite failed: {source}: the request body is over {}",
                                        REQUEST.text
                                    )));
                                    note_rewrites(&handle, rules, notes);
                                    rules.counters().failed();
                                }
                                let script = request_script.as_ref().and_then(|(script, _)| {
                                    // a script that reads no body has no limit to
                                    // be over (`phase 5 M3 design 7.3`, its second
                                    // step)
                                    reads_a_script.then(|| {
                                        let limit = script_limit
                                            .expect("a script that reads the body has a limit");
                                        format!(
                                            "{}: the request body is over {limit} bytes",
                                            label("http-request", &script.name)
                                        )
                                    })
                                });
                                if let Some(note) = &script {
                                    handle.add_note(note.clone());
                                }
                                let record = match &rules {
                                    Some(_) => {
                                        "Body Rewrite: the request body is over 32 MiB".to_string()
                                    }
                                    None => {
                                        script.expect("a script that reads the body is in hand")
                                    }
                                };
                                handle.finish(SessionOutcome::Failed(record));
                                return Err(Close);
                            }
                            Ahead::Stalled => {
                                handle.finish(SessionOutcome::Failed(
                                    "request body stalled".to_string(),
                                ));
                                return Err(Close);
                            }
                            Ahead::Failed(e) => {
                                handle.finish(SessionOutcome::Failed(format!(
                                    "request body failed: {e}"
                                )));
                                return Err(Close);
                            }
                            Ahead::Cancelled => return Err(Close),
                        };
                        Request::from_parts(parts, body)
                    }
                }
            }
        };
        // The request script's hook (`phase 5 M3 design 7.4`, the phase 5 /
        // M3a plan's P5, its fourth step): after the body was read for it and
        // before an upstream connection is taken, so that what it says is what
        // is sent. It waits for the host however long the host takes — the
        // script's own `timeout` bounds that — and a request stopped while it
        // waits ends as any other cancelled one does, the host's future
        // dropped with it.
        if let (Some(scripting), Some((script, _http))) =
            (scripts.as_deref(), request_script.as_ref())
        {
            let label = label("http-request", &script.name);
            let mut headers = req.headers().clone();
            headers::strip(&mut headers, Keep::NONE);
            // an HTTP/2 client's request names its authority in the target, not
            // in a header: the script reads `Host` on both versions
            // (`phase 5 M3 design 7.4`). Only the one added here goes again
            // below: a client that named one itself keeps it.
            let mut host_added = false;
            if self.shared.conn.h2
                && !headers.contains_key(header::HOST)
                && let Some(authority) = req.uri().authority()
                && let Ok(value) = HeaderValue::from_str(&headers::host_port(authority))
            {
                headers.insert(header::HOST, value);
                host_added = true;
            }
            // what the script was given, kept for the framing check a `headers`
            // it gives back is put through (`phase 5 M3 design 9.1`)
            let handed = headers;
            let input = RequestInput {
                id: handle.id(),
                url: url.clone().unwrap_or_default(),
                method: req.method().clone(),
                headers: handed.clone(),
                body: script_body.clone(),
            };
            let answered = tokio::select! {
                biased;
                _ = handle.token().cancelled() => return Err(Close),
                answered = scripting.host.request(script, input) => answered,
            };
            // what a `debug` script printed comes before what it said
            // (`phase 5 M3 design 9.5`)
            note_log(&handle, &label, answered.log, answered.dropped);
            match answered.answer {
                RequestAnswer::NoEffect(why) => {
                    handle.add_note(format!("{label} ended without effect ({why})"));
                }
                RequestAnswer::Invalid(why) => {
                    return self.script_failed(&guard, pages, &label, &why, REQUEST_SCRIPT_FAILED);
                }
                RequestAnswer::Abort => {
                    let record = format!("aborted by {label}");
                    handle.add_note(record.clone());
                    handle.finish(SessionOutcome::Failed(record));
                    return Err(Close);
                }
                RequestAnswer::Respond(reply) => {
                    return self.reply(&guard, pages, req.method(), reply, &label, slot);
                }
                RequestAnswer::Change {
                    url: new_url,
                    headers: new_headers,
                    body: new_body,
                } => {
                    // everything the script gave is read and checked before
                    // any of it is applied (`phase 5 M3 design 7.5`, the phase
                    // 5 / M3a plan's P5, its eighth step): a request leaves
                    // rurge as the script's, or not at all
                    let new_target = match &new_url {
                        None => None,
                        Some(text) => match NewUrl::parse(text) {
                            None => {
                                return self.script_failed(
                                    &guard,
                                    pages,
                                    &label,
                                    scripts::W1,
                                    REQUEST_SCRIPT_FAILED,
                                );
                            }
                            Some(new) => {
                                if !matches!(new.scheme(), "http" | "https") {
                                    return self.script_failed(
                                        &guard,
                                        pages,
                                        &label,
                                        scripts::W2,
                                        REQUEST_SCRIPT_FAILED,
                                    );
                                }
                                let new_origin = match new.server_name() {
                                    Some(name) => {
                                        let name = name.clone();
                                        match &self.shared.conn.origin {
                                            Some(tls) => Some(OriginTls {
                                                name,
                                                ..tls.clone()
                                            }),
                                            None => match rewrite
                                                .as_deref()
                                                .map(|r| r.origin_tls(name.clone()))
                                                .or_else(|| scripting.origin_tls(name))
                                            {
                                                Some(tls) => Some(tls),
                                                None => {
                                                    return self.script_failed(
                                                        &guard,
                                                        pages,
                                                        &label,
                                                        scripts::NO_ORIGIN_TLS,
                                                        REQUEST_SCRIPT_FAILED,
                                                    );
                                                }
                                            },
                                        }
                                    }
                                    None => None,
                                };
                                Some((new, new_origin))
                            }
                        },
                    };
                    // the body the request leaves with, when rurge holds all
                    // of it (`phase 5 M3 design 9.1`)
                    let whole = match (&new_body, script_buffered) {
                        (Some(body), true) => Some(body.len()),
                        _ => body_whole,
                    };
                    if let Some(body) = &new_body
                        && body.len() as u64 > REQUEST.bytes
                    {
                        return self.script_failed(
                            &guard,
                            pages,
                            &label,
                            scripts::W10,
                            REQUEST_SCRIPT_FAILED,
                        );
                    }
                    let new_fields = match &new_headers {
                        None => None,
                        Some(given) => {
                            let mut map = match scripts::fields(given) {
                                Ok(map) => map,
                                Err(why) => {
                                    return self.script_failed(
                                        &guard,
                                        pages,
                                        &label,
                                        why,
                                        REQUEST_SCRIPT_FAILED,
                                    );
                                }
                            };
                            // the headers the script was given never had
                            // `Transfer-Encoding`: it is this hop's, and one it
                            // writes is a frame it changed (`phase 5 M3 design
                            // 9.1`)
                            if map.contains_key(header::TRANSFER_ENCODING) {
                                return self.script_failed(
                                    &guard,
                                    pages,
                                    &label,
                                    scripts::W6,
                                    REQUEST_SCRIPT_FAILED,
                                );
                            }
                            match whole {
                                // a request that named no length, and a script
                                // that wrote none, keeps none: rurge writes one
                                // only where one is (`phase 5 M3 design 9.1`)
                                Some(0)
                                    if !handed.contains_key(header::CONTENT_LENGTH)
                                        && !map.contains_key(header::CONTENT_LENGTH) => {}
                                Some(len) => {
                                    if let Err(why) = scripts::frame_whole(&mut map, len) {
                                        return self.script_failed(
                                            &guard,
                                            pages,
                                            &label,
                                            why,
                                            REQUEST_SCRIPT_FAILED,
                                        );
                                    }
                                }
                                None => {
                                    if !scripts::same_lengths(&handed, &map) {
                                        return self.script_failed(
                                            &guard,
                                            pages,
                                            &label,
                                            scripts::W8,
                                            REQUEST_SCRIPT_FAILED,
                                        );
                                    }
                                }
                            }
                            Some(map)
                        }
                    };
                    let mut named: Vec<&str> = Vec::new();
                    if let Some((new, new_origin)) = new_target {
                        // the path and query move; `Host` stays where it is
                        // (`phase 5 M3 design 7.5`)
                        retarget_path(&mut req, &new);
                        // an upstream HTTP proxy takes a request in absolute
                        // form, which names one target: this request's `Host`
                        // and the target it is dialled to are two
                        // (`the phase 5 / M3a plan's P5`, its eighth step)
                        (route, key) =
                            self.shared
                                .upstreams
                                .retarget(route, key, new.target(), false);
                        retargeted = true;
                        url = Some(new.url().to_string());
                        origin = new_origin;
                        named.push("url");
                    }
                    if let Some(mut map) = new_fields {
                        // a script writes end-to-end headers: the hop-by-hop
                        // ones are this engine's, and the ones it writes go
                        // (`phase 5 M3 design 7.5`, 9.1). `Connection` goes
                        // first: `strip` reads it as naming the headers of this
                        // hop, and a script's word about one is not that — the
                        // request's own hop-by-hop headers come back below.
                        map.remove(header::CONNECTION);
                        headers::strip(&mut map, Keep::NONE);
                        // the request's own hop-by-hop headers come back: the
                        // script was never given them, so it cannot drop them
                        // (`phase 5 M3 design 7.5`)
                        let mut end_to_end = req.headers().clone();
                        headers::strip(&mut end_to_end, Keep::NONE);
                        let hop: Vec<(HeaderName, HeaderValue)> = req
                            .headers()
                            .iter()
                            .filter(|(name, _)| !end_to_end.contains_key(*name))
                            .map(|(name, value)| (name.clone(), value.clone()))
                            .collect();
                        for (name, value) in hop {
                            map.append(name, value);
                        }
                        let host = map.get(header::HOST).cloned();
                        match host {
                            None => {
                                // a request cannot name no host at all
                                if let Some(host) = handed.get(header::HOST) {
                                    map.insert(header::HOST, host.clone());
                                    handle.add_note(format!("{label}: Host cannot be removed"));
                                }
                            }
                            Some(value) => {
                                if handed.get(header::HOST) != Some(&value) {
                                    host_change = HostChange::Changed(value);
                                    host_replaced = false;
                                }
                            }
                        }
                        // an HTTP/2 client named its authority in the target:
                        // the header rurge added for the script goes again, not
                        // one the client sent itself (`phase 5 M3 design 7.4`)
                        if host_added {
                            map.remove(header::HOST);
                        }
                        *req.headers_mut() = map;
                        named.push("headers");
                    }
                    if let Some(body) = new_body {
                        if script_buffered {
                            let (mut parts, _) = req.into_parts();
                            parts.headers.remove(header::TRANSFER_ENCODING);
                            parts
                                .headers
                                .insert(header::CONTENT_LENGTH, HeaderValue::from(body.len()));
                            req = Request::from_parts(parts, ReadAhead::whole(body, None));
                            named.push("body");
                        } else {
                            handle.add_note(format!(
                                "{label}: the body it gave back was not applied, because the body was not buffered for it"
                            ));
                        }
                    }
                    if !named.is_empty() {
                        handle.add_note(format!("{label} changed the {}", named.join(", ")));
                    }
                }
            }
        }
        // The `http-response` script this request runs, if one of the
        // generation's matches (`phase 5 M3 design 8.1`, the phase 5 / M3a
        // plan's P6, its first step): chosen before the request leaves, so that
        // the headers it leaves with are kept for the script (`phase 5 M3
        // design 8.3`) and whether its answer's body is buffered is settled
        // once, where the answer is read.
        let response_script = match (scripts.as_deref(), url.as_deref()) {
            (Some(scripting), Some(text)) if !needs_h1 => {
                // a request a rewrite or a request script sent elsewhere
                // compares the URL it goes to alone (`the phase 5 / M3a
                // plan's P5`, its second step)
                let urls = if retargeted {
                    vec![text.to_string()]
                } else {
                    let session = handle.session();
                    candidates(
                        scheme,
                        text,
                        req.headers().get(header::HOST),
                        path_and_query(req.uri()),
                        &session.dst_host,
                        session.dst_port,
                    )
                };
                pick_script(&scripting.responses, "http-response", &urls, &handle)
            }
            _ => None,
        };
        // 5. an upstream connection (`phase 4 M2 design 10.2`, `the phase 4 /
        // M2b plan's P10`): one shared under this key if what carries this
        // request may speak HTTP/2 and such a connection is open, then one
        // idle in the pool under this key, then a fresh dial in this task
        // (design 8.4, 8.5). The key leaves the request only if a shared
        // HTTP/2 connection takes it over.
        //
        // The key is the connection's own origin side as well as what `dial`
        // chose: a request whose upstream is under TLS and one whose upstream
        // is plain are not lent each other's connection, nor are two names'
        // (`phase 4 M3 design 8.3`, `the phase 4 / M3a plan's P14`).
        let mut key = Some((key, OriginKey::of(origin.as_ref())));
        let mut route = Some(route);
        let borrowed_h2 = if needs_h1 {
            None
        } else {
            self.shared
                .borrow_h2(key.as_ref().expect("the key is still in hand"))
        };
        // Whether this request borrowed an upstream connection rather than
        // dialling one (`phase 4 M4 design 6.5`). A request sent again on a
        // fresh connection keeps it: it was lent one, and the connect time is
        // the lending dial's.
        let mut reused = false;
        // The route of a borrowed connection is still unused: a request the
        // borrowed connection does not carry is sent again on a connection
        // dialled with it (design 8.6).
        let (mut sender, mut meter, mut forward, mut peer) =
            if let Some((sender, peer)) = borrowed_h2 {
                // a shared connection is live now, and its dial is the one the
                // record's peer address belongs to (its bytes were the dialling
                // request's: `the phase 4 / M2b plan's P11`)
                reused = true;
                handle.mark_connected();
                if let Some(peer) = peer {
                    handle.trail().set_peer(peer);
                }
                // no `forward`: only a decrypted connection's upstream speaks
                // HTTP/2, and a sniffed request is never forwarded in absolute
                // form (`forwardable` is false for it), so an HTTP/2 upstream
                // has none to lose (`the phase 4 / M2b plan's execution record
                // row 39`)
                (Sender::H2(sender), Meter::new(), None, peer)
            } else {
                let borrowed = {
                    let mut pool = self.shared.pool.lock().expect("pool");
                    pool.take(
                        key.as_ref().expect("the key is still in hand"),
                        Instant::now(),
                    )
                };
                match borrowed {
                    Some(pooled) => {
                        // a borrowed connection is ready now, and its dial is the
                        // one the record's peer address and bytes belong to
                        reused = true;
                        handle.mark_connected();
                        if let Some(peer) = pooled.peer {
                            handle.trail().set_peer(peer);
                        }
                        pooled.meter.set(Some(handle.clone()));
                        (
                            Sender::H1(pooled.sender),
                            pooled.meter,
                            pooled.forward,
                            pooled.peer,
                        )
                    }
                    None => match self
                        .redial(
                            &guard,
                            pages,
                            route.take().expect("the dial is not used yet"),
                            &mut key,
                            origin.as_ref(),
                            needs_h1,
                        )
                        .await
                    {
                        Ok(parts) => parts,
                        Err(answer) => return answer,
                    },
                }
            };

        // 5. the request as its upstream takes it (design 8.7), sent with the
        // idle timeout between the frames of its body
        // What the request names, read before `strip` takes `TE` away
        // (`phase 4 M2 design 10.3`, `the phase 4 / M2b plan's P8`).
        let form = Form::of(&req, fallback);
        headers::strip(
            req.headers_mut(),
            Keep {
                upgrade,
                // the credentials a client gave rurge's own proxy go to the
                // target the client asked for, not to one a rewrite chose
                // (`phase 4 M3 design 8.1`)
                proxy_authorization: sniffed && !retargeted,
            },
        );
        // The headers the answer's script is given as the request's, taken
        // before the request is written in its upstream's form (`phase 5 M3
        // design 8.3`, the phase 5 / M3a plan's P6, its second step): the
        // end-to-end ones, and the `Host` the request goes out with.
        let response_request_headers = response_script.as_ref().map(|_| {
            let mut kept = req.headers().clone();
            headers::strip(&mut kept, Keep::NONE);
            let written = match (&host_change, host_replaced, &forward) {
                (HostChange::Changed(value), false, None) => Some(value.clone()),
                _ => None,
            };
            match written {
                Some(value) => {
                    kept.insert(header::HOST, value);
                }
                None if !kept.contains_key(header::HOST) => {
                    // an HTTP/2 client names its authority in the target
                    if let Some(authority) = req.uri().authority()
                        && let Ok(value) = HeaderValue::from_str(&headers::host_port(authority))
                    {
                        kept.insert(header::HOST, value);
                    }
                }
                None => {}
            }
            kept
        });
        // The request as it leaves, before anything an upstream proxy form
        // adds goes on: what it carries is what rurge sends, not what rurge
        // adds for an upstream of its own (`phase 4 M4 design 6.1`, the
        // phase 4 / M4a plan's P9).
        if slot.armed() {
            slot.leaving(
                Head {
                    method: req.method().clone(),
                    url: captured_url(url.as_deref(), &req),
                    version: client_version,
                    headers: req.headers().clone(),
                },
                reused,
            );
        }
        if !sniffed {
            let rewritten = match &forward {
                Some(extra) => absolute_form(&mut req, extra),
                None => origin_form(&mut req),
            };
            if let Err(e) = rewritten {
                handle.set_status(StatusCode::BAD_REQUEST.as_u16());
                let response = responses::bad_request("malformed request URI");
                Self::own_body(&handle, &response, self.shared.conn.h2);
                handle.finish(SessionOutcome::Failed(format!("bad request uri: {e}")));
                return Ok(response);
            }
        }
        // A body whose length nobody named goes upstream chunked: hyper reads
        // an unknown length as no body at all for GET, HEAD and CONNECT
        // (`proto/h1/role.rs`), which would drop the body silently. A body
        // already at its end cannot reach here, and hyper drops the header
        // again for one that ends up with nothing to send.
        if !req.body().is_end_stream() && req.body().size_hint().exact().is_none() {
            req.headers_mut().insert(
                header::TRANSFER_ENCODING,
                HeaderValue::from_static("chunked"),
            );
        }
        // The request as the upstream that will carry it takes it (`phase 4
        // M2 design 10.3`, `the phase 4 / M2b plan's P8`): an HTTP/2 request
        // becomes an HTTP/1.1 one — origin form, `Host` from its authority,
        // one `cookie` — an HTTP/1.1 request becomes an HTTP/2 one with no
        // `Host` and only `TE: trailers`, and a request already in the form of
        // its own connection is left alone.
        if let Err(e) = fit(&mut req, sender.version(), &form) {
            handle.set_status(StatusCode::BAD_REQUEST.as_u16());
            let response = responses::bad_request("malformed request URI");
            Self::own_body(&handle, &response, self.shared.conn.h2);
            handle.finish(SessionOutcome::Failed(format!("bad request uri: {e}")));
            return Ok(response);
        }
        // A `Host` a rule rewrote goes on once the form is settled
        // (`phase 4 M3 design 7.4`): for an HTTP/1.1 upstream as it was
        // rewritten, for an HTTP/2 one as the authority of the request target.
        // A request a rewrite retargeted or one an HTTP proxy forwards in
        // absolute form names its target another way, and a request sent again
        // writes the same value back, so its note is left once.
        let rewritten_host = match (&host_change, host_replaced, &forward) {
            (HostChange::Changed(value), false, None) => Some(value.clone()),
            _ => None,
        };
        let mut host_noted = false;
        write_host(
            &mut req,
            rewritten_host.as_ref(),
            sender.version(),
            rewrite.as_deref().map(Rewrite::counters),
            &mut host_noted,
            &handle,
        );
        // The client's side of an upgrade is taken before the request is
        // split: a request that asked for one, and a `CONNECT` on a sniffed
        // connection, whose 2xx answer becomes a tunnel (design 8.9).
        // An idempotent request with no body keeps its head: if a borrowed
        // connection cuts it off after it was written, it goes again on a new
        // one (design 8.6).
        let head = (route.is_some()
            && is_idempotent(req.method())
            && (req.body().is_end_stream() || req.body().size_hint().exact() == Some(0)))
        .then(|| head_of(&req));
        let client_upgrade = (upgrade || tunnel).then(|| hyper::upgrade::on(&mut req));
        let idle = self.shared.conn.idle;
        let progress = Progress::new();
        // What this request's own body and answer count as, on a shared HTTP/2
        // connection whose connection-level meter was cleared when it was
        // dialled (`phase 4 M2 design 10.2`, `the phase 4 / M2b plan's P11`).
        // It is set before every send, by the version of the sender used then.
        let request_meter = Meter::new();
        // what the answer's side asks about this request: whether a body may be
        // buffered at all (`phase 4 M3 design 9.2`)
        let method = req.method().clone();
        let (parts, request_body) = req.into_parts();
        let req = Request::from_parts(
            parts,
            Idle::new(
                request_body,
                idle,
                progress.clone(),
                request_meter.clone(),
                slot.tap(),
                handle.clone(),
            )
            .boxed(),
        );
        // Only an HTTP/2 connection counts by the request: an HTTP/1.1 one is
        // lent to it and counts on the connection (`P11`).
        request_meter.set(match sender {
            Sender::H2(_) => Some(handle.clone()),
            Sender::H1(_) => None,
        });
        // `biased`: once the token is cancelled the answer is "closed by
        // policy", never the error page a dropped upstream would produce; a
        // response head that arrived beats the deadline that ran out
        let answered = tokio::select! {
            biased;
            _ = handle.token().cancelled() => return Err(Close),
            sent = sender.send(req) => sent,
            _ = head_deadline(progress.clone(), idle) => return self.timed_out(&guard, pages),
        };
        let mut resp = match answered {
            Sent::Answered(resp) => resp,
            Sent::NotWritten(req, e) => {
                // Not a byte of the request went out (hyper hands it back
                // whole): any method goes again, whole, on a new connection
                // (design 8.6).
                let Some(route) = route.take() else {
                    return self.upstream_failed(&guard, pages, e);
                };
                meter.set(None);
                let sent = match self
                    .retry(
                        &guard,
                        pages,
                        route,
                        req,
                        Resend {
                            form: &form,
                            progress: &progress,
                            key: &mut key,
                            origin: origin.as_ref(),
                            h1_only: needs_h1,
                            body: &request_meter,
                            host: rewritten_host.as_ref(),
                            noted: &mut host_noted,
                            rewrite: rewrite.as_deref(),
                        },
                    )
                    .await
                {
                    Ok((sent, new_sender, new_meter, new_forward, new_peer)) => {
                        sender = new_sender;
                        meter = new_meter;
                        forward = new_forward;
                        peer = new_peer;
                        sent
                    }
                    Err(answer) => return answer,
                };
                match sent {
                    Sent::Answered(resp) => resp,
                    Sent::NotWritten(_, e) | Sent::Failed(e) => {
                        return self.upstream_failed(&guard, pages, e);
                    }
                }
            }
            Sent::Failed(e) => {
                // The request may have been written: only an idempotent one
                // with no body whose connection cut the answer off goes again,
                // from the head kept above (design 8.6); so does one the
                // origin refused without handling it (RFC 9113 §8.7, `the
                // phase 4 / M2b plan's P13`).
                if !e.is_incomplete_message() && !refused(&e) {
                    return self.upstream_failed(&guard, pages, e);
                }
                let (Some(head), Some(route)) = (head, route.take()) else {
                    return self.upstream_failed(&guard, pages, e);
                };
                if refused(&e) {
                    tracing::debug!(
                        "an upstream refused the request; sending it again on a new connection"
                    );
                }
                meter.set(None);
                let sent = match self
                    .retry(
                        &guard,
                        pages,
                        route,
                        with_empty_body(head),
                        Resend {
                            form: &form,
                            progress: &progress,
                            key: &mut key,
                            origin: origin.as_ref(),
                            h1_only: needs_h1,
                            body: &request_meter,
                            host: rewritten_host.as_ref(),
                            noted: &mut host_noted,
                            rewrite: rewrite.as_deref(),
                        },
                    )
                    .await
                {
                    Ok((sent, new_sender, new_meter, new_forward, new_peer)) => {
                        sender = new_sender;
                        meter = new_meter;
                        forward = new_forward;
                        peer = new_peer;
                        sent
                    }
                    Err(answer) => return answer,
                };
                match sent {
                    Sent::Answered(resp) => resp,
                    Sent::NotWritten(_, e) | Sent::Failed(e) => {
                        return self.upstream_failed(&guard, pages, e);
                    }
                }
            }
        };
        // An HTTP/2 answer's head is the first byte of it: the connection
        // counts nothing itself, so the request marks its own (`phase 4 M2
        // design 10.2`, `the phase 4 / M2b plan's P11`).
        if matches!(sender, Sender::H2(_)) {
            handle.mark_first_byte();
        }
        if forward.is_some() && resp.status() == StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            // the credentials in question are rurge's own, towards its
            // upstream: the client can do nothing about them, and the
            // challenge header is hop-by-hop. Both texts come from the status
            // code, never from the upstream's reason phrase.
            return self.failed(
                &guard,
                pages,
                "http proxy answered 407 Proxy Authentication Required".to_string(),
                "Upstream proxy rejected the request: 407 Proxy Authentication Required"
                    .to_string(),
            );
        }

        // 7. the answer (design 8.2): an upgrade first, then its status, its
        // headers, and a body that ends the request when it ends and puts the
        // connection back. The branch for an upgrade does not build a `Tail`:
        // a 101 and a 2xx to `CONNECT` have no body, so a `Tail` would end the
        // request at once and put the connection back, while a relay is about
        // to run on it (design 8.9).
        let switching = resp.status() == StatusCode::SWITCHING_PROTOCOLS;
        if switching && !upgrade {
            // the upstream switched protocols nobody asked it to; a proxy
            // answers 502, as Go's reverse proxy does (design 8.9)
            return self.failed(
                &guard,
                pages,
                "upstream answered 101 Switching Protocols unasked".to_string(),
                "Upstream answered 101 Switching Protocols to a request that did not ask to upgrade"
                    .to_string(),
            );
        }
        if (upgrade && switching) || (tunnel && resp.status().is_success()) {
            // The head of a 101 is rewritten before the tunnel opens
            // (`phase 4 M3 design 7.2`, `the phase 4 / M3a plan's P15`): the
            // hop-by-hop headers go with what an upgrade needs kept, which is
            // what `promote` does again below, and doing it twice is doing it
            // once.
            if let (Some(rules), Some(text)) = (rewrite.as_deref(), url.as_deref())
                && rules.has_response_rules()
            {
                headers::strip(
                    resp.headers_mut(),
                    Keep {
                        upgrade: true,
                        proxy_authorization: false,
                    },
                );
                let mut notes = Vec::new();
                let out = rules.headers(Direction::Response, text, resp.headers_mut(), &mut notes);
                note_rewrites(&handle, rules, notes);
                if out.changed && !headers_changed {
                    rules.counters().header();
                }
                if out.framing {
                    // a 101 has no body, but a rule that changes its framing
                    // fails the request all the same (`phase 4 M3 design 7.3`)
                    rules.counters().failed();
                    return self.failed(
                        &guard,
                        pages,
                        "Header Rewrite changed Content-Length or Transfer-Encoding".to_string(),
                        RESPONSE_FRAMING_LOST.to_string(),
                    );
                }
            }
            let upstream_upgrade = hyper::upgrade::on(&mut resp);
            let client_upgrade = client_upgrade.expect("an upgrade was asked for");
            // the HTTP part of this request is over here: what is captured is
            // the 101 or the tunnel's 2xx, and the bytes after it belong to
            // the tunnel (`phase 4 M4 design 6.4`)
            slot.upgrading();
            return Ok(self.promote(guard, resp, client_upgrade, upstream_upgrade, meter, tunnel));
        }
        // An answer that came over HTTP/2 is shown to an HTTP/1.1 client as
        // HTTP/1.1 (`phase 4 M2 design 10.3`, `the phase 4 / M2b plan's P8`):
        // hyper's server would rewrite it itself and log that it did, which is
        // not rurge's log line to make. An HTTP/2 client's answer is left alone
        // (hyper's HTTP/2 server writes its own version whatever it is told).
        if resp.version() == http::Version::HTTP_2 && !self.shared.conn.h2 {
            *resp.version_mut() = http::Version::HTTP_11;
        }
        headers::strip(resp.headers_mut(), Keep::NONE);
        // The answer's headers, after the hop-by-hop ones went and before the
        // status the record keeps (`phase 4 M3 design 7.2`, `the phase 4 /
        // M3a plan's P15`): a rule that changes how the answer is framed fails
        // it, and no `Tail` is made for a lost answer.
        if let (Some(rules), Some(text)) = (rewrite.as_deref(), url.as_deref())
            && rules.has_response_rules()
        {
            let mut notes = Vec::new();
            let out = rules.headers(Direction::Response, text, resp.headers_mut(), &mut notes);
            note_rewrites(&handle, rules, notes);
            if out.changed && !headers_changed {
                rules.counters().header();
            }
            if out.framing {
                rules.counters().failed();
                return self.failed(
                    &guard,
                    pages,
                    "Header Rewrite changed Content-Length or Transfer-Encoding".to_string(),
                    RESPONSE_FRAMING_LOST.to_string(),
                );
            }
        }
        // the answer's body (`phase 4 M3 design 9.5`, the phase 4 / M3b plan's
        // P14, its twelfth step): as the request's, on the other side, and only
        // when a rule of this direction matches and the answer can have a body
        // (`M3-D19`).
        let (mut parts, body) = resp.into_parts();
        let response_body_rules = match (rewrite.as_deref(), url.as_deref()) {
            (Some(rules), Some(text)) if response_buffer(&method, parts.status) => {
                let mut notes = Vec::new();
                let matched = rules.body_rules(Direction::Response, text, &mut notes);
                note_rewrites(&handle, rules, notes);
                (!matched.is_empty()).then(|| {
                    (
                        Arc::clone(rewrite.as_ref().expect("the rules are in hand")),
                        matched,
                    )
                })
            }
            _ => None,
        };
        // Whether the answer's script reads the body, and how long the body may
        // be for it (`phase 5 M3 design 8.2`, the phase 5 / M3a plan's P6, its
        // third step): only an answer that can have a body is read at all.
        let response_script_limit = response_script
            .as_ref()
            .map(|(_, http)| scripts::script_limit(http));
        let script_reads_body = response_script
            .as_ref()
            .is_some_and(|(_, http)| http.requires_body)
            && response_buffer(&method, parts.status);
        // The body the script is given, whether the body was buffered for it
        // and whether it had to be decoded for it; whether it has to be
        // skipped; and how long the body rurge holds is, when it holds one
        // (`phase 5 M3 design 8.2`, 9.1).
        let mut script_body: Option<Bytes> = None;
        let mut script_buffered = false;
        let mut script_decoded = false;
        let mut script_skips = false;
        let mut body_whole: Option<usize> = None;
        let mut body = match (response_body_rules, script_reads_body) {
            (None, false) => ReadAhead::through(body),
            (rules, reads_a_script) => {
                // one read serves both: a rewrite's rule that matched and a
                // script that requires the body share it (`phase 5 M3 design
                // 8.2`, the phase 5 / M3a plan's P6, its third step), and the
                // read is as long as the longer of the two asks
                let limit = match (rules.is_some(), reads_a_script) {
                    (true, true) => RESPONSE
                        .bytes
                        .max(response_script_limit.expect("a script that reads the body")),
                    (false, true) => response_script_limit.expect("a script that reads the body"),
                    _ => RESPONSE.bytes,
                };
                // the bytes read here are the upstream's, and on a shared
                // HTTP/2 connection nothing else counts them: `read_ahead`
                // counts them onto this request, and `Tail` leaves them alone
                // because they are no longer polled from upstream
                let ahead = read_ahead(
                    body,
                    limit,
                    self.shared.conn.idle,
                    handle.token(),
                    Some(&request_meter),
                )
                .await;
                match ahead {
                    Ahead::Whole { data, trailers } => {
                        let mut data = data;
                        let mut trailers = trailers.as_ref().and_then(headers::received_trailers);
                        let mut rewritten = false;
                        // whether the answer's rewrite changed the body: a body
                        // it changed carries no `Content-Encoding`, and one it
                        // left alone keeps its own (`phase 5 M3 design 8.2`)
                        if let Some((generation, matched)) = &rules {
                            let rules: &Rewrite = generation;
                            if data.len() as u64 > RESPONSE.bytes {
                                // read for a script past the rewrite's own
                                // limit: the rewrite is skipped, each rule with
                                // the note it gives when it gives up
                                // (`phase 5 M3 design 8.2`, the design's
                                // nineteenth section, its thirteenth item)
                                let mut notes = Vec::new();
                                for &i in matched {
                                    notes.push(crate::rewrite::Note::Skipped(format!(
                                        "Body Rewrite skipped: {}: the body is over {}",
                                        rules.body_rule(i).source(),
                                        RESPONSE.text
                                    )));
                                }
                                note_rewrites(&handle, rules, notes);
                            } else {
                                let encodings: Vec<HeaderValue> = parts
                                    .headers
                                    .get_all(header::CONTENT_ENCODING)
                                    .iter()
                                    .cloned()
                                    .collect();
                                let job = {
                                    let generation = Arc::clone(generation);
                                    let matched = matched.clone();
                                    let data = data.clone();
                                    tokio::task::spawn_blocking(move || {
                                        let mut notes = Vec::new();
                                        let changed = generation.rewrite_body(
                                            &matched, &encodings, &data, RESPONSE, &mut notes,
                                        );
                                        (changed, notes)
                                    })
                                };
                                let outcome = tokio::select! {
                                    biased;
                                    _ = handle.token().cancelled() => return Err(Close),
                                    outcome = job => outcome,
                                };
                                let changed = match outcome {
                                    Ok((changed, notes)) => {
                                        note_rewrites(&handle, rules, notes);
                                        changed
                                    }
                                    Err(e) => {
                                        tracing::error!("body rewrite task failed: {e}");
                                        None
                                    }
                                };
                                if let Some(bytes) = changed {
                                    parts.headers.remove(header::CONTENT_ENCODING);
                                    parts.headers.remove(header::TRANSFER_ENCODING);
                                    parts.headers.insert(
                                        header::CONTENT_LENGTH,
                                        HeaderValue::from(bytes.len()),
                                    );
                                    // one request counts once, however many
                                    // rules and directions changed its body
                                    // (P18)
                                    if !body_changed {
                                        rules.counters().body();
                                    }
                                    data = bytes;
                                    if !reads_a_script {
                                        trailers = None;
                                    }
                                    rewritten = true;
                                }
                            }
                        }
                        body_whole = Some(data.len());
                        // the body the script is given (`phase 5 M3 design
                        // 8.2`, its second to fourth steps): after a rewrite's
                        // say, decoded when the answer came encoded, and never
                        // more than its own limit
                        if let (Some((script, http)), true) = (&response_script, reads_a_script) {
                            let limit = response_script_limit
                                .expect("a script that reads the body has a limit");
                            let label = label("http-response", &script.name);
                            if data.is_empty() {
                                // an empty body is buffered, and
                                // `$response.body` is not there
                                script_buffered = true;
                            } else if !rewritten
                                && parts.headers.contains_key(header::CONTENT_ENCODING)
                            {
                                let encodings: Vec<HeaderValue> = parts
                                    .headers
                                    .get_all(header::CONTENT_ENCODING)
                                    .iter()
                                    .cloned()
                                    .collect();
                                let bytes = data.clone();
                                // the body is decoded off the runtime's threads,
                                // and a stop or a kill ends the request while it
                                // runs (`M3-D21`)
                                let job =
                                    tokio::task::spawn_blocking(move || match layers(&encodings) {
                                        Ok(names) => undo(&names, &bytes, limit),
                                        Err(why) => Err(why),
                                    });
                                let outcome = tokio::select! {
                                    biased;
                                    _ = handle.token().cancelled() => return Err(Close),
                                    outcome = job => outcome,
                                };
                                match outcome {
                                    Ok(Ok(decoded)) => {
                                        if http.binary_body_mode
                                            || std::str::from_utf8(&decoded).is_ok()
                                        {
                                            script_body = Some(decoded);
                                            script_buffered = true;
                                            script_decoded = true;
                                        } else {
                                            // a text-mode script is given no body
                                            // it would have to read as UTF-8
                                            // (`phase 5 M3 design 9.4`)
                                            handle.add_note(format!(
                                                "{label}: the body is not UTF-8, so it was not given to the script"
                                            ));
                                        }
                                    }
                                    Ok(Err(Undo::Over)) => {
                                        handle.add_note(format!(
                                            "{label} skipped: the body is over {limit} bytes"
                                        ));
                                        script_skips = true;
                                    }
                                    Ok(Err(_)) => {
                                        handle.add_note(format!(
                                            "{label} skipped: the body cannot be decoded"
                                        ));
                                        script_skips = true;
                                    }
                                    Err(e) => {
                                        // a panic in the blocking task is no
                                        // reason to drop the answer: the script
                                        // is skipped as for a body it cannot read
                                        tracing::error!("body decode task failed: {e}");
                                        handle.add_note(format!(
                                            "{label} skipped: the body cannot be decoded"
                                        ));
                                        script_skips = true;
                                    }
                                }
                            } else if data.len() as u64 > limit {
                                handle.add_note(format!(
                                    "{label} skipped: the body is over {limit} bytes"
                                ));
                                script_skips = true;
                            } else if http.binary_body_mode || std::str::from_utf8(&data).is_ok() {
                                script_body = Some(data.clone());
                                script_buffered = true;
                            } else {
                                handle.add_note(format!(
                                    "{label}: the body is not UTF-8, so it was not given to the script"
                                ));
                            }
                        }
                        ReadAhead::whole(data, trailers)
                    }
                    Ahead::Over { ahead, rest } => {
                        if let Some((generation, matched)) = &rules {
                            let rules: &Rewrite = generation;
                            let mut notes = Vec::new();
                            for &i in matched {
                                notes.push(crate::rewrite::Note::Skipped(format!(
                                    "Body Rewrite skipped: {}: the body is over {}",
                                    rules.body_rule(i).source(),
                                    RESPONSE.text
                                )));
                            }
                            note_rewrites(&handle, rules, notes);
                        }
                        // a script that reads the body is skipped, and the
                        // answer streams through as it came (`phase 5 M3
                        // design 8.2`, its first step)
                        if reads_a_script && let Some((script, _)) = &response_script {
                            let limit = response_script_limit
                                .expect("a script that reads the body has a limit");
                            handle.add_note(format!(
                                "{} skipped: the body is over {limit} bytes",
                                label("http-response", &script.name)
                            ));
                            script_skips = true;
                        }
                        // what was read goes out first, then the rest as it
                        // comes (`phase 4 M3 design 9.3`)
                        ReadAhead::resumed(ahead, rest)
                    }
                    Ahead::Stalled => {
                        return self.failed(
                            &guard,
                            pages,
                            "upstream body stalled".to_string(),
                            UPSTREAM_BODY_STALLED.to_string(),
                        );
                    }
                    Ahead::Failed(e) => {
                        return self.failed(
                            &guard,
                            pages,
                            format!("upstream body failed: {e}"),
                            UPSTREAM_BODY_FAILED.to_string(),
                        );
                    }
                    Ahead::Cancelled => return Err(Close),
                }
            }
        };
        // The answer script's hook (`phase 5 M3 design 8.3`, the phase 5 /
        // M3a plan's P6, its fourth step): after the answer's body was read as
        // the script requires it and before the answer goes out. It waits for
        // the host however long the host takes — the script's own `timeout`
        // bounds that — and a request stopped while it waits ends as any other
        // cancelled one does, the host's future dropped with it.
        if let (Some(scripting), Some((script, http))) =
            (scripts.as_deref(), response_script.as_ref())
            && !script_skips
        {
            let label = label("http-response", &script.name);
            // the answer's headers as the script is shown them, kept for the
            // framing check a `headers` it gives back is put through
            // (`phase 5 M3 design 9.1`)
            let handed = parts.headers.clone();
            let input = ResponseInput {
                id: handle.id(),
                url: url.clone().unwrap_or_default(),
                method: method.clone(),
                request_headers: response_request_headers
                    .clone()
                    .expect("a chosen script has the request's headers in hand"),
                status: parts.status,
                headers: handed.clone(),
                trailers: if script_reads_body {
                    body.trailers.clone()
                } else {
                    None
                },
                body: script_body.clone(),
            };
            let answered = tokio::select! {
                biased;
                _ = handle.token().cancelled() => return Err(Close),
                answered = scripting.host.response(script, input) => answered,
            };
            // what a `debug` script printed comes before what it said
            // (`phase 5 M3 design 9.5`)
            note_log(&handle, &label, answered.log, answered.dropped);
            match answered.answer {
                ResponseAnswer::NoEffect(why) => {
                    handle.add_note(format!("{label} ended without effect ({why})"));
                }
                ResponseAnswer::Invalid(why) => {
                    return self.script_failed(&guard, pages, &label, &why, RESPONSE_SCRIPT_FAILED);
                }
                ResponseAnswer::Abort => {
                    let record = format!("aborted by {label}");
                    handle.add_note(record.clone());
                    handle.finish(SessionOutcome::Failed(record));
                    return Err(Close);
                }
                ResponseAnswer::Change {
                    status,
                    headers: new_headers,
                    trailers: new_trailers,
                    body: new_body,
                } => {
                    // a body from a script without `requires-body` is never one
                    // rurge sends: the answer is dropped and the connection
                    // ends, as on an abort (`phase 5 M3 design 8.4`)
                    if new_body.is_some() && !http.requires_body {
                        let record =
                            format!("aborted: {label} gave back a body without requires-body");
                        handle.add_note(record.clone());
                        handle.finish(SessionOutcome::Failed(record));
                        return Err(Close);
                    }
                    // everything the script gave is read and checked before
                    // any of it is applied (`phase 5 M3 design 8.4`, 9.1): an
                    // answer goes out as the script's, or not at all
                    let new_status = match status {
                        None => None,
                        Some(code) => {
                            if !(200..=599).contains(&code) {
                                return self.script_failed(
                                    &guard,
                                    pages,
                                    &label,
                                    scripts::Y1,
                                    RESPONSE_SCRIPT_FAILED,
                                );
                            }
                            Some(code)
                        }
                    };
                    if let Some(body) = &new_body
                        && body.len() as u64 > REQUEST.bytes
                    {
                        return self.script_failed(
                            &guard,
                            pages,
                            &label,
                            scripts::W10,
                            RESPONSE_SCRIPT_FAILED,
                        );
                    }
                    // the body the script gave, when rurge can put it in the
                    // answer (`phase 5 M3 design 8.4`)
                    let mut applied = new_body.clone();
                    if applied.is_some() && !script_buffered {
                        applied = None;
                        if response_buffer(&method, parts.status) {
                            handle.add_note(format!(
                                "{label}: the body it gave back was not applied, because the body was not buffered for it"
                            ));
                        } else {
                            handle.add_note(format!(
                                "{label}: the body it gave back was dropped, because this response cannot have a body"
                            ));
                        }
                    }
                    let bodyless_before = !response_buffer(&method, parts.status);
                    if let Some(code) = new_status {
                        parts.status =
                            StatusCode::from_u16(code).expect("a status within 200 to 599");
                    }
                    // a `204` or a `304` carries no body: what was there is
                    // dropped with its frame (`phase 5 M3 design 8.4`)
                    let bodyless_after = matches!(
                        parts.status,
                        StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED
                    );
                    let mut dropped = false;
                    if !bodyless_before && bodyless_after {
                        let empty = match &applied {
                            Some(bytes) => bytes.is_empty(),
                            None => body_whole == Some(0),
                        };
                        if !empty {
                            dropped = true;
                            // the body the script gave is no body of a `204`
                            // either
                            applied = None;
                            handle.add_note(format!(
                                "{label}: the body was dropped, because the status is now {}",
                                parts.status.as_u16()
                            ));
                        }
                    }
                    // an answer that could carry no body and now can, and no
                    // body to name: its end is its length, or an HTTP/1.1
                    // client reads until the connection closes
                    // (`phase 5 M3 design 8.4`, the design's nineteenth
                    // section, its fourteenth item)
                    let framed = match (&applied, dropped) {
                        (Some(bytes), _) => Some(bytes.len()),
                        (None, true) => Some(0),
                        (None, false)
                            if bodyless_before && !bodyless_after && method != Method::HEAD =>
                        {
                            Some(0)
                        }
                        (None, false) => body_whole,
                    };
                    let mut named: Vec<&str> = Vec::new();
                    if new_status.is_some() {
                        named.push("status");
                    }
                    if let Some(given) = new_headers {
                        let mut map = match scripts::fields(&given) {
                            Ok(map) => map,
                            Err(why) => {
                                return self.script_failed(
                                    &guard,
                                    pages,
                                    &label,
                                    why,
                                    RESPONSE_SCRIPT_FAILED,
                                );
                            }
                        };
                        if bodyless_after {
                            // a `204` or a `304` has no frame of its own
                            map.remove(header::TRANSFER_ENCODING);
                            map.remove(header::CONTENT_LENGTH);
                        } else {
                            match framed {
                                Some(len) => {
                                    // rurge frames the body it holds: what the
                                    // script wrote is replaced, and said to be
                                    // (`phase 5 M3 design 9.1`)
                                    let given_lengths: Vec<&HeaderValue> =
                                        map.get_all(header::CONTENT_LENGTH).iter().collect();
                                    let right = given_lengths.len() == 1
                                        && given_lengths[0]
                                            .to_str()
                                            .map(|text| text.trim() == len.to_string())
                                            .unwrap_or(false);
                                    let had_frame = map.contains_key(header::TRANSFER_ENCODING)
                                        || (!given_lengths.is_empty() && !right);
                                    map.remove(header::TRANSFER_ENCODING);
                                    map.remove(header::CONTENT_LENGTH);
                                    map.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
                                    if had_frame {
                                        handle.add_note(format!(
                                            "{label}: the framing headers it gave back were replaced"
                                        ));
                                    }
                                }
                                None => {
                                    if map.contains_key(header::TRANSFER_ENCODING) {
                                        return self.script_failed(
                                            &guard,
                                            pages,
                                            &label,
                                            scripts::W6,
                                            RESPONSE_SCRIPT_FAILED,
                                        );
                                    }
                                    if !scripts::same_lengths(&handed, &map) {
                                        return self.script_failed(
                                            &guard,
                                            pages,
                                            &label,
                                            scripts::W8,
                                            RESPONSE_SCRIPT_FAILED,
                                        );
                                    }
                                }
                            }
                        }
                        // a script writes end-to-end headers: the hop-by-hop
                        // ones are this engine's (`phase 5 M3 design 9.1`).
                        // `Connection` goes first: `strip` reads it as naming
                        // the headers of this hop, and a script's word about one
                        // is not that.
                        map.remove(header::CONNECTION);
                        headers::strip(&mut map, Keep::NONE);
                        parts.headers = map;
                        named.push("headers");
                    }
                    // the frame rurge holds the body under, whether the
                    // script wrote one or not
                    if bodyless_after {
                        parts.headers.remove(header::TRANSFER_ENCODING);
                        parts.headers.remove(header::CONTENT_LENGTH);
                    } else if let Some(len) = framed {
                        parts.headers.remove(header::TRANSFER_ENCODING);
                        parts
                            .headers
                            .insert(header::CONTENT_LENGTH, HeaderValue::from(len));
                    }
                    if let Some(bytes) = applied {
                        // a body the script read decoded is not the answer's
                        // encoded one (`phase 5 M3 design 9.1`)
                        if script_decoded {
                            parts.headers.remove(header::CONTENT_ENCODING);
                        }
                        body = ReadAhead::whole(bytes, body.trailers.take());
                        named.push("body");
                    } else if dropped {
                        body = ReadAhead::whole(Bytes::new(), None);
                    }
                    if let Some(given) = new_trailers {
                        if !http.requires_body {
                            handle.add_note(format!(
                                "{label}: trailers ignored without requires-body"
                            ));
                        } else if script_reads_body && !bodyless_after {
                            body.trailers = scripts::trailers(&given);
                            named.push("trailers");
                        }
                    }
                    if bodyless_after {
                        body.trailers = None;
                    }
                    if !named.is_empty() {
                        handle.add_note(format!("{label} changed the {}", named.join(", ")));
                    }
                }
            }
        }
        // A fixed-length HTTP/1 writer can stop polling after the last byte.
        // Capture buffered fields before that point, including on empty bodies.
        if let Some(fields) = &body.trailers {
            if let Some(tap) = slot.tap() {
                tap.response_trailers(fields);
            }
            if !self.shared.conn.h2 && parts.headers.contains_key(header::CONTENT_LENGTH) {
                body.trailers = None;
            }
        }
        handle.set_status(parts.status.as_u16());
        let fixed_h1 = !self.shared.conn.h2
            && matches!(sender, Sender::H2(_))
            && body_whole.is_none()
            && parts.headers.contains_key(header::CONTENT_LENGTH)
            && response_buffer(&method, parts.status);
        let outing = Outing {
            // a shared HTTP/2 connection is found under its key, not put back
            // there; an HTTP/1.1 connection keeps the key unless a send on
            // HTTP/2 of this request took it over (`the phase 4 / M2b plan's
            // P10`)
            key: match sender {
                Sender::H1(_) => key,
                Sender::H2(_) => None,
            },
            sender,
            meter,
            peer,
            forward,
        };
        let tail = Tail::new(
            body,
            guard,
            self.shared.clone(),
            outing,
            request_meter,
            slot.tap(),
        );
        let writer = if fixed_h1 {
            let mut writer = FixedLengthH1(Some(tail));
            writer.finish_trailers();
            writer.boxed()
        } else {
            tail.boxed()
        };
        Ok(Response::from_parts(parts, writer))
    }

    /// Answers a request a `[Map Local]` rule matched, without dialling
    /// anything (`phase 4 M3 design 10.2`, the phase 4 / M3b plan's P15): the
    /// status and headers the line wrote, and the data it names — a file read
    /// as it goes, the bytes of a URL, or the bytes the line wrote itself.
    async fn map_local(
        &self,
        guard: Guard,
        pages: Pages,
        rules: &Rewrite,
        rule: &MapRule,
        method: &Method,
    ) -> Result<Response<ResponseBody>, Close> {
        let status = rule.status();
        let mut headers = rule.headers().clone();
        // a 204 and a 304 have no body: their data is not read at all, and
        // neither of them carries a length (`M3-D19`)
        let bodyless = status == StatusCode::NO_CONTENT || status == StatusCode::NOT_MODIFIED;
        let head = *method == Method::HEAD;
        let mut file = None;
        let mut data = None;
        if !bodyless {
            match rule.data() {
                MapSource::File(path) => {
                    let Some((opened, size)) = open_local_file(path.as_path()).await else {
                        return self.map_local_failed(
                            guard,
                            pages,
                            rules,
                            rule,
                            format!("Map Local: cannot read {}", path.display()),
                            "the file cannot be read",
                            LOCAL_FILE_MISSING,
                        );
                    };
                    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
                    if !head {
                        file = Some((opened, size, path.clone()));
                    }
                }
                MapSource::Url {
                    data: source,
                    origin,
                } => match source() {
                    Some(bytes) => {
                        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
                        if !head {
                            data = Some(bytes);
                        }
                    }
                    None => {
                        return self.map_local_failed(
                            guard,
                            pages,
                            rules,
                            rule,
                            format!("Map Local: the data from {origin} is not available yet"),
                            "the data is not available yet",
                            LOCAL_DATA_MISSING,
                        );
                    }
                },
                MapSource::Bytes(bytes) => {
                    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
                    if !head {
                        data = Some(bytes.clone());
                    }
                }
            }
        }
        // the request was answered: a note names the line and the kind of its
        // data, never a byte of it (`phase 4 M3 design 8.5`)
        note_rewrites(
            guard.handle(),
            rules,
            vec![crate::rewrite::Note::Done(format!(
                "Map Local: {} by {}",
                rule.kind(),
                rule.source()
            ))],
        );
        rules.counters().map_local();
        guard.handle().set_status(status.as_u16());
        // the file's answer ends when it was read to its end, and it ends the
        // request itself (P16); every other answer ends here, once the bytes
        // of its body are on the handle (`phase 4 M4 design 10.1`)
        let (body, ending): (ResponseBody, Option<Guard>) = match (file, data) {
            (Some((opened, size, path)), _) => {
                let idle = self.shared.conn.idle;
                let file = LocalFile::new(opened, path, size, guard, &self.shared.conn, idle);
                (file.boxed(), None)
            }
            (None, data) => {
                let body = match data {
                    Some(bytes) => responses::full(bytes),
                    None => responses::empty(),
                };
                (body, Some(guard))
            }
        };
        let mut response = Response::builder()
            .status(status)
            .body(body)
            .expect("a response of rurge's own");
        *response.headers_mut() = headers;
        if let Some(guard) = ending {
            Self::own_body(guard.handle(), &response, self.shared.conn.h2);
            guard.handle().finish(SessionOutcome::Completed);
            drop(guard);
        }
        Ok(response)
    }

    /// Answers a request a `[Map Local]` rule matched but could not answer
    /// (`phase 4 M3 design 10.3`, the phase 4 / M3b plan's P15): a 502, or the
    /// connection closed when the generation says no page. The request counts
    /// as failed and not as answered.
    #[allow(clippy::too_many_arguments)]
    fn map_local_failed(
        &self,
        guard: Guard,
        pages: Pages,
        rules: &Rewrite,
        rule: &MapRule,
        record: String,
        reason: &str,
        page: &str,
    ) -> Result<Response<ResponseBody>, Close> {
        rules.counters().failed();
        note_rewrites(
            guard.handle(),
            rules,
            vec![crate::rewrite::Note::Failed(format!(
                "Map Local failed: {}: {reason}",
                rule.source()
            ))],
        );
        self.failed(&guard, pages, record, page.to_string())
    }

    /// The session of one request, before a handle is made of it: what the
    /// rules see, whether the request may be forwarded in absolute form, the
    /// lease of a fake address turned back into its name, and whether the
    /// address had no name at all (`phase 4 M1 design 8.3`, 9). `authority` is
    /// the listener request's request-line authority, if it came from there.
    fn prepare(
        &self,
        req: &mut Request<Incoming>,
        authority: Option<http::uri::Authority>,
    ) -> Prepared<U::Lease> {
        let mut session = self.shared.conn.session.clone();
        // a decrypted connection's requests are HTTPS ones (`phase 4 M2
        // design 9.1`): the rules see that, and their URLs say `https://`
        let decrypted = self.shared.conn.origin.is_some();
        session.protocol = Some(if decrypted {
            ProtocolKind::Https
        } else {
            ProtocolKind::Http
        });
        session.user_agent = req
            .headers()
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let mut lease = None;
        let mut unknown = false;
        let forwardable = match self.shared.conn.entry {
            Entry::Sniffed => false,
            Entry::Listener => {
                if let Some(authority) = authority {
                    let port = authority.port_u16().unwrap_or(80);
                    let mut host = HostName::parse(authority.host()).canonical();
                    match self.shared.upstreams.named(&host) {
                        Named::No => {}
                        Named::Name(name, held) => {
                            rename(req, &authority, &name);
                            host = HostName::parse(&name).canonical();
                            lease = Some(held);
                        }
                        Named::Unknown => unknown = true,
                    }
                    session.dst_host = host;
                    session.dst_port = port;
                }
                true
            }
        };
        // A `CONNECT` on a sniffed connection names its target in the request
        // line and goes there as it came, so it has no URL; the host the rules
        // see is the request line's (design 8.9).
        let (url, http_host) = if req.method() == http::Method::CONNECT {
            (
                None,
                req.uri()
                    .authority()
                    .map(|authority| authority.host().to_ascii_lowercase()),
            )
        } else {
            let scheme = if decrypted { "https" } else { "http" };
            let (url, host) = form_of(req, (&session.dst_host, session.dst_port), scheme);
            (Some(url), host)
        };
        session.url = url;
        session.http_host = http_host;
        Prepared {
            session,
            forwardable,
            lease,
            unknown,
        }
    }

    /// Answers a refusal the engine handed back unfinished (design 8.8, P4):
    /// the status first where there is a response, then the handle, then the
    /// response.
    async fn answer(
        &self,
        guard: &Guard,
        refusal: Refusal,
        pages: Pages,
    ) -> Result<Response<ResponseBody>, Close> {
        let handle = guard.handle();
        match refusal {
            Refusal::Reject(RejectKind::TinyGif) => {
                handle.set_status(StatusCode::OK.as_u16());
                let response = responses::tiny_gif();
                Self::own_body(handle, &response, self.shared.conn.h2);
                handle.finish(SessionOutcome::Rejected(RejectKind::TinyGif));
                Ok(response)
            }
            Refusal::Reject(kind @ (RejectKind::Reject | RejectKind::NoDrop)) => {
                if !pages.reject {
                    handle.finish(SessionOutcome::Rejected(kind));
                    return Err(Close);
                }
                let page = self.page(
                    handle,
                    StatusCode::FORBIDDEN,
                    "Request rejected",
                    format!("The request was rejected by the {} policy.", kind.name()),
                );
                handle.set_status(StatusCode::FORBIDDEN.as_u16());
                Self::own_body(handle, &page, self.shared.conn.h2);
                handle.finish(SessionOutcome::Rejected(kind));
                Ok(page)
            }
            Refusal::Reject(RejectKind::Drop) => {
                handle.finish(SessionOutcome::Rejected(RejectKind::Drop));
                let hold = self.shared.conn.drop_hold;
                // a client that leaves, or a stop, ends the hold early
                tokio::select! {
                    biased;
                    _ = handle.token().cancelled() => {}
                    _ = tokio::time::sleep(hold) => {}
                }
                Err(Close)
            }
            Refusal::Fail { kind, message } => self.failed(
                guard,
                pages,
                message.clone(),
                format!("{}: {message}", failure_prefix(kind)),
            ),
        }
    }

    /// Answers with the connection failed page, or with no answer at all when
    /// the generation says no page (`phase 4 M1 design 8.8`).
    fn failed(
        &self,
        guard: &Guard,
        pages: Pages,
        record: String,
        page: String,
    ) -> Result<Response<ResponseBody>, Close> {
        let handle = guard.handle();
        if !pages.error {
            handle.finish(SessionOutcome::Failed(record));
            return Err(Close);
        }
        let response = self.page(handle, StatusCode::BAD_GATEWAY, "Connection failed", page);
        handle.set_status(StatusCode::BAD_GATEWAY.as_u16());
        Self::own_body(handle, &response, self.shared.conn.h2);
        handle.finish(SessionOutcome::Failed(record));
        Ok(response)
    }

    /// Answers what an `http-request` script replied (`phase 5 M3 design 7.5`,
    /// the phase 5 / M3a plan's P5, its sixth step): the status, the headers
    /// and the body, put through the same checks Map Local's answer is, and no
    /// upstream connection at all.
    fn reply(
        &self,
        guard: &Guard,
        pages: Pages,
        method: &Method,
        reply: Reply,
        label: &str,
        slot: &CaptureSlot,
    ) -> Result<Response<ResponseBody>, Close> {
        let status = reply.status.unwrap_or(200);
        if !(200..=999).contains(&status) {
            return self.script_failed(guard, pages, label, scripts::W9, REQUEST_SCRIPT_FAILED);
        }
        let body = reply.body.unwrap_or_default();
        if body.len() as u64 > REQUEST.bytes {
            return self.script_failed(guard, pages, label, scripts::W10, REQUEST_SCRIPT_FAILED);
        }
        let bodyless = status == StatusCode::NO_CONTENT.as_u16() || status == 304;
        if bodyless && !body.is_empty() {
            return self.script_failed(guard, pages, label, scripts::W3, REQUEST_SCRIPT_FAILED);
        }
        let mut headers = match reply.headers {
            None => HeaderMap::new(),
            Some(given) => match scripts::fields(&given) {
                Ok(headers) => headers,
                Err(why) => {
                    return self.script_failed(guard, pages, label, why, REQUEST_SCRIPT_FAILED);
                }
            },
        };
        if headers.contains_key(header::TRANSFER_ENCODING) {
            return self.script_failed(guard, pages, label, scripts::W6, REQUEST_SCRIPT_FAILED);
        }
        if bodyless {
            // a `204` and a `304` carry no length of their own
            if headers.contains_key(header::CONTENT_LENGTH) {
                return self.script_failed(guard, pages, label, scripts::W7, REQUEST_SCRIPT_FAILED);
            }
        } else if let Err(why) = scripts::frame_whole(&mut headers, body.len()) {
            return self.script_failed(guard, pages, label, why, REQUEST_SCRIPT_FAILED);
        }
        // the headers a script wrote are end-to-end ones: the hop-by-hop ones
        // are this engine's (`phase 5 M3 design 9.1`)
        headers::strip(&mut headers, Keep::NONE);
        let handle = guard.handle();
        let writer = if *method == Method::HEAD || bodyless {
            responses::empty()
        } else {
            handle.add_response_body(body.len() as u64);
            let trailers = reply.trailers.as_ref().and_then(scripts::trailers);
            if let (Some(fields), Some(tap)) = (&trailers, slot.tap()) {
                tap.response_trailers(fields);
            }
            if self.shared.conn.h2 && trailers.is_some() {
                ReadAhead::<ResponseBody>::whole(body, trailers).boxed()
            } else {
                responses::full(body)
            }
        };
        let mut response = Response::builder()
            .status(status)
            .body(writer)
            .expect("a response of rurge's own");
        *response.headers_mut() = headers;
        handle.add_note(format!("answered by {label}"));
        handle.set_status(status);
        handle.finish(SessionOutcome::Completed);
        Ok(response)
    }

    /// A script gave back something rurge cannot send: the request fails
    /// closed (`phase 5 M3 design 9.2`) — a page where the generation has one,
    /// a closed connection where it has none — and the note names the reason
    /// and no value of it.
    fn script_failed(
        &self,
        guard: &Guard,
        pages: Pages,
        label: &str,
        why: &str,
        page: &str,
    ) -> Result<Response<ResponseBody>, Close> {
        let record = format!("{label} failed: {why}");
        guard.handle().add_note(record.clone());
        self.failed(guard, pages, record, page.to_string())
    }

    /// Answers a response head that did not come in time (`design 8.10`).
    fn timed_out(&self, guard: &Guard, pages: Pages) -> Result<Response<ResponseBody>, Close> {
        let handle = guard.handle();
        let record = "upstream response timed out".to_string();
        if !pages.error {
            handle.finish(SessionOutcome::Failed(record));
            return Err(Close);
        }
        let response = self.page(
            handle,
            StatusCode::GATEWAY_TIMEOUT,
            "Gateway timeout",
            "The upstream server did not answer in time.".to_string(),
        );
        handle.set_status(StatusCode::GATEWAY_TIMEOUT.as_u16());
        Self::own_body(handle, &response, self.shared.conn.h2);
        handle.finish(SessionOutcome::Failed(record));
        Ok(response)
    }

    fn page(
        &self,
        handle: &Arc<SessionHandle>,
        status: StatusCode,
        title: &'static str,
        message: String,
    ) -> Response<ResponseBody> {
        let session = handle.session();
        responses::error_page(
            status,
            &responses::ErrorPage {
                title,
                session_id: handle.id(),
                dst: format!("{}:{}", session.dst_host, session.dst_port),
                rule: handle.rule(),
                chain: handle.policy_chain(),
                message,
            },
        )
    }

    /// Counts the body of an answer of rurge's own on the handle, before the
    /// record is made (`phase 4 M4 design 10.1`). The bodies are `Full` ones
    /// or empty, so their length is exact. hyper writes no body for a `HEAD`
    /// answered on HTTP/1.1 (`hyper-1.11.1/src/proto/h1/role.rs`), so that
    /// counts none; its HTTP/2 server sends the body it was given whatever the
    /// method (`hyper-1.11.1/src/proto/h2/server.rs`), so a `HEAD` answered
    /// there counts the page's length, which is what the client is handed.
    fn own_body(handle: &SessionHandle, response: &Response<ResponseBody>, h2: bool) {
        if !h2 && handle.method().as_deref() == Some("HEAD") {
            return;
        }
        handle.add_response_body(response.body().size_hint().exact().unwrap_or(0));
    }

    /// Dials the route and starts its hyper client on the tracker
    /// (`phase 4 M1 design 8.4`): the first send and a send after the request
    /// was not written both come through here. `origin` is what the request's
    /// upstream is on the origin side (`the phase 4 / M3a plan's P14`): what
    /// `Conn::origin` holds unless a rewrite changed the target. A decrypted
    /// connection puts the TLS to the origin over the dialled stream first
    /// (`phase 4 M2 design 9.2`), offering `h2` unless `h1_only`, which an
    /// upgrade or a tunnel asks for (`phase 4 M2 design 10.4`, `the phase 4 /
    /// M2b plan's P12`); what the origin chose in ALPN says which client
    /// starts. The dial is not raced against the request's token; what it
    /// brings back is dropped when the token fired meanwhile (`P1`).
    async fn connect(
        &self,
        handle: &Arc<SessionHandle>,
        route: U::Route,
        origin: Option<&OriginTls>,
        h1_only: bool,
    ) -> Result<
        (
            Sender,
            Meter,
            Option<Vec<(String, String)>>,
            Option<SocketAddr>,
        ),
        DialError,
    > {
        let upstream = match self.shared.upstreams.dial(handle, route).await {
            Ok(upstream) => upstream,
            Err(refusal) => return Err(DialError::Refused(refusal)),
        };
        if handle.token().is_cancelled() {
            return Err(DialError::Stopped);
        }
        let meter = Meter::new();
        meter.set(Some(handle.clone()));
        // The dialled stream is metered before TLS wraps it, so a decrypted
        // connection counts what goes over the wire and not the plaintext
        // (`phase 4 M2 design 9.2`, P14). The handshake is not raced against
        // the token: it has `OriginTls::wait` of its own, as the dial has.
        let metered = Metered::new(upstream.stream, meter.clone());
        let sender = match origin {
            // plain HTTP/2 (h2c) is not something rurge speaks: a plain
            // connection is HTTP/1.1 only (`the phase 4 / M2b plan's P9`)
            None => Sender::H1(self.start_h1(metered).await?),
            Some(tls) => {
                let config = if h1_only {
                    Arc::clone(&tls.h1)
                } else {
                    Arc::clone(&tls.config)
                };
                let connector = TlsConnector::from(config);
                let stream =
                    tokio::time::timeout(tls.wait, connector.connect(tls.name.clone(), metered))
                        .await
                        .map_err(|_| DialError::Tls("timed out".to_string()))?
                        .map_err(|e| DialError::Tls(e.to_string()))?;
                if stream.get_ref().1.alpn_protocol() == Some(b"h2") {
                    Sender::H2(self.start_h2(stream).await?)
                } else {
                    Sender::H1(self.start_h1(stream).await?)
                }
            }
        };
        // From here the request counts only its own body (`phase 4 M2 design
        // 10.2`, `the phase 4 / M2b plan's P11`): the connection is shared,
        // and what it spent so far — the TLS handshake, and whatever of the
        // preface went out before this line — stays with the request that
        // dialled it. Nothing may lend the connection again.
        if matches!(sender, Sender::H2(_)) {
            meter.set(None);
        }
        Ok((sender, meter, upstream.forward, upstream.peer))
    }

    /// Starts the HTTP/1.1 client of a fresh upstream connection on the
    /// tracker (`phase 4 M1 design 8.4`): the plain stream a dial brought back
    /// and the TLS stream a decrypted connection put over it both come
    /// through here. The connection runs on the engine's tracker; an inner
    /// task restores the ERROR log for a panic. It finishes no handle: the
    /// response body's wrapper, the request's guard or the relay of an
    /// upgrade do.
    async fn start_h1<T>(&self, io: T) -> Result<SendRequest<ReqBody>, DialError>
    where
        T: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let (sender, conn) = match hyper::client::conn::http1::Builder::new()
            .preserve_header_case(true)
            .handshake(TokioIo::new(io))
            .await
        {
            Ok(pair) => pair,
            Err(e) => return Err(DialError::Handshake(e.to_string())),
        };
        let tracker = self.shared.conn.tracker.clone();
        tracker.spawn(async move {
            let inner = tokio::spawn(async move {
                if let Err(e) = conn.with_upgrades().await {
                    tracing::debug!(error = %e, "upstream connection ended");
                }
            });
            if let Err(e) = inner.await
                && e.is_panic()
            {
                tracing::error!("upstream connection task panicked: {e}");
            }
        });
        Ok(sender)
    }

    /// Starts the HTTP/2 client of a fresh upstream connection on the tracker,
    /// as `start_h1` does for HTTP/1.1 (`phase 4 M2 design 10.2`, `the phase 4 /
    /// M2b plan's P9`). The parameters are hyper's own defaults: nothing keeps
    /// the connection alive with a PING.
    async fn start_h2<T>(&self, io: T) -> Result<http2::SendRequest<ReqBody>, DialError>
    where
        T: AsyncRead + AsyncWrite + Send + Unpin + 'static,
    {
        let (sender, conn) = match http2::Builder::new(Exec(self.shared.conn.tracker.clone()))
            .handshake(TokioIo::new(io))
            .await
        {
            Ok(pair) => pair,
            Err(e) => return Err(DialError::Handshake(e.to_string())),
        };
        let tracker = self.shared.conn.tracker.clone();
        tracker.spawn(async move {
            let inner = tokio::spawn(async move {
                if let Err(e) = conn.await {
                    tracing::debug!(error = %e, "upstream HTTP/2 connection ended");
                }
            });
            if let Err(e) = inner.await
                && e.is_panic()
            {
                tracing::error!("upstream HTTP/2 connection task panicked: {e}");
            }
        });
        Ok(sender)
    }

    /// A new connection for a request sent again, with the failures of the
    /// dial already answered for the client (`phase 4 M1 design 8.6`, `P4`).
    /// `origin` is what the request's upstream is on the origin side
    /// (`the phase 4 / M3a plan's P14`); `h1_only` is what the request needs
    /// of the connection (`the phase 4 / M2b plan's P12`). An HTTP/2
    /// connection it brings is shared under `key` before anything is sent on
    /// it (`the phase 4 / M2b plan's P10`).
    async fn redial(
        &self,
        guard: &Guard,
        pages: Pages,
        route: U::Route,
        key: &mut Option<UpstreamKey<U>>,
        origin: Option<&OriginTls>,
        h1_only: bool,
    ) -> Result<
        (
            Sender,
            Meter,
            Option<Vec<(String, String)>>,
            Option<SocketAddr>,
        ),
        Result<Response<ResponseBody>, Close>,
    > {
        match self.connect(guard.handle(), route, origin, h1_only).await {
            Ok((sender, meter, forward, peer)) => {
                // at once, not when the answer comes: a concurrent request
                // under the same key has to find it while this one is still
                // waiting for its answer (P10)
                if let Sender::H2(shared) = &sender {
                    self.shared.share(key, shared.clone(), peer);
                }
                Ok((sender, meter, forward, peer))
            }
            Err(DialError::Refused(refusal)) => Err(self.answer(guard, refusal, pages).await),
            Err(DialError::Stopped) => Err(Err(Close)),
            Err(DialError::Handshake(e)) => Err(self.failed(
                guard,
                pages,
                format!("upstream handshake failed: {e}"),
                format!("Upstream handshake failed: {e}"),
            )),
            // an origin's certificate or its silence is not the policy's or
            // the proxy's own failure (`phase 4 M2 design 9.2`, P14)
            Err(DialError::Tls(e)) => Err(self.failed(
                guard,
                pages,
                format!("upstream TLS handshake failed: {e}"),
                format!("Upstream TLS handshake failed: {e}"),
            )),
        }
    }

    /// The one send a request sent again gets: on a new connection under the
    /// same route, with the wait for the answer started over (`phase 4 M1
    /// design 8.6`, `P1`). The new connection's parts come back with the
    /// result so that the caller keeps answering on it. The request is fitted
    /// to what that connection speaks, as the first send was (`phase 4 M2
    /// design 10.3`, `the phase 4 / M2b plan's P8`); the idle timeout is the
    /// connection's, as it was for the first send.
    async fn retry(
        &self,
        guard: &Guard,
        pages: Pages,
        route: U::Route,
        mut req: Request<ReqBody>,
        resend: Resend<'_, UpstreamKey<U>>,
    ) -> Result<
        (
            Sent,
            Sender,
            Meter,
            Option<Vec<(String, String)>>,
            Option<SocketAddr>,
        ),
        Result<Response<ResponseBody>, Close>,
    > {
        let Resend {
            form,
            progress,
            key,
            origin,
            h1_only,
            body,
            host,
            noted,
            rewrite,
        } = resend;
        let (mut sender, meter, forward, peer) =
            match self.redial(guard, pages, route, key, origin, h1_only).await {
                Ok(parts) => parts,
                Err(answer) => return Err(answer),
            };
        let handle = guard.handle();
        handle.mark_connected();
        if let Some(peer) = peer {
            handle.trail().set_peer(peer);
        }
        // A connection lent out by turns counts the bytes of whoever holds it;
        // one shared by HTTP/2 counts nothing of its own since it was dialled
        // (`phase 4 M2 design 10.2`, `the phase 4 / M2b plan's P11`).
        if matches!(sender, Sender::H1(_)) {
            meter.set(Some(handle.clone()));
        }
        // what this request counts by itself follows the version it is sent in
        // (`P11`)
        body.set(match sender {
            Sender::H2(_) => Some(handle.clone()),
            Sender::H1(_) => None,
        });
        progress.restart();
        let idle = self.shared.conn.idle;
        // the request goes out on this connection as it would have on the
        // first one: whatever it now speaks is what it is fitted to (`phase 4
        // M2 design 10.3`, `the phase 4 / M2b plan's P8`).
        if let Err(e) = fit(&mut req, sender.version(), form) {
            handle.set_status(StatusCode::BAD_REQUEST.as_u16());
            let response = responses::bad_request("malformed request URI");
            Self::own_body(handle, &response, self.shared.conn.h2);
            handle.finish(SessionOutcome::Failed(format!("bad request uri: {e}")));
            return Err(Ok(response));
        }
        // the rewritten `Host` goes back on this send as on the first, and the
        // note a value that is no authority needs is left once per request
        write_host(
            &mut req,
            host,
            sender.version(),
            rewrite.map(Rewrite::counters),
            noted,
            handle,
        );
        let sent = tokio::select! {
            biased;
            _ = handle.token().cancelled() => return Err(Err(Close)),
            sent = sender.send(req) => sent,
            _ = head_deadline(progress.clone(), idle) => {
                return Err(self.timed_out(guard, pages));
            }
        };
        Ok((sent, sender, meter, forward, peer))
    }

    /// The send failed for good: upstream is counted as failed unless the
    /// error was the client's own, and the client gets the failure page
    /// (`phase 4 M1 design 8.8`).
    fn upstream_failed(
        &self,
        guard: &Guard,
        pages: Pages,
        e: hyper::Error,
    ) -> Result<Response<ResponseBody>, Close> {
        if !e.is_user() {
            guard.handle().mark_upstream_failed();
        }
        self.failed(
            guard,
            pages,
            format!("upstream request failed: {e}"),
            format!("Upstream request failed: {e}"),
        )
    }

    /// Hands an upgraded exchange to a relay on the tracker (`phase 4 M1
    /// design 8.9`): the status and the headers the client needs, the bytes
    /// the upstream read ahead, and the guard, whose handle the relay ends.
    /// The upstream connection is not put back: it is the tunnel now.
    fn promote(
        &self,
        guard: Guard,
        mut resp: Response<Incoming>,
        client: hyper::upgrade::OnUpgrade,
        upstream: hyper::upgrade::OnUpgrade,
        meter: Meter,
        tunnel: bool,
    ) -> Response<ResponseBody> {
        let handle = guard.handle().clone();
        handle.set_status(resp.status().as_u16());
        if tunnel {
            headers::strip(resp.headers_mut(), Keep::NONE);
            // a 2xx to `CONNECT` carries no length: hyper's server voids the
            // answer if one is there (`proto/h1/role.rs`, RFC 9110 §9.3.6)
            resp.headers_mut().remove(header::CONTENT_LENGTH);
        } else {
            headers::strip(
                resp.headers_mut(),
                Keep {
                    upgrade: true,
                    proxy_authorization: false,
                },
            );
        }
        let (parts, _) = resp.into_parts();
        let abort = self.shared.conn.abort.clone();
        let idle = self.shared.conn.idle;
        let shared = self.shared.clone();
        let tracker = self.shared.conn.tracker.clone();
        tracker.spawn(async move {
            let inner = tokio::spawn(async move {
                // the guard lives with the relay: it is what ends the handle
                // if the task is cut off before the relay does
                let _guard = guard;
                let (client, upstream) = tokio::select! {
                    biased;
                    _ = handle.token().cancelled() => {
                        // the server may still be writing the 101; ending the
                        // client connection is what closes it
                        abort.cancel();
                        return;
                    }
                    pair = async { tokio::join!(client, upstream) } => pair,
                };
                let (client, upstream) = match (client, upstream) {
                    (Ok(client), Ok(upstream)) => (client, upstream),
                    (Err(e), _) | (_, Err(e)) => {
                        handle.finish(SessionOutcome::Failed(format!("upgrade failed: {e}")));
                        return;
                    }
                };
                // The bytes hyper read ahead while it parsed the 101 are
                // already counted as down; from here the relay counts, so the
                // meter is cleared before anything reads the upstream again
                // (design 8.9).
                meter.set(None);
                let (client, upstream): (BoxedStream, BoxedStream) = match upstream
                    // A decrypted connection's upstream stream has a TLS layer
                    // over the metered one, so it is no `Metered<BoxedStream>`:
                    // it takes the general branch, and from here the relay
                    // counts what goes over the tunnel (`phase 4 M2 design
                    // 9.5`).
                    .downcast::<TokioIo<Metered<BoxedStream>>>()
                {
                    Ok(parts) => {
                        let hyper::upgrade::Parts { io, read_buf, .. } = parts;
                        let mut client = TokioIo::new(client);
                        if !read_buf.is_empty() {
                            // the client is owed these before the tunnel opens
                            let wrote = tokio::select! {
                                biased;
                                _ = handle.token().cancelled() => None,
                                res = tokio::time::timeout(idle, client.write_all(&read_buf)) => {
                                    Some(res)
                                }
                            };
                            match wrote {
                                None => {
                                    abort.cancel();
                                    return;
                                }
                                Some(Ok(Ok(()))) => {}
                                Some(Ok(Err(e))) => {
                                    handle.finish(SessionOutcome::Failed(format!(
                                        "upgrade failed: {e}"
                                    )));
                                    return;
                                }
                                Some(Err(_)) => {
                                    handle.finish(SessionOutcome::Failed(
                                        "upgrade failed: writing to the client timed out"
                                            .to_string(),
                                    ));
                                    return;
                                }
                            }
                        }
                        (Box::new(client), Box::new(io.into_inner()))
                    }
                    Err(upstream) => (
                        Box::new(TokioIo::new(client)),
                        Box::new(TokioIo::new(upstream)),
                    ),
                };
                shared
                    .upstreams
                    .relay(client, upstream, handle.clone())
                    .await;
            });
            if let Err(e) = inner.await
                && e.is_panic()
            {
                tracing::error!("upgrade relay panicked: {e}");
            }
        });
        Response::from_parts(parts, responses::empty())
    }
}

/// One request's session, worked out before its handle is made.
struct Prepared<L> {
    session: SessionInfo,
    forwardable: bool,
    lease: Option<L>,
    /// The request named an address of rurge's own with no name behind it: it
    /// is answered as a failure once the rules have seen it (`design 9`).
    unknown: bool,
}

/// Why a fresh upstream connection could not be had (`phase 4 M1 design 8.4`).
enum DialError {
    /// The engine's `dial` refused, unanswered (`P4`).
    Refused(Refusal),
    /// The request's token fired while the connection was being dialled: the
    /// dial is not raced against it, but what it brings back is dropped (`P1`).
    Stopped,
    /// The stream was there, hyper's handshake was not.
    Handshake(String),
    /// The TLS handshake with the origin did not finish, or the origin's
    /// certificate was not accepted (`phase 4 M2 design 9.2`).
    Tls(String),
}

/// The three ways one send can end (`phase 4 M1 design 8.6`).
enum Sent {
    /// A response head came back.
    Answered(Response<Incoming>),
    /// The request was never written and is handed back whole, to be sent
    /// again on another connection.
    NotWritten(Request<ReqBody>, hyper::Error),
    /// The request may have been written; a second attempt has to be built
    /// from its head, if the request allows one at all.
    Failed(hyper::Error),
}

/// What a request sent again brings from its first send: the form it names
/// itself in, how far it got, the key its upstream connection is shared or
/// pooled under, and what that connection has to speak (`phase 4 M1 design
/// 8.6`, `phase 4 M2 design 10.2`, 10.3). Grouped so that `retry` stays within
/// clippy's argument count (`the phase 4 / M2b plan's execution record row
/// 25`).
struct Resend<'a, K> {
    form: &'a Form,
    progress: &'a Arc<Progress>,
    /// The key, until a connection that carries this request takes it over
    /// (`the phase 4 / M2b plan's P10`). What `dial` chose and the origin side
    /// the request reached (`the phase 4 / M3a plan's P14`).
    key: &'a mut Option<K>,
    /// What the request's upstream is on the origin side (`the phase 4 / M3a
    /// plan's P14`): the new connection is dialled with it, as the first was.
    origin: Option<&'a OriginTls>,
    /// An upgrade or a tunnel needs an upstream that speaks HTTP/1.1
    /// (`phase 4 M2 design 10.4`, `the phase 4 / M2b plan's P12`).
    h1_only: bool,
    /// What the request counts its own body and answer as, once it is sent on
    /// a shared HTTP/2 connection (`the phase 4 / M2b plan's P11`).
    body: &'a Meter,
    /// The `Host` a header rule rewrote, for the send that follows the one it
    /// was rewritten before (`phase 4 M3 design 7.4`, `the phase 4 / M3a
    /// plan's P15`).
    host: Option<&'a HeaderValue>,
    /// Whether the note a `Host` that cannot be an HTTP/2 authority needs was
    /// left already, so that one request leaves one
    /// (`the phase 4 / M3a plan's execution record row 44`).
    noted: &'a mut bool,
    /// The generation's rules, for the count a note leaves
    /// (`the phase 4 / M3a plan's P11`).
    rewrite: Option<&'a Rewrite>,
}

/// The upstream connection one request is sent on, in the version it speaks
/// (`phase 4 M2 design 10.2`, `the phase 4 / M2b plan's P9`): an HTTP/1.1
/// connection of the pool, which one request holds at a time, or one of the
/// streams of a shared HTTP/2 connection.
enum Sender {
    H1(SendRequest<ReqBody>),
    H2(http2::SendRequest<ReqBody>),
}

impl Sender {
    /// The version the request is fitted to before it is sent (`phase 4 M2
    /// design 10.3`, `the phase 4 / M2b plan's P8`).
    fn version(&self) -> http::Version {
        match self {
            Sender::H1(_) => http::Version::HTTP_11,
            Sender::H2(_) => http::Version::HTTP_2,
        }
    }

    /// Sends one request and tells the caller whether it was written
    /// (`phase 4 M1 design 8.6`). Both versions hand a request back whole, or
    /// none of it, through the same `TrySendError`.
    async fn send(&mut self, req: Request<ReqBody>) -> Sent {
        let sent = match self {
            Sender::H1(sender) => sender.try_send_request(req).await,
            Sender::H2(sender) => sender.try_send_request(req).await,
        };
        match sent {
            Ok(resp) => Sent::Answered(resp),
            Err(mut e) => match e.take_message() {
                Some(req) => Sent::NotWritten(req, e.into_error()),
                None => Sent::Failed(e.into_error()),
            },
        }
    }
}

/// Whether the upstream refused the request without handling it (`the phase 4
/// / M2b plan's P13`): h2's `REFUSED_STREAM`, or a GOAWAY from the origin that
/// says this stream was not processed (RFC 9113 §8.7, which is what h2 makes
/// of a stream id beyond the last one a received GOAWAY named). Such a request
/// may be sent again whole. The `h2::Error` sits at the first layer of
/// `hyper::Error` today; the walk does not count on it.
fn refused(e: &hyper::Error) -> bool {
    let mut source = StdError::source(e);
    while let Some(error) = source {
        if let Some(h2) = error.downcast_ref::<h2::Error>() {
            return h2.reason() == Some(h2::Reason::REFUSED_STREAM)
                || (h2.is_go_away() && h2.is_remote());
        }
        source = StdError::source(error);
    }
    false
}

/// What a request or response script is called in a record's note (`phase 5 M3
/// design 9.5`, 12): its name when that reads as one, and a phrase that names
/// no script at all when it does not — a name's place may hold a link with a
/// token in it, and a note may be read by anyone.
fn label(kind: &str, name: &str) -> String {
    if rurge_config::policy::is_name(name) && !name.is_empty() {
        format!("{kind} script `{name}`")
    } else {
        format!("an {kind} script")
    }
}

/// Hands the `console` lines of one run to the record (`phase 5 M3 design
/// 9.5`): at most `scripts::LOG_LINES` of them, each cut at
/// `scripts::LOG_LINE_MAX` bytes, and one more line counting both lines
/// already dropped upstream and any remainder here — a run cannot write a
/// record full.
fn note_log(handle: &Arc<SessionHandle>, label: &str, log: Vec<String>, dropped: usize) {
    let mut lines = log.into_iter();
    for _ in 0..scripts::LOG_LINES {
        let Some(line) = lines.next() else {
            if dropped > 0 {
                handle.add_note(format!("{label}: … {dropped} more lines"));
            }
            return;
        };
        handle.add_note(format!("{label}: {}", cut(line)));
    }
    let more = dropped.saturating_add(lines.count());
    if more > 0 {
        handle.add_note(format!("{label}: … {more} more lines"));
    }
}

/// `line` cut at `scripts::LOG_LINE_MAX` bytes on a character's boundary, with
/// `scripts::CUT` after it (`phase 5 M3 design 9.5`): a line of a script's is
/// no place to split a character in, and a line already truncated upstream
/// (`<= LOG_LINE_MAX + CUT.len()` ending with `CUT`) is kept intact rather
/// than sliced through its `" [truncated]"` marker.
fn cut(line: String) -> String {
    if line.len() <= scripts::LOG_LINE_MAX {
        return line;
    }
    if line.len() <= scripts::LOG_LINE_MAX + scripts::CUT.len() && line.ends_with(scripts::CUT) {
        return line;
    }
    let mut end = scripts::LOG_LINE_MAX;
    // a boundary is at or before the limit, and byte 0 is always one
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let mut cut = line;
    cut.truncate(end);
    cut.push_str(scripts::CUT);
    cut
}

/// The first script of `scripts` whose pattern matches one of `urls`, with the
/// parameters it was defined with (`phase 5 M3 design 7.2`, 8.1, the phase 5 /
/// M3a plan's P5 and P6, their second and first steps): `kind` says which side
/// it is, for the note. A pattern that hits its backtracking limit is skipped
/// with a note and the next script is asked, as a rewrite rule that hits it is
/// skipped (`phase 5 M3 design 7.2`, the design's nineteenth section, its
/// sixth item).
fn pick_script(
    scripts: &[Arc<Script>],
    kind: &str,
    urls: &[String],
    handle: &Arc<SessionHandle>,
) -> Option<(Arc<Script>, rurge_config::script::HttpScript)> {
    for script in scripts {
        // `HttpScripting::new` keeps each list to its own kind, so the other
        // arms are unreachable whatever the line said
        let http = match (&script.kind, kind) {
            (rurge_config::script::ScriptKind::HttpRequest(http), "http-request") => http,
            (rurge_config::script::ScriptKind::HttpResponse(http), "http-response") => http,
            _ => continue,
        };
        // the list of candidates is finite, and a match or an expression that
        // gives up ends the walk over it
        let mut matched = false;
        let mut limited = false;
        for url in urls {
            match http.pattern.regex.is_match(url) {
                Ok(true) => {
                    matched = true;
                    break;
                }
                Ok(false) => {}
                Err(_) => {
                    limited = true;
                    break;
                }
            }
        }
        if limited {
            handle.add_note(format!(
                "{} skipped: the regular expression hit its backtracking limit",
                label(kind, &script.name)
            ));
            continue;
        }
        if matched {
            return Some((Arc::clone(script), http.clone()));
        }
    }
    None
}

/// The methods a request may be sent again after it was written (RFC 9110
/// §9.2.2, `phase 4 M1 design 8.6`).
fn is_idempotent(method: &http::Method) -> bool {
    matches!(
        *method,
        http::Method::GET
            | http::Method::HEAD
            | http::Method::OPTIONS
            | http::Method::TRACE
            | http::Method::PUT
            | http::Method::DELETE
    )
}

/// Hands the notes one rewrite left to the request's record, counting the ones
/// that were skipped (`the phase 4 / M3a plan's P11`): the record says which
/// rule acted, and nothing of a header value, a query string or the gateway's
/// address is in them (`phase 4 M3 design 8.5`).
fn note_rewrites(handle: &Arc<SessionHandle>, rewrite: &Rewrite, notes: Vec<crate::rewrite::Note>) {
    for note in notes {
        if matches!(note, crate::rewrite::Note::Skipped(_)) {
            rewrite.counters().skipped();
        }
        handle.add_note(note.text().to_string());
    }
}

/// Writes a `Host` a header rule rewrote back once the request's form is
/// settled (`phase 4 M3 design 7.4`, `the phase 4 / M3a plan's P15`), leaving
/// the note a value that cannot be an HTTP/2 authority needs. `noted` keeps
/// that note to one per request: the first send and a send after it write the
/// same value back.
fn write_host<B>(
    req: &mut Request<B>,
    host: Option<&HeaderValue>,
    version: http::Version,
    counters: Option<&crate::rewrite::RewriteCounters>,
    noted: &mut bool,
    handle: &Arc<SessionHandle>,
) {
    let Some(host) = host else { return };
    if write_back_host(req, host, version) || *noted {
        return;
    }
    *noted = true;
    if let Some(counters) = counters {
        counters.skipped();
    }
    handle.add_note(
        "Header Rewrite skipped: the rewritten Host is not a valid HTTP/2 authority".to_string(),
    );
}

/// Whether a request asks for an upgrade (WebSocket, `phase 4 M1 design 8.9`):
/// HTTP/1.1, an `Upgrade` header, and a `Connection` that lists the `upgrade`
/// token. The same reading Go's reverse proxy makes.
fn wants_upgrade<B>(req: &Request<B>) -> bool {
    req.version() == http::Version::HTTP_11
        && req.headers().contains_key(header::UPGRADE)
        && req
            .headers()
            .get_all(header::CONNECTION)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
}

/// The URL a captured request is written down with (`phase 4 M4 design 6.1`):
/// the one the connection came with, or for a `CONNECT` -- which has none --
/// the authority of its request line, so that a tunnel says where it went
/// (`M4-D26`).
fn captured_url<B>(url: Option<&str>, req: &Request<B>) -> String {
    if let Some(url) = url {
        return url.to_string();
    }
    match req.uri().authority() {
        Some(authority) => authority.to_string(),
        None => String::new(),
    }
}

/// A request's head alone, kept so that an idempotent request with no body can
/// be built again after its connection cut it off (`phase 4 M1 design 8.6`).
fn head_of<B>(req: &Request<B>) -> Request<()> {
    let mut head = Request::builder()
        .method(req.method().clone())
        .version(req.version())
        .uri(req.uri().clone())
        .body(())
        .expect("a request's own head is a valid request");
    *head.headers_mut() = req.headers().clone();
    head
}

/// The request of a kept head, with no body at all (`phase 4 M1 design 8.6`).
fn with_empty_body(head: Request<()>) -> Request<ReqBody> {
    let (parts, _) = head.into_parts();
    Request::from_parts(
        parts,
        http_body_util::Empty::<Bytes>::new()
            .map_err(|never| match never {})
            .boxed(),
    )
}

/// The three prefixes a failed connection's page and record start with, by the
/// kind of failure (`phase 4 M1 design 8.8`).
fn failure_prefix(kind: FailKind) -> &'static str {
    match kind {
        FailKind::Dns => "DNS lookup failed",
        FailKind::Timeout => "Connection timed out",
        FailKind::Connect | FailKind::Other => "Connection failed",
    }
}

/// The path and query of a URI, or `/`.
pub(crate) fn path_and_query(uri: &Uri) -> &str {
    uri.path_and_query().map(|p| p.as_str()).unwrap_or("/")
}

/// The URL of a request and the host the rules see (`phase 4 M1 design 8.3`,
/// P22): an absolute-form request line for both, or `Host` and the request
/// line's path for an origin-form one. `scheme` is what a decrypted
/// connection's URLs start with, whatever an absolute request line writes
/// (`phase 4 / M2a plan P13`).
fn form_of<B>(
    req: &Request<B>,
    fallback: (&HostName, u16),
    scheme: &str,
) -> (String, Option<String>) {
    if req.uri().scheme().is_some()
        && let Some(authority) = req.uri().authority()
    {
        return (
            format!(
                "{scheme}://{}{}",
                headers::host_port(authority),
                path_and_query(req.uri())
            ),
            Some(authority.host().to_ascii_lowercase()),
        );
    }
    let path = path_and_query(req.uri());
    if let Some(authority) = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<http::uri::Authority>().ok())
    {
        return (
            format!("{scheme}://{}{}", headers::host_port(&authority), path),
            Some(authority.host().to_ascii_lowercase()),
        );
    }
    let default_port = default_port(scheme);
    (
        format!(
            "{scheme}://{}{}",
            origin_authority(fallback.0, fallback.1, default_port),
            path
        ),
        None,
    )
}

/// The port a request's URL leaves out when the connection's target names
/// none: 80 over plain HTTP, 443 over TLS (`phase 4 M2 design 9.1`).
pub(crate) fn default_port(scheme: &str) -> u16 {
    if scheme == "https" { 443 } else { 80 }
}

/// A target as a URL can carry it: the port unless it is `default_port`, and
/// an IPv6 address in brackets (`HostName`'s own display has none,
/// `types.rs`).
pub(crate) fn origin_authority(host: &HostName, port: u16, default_port: u16) -> String {
    let host = match host {
        HostName::Domain(d) => d.clone(),
        HostName::Ip(IpAddr::V6(v6)) => format!("[{v6}]"),
        HostName::Ip(IpAddr::V4(v4)) => v4.to_string(),
    };
    if port == default_port {
        host
    } else {
        format!("{host}:{port}")
    }
}

/// Turns the fake address a listener request names back into its name (`phase
/// 4 M1 design 9`, R27): the request line and, where it names the same
/// address, the `Host` header follow.
fn rename<B>(req: &mut Request<B>, authority: &http::uri::Authority, name: &str) {
    let port = authority.port_u16();
    let host_with_port = |port: Option<u16>| match port {
        Some(p) => format!("{name}:{p}"),
        None => name.to_string(),
    };
    let line = host_with_port(port);
    if let Ok(uri) = format!("http://{line}{}", path_and_query(req.uri())).parse::<Uri>() {
        *req.uri_mut() = uri;
    }
    let named = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<http::uri::Authority>().ok())
        .filter(|host| host.host().eq_ignore_ascii_case(authority.host()))
        .map(|host| host_with_port(host.port_u16()));
    if let Some(named) = named
        && let Ok(value) = HeaderValue::from_str(&named)
    {
        req.headers_mut().insert(header::HOST, value);
    }
}

/// The parts of an upstream connection the request that used it hands back
/// to the pool once the response body is over (`design 8.5`, 10.1).
struct Outing<K> {
    /// The key of a pooled HTTP/1.1 connection; `None` for a shared HTTP/2
    /// one, and for an HTTP/1.1 connection whose key a send on HTTP/2 took
    /// over (`the phase 4 / M2b plan's P10`). What `dial` chose and the origin
    /// side the request reached: the pool keeps the two together
    /// (`the phase 4 / M3a plan's P14`).
    key: Option<K>,
    /// HTTP/1.1's connection or HTTP/2's shared one (`phase 4 M2 design 10.2`):
    /// only the first goes back to the pool (`the phase 4 / M2b plan's P10`).
    sender: Sender,
    meter: Meter,
    peer: Option<SocketAddr>,
    forward: Option<Vec<(String, String)>>,
}

/// The upstream side of a response on its way to the client (`phase 4 M2 design
/// 10.5`, `the phase 4 / M2b plan's P14`): the answer's body and the connection
/// it came on. It sits in a slot `Tail` shares with its watchdog, so that either
/// can let the upstream go — a client that stopped reading, a killed request,
/// a stop — and the other one then stops polling a body whose upstream is gone.
struct UpstreamBody<K> {
    inner: ReadAhead<Incoming>,
    outing: Box<Outing<K>>,
}

/// Rewrites a request into the form the origin expects: origin-form URI, a
/// `Host` header matching the request target (`RFC 9112 §3.2.2`).
fn origin_form<B>(req: &mut Request<B>) -> Result<(), http::Error> {
    let authority = req.uri().authority().map(headers::host_port);
    let path = path_and_query(req.uri()).to_string();
    *req.uri_mut() = path.parse::<Uri>()?;
    // the request target wins over whatever `Host` the client sent
    if let Some(a) = authority
        && let Ok(v) = HeaderValue::from_str(&a)
    {
        req.headers_mut().insert(header::HOST, v);
    }
    Ok(())
}

/// Keeps a request in absolute form for an upstream HTTP proxy
/// (`always-use-connect = false`): the URI is rebuilt without userinfo,
/// `Host` follows the request target, and `extra` — the upstream's
/// `Proxy-Authorization` and configured headers — replaces same-name headers,
/// `Host` included (manual: Policies › HTTP).
fn absolute_form<B>(req: &mut Request<B>, extra: &[(String, String)]) -> Result<(), http::Error> {
    let authority = req
        .uri()
        .authority()
        .map(headers::host_port)
        .unwrap_or_default();
    let path = path_and_query(req.uri()).to_string();
    *req.uri_mut() = format!("http://{authority}{path}").parse::<Uri>()?;
    if let Ok(v) = HeaderValue::from_str(&authority) {
        req.headers_mut().insert(header::HOST, v);
    }
    for (name, value) in extra {
        let (Ok(name), Ok(value)) = (
            HeaderName::try_from(name.as_str()),
            HeaderValue::from_str(value),
        ) else {
            // the outbound validated its templates; whatever the http crate
            // still refuses is dropped rather than sent malformed. The name
            // only, Debug-escaped; the value is a credential.
            tracing::debug!(name = ?name, "dropped an upstream proxy header");
            continue;
        };
        req.headers_mut().insert(name, value);
    }
    Ok(())
}

/// The body of a response on its way to the client that failed upstream
/// (`the phase 4 / M2b plan's execution record row 48`): the text alone,
/// because hyper takes the HTTP/2 reason to reset the client's stream by from
/// the error's cause chain (`hyper-1.11.1/src/error.rs`), and an upstream's own
/// reason must not reach the client — `REFUSED_STREAM` says the request was not
/// handled and may be sent again (`RFC 9113 §8.7`), when its answer had begun.
#[derive(Debug)]
struct UpstreamBodyFailed(String);

impl std::fmt::Display for UpstreamBodyFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UpstreamBodyFailed {}

/// A body that went `Conn::idle` without a frame (`phase 4 M1 design 8.10`).
/// hyper takes an error out of a body it writes as a user error, so a client's
/// upload that stalls is no failure of upstream's.
#[derive(Debug)]
struct Stalled(&'static str);

impl std::fmt::Display for Stalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Stalled {}

/// How far a body got, for the two idle timeouts of a request (`phase 4 M1
/// design 8.10`): when it last handed a frame on, and whether its last poll
/// found its source empty. hyper polls a body again whenever it can take more
/// (`proto/h1/dispatch.rs`, `poll_write`), so a body whose last poll handed a
/// frame on waits for its reader, and one whose last poll found nothing waits
/// for its source.
struct Progress {
    /// The clock every other field counts from. It never moves, so that a
    /// request sent again on a new connection can start its count over
    /// without a lock (`restart`).
    epoch: tokio::time::Instant,
    /// Milliseconds since `epoch` at which this attempt started. Zero for the
    /// first one.
    started: AtomicU64,
    /// Milliseconds since `started` of the last frame handed on, or of the
    /// end; zero until the first frame moves it.
    last: AtomicU64,
    /// The last poll found the source empty.
    waiting_on_source: AtomicBool,
}

impl Progress {
    fn new() -> Arc<Progress> {
        Arc::new(Progress {
            epoch: tokio::time::Instant::now(),
            started: AtomicU64::new(0),
            last: AtomicU64::new(0),
            waiting_on_source: AtomicBool::new(false),
        })
    }

    /// How long this attempt has been going.
    fn since_started(&self) -> Duration {
        self.epoch
            .elapsed()
            .saturating_sub(Duration::from_millis(self.started.load(Ordering::Relaxed)))
    }

    /// A request sent again on a new connection starts its wait for the
    /// response head over: the dial of the new connection is no upload and no
    /// late answer (`phase 4 M1 design 8.6`).
    fn restart(&self) {
        self.started
            .store(self.epoch.elapsed().as_millis() as u64, Ordering::Relaxed);
        self.last.store(0, Ordering::Relaxed);
        self.waiting_on_source.store(false, Ordering::Relaxed);
    }

    /// A frame was handed on, or the body reached its end.
    fn moved(&self) {
        self.last
            .store(self.since_started().as_millis() as u64, Ordering::Relaxed);
        self.waiting_on_source.store(false, Ordering::Relaxed);
    }

    /// The last poll found the source empty.
    fn waiting(&self) {
        self.waiting_on_source.store(true, Ordering::Relaxed);
    }

    fn is_waiting(&self) -> bool {
        self.waiting_on_source.load(Ordering::Relaxed)
    }

    /// How much of `idle` is left before the body counts as stopped.
    fn remaining(&self, idle: Duration) -> Duration {
        let last = Duration::from_millis(self.last.load(Ordering::Relaxed));
        (last + idle).saturating_sub(self.since_started())
    }
}

/// Waits for the response head with the request's body in mind (`phase 4 M1
/// design 8.10`): a head that does not come while the body is not moving is
/// late; one that does not come while the body waits for the client is not,
/// because `Idle` times that wait itself.
async fn head_deadline(progress: Arc<Progress>, idle: Duration) {
    loop {
        if progress.is_waiting() {
            // the body waits for the client: `Idle` is the one to time that
            tokio::time::sleep(idle).await;
            continue;
        }
        let remaining = progress.remaining(idle);
        if remaining.is_zero() {
            return;
        }
        tokio::time::sleep(remaining).await;
    }
}

/// The body of a request being sent upstream, with `Conn::idle` allowed
/// between two of its frames (`phase 4 M1 design 8.10`). `is_end_stream` and
/// `size_hint` are the inner body's: hyper's client decides by them whether
/// there is a body to frame, and a wrapper that hid an empty body would send
/// a `GET` chunked.
struct Idle<B> {
    inner: B,
    idle: Duration,
    /// Started by the first poll, not by `new`: a request sent again on a new
    /// connection must not count the dial of that connection as an upload
    /// that stopped (`phase 4 M1 design 8.6`).
    deadline: Option<Pin<Box<Sleep>>>,
    /// What the wait for the response head reads (`design 8.10`).
    progress: Arc<Progress>,
    /// Counts the bytes of this request's body as its own, on a shared HTTP/2
    /// connection (`phase 4 M2 design 10.2`, `the phase 4 / M2b plan's P11`).
    body: Meter,
    /// Takes the request's body as it goes by, when the request is captured
    /// (`phase 4 M4 design 6.1`).
    tap: Option<CaptureTap>,
    /// The session that records this request: the bytes of its body go on the
    /// handle as they are handed over, so that the record made when the
    /// session ends counts them (`phase 4 M4 design 10.1`).
    handle: Arc<SessionHandle>,
}

impl<B> Idle<B> {
    fn new(
        inner: B,
        idle: Duration,
        progress: Arc<Progress>,
        body: Meter,
        tap: Option<CaptureTap>,
        handle: Arc<SessionHandle>,
    ) -> Idle<B> {
        Idle {
            inner,
            idle,
            deadline: None,
            progress,
            body,
            tap,
            handle,
        }
    }
}

impl<B> Body for Idle<B>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: Into<BoxError>,
{
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = self.get_mut();
        if this.inner.is_end_stream() {
            return Poll::Ready(None);
        }
        let idle = this.idle;
        let deadline = this
            .deadline
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(idle)));
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                deadline
                    .as_mut()
                    .reset(tokio::time::Instant::now() + this.idle);
                this.progress.moved();
                // a data frame is this request's body; trailers are not bytes
                // of it (`the phase 4 / M2b plan's P11`)
                if let Some(data) = frame.data_ref() {
                    this.body.count_up(data.len() as u64);
                    // the record made when the session ends counts the bytes
                    // handed over so far (`phase 4 M4 design 10.1`)
                    this.handle.add_request_body(data.len() as u64);
                    // the same data, kept as the captured request's body; the
                    // trailers after it are not its body (`phase 4 M4 design
                    // 6.1`)
                    if let Some(tap) = &this.tap {
                        tap.chunk(data);
                    }
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Poll::Ready(Some(Err(e))) => Poll::Ready(Some(Err(e.into()))),
            Poll::Ready(None) => {
                this.progress.moved();
                Poll::Ready(None)
            }
            Poll::Pending => {
                this.progress.waiting();
                if deadline.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(Some(Err(Box::new(Stalled("request body stalled")))));
                }
                Poll::Pending
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// Watches the client while a body is on its way to it (`design 8.10, 8.11`):
/// a client that stopped reading never polls the body again, so `kill`, a stop
/// and the idle timeout could not be seen from `poll_frame`. The watchdog ends
/// them: the connection goes at once, and the guard says how the request
/// ended.
///
/// On HTTP/2 a request ends with its stream, not the client's connection
/// (`phase 4 M2 design 10.5`, `the phase 4 / M2b plan's P14`): what is in
/// `slot` is let go and `abort` is left alone — except for a stop, which takes
/// the whole connection anyway, and must not wait for a stream nobody reads.
///
/// It takes the body's slot rather than the body: `Tail` keeps an upstream
/// connection there, and a `[Map Local]` answer keeps the file it reads (the
/// phase 4 / M3b plan's P16).
fn watch_the_client<T: Send + 'static>(
    conn: &Conn,
    handle: &Arc<SessionHandle>,
    left: &'static str,
    progress: Arc<Progress>,
    idle: Duration,
    slot: Arc<Mutex<Option<T>>>,
    done: CancellationToken,
) {
    let handle = handle.clone();
    let request = handle.token().clone();
    let abort = conn.abort.clone();
    let tracker = conn.tracker.clone();
    let h2 = conn.h2;
    let connection = conn.token.clone();
    tracker.spawn(async move {
        let inner = tokio::spawn(async move {
            loop {
                // What to sleep for, and whether that sleep is a deadline at
                // all: a body waiting for upstream is the body's own to time,
                // so the watchdog only sleeps and looks again.
                let sleep_for = if progress.is_waiting() {
                    idle
                } else {
                    let remaining = progress.remaining(idle);
                    if remaining.is_zero() {
                        handle.finish(SessionOutcome::Failed("client stopped reading".to_string()));
                        tracing::debug!("a client stopped reading its response");
                        if h2 {
                            // the body is let go, and the client's stream is
                            // reset when hyper polls the body again (`the phase
                            // 4 / M2b plan's P14`)
                            let held = slot.lock().expect("upstream body").take();
                            drop(held);
                        } else {
                            abort.cancel();
                        }
                        return;
                    }
                    remaining
                };
                tokio::select! {
                    biased;
                    _ = done.cancelled() => return,
                    _ = request.cancelled() => {
                        // A stop takes every stream of the connection, so the
                        // connection goes; a kill ends this stream alone
                        // (`phase 4 M2 design 10.5`).
                        if h2 && !connection.is_cancelled() {
                            let held = slot.lock().expect("upstream body").take();
                            handle.finish(outcome_of(&handle, &connection, left));
                            drop(held);
                        } else {
                            abort.cancel();
                        }
                        return;
                    }
                    _ = tokio::time::sleep(sleep_for) => {}
                }
            }
        });
        if let Err(e) = inner.await
            && e.is_panic()
        {
            tracing::error!("response watchdog panicked: {e}");
        }
    });
}

/// The body of a response on its way to the client (`phase 4 M1 design 8.2,
/// 8.10`): it ends the request when the body is read, puts the upstream
/// connection back into the pool, and ends both when the body stalls or the
/// request is cancelled.
struct Tail<U: Upstreams> {
    tap: Option<CaptureTap>,
    /// The upstream, `None` once it was let go — by `complete`, `fail`, `stop`
    /// or the watchdog (`phase 4 M2 design 10.5`, `the phase 4 / M2b plan's
    /// P14`). The lock is held for one poll at a time and never across
    /// `complete`, `fail` or `stop`, which take from it themselves.
    up: Arc<Mutex<Option<UpstreamBody<UpstreamKey<U>>>>>,
    idle: Duration,
    deadline: Pin<Box<Sleep>>,
    /// The request's token: `kill` and a stop end the exchange here, because
    /// ending one response on HTTP/1.1 means ending the client connection.
    cancelled: Pin<Box<tokio_util::sync::WaitForCancellationFutureOwned>>,
    /// How far the body got, for the watchdog that watches the client
    /// (`design 8.10`).
    progress: Arc<Progress>,
    /// Counts the bytes of this request's answer as its own, on a shared
    /// HTTP/2 connection (`phase 4 M2 design 10.2`, `the phase 4 / M2b plan's
    /// P11`).
    body: Meter,
    /// Fired when the body is over (or the body is dropped): the watchdog
    /// stops caring.
    watchdog: CancellationToken,
    guard: Guard,
    shared: Arc<Shared<U>>,
    /// The body was read to its end: `is_end_stream` says this and nothing
    /// else, so that a body whose upstream the watchdog let go — and whose one
    /// error has not been handed on yet — is not taken for a finished one
    /// (`the phase 4 / M2b plan's P14`).
    reached_end: bool,
    /// Nothing more will be handed on: the body ended, or its one error went.
    done: bool,
}

impl<U: Upstreams> Tail<U> {
    fn new(
        inner: ReadAhead<Incoming>,
        guard: Guard,
        shared: Arc<Shared<U>>,
        outing: Outing<UpstreamKey<U>>,
        body: Meter,
        tap: Option<CaptureTap>,
    ) -> Tail<U> {
        let idle = shared.conn.idle;
        let cancelled = Box::pin(guard.handle().token().clone().cancelled_owned());
        let progress = Progress::new();
        let watchdog = CancellationToken::new();
        let up = Arc::new(Mutex::new(Some(UpstreamBody {
            inner,
            outing: Box::new(outing),
        })));
        let mut tail = Tail {
            tap,
            up,
            idle,
            deadline: Box::pin(tokio::time::sleep(idle)),
            cancelled,
            progress,
            body,
            watchdog,
            guard,
            shared,
            reached_end: false,
            done: false,
        };
        // hyper drops a body whose `is_end_stream` is true without polling it
        // (`proto/h1/dispatch.rs`): a response that arrives with no body at
        // all is read to its end here, where it can still be ended properly
        let empty = tail
            .up
            .lock()
            .expect("upstream body")
            .as_ref()
            .is_some_and(|up| up.inner.is_end_stream());
        if empty {
            tail.complete();
        } else {
            tail.watch_the_client();
        }
        tail
    }

    /// Takes the upstream out of the slot, letting nothing go while the lock
    /// is held (`the phase 4 / M2b plan's P14`).
    fn take_upstream(&self) -> Option<UpstreamBody<UpstreamKey<U>>> {
        self.up.lock().expect("upstream body").take()
    }

    /// Starts the watchdog of the free `watch_the_client` (`phase 4 M1 design
    /// 8.10`, 8.11), with this body's slot for the upstream it may let go.
    fn watch_the_client(&self) {
        watch_the_client(
            &self.shared.conn,
            self.guard.handle(),
            self.guard.left,
            self.progress.clone(),
            self.idle,
            self.up.clone(),
            self.watchdog.clone(),
        );
    }

    /// The body was read to its end: the request is complete, and the
    /// upstream connection goes back to the pool unless it closed.
    fn complete(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        self.reached_end = true;
        self.watchdog.cancel();
        self.guard.handle().finish(SessionOutcome::Completed);
        if let Some(UpstreamBody { outing, .. }) = self.take_upstream() {
            let Outing {
                key,
                sender,
                meter,
                peer,
                forward,
            } = *outing;
            meter.set(None);
            // a shared HTTP/2 connection is never put back: the next request
            // under its key finds it where it is (`the phase 4 / M2b plan's
            // P10`), and one whose key a send on HTTP/2 took over has none
            if let (Some(key), Sender::H1(sender)) = (key, sender)
                && !sender.is_closed()
            {
                let pooled = Pooled {
                    sender,
                    meter,
                    peer,
                    forward,
                };
                self.shared
                    .pool
                    .lock()
                    .expect("pool")
                    .put(key, pooled, Instant::now());
            }
        }
    }

    /// The body failed or stalled: the request fails, and the upstream
    /// connection is not lent again (dropping the sender closes it).
    fn fail(&mut self, message: String) {
        if self.done {
            return;
        }
        self.done = true;
        self.watchdog.cancel();
        self.take_upstream();
        self.guard.handle().finish(SessionOutcome::Failed(message));
    }

    /// The request's token fired: the guard says how it ends.
    fn stop(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        self.watchdog.cancel();
        self.take_upstream();
        self.guard.retire();
    }
}

impl<U: Upstreams> Drop for Tail<U> {
    /// The body went away without a word (hyper dropped it): there is nothing
    /// left for the watchdog to watch, and the upstream goes with it, as it did
    /// when it was a field of its own (`the phase 4 / M2b plan's P14`).
    fn drop(&mut self) {
        self.watchdog.cancel();
        let upstream = self.up.lock().expect("upstream body").take();
        drop(upstream);
    }
}

/// How much of a `[Map Local]` file one read takes: a block of its own, copied
/// into a `Bytes` before the lock goes (`phase 4 M3 design 10.3`, the phase 4 /
/// M3b plan's P16).
const LOCAL_BLOCK: usize = 64 * 1024;

/// The body of a `[Map Local]` answer that reads a file as the client takes it
/// (`phase 4 M3 design 10.3`, the phase 4 / M3b plan's P16): the file is opened
/// per request, a block at a time goes out, the request ends when the file
/// does, and a file that became shorter or stalls ends the answer with an
/// error.
struct LocalFile {
    /// The file, read no further than the length it had when it was opened,
    /// `None` once it was let go — by `complete`, `fail`, `stop` or the
    /// watchdog. One read at a time, and never across any of those.
    file: Arc<Mutex<Option<tokio::io::Take<tokio::fs::File>>>>,
    /// The path the file was opened at, which is what a record names, never
    /// a byte of the file: a relative one in the line was joined to the main
    /// profile's directory when the profile was read (`phase 4 M3 design
    /// 10.1`).
    path: PathBuf,
    /// How many bytes of the file the answer still owes the client.
    left: u64,
    idle: Duration,
    deadline: Pin<Box<Sleep>>,
    /// The request's token: `kill` and a stop end the answer here.
    cancelled: Pin<Box<tokio_util::sync::WaitForCancellationFutureOwned>>,
    /// How far the answer got, for the watchdog that watches the client
    /// (`design 8.10`).
    progress: Arc<Progress>,
    /// Fired when the answer is over (or the body is dropped).
    watchdog: CancellationToken,
    guard: Guard,
    /// The file was read to its end: `is_end_stream` says this and nothing
    /// else.
    reached_end: bool,
    /// Nothing more will be handed on: the answer ended, or its one error went.
    done: bool,
}

/// One read of a `[Map Local]` file, taken out of the lock before anything
/// else is done with it.
enum LocalRead {
    Data(Bytes),
    /// The file ended before the length it was opened with.
    Short,
    Failed(std::io::Error),
    Pending,
    /// The watchdog let the file go.
    Gone,
}

impl LocalFile {
    fn new(
        file: tokio::io::Take<tokio::fs::File>,
        path: PathBuf,
        size: u64,
        guard: Guard,
        conn: &Conn,
        idle: Duration,
    ) -> LocalFile {
        let cancelled = Box::pin(guard.handle().token().clone().cancelled_owned());
        let progress = Progress::new();
        let watchdog = CancellationToken::new();
        let slot = Arc::new(Mutex::new(Some(file)));
        let mut body = LocalFile {
            file: Arc::clone(&slot),
            path,
            left: size,
            idle,
            deadline: Box::pin(tokio::time::sleep(idle)),
            cancelled,
            progress: progress.clone(),
            watchdog: watchdog.clone(),
            guard,
            reached_end: false,
            done: false,
        };
        if size == 0 {
            // nothing to read: the request ends here, as `Tail` ends a
            // response that came with no body at all
            body.complete();
        } else {
            watch_the_client(
                conn,
                body.guard.handle(),
                body.guard.left,
                progress,
                idle,
                slot,
                watchdog,
            );
        }
        body
    }

    /// The answer was read to its end: the request is complete, and there is
    /// no connection to put back.
    fn complete(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        self.reached_end = true;
        self.watchdog.cancel();
        self.file.lock().expect("local file").take();
        self.guard.handle().finish(SessionOutcome::Completed);
    }

    /// A file that ended too early or could not be read: the request fails,
    /// and the client's body ends with an error.
    fn fail(&mut self, message: String) {
        if self.done {
            return;
        }
        self.done = true;
        self.watchdog.cancel();
        self.file.lock().expect("local file").take();
        self.guard.handle().finish(SessionOutcome::Failed(message));
    }

    /// The request's token fired: the guard says how it ends.
    fn stop(&mut self) {
        if self.done {
            return;
        }
        self.done = true;
        self.watchdog.cancel();
        self.file.lock().expect("local file").take();
        self.guard.retire();
    }
}

impl Drop for LocalFile {
    /// The body went away without a word (hyper dropped it): the watchdog has
    /// nothing left to watch, and the file goes with it.
    fn drop(&mut self) {
        self.watchdog.cancel();
        let file = self.file.lock().expect("local file").take();
        drop(file);
    }
}

impl Body for LocalFile {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        // one read, under the lock, and its result taken out of it: the
        // watchdog takes from the same slot
        let read = {
            let mut held = this.file.lock().expect("local file");
            match held.as_mut() {
                None => LocalRead::Gone,
                Some(file) => {
                    let want = this.left.min(LOCAL_BLOCK as u64) as usize;
                    if want == 0 {
                        LocalRead::Short
                    } else {
                        let mut block = [0u8; LOCAL_BLOCK];
                        let mut buf = tokio::io::ReadBuf::new(&mut block[..want]);
                        match Pin::new(file).poll_read(cx, &mut buf) {
                            Poll::Ready(Ok(())) if buf.filled().is_empty() => LocalRead::Short,
                            Poll::Ready(Ok(())) => {
                                LocalRead::Data(Bytes::copy_from_slice(buf.filled()))
                            }
                            Poll::Ready(Err(e)) => LocalRead::Failed(e),
                            Poll::Pending => LocalRead::Pending,
                        }
                    }
                }
            }
        };
        match read {
            LocalRead::Data(data) => {
                this.deadline
                    .as_mut()
                    .reset(tokio::time::Instant::now() + this.idle);
                this.progress.moved();
                this.left -= data.len() as u64;
                // before the frame that ends the file ends the record: a
                // record made then counts every byte handed over, this one
                // included (`phase 4 M4 design 10.1`)
                this.guard.handle().add_response_body(data.len() as u64);
                if this.left == 0 {
                    this.complete();
                }
                Poll::Ready(Some(Ok(Frame::data(data))))
            }
            LocalRead::Short => {
                let message = format!(
                    "Map Local: {} became shorter while it was read",
                    this.path.display()
                );
                this.fail(message.clone());
                Poll::Ready(Some(Err(Box::new(UpstreamBodyFailed(message)))))
            }
            LocalRead::Failed(e) => {
                let message = format!("Map Local: reading {} failed: {e}", this.path.display());
                this.fail(message.clone());
                Poll::Ready(Some(Err(Box::new(UpstreamBodyFailed(message)))))
            }
            LocalRead::Gone => {
                // the watchdog let the file go, and hyper resets the client's
                // stream with this one error (`the phase 4 / M2b plan's P14`)
                this.done = true;
                let error: BoxError = if this.guard.handle().token().is_cancelled() {
                    Box::new(Close)
                } else {
                    Box::new(Stalled("client stopped reading"))
                };
                Poll::Ready(Some(Err(error)))
            }
            LocalRead::Pending => {
                this.progress.waiting();
                if this.cancelled.as_mut().poll(cx).is_ready() {
                    this.stop();
                    return Poll::Ready(Some(Err(Box::new(Close))));
                }
                if this.deadline.as_mut().poll(cx).is_ready() {
                    let message = format!("Map Local: reading {} stalled", this.path.display());
                    this.fail(message);
                    return Poll::Ready(Some(Err(Box::new(Stalled("local file stalled")))));
                }
                Poll::Pending
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.reached_end
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left)
    }
}

/// The file a `[Map Local]` line names, opened for this request, and how long
/// it is (`phase 4 M3 design 10.3`, the phase 4 / M3b plan's P15): opening a
/// directory differs between the three platforms, and none of their answers is
/// a file to read.
async fn open_local_file(
    path: &std::path::Path,
) -> Option<(tokio::io::Take<tokio::fs::File>, u64)> {
    let file = tokio::fs::File::open(path).await.ok()?;
    let metadata = file.metadata().await.ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some((file.take(metadata.len()), metadata.len()))
}

/// One poll of an upstream body, taken out of the slot before anything else is
/// done with it (`the phase 4 / M2b plan's P14`): the frame and whether it was
/// the last one, the error, the end, `Pending`, or a slot the watchdog emptied.
enum PolledUpstream {
    Frame(Frame<Bytes>, bool, bool),
    Failed(hyper::Error),
    End,
    Pending,
    Gone,
}

/// HTTP/1 stops polling at Content-Length. An HTTP/2 origin can still owe
/// a trailing HEADERS frame at that point, even for a zero-length answer.
/// Keep the existing timeout, cancellation and capture machinery alive
/// until the stream ends, without delaying or buffering any DATA.
struct FixedLengthH1<U: Upstreams>(Option<Tail<U>>);

impl<U: Upstreams> FixedLengthH1<U> {
    fn finish_trailers(&mut self) {
        if let Some(tail) = &self.0
            && !tail.done
            && tail.size_hint().exact() == Some(0)
        {
            let mut tail = self.0.take().expect("checked above");
            tokio::spawn(async move { while let Some(Ok(_)) = tail.frame().await {} });
        }
    }
}

impl<U: Upstreams> Body for FixedLengthH1<U> {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = self.get_mut();
        let Some(tail) = &mut this.0 else {
            return Poll::Ready(None);
        };
        let frame = Pin::new(tail).poll_frame(cx);
        if frame.is_ready() {
            this.finish_trailers();
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.0.as_ref().is_none_or(Body::is_end_stream)
    }

    fn size_hint(&self) -> SizeHint {
        self.0
            .as_ref()
            .map_or_else(|| SizeHint::with_exact(0), Body::size_hint)
    }
}

impl<U: Upstreams> Body for Tail<U> {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        // one poll of the upstream, under the lock, and its result taken out
        // of it: `complete`, `fail` and `stop` take from the same slot
        // themselves, and a lock taken twice never comes back
        let polled = {
            let mut up = this.up.lock().expect("upstream body");
            match up.as_mut() {
                None => PolledUpstream::Gone,
                Some(up) => {
                    if up.inner.is_end_stream() {
                        PolledUpstream::End
                    } else {
                        // Bytes read ahead of a rewrite are not the upstream's
                        // own here: `read_ahead` counted them onto the request
                        // already, and a rewritten body was never the
                        // upstream's at all (`phase 4 M3 design 9.3`, the phase
                        // 4 / M3b plan's P14).
                        let counted = !up.inner.has_ahead();
                        match Pin::new(&mut up.inner).poll_frame(cx) {
                            Poll::Ready(Some(Ok(frame))) => {
                                PolledUpstream::Frame(frame, up.inner.is_end_stream(), counted)
                            }
                            Poll::Ready(Some(Err(e))) => PolledUpstream::Failed(e),
                            Poll::Ready(None) => PolledUpstream::End,
                            Poll::Pending => PolledUpstream::Pending,
                        }
                    }
                }
            }
        };
        match polled {
            PolledUpstream::Frame(frame, ended, counted) => {
                this.deadline
                    .as_mut()
                    .reset(tokio::time::Instant::now() + this.idle);
                this.progress.moved();
                if let Some(fields) = frame.trailers_ref() {
                    // Buffered fields have already been filtered and recorded.
                    // Streaming replies first reveal them here.
                    let trailers = if counted {
                        let filtered = headers::received_trailers(fields);
                        if let (Some(fields), Some(tap)) = (&filtered, &this.tap) {
                            tap.response_trailers(fields);
                        }
                        filtered
                    } else {
                        frame.into_trailers().ok()
                    };
                    this.complete();
                    return Poll::Ready(if this.shared.conn.h2 {
                        trailers.map(|fields| Ok(Frame::trailers(fields)))
                    } else {
                        None
                    });
                }
                // a data frame is this request's answer; trailers are not
                // bytes of it (`the phase 4 / M2b plan's P11`)
                if let Some(data) = frame.data_ref()
                    && counted
                {
                    this.body.count_down(data.len() as u64);
                }
                // the record is made the moment the session ends, so the bytes
                // of the answer have to be on the handle before that: counted
                // here for both versions of the connection, and whatever was
                // handed to the client counts (`phase 4 M4 design 10.1`)
                if let Some(data) = frame.data_ref() {
                    this.guard.handle().add_response_body(data.len() as u64);
                }
                // the frame just handed out was the last one: hyper will drop
                // the body now instead of polling it again
                if ended {
                    this.complete();
                }
                Poll::Ready(Some(Ok(frame)))
            }
            PolledUpstream::Failed(e) => {
                let message = format!("upstream body failed: {e}");
                this.fail(message.clone());
                Poll::Ready(Some(Err(Box::new(UpstreamBodyFailed(message)))))
            }
            PolledUpstream::End => {
                this.progress.moved();
                this.complete();
                Poll::Ready(None)
            }
            PolledUpstream::Gone => {
                // the watchdog let the upstream go: one error, and hyper resets
                // the client's stream with it (`the phase 4 / M2b plan's P14`).
                // A request whose token fired was killed or stopped, and ends
                // as `stop` ends it; otherwise the idle timeout ended it. Both
                // make hyper reset the stream with `INTERNAL_ERROR`, their
                // `source` being `None`.
                this.done = true;
                let error: BoxError = if this.guard.handle().token().is_cancelled() {
                    Box::new(Close)
                } else {
                    Box::new(Stalled("client stopped reading"))
                };
                Poll::Ready(Some(Err(error)))
            }
            PolledUpstream::Pending => {
                this.progress.waiting();
                if this.cancelled.as_mut().poll(cx).is_ready() {
                    this.stop();
                    return Poll::Ready(Some(Err(Box::new(Close))));
                }
                if this.deadline.as_mut().poll(cx).is_ready() {
                    this.fail("upstream body stalled".to_string());
                    return Poll::Ready(Some(Err(Box::new(Stalled("upstream body stalled")))));
                }
                Poll::Pending
            }
        }
    }

    /// Only a body read to its end is over: a body whose upstream was let go
    /// still owes its client the one error (`the phase 4 / M2b plan's P14`).
    fn is_end_stream(&self) -> bool {
        self.reached_end
    }

    fn size_hint(&self) -> SizeHint {
        if self.reached_end {
            // nothing is left; hyper asks only while `is_end_stream` is false,
            // so this is for `http-body`'s contract and not for hyper
            return SizeHint::with_exact(0);
        }
        match self.up.lock().expect("upstream body").as_ref() {
            Some(up) => up.inner.size_hint(),
            // the upstream was let go: nothing is known of what is left
            None => SizeHint::default(),
        }
    }
}

/// How a request nobody finished ended (`P18`): killed, stopped with the
/// connection, or left by the client (`phase 4 M2 design 10.5`). The guard asks
/// it when it drops or is retired, and so does the watchdog for a request whose
/// token fired while the client was not reading, where the guard cannot see it
/// (`the phase 4 / M2b plan's P14`).
fn outcome_of(
    handle: &SessionHandle,
    stop: &CancellationToken,
    left: &'static str,
) -> SessionOutcome {
    if handle.was_killed() {
        SessionOutcome::Failed("killed".to_string())
    } else if stop.is_cancelled() {
        SessionOutcome::Completed
    } else {
        SessionOutcome::Failed(left.to_string())
    }
}

/// The guard of one request (`phase 4 M1 design 8.11`, P18): while the future
/// lives it holds the handle; dropped first, it ends the handle the way the
/// request ended — killed, stopped with the connection, or left by the client.
/// It also holds the connection's count of requests in flight (`phase 4 M2
/// design 10.1`, `the phase 4 / M2b plan's P4`).
struct Guard {
    handle: Arc<SessionHandle>,
    /// The connection's token: a request ended by it was not left behind.
    stop: CancellationToken,
    /// The connection's requests in flight: one more while this guard lives.
    activity: Arc<Activity>,
    /// What the handle says when the client went away without a word: on
    /// HTTP/1.1 that is the connection closing, on HTTP/2 a stream the client
    /// reset (`phase 4 M2 design 10.1`, `the phase 4 / M2b plan's P7`).
    left: &'static str,
}

impl Guard {
    fn new(
        handle: Arc<SessionHandle>,
        stop: CancellationToken,
        activity: Arc<Activity>,
        left: &'static str,
    ) -> Guard {
        activity.enter();
        Guard {
            handle,
            stop,
            activity,
            left,
        }
    }

    fn handle(&self) -> &Arc<SessionHandle> {
        &self.handle
    }

    /// How a request nobody finished ended (`P18`; `cancelled_outcome` before
    /// it).
    fn outcome(&self) -> SessionOutcome {
        outcome_of(&self.handle, &self.stop, self.left)
    }

    /// Ends the handle the way the guard would, and from now on the guard
    /// leaves it alone.
    fn retire(&self) {
        self.handle.finish(self.outcome());
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if !self.handle.is_finished() {
            self.handle.finish(self.outcome());
        }
        self.activity.leave();
    }
}

/// What is in flight on one client connection, and when it last went quiet
/// (`phase 4 M2 design 10.1`, `the phase 4 / M2b plan's P4`). An HTTP/2
/// connection with nothing in flight for `Conn::idle` is sent a GOAWAY; an
/// HTTP/1.1 connection keeps the count and never reads it.
struct Activity {
    /// The clock every other field counts from. It never moves, so that the
    /// count needs no lock.
    epoch: tokio::time::Instant,
    /// Requests between their guard being made and being dropped, an upgrade's
    /// relay included: the guard lives with the relay.
    in_flight: AtomicUsize,
    /// Milliseconds since `epoch` at which a request last left. Every `leave`
    /// writes it, so the last writer's moment is the one the count falls to
    /// zero at; `leave` writes it before the count goes down.
    quiet_since: AtomicU64,
}

impl Activity {
    fn new() -> Arc<Activity> {
        Arc::new(Activity {
            epoch: tokio::time::Instant::now(),
            in_flight: AtomicUsize::new(0),
            quiet_since: AtomicU64::new(0),
        })
    }

    fn enter(&self) {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
    }

    /// One request fewer. The moment goes in first, and the count only after
    /// it: `quiet` reads the count and then the moment, so a request that ends
    /// after a long time must not be seen as a count of zero beside a moment
    /// from before it began — that would be quiet at once instead of after
    /// `d`. Writing it on every `leave` is what makes the last writer's moment
    /// the one read once the count is zero.
    fn leave(&self) {
        self.quiet_since
            .fetch_max(self.epoch.elapsed().as_millis() as u64, Ordering::Relaxed);
        // `Release` against `in_flight`'s `Acquire`: a reader that sees the
        // count after this decrement sees the moment written above it.
        self.in_flight.fetch_sub(1, Ordering::Release);
    }

    fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Acquire)
    }

    fn quiet_since(&self) -> tokio::time::Instant {
        self.epoch + Duration::from_millis(self.quiet_since.load(Ordering::Relaxed))
    }
}

/// Waits until no request has been in flight on `activity` for `d`, counting
/// from the later of `since` and the moment the last one ended (`phase 4 M2
/// design 10.1`, `the phase 4 / M2b plan's P4`). `since` is when the
/// connection started serving, or when a GOAWAY went out: the grace after a
/// GOAWAY is not eaten by the quiet time before it.
async fn quiet(activity: &Activity, d: Duration, since: tokio::time::Instant) {
    loop {
        if activity.in_flight() == 0 {
            let deadline = activity.quiet_since().max(since) + d;
            if tokio::time::Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep_until(deadline).await;
        } else {
            // A request in flight has to end before this can be quiet, and
            // `leave` is what records the moment; until then there is nothing
            // to wake early for.
            tokio::time::sleep(d).await;
        }
    }
}

/// How a served connection ended (`phase 4 M1 design 8.1, 10.2`).
pub struct Served {
    /// How many requests reached `route`.
    pub routed: u64,
    /// hyper's own error for the connection, if it had one: a request head
    /// that could not be read, a request head that timed out, a client that
    /// half-sent one and left.
    pub error: Option<String>,
}

/// Serves `client` until it ends or `requests`' connection token fires, and
/// then until the connection has let go (`phase 4 M1 design 8.1, 8.11`).
pub async fn serve_connection<U: Upstreams>(client: BoxedStream, requests: Requests<U>) -> Served {
    if requests.shared.conn.h2 {
        serve_h2(client, requests).await
    } else {
        serve_h1(client, requests).await
    }
}

/// How many streams one client connection may have open at once (`phase 4 M2
/// design 10.1`, M2-D14): RFC 9113 §6.5.2 asks for at least 100, and hyper's
/// own default of 200 is more than a proxy of this size needs.
const MAX_CONCURRENT_STREAMS: u32 = 100;

/// How long an HTTP/2 connection gets after a GOAWAY before it is dropped
/// (`phase 4 M2 design 10.1`, `the phase 4 / M2b plan's P5`). h2 finishes its
/// graceful close only after the client answers a PING (`h2-0.4.19/src/proto/
/// connection.rs`), and hyper during a handshake only notes that the close was
/// asked for; a client that does neither must not hold an idle connection or a
/// stop open. One second is what Go's `net/http` gives its HTTP/2 server after
/// a GOAWAY.
const GOAWAY_GRACE: Duration = Duration::from_secs(1);

/// What a `CONNECT` on an HTTP/2 connection is answered with and recorded as
/// (`phase 4 M2 design 10.1`, `the phase 4 / M2b plan's P6`): the tunnel of
/// RFC 9113 §8.5 is not something rurge carries.
const CONNECT_NOT_SUPPORTED: &str = "CONNECT over HTTP/2 is not supported";

/// What the page of an answer a rewrite lost says (`phase 4 M3 design 7.3`,
/// `the phase 4 / M3a plan's P15`, `execution record row 51`): the request went
/// out and the origin answered, so what did not reach the client is the answer.
/// The record keeps `Header Rewrite changed Content-Length or
/// Transfer-Encoding` on both sides.
const RESPONSE_FRAMING_LOST: &str = "A Header Rewrite rule changed Content-Length or Transfer-Encoding of the response, so the response was not passed on.";

/// What the page of a `[Map Local]` answer whose file cannot be read says
/// (`phase 4 M3 design 10.3`, the phase 4 / M3b plan's P18).
const LOCAL_FILE_MISSING: &str = "The file a Map Local rule names cannot be read.";

/// What the page of a `[Map Local]` answer whose URL has no data yet says
/// (`phase 4 M3 design 10.3`, the phase 4 / M3b plan's P18).
const LOCAL_DATA_MISSING: &str = "The data a Map Local rule names has not been downloaded yet.";

/// What the page of a 502 says when the upstream stopped sending the body a
/// `[Body Rewrite]` rule was buffering (`phase 4 M3 design 9.3`, the phase 4 /
/// M3b plan's P18).
const UPSTREAM_BODY_STALLED: &str = "The upstream server stopped sending the response body.";

/// What the page of a 502 says when the body a `[Body Rewrite]` rule was
/// buffering ended with an error (`phase 4 M3 design 9.3`, the phase 4 / M3b
/// plan's P18).
const UPSTREAM_BODY_FAILED: &str = "The upstream server's response body failed.";

/// What the page of a request a script gave something unsendable for says
/// (`phase 5 M3 design 9.2`, the phase 5 / M3a plan's P5, its fifth step).
const REQUEST_SCRIPT_FAILED: &str =
    "An http-request script gave back something that cannot be sent, so the request was not sent.";

/// What the page of a `502` says when an `http-response` script gave back
/// something rurge cannot send (`phase 5 M3 design 8.4`, 9.2).
const RESPONSE_SCRIPT_FAILED: &str = "An http-response script gave back something that cannot be sent, so the response was not passed on.";

/// Serves `client` as HTTP/1.1 (`phase 4 M1 design 8.1`): until the connection
/// ends or `requests`' connection token fires, and then until the connection
/// has let go.
async fn serve_h1<U: Upstreams>(client: BoxedStream, requests: Requests<U>) -> Served {
    let head_wait = requests.shared.conn.head_wait;
    let token = requests.token().clone();
    let abort = requests.shared.conn.abort.clone();
    let counter = requests.clone();
    let service = service_fn(move |req: Request<Incoming>| {
        let requests = requests.clone();
        async move { requests.handle(req).await }
    });
    let conn = hyper::server::conn::http1::Builder::new()
        .preserve_header_case(true)
        // hyper only enforces `header_read_timeout` when a timer is installed.
        .timer(TokioTimer::new())
        .header_read_timeout(head_wait)
        .keep_alive(true)
        .serve_connection(TokioIo::new(client), service)
        .with_upgrades();
    let mut conn = std::pin::pin!(conn);
    // `abort` is the engine's word that the connection has to go at once (a
    // killed request, a client that stopped reading): dropping the connection
    // is what ends it then, and no error is recorded for it.
    let error = tokio::select! {
        biased;
        _ = abort.cancelled() => None,
        res = conn.as_mut() => res.err().map(|e| e.to_string()),
        _ = token.cancelled() => {
            if counter.routed() == 0 {
                // Nothing of this connection reached the rules, so there is
                // nothing to wind down: dropping the connection is what ends
                // it, as `abort` does. A graceful shutdown could not end it
                // anyway while the first head is still incomplete: hyper
                // starts a new connection from `KA::Busy` (`proto/h1/conn.rs`),
                // and the dispatcher's `disable_keep_alive` ends a connection
                // at once only when its write side is closed or its read and
                // write are both untouched and its read buffer is empty
                // (`proto/h1/dispatch.rs`, `has_initial_read_write_state`);
                // otherwise `Conn::disable_keep_alive` only ends a `KA::Idle`
                // connection. A sniffed connection's first bytes are in that
                // buffer, so the stop would wait for the head or its timeout
                // (design 8.10).
                None
            } else {
                conn.as_mut().graceful_shutdown();
                tokio::select! {
                    biased;
                    _ = abort.cancelled() => None,
                    res = conn.as_mut() => res.err().map(|e| e.to_string()),
                }
            }
        }
    };
    Served {
        routed: counter.routed(),
        error,
    }
}

/// Serves `client` as HTTP/2 (`phase 4 M2 design 10.1`, `the phase 4 / M2b
/// plan's P3`, P5): until the connection ends, `abort` fires, the connection's
/// token fires, or nothing has been in flight for `Conn::idle`. A stop and a
/// quiet connection wind it down with a GOAWAY and then wait at most
/// `GOAWAY_GRACE` for it to close itself.
async fn serve_h2<U: Upstreams>(client: BoxedStream, requests: Requests<U>) -> Served {
    let idle = requests.shared.conn.idle;
    let activity = requests.shared.activity.clone();
    let token = requests.token().clone();
    let abort = requests.shared.conn.abort.clone();
    let counter = requests.clone();
    let tracker = requests.shared.conn.tracker.clone();
    let service = service_fn(move |req: Request<Incoming>| {
        let requests = requests.clone();
        async move { requests.handle(req).await }
    });
    let conn = hyper::server::conn::http2::Builder::new(Exec(tracker))
        .timer(TokioTimer::new())
        // no keep-alive PING (the default `None`), and no extended `CONNECT`
        // (the default `false`; the general design's P4-D11)
        .max_concurrent_streams(MAX_CONCURRENT_STREAMS)
        .serve_connection(TokioIo::new(client), service);
    let mut conn = std::pin::pin!(conn);
    let serving = tokio::time::Instant::now();
    // `abort` is the engine's word that the connection has to go at once (a
    // killed request, a client that stopped reading): dropping the connection
    // is what ends it then, and no error is recorded for it. A stop with
    // nothing routed is the same (P5).
    let mut goaway = false;
    let ended = tokio::select! {
        biased;
        _ = abort.cancelled() => None,
        res = conn.as_mut() => res.err().map(|e| e.to_string()),
        _ = token.cancelled() => {
            // nothing of this connection reached the rules: there is nothing
            // to wind down, as on HTTP/1.1
            goaway = counter.routed() > 0;
            None
        }
        // nothing in flight for `idle`: the client keeps the connection for
        // nothing, so it is told to stop opening streams here (P4, P5)
        _ = quiet(&activity, idle, serving) => {
            goaway = true;
            None
        }
    };
    // A GOAWAY is not the end by itself: the streams already open are answered,
    // and h2's graceful close waits for the client to answer a PING before it
    // sends its last GOAWAY (P5). The grace is the engine's own limit.
    let error = if goaway {
        conn.as_mut().graceful_shutdown();
        let sent = tokio::time::Instant::now();
        tokio::select! {
            biased;
            _ = abort.cancelled() => None,
            res = conn.as_mut() => res.err().map(|e| e.to_string()),
            _ = quiet(&activity, GOAWAY_GRACE, sent) => {
                tracing::debug!(
                    "an HTTP/2 client did not close its connection within a second of GOAWAY; dropping it"
                );
                None
            }
        }
    } else {
        ended
    };
    Served {
        routed: counter.routed(),
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mitm::testing::generated;
    use crate::rewrite::RewriteCounts;
    use crate::scripts::{Answered, HttpScripts, ResponseAnswer, ResponseInput};
    use http_body_util::Full;
    use hyper::client::conn::http2;
    use hyper_util::rt::TokioExecutor;
    use rcgen::PKCS_ECDSA_P256_SHA256;
    use rurge_config::mitm::MitmConfig;
    use rurge_net::testing::TestServer;
    use rurge_proto::testing::TlsFixture;
    use rurge_proto::transport::tls::origin_client_config;
    use rustls::RootCertStore;
    use rustls::pki_types::ServerName;
    use std::collections::HashMap;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

    /// What the fake engine answers for one path of a request's URL.
    #[derive(Clone)]
    enum Step {
        /// A route and the key it and the request's pool entry share.
        Go(u32),
        /// Unfinished, as `route` hands refusals back.
        Refused { refusal: Refusal, pages: Pages },
    }

    /// What `route` was given for one request.
    #[derive(Clone)]
    struct Seen {
        forwardable: bool,
        session: SessionInfo,
    }

    struct Inner {
        token: CancellationToken,
        target: SocketAddr,
        script: Mutex<HashMap<String, Step>>,
        dial_refusals: Mutex<HashMap<u32, Refusal>>,
        /// Addresses of rurge's own: `Some(name)` when one is behind it.
        names: Mutex<HashMap<String, Option<String>>>,
        next_id: AtomicU64,
        dials: AtomicUsize,
        handles: Mutex<Vec<Arc<SessionHandle>>>,
        seen: Mutex<Vec<Seen>>,
        routed: AtomicUsize,
        relayed: AtomicUsize,
        /// The generation's rules, `Routed::Go` hands back whatever was put
        /// here: `None` for none.
        rewrite: Mutex<Option<Arc<Rewrite>>>,
        /// What `retarget` was given, in order: the target and whether an
        /// upstream HTTP proxy may take the request in absolute form.
        retargets: Mutex<Vec<(Target, bool)>>,
        /// The IPv4 gateway `gateway` answers.
        gateway: Mutex<Option<Ipv4Addr>>,
        /// The pages a `Step::Go` hands back.
        go_pages: Mutex<Pages>,
        /// The headers `dial` says an upstream HTTP proxy takes the request
        /// with: `Some` is a forward, `None` is no proxy.
        forward: Mutex<Option<Vec<(String, String)>>>,
        /// Where `route` says the request is captured: `None` for nowhere.
        capture: Mutex<Option<Capture>>,
        /// The (request body, answer body) bytes of every handle, as `finish`
        /// ran: what a record made of the handle would have counted.
        bodies: Arc<Mutex<HashMap<u64, (u64, u64)>>>,
        /// The generation's HTTP scripts, `Routed::Go` hands back whatever was
        /// put here: `None` for none (`phase 5 M3 design 7.1`).
        scripts: Mutex<Option<Arc<HttpScripting>>>,
    }

    /// The engine side of `Upstreams`, scripted by the path of each request’s
    /// URL: its dials all go to one loopback origin.
    #[derive(Clone)]
    struct Fake(Arc<Inner>);

    impl Fake {
        fn new(token: CancellationToken, target: SocketAddr) -> Fake {
            Fake(Arc::new(Inner {
                token,
                target,
                script: Mutex::new(HashMap::new()),
                dial_refusals: Mutex::new(HashMap::new()),
                names: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(1),
                dials: AtomicUsize::new(0),
                handles: Mutex::new(Vec::new()),
                seen: Mutex::new(Vec::new()),
                routed: AtomicUsize::new(0),
                relayed: AtomicUsize::new(0),
                rewrite: Mutex::new(None),
                retargets: Mutex::new(Vec::new()),
                gateway: Mutex::new(None),
                go_pages: Mutex::new(Pages {
                    error: true,
                    reject: true,
                }),
                forward: Mutex::new(None),
                capture: Mutex::new(None),
                bodies: Arc::new(Mutex::new(HashMap::new())),
                scripts: Mutex::new(None),
            }))
        }

        /// Answers `path` with `step`; every other path goes the way of
        /// `Step::Go(1)`.
        fn script(&self, path: &str, step: Step) -> &Fake {
            self.0.script.lock().unwrap().insert(path.to_string(), step);
            self
        }

        /// What the name behind an address of rurge's own is: `None` for no
        /// name at all.
        fn name(&self, address: &str, name: Option<&str>) {
            self.0
                .names
                .lock()
                .unwrap()
                .insert(address.to_string(), name.map(str::to_string));
        }

        fn dials(&self) -> usize {
            self.0.dials.load(Ordering::Relaxed)
        }

        /// What `retarget` was given, in order.
        fn retargets(&self) -> Vec<(Target, bool)> {
            self.0.retargets.lock().unwrap().clone()
        }

        /// The generation's rules, as `route` hands them back.
        fn rewrite(&self, rewrite: Arc<Rewrite>) {
            *self.0.rewrite.lock().unwrap() = Some(rewrite);
        }

        /// The generation's HTTP scripts, as `route` hands them back
        /// (`phase 5 M3 design 7.1`).
        fn scripts(&self, scripting: Arc<HttpScripting>) {
            *self.0.scripts.lock().unwrap() = Some(scripting);
        }

        /// What `gateway` answers.
        fn gateway(&self, address: Ipv4Addr) {
            *self.0.gateway.lock().unwrap() = Some(address);
        }

        /// The pages a `Step::Go` hands back.
        fn go_pages(&self, pages: Pages) {
            *self.0.go_pages.lock().unwrap() = pages;
        }

        /// Makes `dial` hand back the headers an upstream HTTP proxy takes the
        /// request with, so that the request goes to it in absolute form.
        fn forward(&self, headers: Vec<(String, String)>) {
            *self.0.forward.lock().unwrap() = Some(headers);
        }

        fn seen(&self) -> Vec<Seen> {
            self.0.seen.lock().unwrap().clone()
        }

        /// Makes `route` hand the request a place to be captured into.
        fn capture(&self, capture: Capture) {
            *self.0.capture.lock().unwrap() = Some(capture);
        }

        /// The `n`th handle, waiting for it to be made.
        async fn handle(&self, n: usize) -> Arc<SessionHandle> {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let Some(h) = self.0.handles.lock().unwrap().get(n) {
                        return h.clone();
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the handle was made within 5 s")
        }

        /// The `n`th handle's (request body, answer body) bytes at the moment
        /// `finish` ran, waiting for both. The hooks run after `finished` is
        /// set, so a multi-threaded runtime may see this handle finished
        /// before its hook filed the bytes: wait for the hook, within a limit.
        async fn body_at_finish(&self, n: usize) -> (u64, u64) {
            let handle = self.finished(n).await;
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let Some(bytes) = self.0.bodies.lock().unwrap().get(&handle.id()).copied() {
                        return bytes;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the handle finished without its hook")
        }

        /// The `n`th handle, waiting for it to finish.
        async fn finished(&self, n: usize) -> Arc<SessionHandle> {
            let handle = self.handle(n).await;
            tokio::time::timeout(Duration::from_secs(5), async {
                while !handle.is_finished() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the handle finished within 5 s");
            handle
        }
    }

    impl Upstreams for Fake {
        type Key = u32;
        type Route = u32;
        type Lease = ();

        fn named(&self, host: &HostName) -> Named<()> {
            match self.0.names.lock().unwrap().get(&host.to_string()) {
                Some(Some(name)) => Named::Name(name.clone(), ()),
                Some(None) => Named::Unknown,
                None => Named::No,
            }
        }

        fn open(&self, session: SessionInfo) -> Arc<SessionHandle> {
            let id = self.0.next_id.fetch_add(1, Ordering::Relaxed);
            let handle = SessionHandle::new_with_token(id, session, self.0.token.child_token());
            // a hook added before the handle can finish is run by `finish`
            // itself, in the same step that makes the record
            let bodies = self.0.bodies.clone();
            handle.on_finish(move |h, _| {
                bodies.lock().unwrap().insert(h.id(), h.body_bytes());
            });
            self.0.handles.lock().unwrap().push(handle.clone());
            handle
        }

        fn route<'a>(
            &'a self,
            handle: &'a Arc<SessionHandle>,
            forwardable: bool,
        ) -> BoxFuture<'a, Routed<u32, u32>> {
            self.0.seen.lock().unwrap().push(Seen {
                forwardable,
                session: handle.session().clone(),
            });
            self.0.routed.fetch_add(1, Ordering::Relaxed);
            let path = path_of(handle.session().url.as_deref().unwrap_or("/"));
            let step = self
                .0
                .script
                .lock()
                .unwrap()
                .get(&path)
                .cloned()
                .unwrap_or(Step::Go(1));
            Box::pin(async move {
                let pages = *self.0.go_pages.lock().unwrap();
                let rewrite = self.0.rewrite.lock().unwrap().clone();
                let capture = self.0.capture.lock().unwrap().clone();
                let scripts = self.0.scripts.lock().unwrap().clone();
                match step {
                    Step::Go(key) => Routed::Go {
                        route: key,
                        key,
                        pages,
                        rewrite,
                        capture,
                        scripts,
                    },
                    Step::Refused { refusal, pages } => Routed::Refused {
                        refusal,
                        pages,
                        capture,
                    },
                }
            })
        }

        fn dial<'a>(
            &'a self,
            handle: &'a Arc<SessionHandle>,
            route: u32,
        ) -> BoxFuture<'a, Result<Upstream, Refusal>> {
            Box::pin(async move {
                if let Some(refusal) = self.0.dial_refusals.lock().unwrap().get(&route).cloned() {
                    return Err(refusal);
                }
                self.0.dials.fetch_add(1, Ordering::Relaxed);
                let stream = tokio::net::TcpStream::connect(self.0.target)
                    .await
                    .map_err(|e| Refusal::Fail {
                        kind: FailKind::Connect,
                        message: e.to_string(),
                    })?;
                let peer = stream.peer_addr().ok();
                handle.mark_connected();
                // what the engine's own `dial` leaves on the trail through the
                // follow: a fresh dial is where the peer came from (`phase 4
                // M4 design 6.5`)
                if let Some(peer) = peer {
                    handle.trail().set_peer(peer);
                }
                let forward = self.0.forward.lock().unwrap().clone();
                Ok(Upstream {
                    stream: Box::new(stream),
                    forward,
                    peer,
                })
            })
        }

        fn retarget(&self, route: u32, key: u32, target: Target, forwardable: bool) -> (u32, u32) {
            self.0.retargets.lock().unwrap().push((target, forwardable));
            // the key does not follow the target here: what tells two upstream
            // connections of one key apart is the origin side they reached
            // (`the phase 4 / M3a plan's P14`)
            (route, key)
        }

        fn gateway(&self) -> Option<Ipv4Addr> {
            *self.0.gateway.lock().unwrap()
        }

        fn relay<'a>(
            &'a self,
            client: BoxedStream,
            upstream: BoxedStream,
            handle: Arc<SessionHandle>,
        ) -> BoxFuture<'a, ()> {
            self.0.relayed.fetch_add(1, Ordering::Relaxed);
            Box::pin(async move {
                let mut client = client;
                let mut upstream = upstream;
                if let Ok((up, down)) =
                    tokio::io::copy_bidirectional(&mut client, &mut upstream).await
                {
                    // the relay counts what it moves: client to upstream is
                    // up, upstream to client is down (`design 8.9`, 10.1)
                    handle.add_up(up);
                    handle.add_down(down);
                }
                handle.finish(SessionOutcome::Completed);
            })
        }
    }

    /// The HTTP scripts' host, scripted by a case (`phase 5 M3 design 13`):
    /// it writes down every run it was asked for and answers with the answer
    /// the case set up, or holds its answer so that a case can watch a request
    /// wait for it.
    struct FakeHttp(Arc<HttpInner>);

    /// What a request script answers, as a case sets it up.
    type AnswerFn = Box<dyn Fn(&RequestInput) -> Answered<RequestAnswer> + Send + Sync>;

    /// What a response script answers, as a case sets it up.
    type ResponseAnswerFn = Box<dyn Fn(&ResponseInput) -> Answered<ResponseAnswer> + Send + Sync>;

    struct HttpInner {
        /// Every run, in order: the script's name and what it was given.
        calls: Mutex<Vec<(String, RequestInput)>>,
        /// What a request script answers.
        answer: Mutex<AnswerFn>,
        /// Every response script's run, in order: its name and what it was
        /// given.
        response_calls: Mutex<Vec<(String, ResponseInput)>>,
        /// What a response script answers.
        response_answer: Mutex<ResponseAnswerFn>,
        /// Held: the answer never comes until the run is dropped.
        held: AtomicBool,
        /// The runs whose future was dropped before they answered.
        dropped: AtomicUsize,
    }

    impl FakeHttp {
        fn new() -> Arc<FakeHttp> {
            Arc::new(FakeHttp(Arc::new(HttpInner {
                calls: Mutex::new(Vec::new()),
                answer: Mutex::new(Box::new(|_| Answered {
                    answer: RequestAnswer::Change {
                        url: None,
                        headers: None,
                        body: None,
                    },
                    log: Vec::new(),
                    dropped: 0,
                })),
                response_calls: Mutex::new(Vec::new()),
                response_answer: Mutex::new(Box::new(|_| Answered {
                    answer: ResponseAnswer::Change {
                        trailers: None,
                        status: None,
                        headers: None,
                        body: None,
                    },
                    log: Vec::new(),
                    dropped: 0,
                })),
                held: AtomicBool::new(false),
                dropped: AtomicUsize::new(0),
            })))
        }

        /// Answers every request script with what `f` makes of its input.
        fn answer(
            &self,
            f: impl Fn(&RequestInput) -> Answered<RequestAnswer> + Send + Sync + 'static,
        ) {
            *self.0.answer.lock().unwrap() = Box::new(f);
        }

        /// Answers every response script with what `f` makes of its input.
        fn response_answer(
            &self,
            f: impl Fn(&ResponseInput) -> Answered<ResponseAnswer> + Send + Sync + 'static,
        ) {
            *self.0.response_answer.lock().unwrap() = Box::new(f);
        }

        /// Every response script's run, in order: its name and what it was
        /// given.
        fn response_calls(&self) -> Vec<(String, ResponseInput)> {
            self.0.response_calls.lock().unwrap().clone()
        }

        /// Waits at most two seconds for the `n`th response run to be asked
        /// for.
        async fn response_called(&self, n: usize) {
            tokio::time::timeout(Duration::from_secs(2), async {
                while self.0.response_calls.lock().unwrap().len() < n {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the response script was run within 2 s");
        }

        /// Holds every answer, both sides': a run's future never comes back on
        /// its own.
        fn hold(&self) {
            self.0.held.store(true, Ordering::Relaxed);
        }

        /// Every run, in order: the script's name and what it was given.
        fn calls(&self) -> Vec<(String, RequestInput)> {
            self.0.calls.lock().unwrap().clone()
        }

        /// How many held runs were dropped before they answered.
        fn dropped(&self) -> usize {
            self.0.dropped.load(Ordering::Relaxed)
        }

        /// Waits at most two seconds for the `n`th run to be asked for.
        async fn called(&self, n: usize) {
            tokio::time::timeout(Duration::from_secs(2), async {
                while self.0.calls.lock().unwrap().len() < n {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the script was run within 2 s");
        }
    }

    /// Counts a held run's future as dropped (`phase 5 M3 design 13`): the
    /// request that waited for it ends and drops it, which a case can see.
    struct Dropped(Arc<HttpInner>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    impl HttpScripts for FakeHttp {
        fn request<'a>(
            &'a self,
            script: &'a Arc<Script>,
            input: RequestInput,
        ) -> BoxFuture<'a, Answered<RequestAnswer>> {
            self.0
                .calls
                .lock()
                .unwrap()
                .push((script.name.clone(), input.clone()));
            let answered = (self.0.answer.lock().unwrap())(&input);
            let held = self.0.held.load(Ordering::Relaxed);
            let inner = self.0.clone();
            Box::pin(async move {
                if held {
                    let _dropped = Dropped(inner);
                    std::future::pending::<()>().await;
                }
                answered
            })
        }

        fn response<'a>(
            &'a self,
            script: &'a Arc<Script>,
            input: ResponseInput,
        ) -> BoxFuture<'a, Answered<ResponseAnswer>> {
            self.0
                .response_calls
                .lock()
                .unwrap()
                .push((script.name.clone(), input.clone()));
            let answered = (self.0.response_answer.lock().unwrap())(&input);
            let held = self.0.held.load(Ordering::Relaxed);
            let inner = self.0.clone();
            Box::pin(async move {
                if held {
                    let _dropped = Dropped(inner);
                    std::future::pending::<()>().await;
                }
                answered
            })
        }
    }

    /// The generation's HTTP scripts, from the profile text `profile` — whose
    /// `[Script]` lines name them, and which a case that needs other sections
    /// writes whole — run by `fake` (`the phase 5 / M3a plan's P5`, its tenth
    /// step).
    fn scripting(profile: &str, fake: &Arc<FakeHttp>) -> Arc<HttpScripting> {
        let text = format!("{profile}\n[Rule]\nFINAL,DIRECT\n");
        let loaded = rurge_config::config::from_text(
            &text,
            std::path::Path::new("t.conf"),
            &rurge_config::config::LoadOptions::for_tests(),
        );
        assert!(
            !loaded.diagnostics.has_errors(),
            "the profile read cleanly: {:#?}",
            loaded.diagnostics
        );
        let host: Arc<dyn HttpScripts> = fake.clone();
        Arc::new(
            HttpScripting::new(loaded.config.scripts.into_iter().map(Arc::new), host)
                .expect("a generation with scripts"),
        )
    }

    /// Like `scripting`, attaching an origin TLS configuration built with
    /// `roots` so `http-request` scripts can retarget plain HTTP to HTTPS
    /// without any rewrite section.
    fn scripting_with_tls(
        profile: &str,
        fake: &Arc<FakeHttp>,
        roots: Arc<RootCertStore>,
    ) -> Arc<HttpScripting> {
        let text = format!("{profile}\n[Rule]\nFINAL,DIRECT\n");
        let loaded = rurge_config::config::from_text(
            &text,
            std::path::Path::new("t.conf"),
            &rurge_config::config::LoadOptions::for_tests(),
        );
        assert!(
            !loaded.diagnostics.has_errors(),
            "the profile read cleanly: {:#?}",
            loaded.diagnostics
        );
        let tls = crate::scripts::OriginTlsConfig::build(&loaded.config.mitm, roots)
            .expect("origin TLS config");
        let host: Arc<dyn HttpScripts> = fake.clone();
        Arc::new(
            HttpScripting::with_tls(loaded.config.scripts.into_iter().map(Arc::new), host, tls)
                .expect("a generation with scripts"),
        )
    }

    /// The path of a URL, for picking the scripted step.
    fn path_of(url: &str) -> String {
        let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
        match rest.find('/') {
            Some(at) => rest[at..].to_string(),
            None => "/".to_string(),
        }
    }

    /// The client's end of the connection the engine serves, and a reader
    /// that keeps what it has read of it.
    struct Client {
        stream: DuplexStream,
        buf: Vec<u8>,
    }

    impl Client {
        async fn send(&mut self, bytes: &str) -> std::io::Result<()> {
            self.stream.write_all(bytes.as_bytes()).await
        }

        /// Closes the client's write side: the server sees a FIN.
        async fn shutdown(&mut self) {
            self.stream.shutdown().await.expect("a shutdown")
        }

        /// Reads more into `buf`; false at EOF.
        async fn fill(&mut self) -> bool {
            let mut chunk = [0u8; 4096];
            let n = tokio::time::timeout(Duration::from_secs(5), self.stream.read(&mut chunk))
                .await
                .expect("a read within 5 s")
                .expect("a read");
            if n == 0 {
                return false;
            }
            self.buf.extend_from_slice(&chunk[..n]);
            true
        }

        /// One response: its head and its body, by `Content-Length`.
        async fn response(&mut self) -> (String, Vec<u8>) {
            let at = loop {
                if let Some(at) = find(&self.buf, b"\r\n\r\n") {
                    break at;
                }
                assert!(self.fill().await, "the connection closed before a head");
            };
            let head = String::from_utf8_lossy(&self.buf[..at]).to_string();
            let len = head
                .lines()
                .find_map(|l| {
                    l.split_once(':')
                        .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .map(|(_, v)| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while self.buf.len() < at + 4 + len {
                assert!(self.fill().await, "the connection closed mid-body");
            }
            let body = self.buf[at + 4..at + 4 + len].to_vec();
            self.buf.drain(..at + 4 + len);
            (head, body)
        }

        /// One response head and nothing else: a HEAD's answer names a body
        /// it does not send.
        async fn response_head(&mut self) -> String {
            let at = loop {
                if let Some(at) = find(&self.buf, b"\r\n\r\n") {
                    break at;
                }
                assert!(self.fill().await, "the connection closed before a head");
            };
            let head = String::from_utf8_lossy(&self.buf[..at]).to_string();
            self.buf.drain(..at + 4);
            head
        }

        /// Reads exactly `n` bytes, however many reads it takes.
        async fn take(&mut self, n: usize) -> Vec<u8> {
            while self.buf.len() < n {
                assert!(self.fill().await, "the connection closed early");
            }
            self.buf.drain(..n).collect()
        }

        /// Everything the engine says until it closes the connection.
        async fn until_eof(&mut self) -> String {
            while self.fill().await {}
            String::from_utf8_lossy(&self.buf).to_string()
        }

        /// Everything the engine says until it closes the connection, as the
        /// bytes they are: a body cut short is not text.
        async fn until_close(&mut self) -> Vec<u8> {
            while self.fill().await {}
            std::mem::take(&mut self.buf)
        }

        /// One response whose body is chunked: its head and the body unwrapped
        /// (`phase 4 M3 design 9.3`).
        async fn response_chunked(&mut self) -> (String, Vec<u8>) {
            let head = self.response_head().await;
            let body = tokio::time::timeout(
                Duration::from_secs(10),
                read_chunked(&mut self.buf, &mut self.stream),
            )
            .await
            .expect("a chunked body within 10 s")
            .expect("a chunked body before the connection closed");
            (head, body)
        }

        /// One response whatever frames it: its head and the body, read by the
        /// `Transfer-Encoding` when there is one and by the length otherwise.
        async fn response_any(&mut self) -> (String, Vec<u8>) {
            let head = self.response_head().await;
            let body = if head
                .to_ascii_lowercase()
                .contains("transfer-encoding: chunked")
            {
                tokio::time::timeout(
                    Duration::from_secs(10),
                    read_chunked(&mut self.buf, &mut self.stream),
                )
                .await
                .expect("a chunked body within 10 s")
                .expect("a chunked body before the connection closed")
            } else {
                let len = content_length(&head);
                self.take(len).await
            };
            (head, body)
        }
    }

    fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }

    /// A client connection being served, the engine side of it, and the task
    /// that serves it.
    struct Rig {
        client: Client,
        fake: Fake,
        token: CancellationToken,
        served: tokio::task::JoinHandle<Served>,
    }

    impl Rig {
        fn stop(&self) {
            self.token.cancel();
        }

        async fn served(self) -> Served {
            tokio::time::timeout(Duration::from_secs(5), self.served)
                .await
                .expect("the connection ended within 5 s")
                .expect("the serving task did not panic")
        }
    }

    /// A connection the engine serves over a duplex stream, with an origin to
    /// dial.
    async fn connected(entry: Entry, target: SocketAddr) -> Rig {
        rig_timed(
            entry,
            target,
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await
    }

    async fn rig_timed(
        entry: Entry,
        target: SocketAddr,
        idle: Duration,
        drop_hold: Duration,
    ) -> Rig {
        rig_head_wait(entry, target, idle, drop_hold, Duration::from_secs(5)).await
    }

    /// As `rig_timed`, with the request-head timeout the connection waits by
    /// (design 8.10): `rig_timed` keeps the five seconds its tests are bounded
    /// by.
    async fn rig_head_wait(
        entry: Entry,
        target: SocketAddr,
        idle: Duration,
        drop_hold: Duration,
        head_wait: Duration,
    ) -> Rig {
        rig_made(
            |token| Conn {
                session: SessionInfo::tcp(HostName::parse("target.test"), 80),
                entry,
                origin: None,
                idle,
                head_wait,
                drop_hold,
                abort: CancellationToken::new(),
                token,
                tracker: TaskTracker::new(),
                h2: false,
            },
            target,
        )
        .await
    }

    /// As `connected`, for a decrypted connection (`phase 4 M2 design 9`): its
    /// target is `target.test:443`, and its requests reach the origin over TLS
    /// as `origin` says.
    async fn rig_tls(origin: OriginTls, target: SocketAddr) -> Rig {
        rig_made(
            |token| Conn {
                session: SessionInfo::tcp(HostName::parse("target.test"), 443),
                entry: Entry::Sniffed,
                origin: Some(origin),
                idle: Duration::from_secs(5),
                head_wait: Duration::from_secs(5),
                drop_hold: Duration::from_secs(5),
                abort: CancellationToken::new(),
                token,
                tracker: TaskTracker::new(),
                h2: false,
            },
            target,
        )
        .await
    }

    /// As `rig_tls`, for a client that speaks HTTP/2 (`phase 4 M2 design
    /// 10.1`, `the phase 4 / M2b plan's P9`): its end is the h2 client's to
    /// drive.
    async fn rig_tls_h2(origin: OriginTls, target: SocketAddr) -> Rig {
        rig_made(
            |token| Conn {
                session: SessionInfo::tcp(HostName::parse("target.test"), 443),
                entry: Entry::Sniffed,
                origin: Some(origin),
                idle: Duration::from_secs(5),
                head_wait: Duration::from_secs(5),
                drop_hold: Duration::from_secs(5),
                abort: CancellationToken::new(),
                token,
                tracker: TaskTracker::new(),
                h2: true,
            },
            target,
        )
        .await
    }

    /// A connection the engine serves over a duplex stream, built as `made`
    /// says, with an origin to dial.
    async fn rig_made(made: impl FnOnce(CancellationToken) -> Conn, target: SocketAddr) -> Rig {
        let token = CancellationToken::new();
        let fake = Fake::new(token.clone(), target);
        let conn = made(token.clone());
        let requests = Requests::new(conn, fake.clone());
        let (server_end, client_end) = tokio::io::duplex(64 * 1024);
        let served = tokio::spawn(serve_connection(Box::new(server_end), requests));
        Rig {
            client: Client {
                stream: client_end,
                buf: Vec::new(),
            },
            fake,
            token,
            served,
        }
    }

    /// The TLS of the origin side of a decrypted connection (`phase 4 M2
    /// design 9.2`): a client configuration that verifies against `roots`
    /// unless `insecure`, the name the origin is verified against (an address
    /// is verified as one and sends no SNI), and how long the handshake may
    /// take.
    fn origin_tls(
        roots: Arc<RootCertStore>,
        name: &str,
        insecure: bool,
        wait: Duration,
    ) -> OriginTls {
        let config =
            origin_client_config(roots, insecure, &[b"http/1.1"]).expect("a client configuration");
        OriginTls {
            h1: Arc::clone(&config),
            config,
            name: match name.parse::<IpAddr>() {
                Ok(ip) => ServerName::IpAddress(ip.into()),
                Err(_) => ServerName::try_from(name.to_string()).expect("a server name"),
            },
            wait,
        }
    }

    /// As `origin_tls`, for an origin that speaks HTTP/2 too (`the phase 4 /
    /// M2b plan's P9`): the connection offers `h2` first and `http/1.1`
    /// second, and what an upgrade takes offers HTTP/1.1 alone.
    fn origin_tls_h2(roots: Arc<RootCertStore>, name: &str) -> OriginTls {
        let h1 = origin_client_config(Arc::clone(&roots), false, &[b"http/1.1"])
            .expect("a client configuration");
        OriginTls {
            config: origin_client_config(roots, false, &[b"h2", b"http/1.1"])
                .expect("a client configuration"),
            h1,
            name: match name.parse::<IpAddr>() {
                Ok(ip) => ServerName::IpAddress(ip.into()),
                Err(_) => ServerName::try_from(name.to_string()).expect("a server name"),
            },
            wait: Duration::from_secs(5),
        }
    }

    fn addr_of(server: &TestServer) -> SocketAddr {
        format!("127.0.0.1:{}", server.url("/").port().unwrap())
            .parse()
            .unwrap()
    }

    #[tokio::test]
    async fn a_request_goes_through_and_its_handle_finishes() {
        let origin = TestServer::spawn().await;
        origin.set("/hello", "hi there");
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.client
            .send("GET /hello HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"hi there");
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(handle.method().as_deref(), Some("GET"));
        assert_eq!(handle.status(), Some(200));
        let (up, down) = handle.bytes();
        assert!(up > 0 && down > 0, "up {up}, down {down}");
        assert!(handle.connect_time().is_some());
        assert!(handle.first_byte_time().is_some());
        assert_eq!(origin.hits("/hello"), 1);
    }

    #[tokio::test]
    async fn two_requests_on_one_connection_share_an_upstream_connection() {
        let origin = TestServer::spawn().await;
        origin.set("/one", "first");
        origin.set("/two", "second");
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        for path in ["/one", "/two"] {
            rig.client
                .send(&format!("GET {path} HTTP/1.1\r\nHost: target.test\r\n\r\n"))
                .await
                .unwrap();
            let (head, _) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        }
        assert_eq!(rig.fake.dials(), 1, "the second request borrows");
        assert_eq!(origin.connections(), 1);
        let second = rig.fake.finished(1).await;
        assert!(second.connect_time().is_some());
        assert_eq!(second.trail().peer(), Some(addr_of(&origin)));
    }

    #[tokio::test]
    async fn a_connection_is_lent_to_its_own_key_only() {
        let origin = TestServer::spawn().await;
        origin.set("/a", "one");
        origin.set("/b", "two");
        let rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        let fake = rig.fake.clone();
        fake.script("/a", Step::Go(7)).script("/b", Step::Go(8));
        let mut rig = rig;
        for path in ["/a", "/b"] {
            rig.client
                .send(&format!("GET {path} HTTP/1.1\r\nHost: target.test\r\n\r\n"))
                .await
                .unwrap();
            let (head, _) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        }
        assert_eq!(fake.dials(), 2, "another key is another connection");
        assert_eq!(origin.connections(), 2);
    }

    #[tokio::test]
    async fn the_session_of_a_request_says_what_the_rules_see() {
        let origin = TestServer::spawn().await;
        origin.set("/a/b", "one");
        origin.set("/x", "two");
        origin.set("/p", "three");

        // sniffed, origin form: the target is the connection's
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.client
            .send("GET /a/b?q=1 HTTP/1.1\r\nHost: Target.Test:8080\r\nUser-Agent: t/1\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = rig.fake.seen();
        let s = &seen[0];
        assert!(!s.forwardable, "a sniffed request is never forwarded on");
        // the URL is rebuilt from the `Host` header as the client wrote it;
        // the host the rules read (`http_host`) is the lowercase one
        assert_eq!(
            s.session.url.as_deref(),
            Some("http://Target.Test:8080/a/b?q=1")
        );
        assert_eq!(s.session.http_host.as_deref(), Some("target.test"));
        assert_eq!(s.session.dst_host, HostName::parse("target.test"));
        assert_eq!(s.session.dst_port, 80, "the connection's target");
        assert_eq!(s.session.protocol, Some(ProtocolKind::Http));
        assert_eq!(s.session.user_agent.as_deref(), Some("t/1"));

        // sniffed, absolute form: the URL is the request line's, the host the
        // request line's too (P22), the target still the connection's
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.client
            .send("GET http://other.test:8081/x?y=2 HTTP/1.1\r\nHost: lying.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = rig.fake.seen();
        let s = &seen[0];
        assert!(!s.forwardable, "a client's own proxy target is not ours");
        assert_eq!(
            s.session.url.as_deref(),
            Some("http://other.test:8081/x?y=2")
        );
        assert_eq!(s.session.http_host.as_deref(), Some("other.test"));
        assert_eq!(s.session.dst_host, HostName::parse("target.test"));
        // a request line and a `Host` the client wrote for its own proxy go on
        // exactly as they came
        let requests = origin.requests();
        let last = &requests[requests.len() - 1];
        assert_eq!(last.authority.as_deref(), Some("other.test:8081"));
        assert_eq!(last.header("host"), Some("lying.test"));

        // the listener's absolute form: the target is the URL's, the port 80
        // when the URL names none, without the userinfo
        let mut rig = connected(Entry::Listener, addr_of(&origin)).await;
        rig.client
            .send("GET http://user:pw@site.test/p?q=3 HTTP/1.1\r\nHost: site.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = rig.fake.seen();
        let s = &seen[0];
        assert!(
            s.forwardable,
            "the listener's plain request may be forwarded"
        );
        assert_eq!(s.session.url.as_deref(), Some("http://site.test/p?q=3"));
        assert_eq!(s.session.http_host.as_deref(), Some("site.test"));
        assert_eq!(s.session.dst_host, HostName::parse("site.test"));
        assert_eq!(s.session.dst_port, 80);
        // to an origin the request goes in origin form, its `Host` the target
        let requests = origin.requests();
        let last = &requests[requests.len() - 1];
        assert_eq!(last.path, "/p");
        assert_eq!(last.authority, None);
        assert_eq!(last.header("host"), Some("site.test"));
    }

    #[tokio::test]
    async fn a_fake_address_is_turned_back_into_its_name() {
        let origin = TestServer::spawn().await;
        origin.set("/where", "here");
        let mut rig = connected(Entry::Listener, addr_of(&origin)).await;
        rig.fake.name("10.1.2.3", Some("site.test"));
        rig.client
            .send("GET http://10.1.2.3/where HTTP/1.1\r\nHost: 10.1.2.3\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"here");
        let seen = rig.fake.seen();
        let s = &seen[0];
        assert_eq!(s.session.dst_host, HostName::parse("site.test"));
        assert_eq!(s.session.url.as_deref(), Some("http://site.test/where"));
        assert_eq!(s.session.http_host.as_deref(), Some("site.test"));
        let requests = origin.requests();
        assert_eq!(requests[0].header("host"), Some("site.test"));

        // an address with no name behind it: a failure, and nothing dialed
        let mut rig = connected(Entry::Listener, addr_of(&origin)).await;
        rig.fake.name("10.9.9.9", None);
        rig.client
            .send("GET http://10.9.9.9/x HTTP/1.1\r\nHost: 10.9.9.9\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("fake address not known".into()))
        );
        assert_eq!(rig.fake.dials(), 0);
    }

    #[tokio::test]
    async fn hop_by_hop_headers_are_dropped_both_ways() {
        let origin = TestServer::spawn().await;
        origin.set("/hop", "there");
        origin.set_header("/hop", "connection", "X-Down");
        origin.set_header("/hop", "x-down", "leaked");
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.client
            .send(
                "GET /hop HTTP/1.1\r\nHost: target.test\r\n\
                 Connection: keep-alive, X-Hop\r\nX-Hop: leaked\r\n\
                 Keep-Alive: timeout=5\r\nProxy-Connection: keep-alive\r\n\
                 TE: trailers\r\n\r\n",
            )
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"there");
        let requests = origin.requests();
        for gone in [
            "connection",
            "x-hop",
            "keep-alive",
            "proxy-connection",
            "te",
        ] {
            assert!(requests[0].header(gone).is_none(), "{gone} was forwarded");
        }
        let lower = head.to_ascii_lowercase();
        assert!(
            !lower.contains("\r\nconnection:") && !lower.contains("x-down"),
            "a hop-by-hop response header came back: {head}"
        );
    }

    #[tokio::test]
    async fn proxy_authorization_is_forwarded_only_on_a_sniffed_connection() {
        let origin = TestServer::spawn().await;
        origin.set("/up", "there");
        for (entry, forwarded) in [(Entry::Sniffed, true), (Entry::Listener, false)] {
            let mut rig = connected(entry, addr_of(&origin)).await;
            let line = match entry {
                Entry::Sniffed => "/up".to_string(),
                Entry::Listener => format!("http://target.test:{}/up", addr_of(&origin).port()),
            };
            rig.client
                .send(&format!(
                    "GET {line} HTTP/1.1\r\nHost: target.test\r\n\
                     Proxy-Authorization: Basic dXA=\r\n\r\n"
                ))
                .await
                .unwrap();
            let (head, _) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            let requests = origin.requests();
            let seen = &requests[requests.len() - 1];
            assert_eq!(
                seen.header("proxy-authorization"),
                forwarded.then_some("Basic dXA="),
                "{entry:?}"
            );
        }
    }

    #[tokio::test]
    async fn refusals_are_answered_as_the_pages_say() {
        let origin = TestServer::spawn().await;
        let pages = Pages {
            error: true,
            reject: true,
        };

        // REJECT with the page on
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.script(
            "/reject",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::Reject),
                pages,
            },
        );
        rig.client
            .send("GET /reject HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 403"), "{head}");
        let page = String::from_utf8_lossy(&body);
        assert!(
            page.contains("Request rejected")
                && page.contains("The request was rejected by the REJECT policy."),
            "{page}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Rejected(RejectKind::Reject))
        );
        assert_eq!(handle.status(), Some(403));

        // REJECT with the page off: no answer, the connection closes
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.script(
            "/reject",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::NoDrop),
                pages: Pages {
                    error: true,
                    reject: false,
                },
            },
        );
        rig.client
            .send("GET /reject HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Rejected(RejectKind::NoDrop))
        );
        assert_eq!(handle.status(), None, "no answer, no status");

        // TINYGIF is one pixel, answered by rurge itself
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.script(
            "/gif",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::TinyGif),
                pages,
            },
        );
        rig.client
            .send("GET /gif HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body.len(), 43);
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Rejected(RejectKind::TinyGif))
        );
        assert_eq!(handle.status(), Some(200));

        // a failure with the page on, and with it off
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.script(
            "/fail",
            Step::Refused {
                refusal: Refusal::Fail {
                    kind: FailKind::Dns,
                    message: "dns.test:80".to_string(),
                },
                pages,
            },
        );
        rig.client
            .send("GET /fail HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        let page = String::from_utf8_lossy(&body);
        assert!(
            page.contains("Connection failed") && page.contains("DNS lookup failed: dns.test:80"),
            "{page}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("dns.test:80".into()))
        );
        assert_eq!(handle.status(), Some(502));

        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.script(
            "/fail",
            Step::Refused {
                refusal: Refusal::Fail {
                    kind: FailKind::Connect,
                    message: "refused".to_string(),
                },
                pages: Pages {
                    error: false,
                    reject: true,
                },
            },
        );
        rig.client
            .send("GET /fail HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("refused".into()))
        );
        assert_eq!(handle.status(), None);
    }

    #[tokio::test]
    async fn a_dropped_request_is_held_then_closed() {
        let origin = TestServer::spawn().await;
        let mut rig = rig_timed(
            Entry::Sniffed,
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_millis(300),
        )
        .await;
        rig.fake.script(
            "/drop",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::Drop),
                pages: Pages {
                    error: true,
                    reject: true,
                },
            },
        );
        let started = std::time::Instant::now();
        rig.client
            .send("GET /drop HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        // the handle is ended before the hold begins
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Rejected(RejectKind::Drop))
        );
        assert!(started.elapsed() < Duration::from_millis(300));
        assert_eq!(rig.client.until_eof().await, "");
        let held = started.elapsed();
        assert!(
            held >= Duration::from_millis(300) && held < Duration::from_secs(5),
            "held {held:?}"
        );
    }

    /// The other half of `REJECT-DROP` (`phase 4 M1 design 8.8`, the phase 4
    /// / M6 plan's execution record row 9): a client that closes its own side
    /// after its bodyless request was read ends the hold early — hyper sees
    /// the FIN with the request complete and drops the in-flight service
    /// future, so the connection goes long before `drop_hold`.
    #[tokio::test]
    async fn a_dropped_request_ends_early_when_the_client_closes() {
        let origin = TestServer::spawn().await;
        let mut rig = rig_timed(
            Entry::Sniffed,
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        rig.fake.script(
            "/drop",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::Drop),
                pages: Pages {
                    error: true,
                    reject: true,
                },
            },
        );
        rig.client
            .send("GET /drop HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        // the handle is ended before the hold begins; wait for it so that the
        // client's FIN lands while the hold is running
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Rejected(RejectKind::Drop))
        );
        rig.client.shutdown().await;
        let started = std::time::Instant::now();
        assert_eq!(rig.client.until_eof().await, "");
        let held = started.elapsed();
        assert!(
            held < Duration::from_secs(2),
            "the hold did not end early: {held:?}"
        );
    }

    /// One request as a loopback origin read it.
    #[derive(Clone)]
    struct Recorded {
        head: String,
        body: Vec<u8>,
    }

    /// Reads until at least `len` bytes are in `buf`; false when the
    /// connection ended first.
    async fn fill_to(
        buf: &mut Vec<u8>,
        stream: &mut (impl tokio::io::AsyncRead + Unpin),
        len: usize,
    ) -> bool {
        while buf.len() < len {
            let mut chunk = [0u8; 4096];
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return false,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        true
    }

    /// Reads a `Transfer-Encoding: chunked` body out of `buf` and `stream`,
    /// unwrapped; `None` when the connection ended before its end.
    async fn read_chunked(
        buf: &mut Vec<u8>,
        stream: &mut (impl tokio::io::AsyncRead + Unpin),
    ) -> Option<Vec<u8>> {
        let mut body = Vec::new();
        loop {
            let at = loop {
                if let Some(at) = find(buf, b"\r\n") {
                    break at;
                }
                let mut chunk = [0u8; 4096];
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return None,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                }
            };
            let line = String::from_utf8_lossy(&buf[..at]).to_string();
            buf.drain(..at + 2);
            let size =
                usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16).ok()?;
            if !fill_to(buf, stream, size + 2).await {
                return None;
            }
            body.extend_from_slice(&buf[..size]);
            buf.drain(..size + 2);
            if size == 0 {
                return Some(body);
            }
        }
    }

    /// An origin that reads every request whole, records it and answers `ok`,
    /// on as many connections and requests as it is given.
    async fn recording_origin() -> (SocketAddr, Arc<Mutex<Vec<Recorded>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let records: Arc<Mutex<Vec<Recorded>>> = Arc::new(Mutex::new(Vec::new()));
        let rec = records.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let rec = rec.clone();
                tokio::spawn(async move {
                    let mut buf: Vec<u8> = Vec::new();
                    loop {
                        let at = loop {
                            if let Some(at) = find(&buf, b"\r\n\r\n") {
                                break at;
                            }
                            let mut chunk = [0u8; 4096];
                            match stream.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        };
                        let head = String::from_utf8_lossy(&buf[..at]).to_string();
                        buf.drain(..at + 4);
                        let body = if head
                            .to_ascii_lowercase()
                            .contains("transfer-encoding: chunked")
                        {
                            let Some(body) = read_chunked(&mut buf, &mut stream).await else {
                                return;
                            };
                            body
                        } else {
                            let len = content_length(&head);
                            if !fill_to(&mut buf, &mut stream, len).await {
                                return;
                            }
                            buf.drain(..len).collect()
                        };
                        rec.lock().unwrap().push(Recorded { head, body });
                        if stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                });
            }
        });
        (addr, records)
    }

    /// An origin that reads each request and then says `answer` and stops
    /// talking, holding the connection open; it counts the connections it
    /// accepted and those whose peer has ended them.
    struct Holding {
        addr: SocketAddr,
        accepted: Arc<AtomicUsize>,
        closed: Arc<AtomicUsize>,
    }

    /// How large the answer of `streaming_origin` is: far more than the
    /// rig's duplex (64 KiB) and hyper's write buffer, so whoever serves it
    /// stops reading it once the client stops taking bytes.
    const BIG_BODY: usize = 4 << 20;

    /// An origin that answers 200 with `BIG_BODY` bytes and writes them until
    /// the client stops taking them. It counts the connections it accepted
    /// and those whose peer ended them.
    async fn streaming_origin() -> Holding {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));
        let (a, c) = (accepted.clone(), closed.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                a.fetch_add(1, Ordering::Relaxed);
                let c = c.clone();
                tokio::spawn(async move {
                    let mut buf: Vec<u8> = Vec::new();
                    loop {
                        if find(&buf, b"\r\n\r\n").is_some() {
                            break;
                        }
                        let mut chunk = [0u8; 4096];
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => {
                                c.fetch_add(1, Ordering::Relaxed);
                                return;
                            }
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {BIG_BODY}\r\n\r\n");
                    if stream.write_all(head.as_bytes()).await.is_err() {
                        c.fetch_add(1, Ordering::Relaxed);
                        return;
                    }
                    let chunk = vec![b'x'; 16 * 1024];
                    let mut sent = 0;
                    while sent < BIG_BODY {
                        if stream.write_all(&chunk).await.is_err() {
                            c.fetch_add(1, Ordering::Relaxed);
                            return;
                        }
                        sent += chunk.len();
                    }
                    let mut chunk = [0u8; 1024];
                    while matches!(stream.read(&mut chunk).await, Ok(n) if n > 0) {}
                    c.fetch_add(1, Ordering::Relaxed);
                });
            }
        });
        Holding {
            addr,
            accepted,
            closed,
        }
    }

    /// Waits (5 s at most) until `done` holds.
    async fn wait_until(mut done: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the condition held within 5 s");
    }

    /// A store of `limits`, given to `fake` as the place its requests are
    /// captured into, in the session `t`.
    fn capturing(fake: &Fake, limits: crate::capture::Limits) -> Arc<crate::capture::CaptureStore> {
        let store = crate::capture::CaptureStore::new(limits);
        fake.capture(Capture {
            store: store.clone(),
            session: Arc::from("t"),
        });
        store
    }

    /// The one entry of the session `t`, waiting (5 s at most) for it to be
    /// stored; says what the store counted when none came.
    async fn one_entry(store: &crate::capture::CaptureStore) -> Arc<crate::capture::Entry> {
        let got = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let mut entries = store.session("t");
                if entries.len() == 1 {
                    return entries.remove(0);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        match got {
            Ok(entry) => entry,
            Err(_) => {
                let status = store.status();
                panic!(
                    "no single entry in \"t\" within 5 s: entries {}, stored {}, evicted {}, \
                     dropped {}, truncated {}, used {}",
                    status.entries,
                    status.stored,
                    status.evicted,
                    status.dropped,
                    status.truncated,
                    status.used
                )
            }
        }
    }

    /// An origin that answers a chunked body of `body` with a trailer `x-t: 1`
    /// and a plain `X-O: 1`, on a connection it keeps open (`the phase 4 /
    /// M3b plan's task 5`): the manual has no such example, and what the cases
    /// about chunked answers need is the framing.
    async fn chunked_origin(body: Vec<u8>) -> SocketAddr {
        let answer = {
            let mut answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nX-O: 1\r\n\
                 Trailer: x-t\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                body.len()
            )
            .into_bytes();
            answer.extend_from_slice(&body);
            answer.extend_from_slice(b"\r\n0\r\nx-t: 1\r\n\r\n");
            answer
        };
        origin_answering(answer).await
    }

    /// As `chunked_origin`, with a `Content-Length` instead of the chunked
    /// framing (`phase 4 M3 design 9.3`).
    async fn fixed_origin(body: Vec<u8>) -> SocketAddr {
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
             Content-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        answer.extend_from_slice(&body);
        origin_answering(answer).await
    }

    /// An origin that answers the head of a ten-byte body and five of its
    /// bytes, then stops talking (`phase 4 M3 design 9.3`).
    async fn stalled_origin() -> SocketAddr {
        origin_answering(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nxxxxx".to_vec()).await
    }

    /// An origin that answers `answer` and then closes the connection: the
    /// answer promises more than it sends, so the body being buffered fails
    /// rather than stalls (`phase 4 M3 design 9.3`).
    async fn short_body_origin(answer: &[u8]) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let answer = answer.to_vec();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let _ = stream.write_all(&answer).await;
                // dropping the stream here closes the connection
            }
        });
        addr
    }

    /// An origin that answers `answer` to every request it reads, on a
    /// connection it keeps open.
    async fn origin_answering(answer: Vec<u8>) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let answer = answer.clone();
                tokio::spawn(async move {
                    let mut buf: Vec<u8> = Vec::new();
                    loop {
                        let at = loop {
                            if let Some(at) = find(&buf, b"\r\n\r\n") {
                                break at;
                            }
                            let mut chunk = [0u8; 4096];
                            match stream.read(&mut chunk).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                            }
                        };
                        let head = String::from_utf8_lossy(&buf[..at]).to_string();
                        buf.drain(..at + 4);
                        let len = content_length(&head);
                        if !fill_to(&mut buf, &mut stream, len).await {
                            return;
                        }
                        buf.drain(..len);
                        if stream.write_all(&answer).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        addr
    }

    /// `data` gzipped, for a body that arrives compressed (`phase 4 M3 design
    /// 9.4`): the case makes it here, not in the repository.
    fn gzipped(data: &[u8]) -> Vec<u8> {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write;

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).expect("a gzip body");
        encoder.finish().expect("a gzip body")
    }

    /// A response body read to its end, with the trailers it ended with
    /// (`the phase 4 / M3b plan's execution record row 20`).
    async fn body_and_trailers(resp: Response<Incoming>) -> (Vec<u8>, Option<http::HeaderMap>) {
        let mut body = resp.into_body();
        let mut data = Vec::new();
        let mut trailers = None;
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(5), body.frame())
                .await
                .expect("a frame within 5 s");
            let Some(frame) = frame else { break };
            let frame = frame.expect("a frame");
            if let Some(chunk) = frame.data_ref() {
                data.extend_from_slice(chunk);
            }
            if let Some(seen) = frame.trailers_ref() {
                trailers = Some(seen.clone());
            }
        }
        (data, trailers)
    }

    /// A listener a `[Map Local]` answer must never reach: it counts the
    /// connections it accepted, and a case that answers nothing dials it
    /// (`the phase 4 / M3b plan's P14`).
    struct Guarded {
        addr: SocketAddr,
        accepted: Arc<AtomicUsize>,
    }

    async fn guarded_origin() -> Guarded {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let count = accepted.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::Relaxed);
                drop(stream);
            }
        });
        Guarded { addr, accepted }
    }

    async fn holding_origin(answer: &'static [u8]) -> Holding {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));
        let (a, c) = (accepted.clone(), closed.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                a.fetch_add(1, Ordering::Relaxed);
                let c = c.clone();
                tokio::spawn(async move {
                    let mut buf: Vec<u8> = Vec::new();
                    loop {
                        if find(&buf, b"\r\n\r\n").is_some() {
                            break;
                        }
                        let mut chunk = [0u8; 4096];
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => {
                                c.fetch_add(1, Ordering::Relaxed);
                                return;
                            }
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    if !answer.is_empty() && stream.write_all(answer).await.is_err() {
                        c.fetch_add(1, Ordering::Relaxed);
                        return;
                    }
                    let mut chunk = [0u8; 1024];
                    while matches!(stream.read(&mut chunk).await, Ok(n) if n > 0) {}
                    c.fetch_add(1, Ordering::Relaxed);
                });
            }
        });
        Holding {
            addr,
            accepted,
            closed,
        }
    }

    /// Reads until the end of a request head, returning where it ends; `None`
    /// when the connection ended first.
    async fn read_head(
        buf: &mut Vec<u8>,
        stream: &mut (impl tokio::io::AsyncRead + Unpin),
    ) -> Option<usize> {
        loop {
            if let Some(at) = find(buf, b"\r\n\r\n") {
                return Some(at);
            }
            let mut chunk = [0u8; 4096];
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return None,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
    }

    /// An origin that reads one request head, writes `answer` in one go, and
    /// then echoes whatever it reads; it counts every byte it read and every
    /// byte it wrote, and keeps the head of every request it was sent
    /// (`design 8.9`).
    async fn upgrading_origin(
        answer: &'static [u8],
    ) -> (
        SocketAddr,
        Arc<AtomicUsize>,
        Arc<AtomicUsize>,
        Arc<Mutex<Vec<String>>>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let read = Arc::new(AtomicUsize::new(0));
        let written = Arc::new(AtomicUsize::new(0));
        let heads: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let (r, w, h) = (read.clone(), written.clone(), heads.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let (r, w, h) = (r.clone(), w.clone(), h.clone());
                tokio::spawn(async move {
                    let mut buf: Vec<u8> = Vec::new();
                    let Some(at) = read_head(&mut buf, &mut stream).await else {
                        return;
                    };
                    h.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&buf[..at]).to_string());
                    r.fetch_add(at + 4, Ordering::Relaxed);
                    buf.drain(..at + 4);
                    if stream.write_all(answer).await.is_err() {
                        return;
                    }
                    w.fetch_add(answer.len(), Ordering::Relaxed);
                    // anything that came with the request head belongs to the
                    // exchange that follows it
                    if !buf.is_empty() {
                        r.fetch_add(buf.len(), Ordering::Relaxed);
                        if stream.write_all(&buf).await.is_err() {
                            return;
                        }
                        w.fetch_add(buf.len(), Ordering::Relaxed);
                        buf.clear();
                    }
                    let mut chunk = [0u8; 4096];
                    loop {
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => {
                                r.fetch_add(n, Ordering::Relaxed);
                                if stream.write_all(&chunk[..n]).await.is_err() {
                                    return;
                                }
                                w.fetch_add(n, Ordering::Relaxed);
                            }
                        }
                    }
                });
            }
        });
        (addr, read, written, heads)
    }

    /// An origin whose first connection answers its first request, reads its
    /// second whole and then closes without an answer; every later connection
    /// answers every request (`design 8.6`).
    async fn cutting_origin() -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut first = true;
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let cut = std::mem::replace(&mut first, false);
                tokio::spawn(async move {
                    let mut buf: Vec<u8> = Vec::new();
                    let mut answered = 0u32;
                    loop {
                        let Some(at) = read_head(&mut buf, &mut stream).await else {
                            return;
                        };
                        let head = String::from_utf8_lossy(&buf[..at]).to_string();
                        buf.drain(..at + 4);
                        let len = content_length(&head);
                        if !fill_to(&mut buf, &mut stream, len).await {
                            return;
                        }
                        buf.drain(..len);
                        answered += 1;
                        if cut && answered >= 2 {
                            // the request was read whole; closing now is what
                            // the engine has to recover from
                            return;
                        }
                        if stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                });
            }
        });
        addr
    }

    /// An origin that reads one request whole and closes without an answer.
    async fn cuts_after_reading() -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf: Vec<u8> = Vec::new();
                if let Some(at) = read_head(&mut buf, &mut stream).await {
                    let head = String::from_utf8_lossy(&buf[..at]).to_string();
                    buf.drain(..at + 4);
                    let len = content_length(&head);
                    let _ = fill_to(&mut buf, &mut stream, len).await;
                }
            }
        });
        addr
    }

    fn content_length(head: &str) -> usize {
        head.lines()
            .find_map(|l| {
                l.split_once(':')
                    .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .map(|(_, v)| v.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0)
    }

    #[tokio::test]
    async fn a_late_response_head_is_a_504() {
        let origin = holding_origin(b"").await;
        let mut rig = rig_timed(
            Entry::Sniffed,
            origin.addr,
            Duration::from_millis(300),
            Duration::from_secs(5),
        )
        .await;
        rig.client
            .send("GET /slow HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 504"), "{head}");
        assert!(String::from_utf8_lossy(&body).contains("Gateway timeout"));
        assert_eq!(rig.fake.body_at_finish(0).await.1, body.len() as u64);
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("upstream response timed out".into()))
        );
        assert_eq!(handle.status(), Some(504));
    }

    #[tokio::test]
    async fn a_stalled_body_fails_the_request() {
        let origin = holding_origin(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc").await;
        let mut rig = rig_timed(
            Entry::Sniffed,
            origin.addr,
            Duration::from_millis(300),
            Duration::from_secs(5),
        )
        .await;
        rig.client
            .send("GET /stall HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let seen = rig.client.until_eof().await;
        assert!(seen.starts_with("HTTP/1.1 200"), "{seen}");
        assert!(seen.ends_with("abc"), "{seen}");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("upstream body stalled".into()))
        );
        // the upstream connection went with it, not back into the pool
        tokio::time::timeout(Duration::from_secs(5), async {
            while origin.closed.load(Ordering::Relaxed) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the upstream connection was closed");
        assert_eq!(origin.accepted.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn a_request_hyper_drops_is_finished_by_its_guard() {
        let origin = holding_origin(b"").await;
        let rig = connected(Entry::Sniffed, origin.addr).await;
        let Rig {
            mut client, fake, ..
        } = rig;
        client
            .send("GET /leave HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        // the request is in flight: the record exists
        fake.handle(0).await;
        drop(client);
        let handle = fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "client closed the connection".into()
            ))
        );
        assert_eq!(handle.status(), None);
    }

    #[tokio::test]
    async fn a_killed_request_closes_its_connection() {
        let origin = holding_origin(b"").await;
        let mut rig = connected(Entry::Sniffed, origin.addr).await;
        rig.client
            .send("GET /hang HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let handle = rig.fake.handle(0).await;
        handle.kill();
        assert_eq!(rig.client.until_eof().await, "");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("killed".into()))
        );
    }

    /// What `serve_connection` returned, within 5 s.
    async fn served_of(served: tokio::task::JoinHandle<Served>) -> Served {
        tokio::time::timeout(Duration::from_secs(5), served)
            .await
            .expect("the connection ended within 5 s")
            .expect("the serving task did not panic")
    }

    #[tokio::test]
    async fn stopping_a_connection_ends_its_requests() {
        // a request waiting for its upstream
        let origin = holding_origin(b"").await;
        let Rig {
            mut client,
            fake,
            token,
            served,
        } = connected(Entry::Sniffed, origin.addr).await;
        client
            .send("GET /wait HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let handle = fake.handle(0).await;
        assert!(!handle.is_finished(), "the request was in flight");
        token.cancel();
        let served = served_of(served).await;
        assert_eq!(served.routed, 1);
        let handle = fake.finished(0).await;
        assert!(handle.is_finished());
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));

        // an idle keep-alive connection
        let origin = holding_origin(b"").await;
        let rig = connected(Entry::Sniffed, origin.addr).await;
        rig.stop();
        let served = rig.served().await;
        assert_eq!(served.routed, 0);

        // an answer on its way to a client that does not read it: the
        // graceful shutdown would wait for it to be written
        let origin = streaming_origin().await;
        let Rig {
            mut client,
            fake,
            token,
            served,
        } = rig_timed(
            Entry::Sniffed,
            origin.addr,
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        client
            .send("GET /big HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let handle = fake.handle(0).await;
        wait_until(|| handle.status() == Some(200) && handle.bytes().1 > 0).await;
        token.cancel();
        let served = served_of(served).await;
        assert_eq!(served.routed, 1);
        let handle = fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
    }

    /// A stop that comes while the first request head is still half read ends
    /// the connection at once, not at the head timeout (design 8.10, 8.11):
    /// nothing of the connection reached the rules, so there is nothing to
    /// wind down.
    #[tokio::test]
    async fn a_stop_before_the_first_head_is_whole_ends_the_connection_at_once() {
        let origin = TestServer::spawn().await;
        // far beyond this test's bounds: the stop is what has to end it
        let mut rig = rig_head_wait(
            Entry::Sniffed,
            addr_of(&origin),
            Duration::from_secs(60),
            Duration::from_secs(60),
            Duration::from_secs(60),
        )
        .await;
        // one write, and no blank line: the head is not whole
        rig.client
            .send("GET / HTTP/1.1\r\nHost: target.test\r\n")
            .await
            .unwrap();
        // The `select!` in `serve_connection` is `biased`, in the order abort,
        // the connection, the token: hyper is polled once before the token is
        // looked at and reads these bytes into its buffer, so a half head is
        // there when the stop comes.
        rig.stop();
        let served = tokio::time::timeout(Duration::from_secs(2), rig.served)
            .await
            .expect("the connection ends at once, not at the 60 s head timeout")
            .expect("the serving task did not panic");
        assert_eq!(served.routed, 0);
        assert_eq!(served.error, None, "nothing was read as a request");
    }

    #[tokio::test]
    async fn a_connection_that_reaches_no_route_says_why() {
        let origin = TestServer::spawn().await;
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.client.send("GET \u{1}\r\n\r\n").await.unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 400"), "{head}");
        let served = rig.served().await;
        assert_eq!(served.routed, 0);
        assert!(served.error.is_some(), "hyper says what it could not read");

        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        origin.set("/one", "first");
        origin.set("/two", "second");
        for (path, close) in [("/one", ""), ("/two", "Connection: close\r\n")] {
            rig.client
                .send(&format!(
                    "GET {path} HTTP/1.1\r\nHost: target.test\r\n{close}\r\n"
                ))
                .await
                .unwrap();
            let (head, _) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        }
        let served = rig.served().await;
        assert_eq!(served.routed, 2);
        assert_eq!(served.error, None, "the client ended the connection");
    }

    #[tokio::test]
    async fn a_response_without_a_body_completes_its_request() {
        let origin = TestServer::spawn().await;
        origin.set("/head", "never sent for a HEAD");
        origin.set("/empty", "");
        origin.set_status("/empty", 204);
        origin.set("/again", "third");
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;

        rig.client
            .send("HEAD /head HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(
            head.to_ascii_lowercase().contains("content-length: 21"),
            "the origin named a body the HEAD does not send: {head}"
        );
        let first = rig.fake.finished(0).await;
        assert_eq!(first.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(first.status(), Some(200));

        rig.client
            .send("GET /empty HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 204"), "{head}");
        assert!(body.is_empty());
        let second = rig.fake.finished(1).await;
        assert_eq!(second.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(second.status(), Some(204));

        rig.client
            .send("GET /again HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"third");
        assert_eq!(rig.fake.dials(), 1, "the third request borrows too");
        assert_eq!(origin.connections(), 1);
    }

    /// The bytes of a request's body that went upstream are on its handle at
    /// the moment the record is made (`phase 4 M4 design 10.1`); a request
    /// with none counts none.
    #[tokio::test]
    async fn the_request_body_sent_upstream_is_counted_before_the_record_ends() {
        let (addr, records) = recording_origin().await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        let body = "x".repeat(3000);
        // head and body in one write, as a client sends them
        rig.client
            .send(&format!(
                "POST /post HTTP/1.1\r\nHost: target.test\r\nContent-Length: 3000\r\n\r\n{body}"
            ))
            .await
            .unwrap();
        let (head, answer) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(answer, b"ok");
        assert_eq!(records.lock().unwrap()[0].body.len(), 3000);
        assert_eq!(rig.fake.body_at_finish(0).await.0, 3000);

        rig.client
            .send("GET /plain HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, answer) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(answer, b"ok");
        assert_eq!(rig.fake.body_at_finish(1).await.0, 0);
    }

    /// An answer whose whole body came in the frame that ended it is counted
    /// before the record is made: the count happens before the frame ends the
    /// session (`phase 4 M4 design 10.1`).
    #[tokio::test]
    async fn a_one_frame_answer_is_counted_before_the_record_ends() {
        let addr = fixed_origin(b"hello".to_vec()).await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.client
            .send("GET /one HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"hello");
        let (request, answer) = rig.fake.body_at_finish(0).await;
        assert_eq!(request, 0);
        assert_eq!(answer, 5);
    }

    /// Every frame of a chunked answer counts, and its trailers do not: the
    /// count is of what the client was handed as body (`phase 4 M4 design
    /// 10.1`).
    #[tokio::test]
    async fn a_chunked_answer_counts_every_frame() {
        // more than one read of the origin's answer, so that hyper hands the
        // body over in more than one frame
        let whole = vec![b'y'; 40_000];
        let addr = chunked_origin(whole.clone()).await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.client
            .send("GET /chunks HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response_chunked().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body.len(), whole.len());
        assert_eq!(body, whole);
        let (request, answer) = rig.fake.body_at_finish(0).await;
        assert_eq!(request, 0);
        assert_eq!(answer, body.len() as u64);
    }

    /// An answer of rurge's own counts the bytes of its page on the handle
    /// before the record is made (`phase 4 M4 design 10.1`); the answers that
    /// carry no body count none.
    #[tokio::test]
    async fn rurges_own_answers_count_their_length() {
        let origin = TestServer::spawn().await;
        let pages = Pages {
            error: true,
            reject: true,
        };

        // a failed dial's page, a refusal's page, and the tiny gif
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.script(
            "/fail",
            Step::Refused {
                refusal: Refusal::Fail {
                    kind: FailKind::Connect,
                    message: "refused".to_string(),
                },
                pages,
            },
        );
        rig.fake.script(
            "/reject",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::Reject),
                pages,
            },
        );
        rig.fake.script(
            "/gif",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::TinyGif),
                pages,
            },
        );
        for (n, (path, status)) in [("/fail", "502"), ("/reject", "403"), ("/gif", "200")]
            .iter()
            .enumerate()
        {
            rig.client
                .send(&format!("GET {path} HTTP/1.1\r\nHost: target.test\r\n\r\n"))
                .await
                .unwrap();
            let (head, body) = rig.client.response().await;
            assert!(
                head.starts_with(&format!("HTTP/1.1 {status}")),
                "{path}: {head}"
            );
            assert!(!body.is_empty(), "{path}: {head}");
            let (request, answer) = rig.fake.body_at_finish(n).await;
            assert_eq!(request, 0, "{path}");
            assert_eq!(answer, body.len() as u64, "{path}: {head}");
        }

        // a URL Rewrite `reject` answers with a page, its `302` with none
        let (rules, _) = rewrite_of(
            "[URL Rewrite]\n^http://target\\.test/no http://b.test/ reject\n\
             ^http://target\\.test/away http://b.test/login 302",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /no HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 403"), "{head}");
        assert!(!body.is_empty());
        assert_eq!(rig.fake.body_at_finish(0).await.1, body.len() as u64);
        rig.client
            .send("GET /away HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 302"), "{head}");
        assert!(body.is_empty(), "a redirect carries no body");
        assert_eq!(rig.fake.body_at_finish(1).await, (0, 0));

        // a dropped request hands nothing over at all
        let mut rig = rig_timed(
            Entry::Sniffed,
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_millis(300),
        )
        .await;
        rig.fake.script(
            "/drop",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::Drop),
                pages,
            },
        );
        rig.client
            .send("GET /drop HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(rig.fake.body_at_finish(0).await, (0, 0));
        assert_eq!(rig.client.until_eof().await, "");
    }

    /// A `HEAD` answered on HTTP/1.1 counts no body (`phase 4 M4 design 10.1`):
    /// hyper writes none for it (`hyper-1.11.1/src/proto/h1/role.rs`), so the
    /// page's length is not what the client is handed.
    #[tokio::test]
    async fn a_head_answer_counts_no_body_on_http1() {
        let origin = TestServer::spawn().await;
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.script(
            "/reject",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::Reject),
                pages: Pages {
                    error: true,
                    reject: true,
                },
            },
        );
        rig.client
            .send("HEAD /reject HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 403"), "{head}");
        assert!(
            header_value(&head, "content-length").is_some_and(|len| len != "0"),
            "the page's length is named and no body follows it: {head}"
        );
        assert_eq!(rig.fake.body_at_finish(0).await.1, 0);
        // nothing of the page follows that head: the next answer's head starts
        // where this one ended
        rig.client
            .send("GET /reject HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (next, body) = rig.client.response().await;
        assert!(next.starts_with("HTTP/1.1 403"), "{next}");
        assert!(!body.is_empty(), "a `GET` is handed the page");
        assert_eq!(rig.fake.body_at_finish(1).await.1, body.len() as u64);
    }

    #[tokio::test]
    async fn a_request_body_keeps_its_framing() {
        let (addr, records) = recording_origin().await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.client
            .send("GET /plain HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        {
            let records = records.lock().unwrap();
            let plain = records[0].head.to_ascii_lowercase();
            assert!(
                !plain.contains("transfer-encoding") && !plain.contains("content-length"),
                "a GET with no body was framed: {}",
                records[0].head
            );
        }

        rig.client
            .send("POST /post HTTP/1.1\r\nHost: target.test\r\nContent-Length: 5\r\n\r\nabcde")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        {
            let records = records.lock().unwrap();
            let post = &records[1];
            assert!(
                post.head.to_ascii_lowercase().contains("content-length: 5"),
                "{}",
                post.head
            );
            assert_eq!(post.body, b"abcde");
        }

        // A body-less `POST` is no body at all, not a chunked empty one:
        // hyper frames an unknown length as chunked for every method but
        // GET, HEAD and CONNECT (`proto/h1/role.rs`), so a wrapper that hid
        // the end of the body would frame this request.
        rig.client
            .send("POST /none HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        {
            let recorded = records.lock().unwrap();
            let none = recorded[2].head.to_ascii_lowercase();
            assert!(
                !none.contains("transfer-encoding") && !none.contains("content-length"),
                "a POST with no body was framed: {}",
                recorded[2].head
            );
        }

        // A body the client never gave a length for keeps its framing even on
        // a method hyper would otherwise send with no body at all.
        rig.client
            .send(
                "GET /chunked HTTP/1.1\r\nHost: target.test\r\n\
                 Transfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
            )
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let recorded = records.lock().unwrap();
        assert!(
            recorded[3]
                .head
                .to_ascii_lowercase()
                .contains("transfer-encoding: chunked"),
            "the body lost its framing: {}",
            recorded[3].head
        );
        assert_eq!(recorded[3].body, b"hello");
    }

    /// A body that arrives slower than `Conn::idle`: the wait for the response
    /// head counts from the last frame of the request's body, not from the
    /// send (`phase 4 M1 design 8.10`). The body is written in pieces on
    /// purpose — that is what the test is about — and `docs/testing.md` allows
    /// it for a test of a body that arrives late.
    #[tokio::test]
    async fn a_slow_upload_is_not_a_late_response() {
        let (addr, records) = recording_origin().await;
        let mut rig = rig_timed(
            Entry::Sniffed,
            addr,
            Duration::from_millis(400),
            Duration::from_secs(5),
        )
        .await;
        rig.client
            .send("POST /slow HTTP/1.1\r\nHost: target.test\r\nTransfer-Encoding: chunked\r\n\r\n")
            .await
            .unwrap();
        for _ in 0..8 {
            // the engine may answer early: the write that finds it closed is no failure of the test
            let _ = rig.client.send("1\r\nx\r\n").await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let _ = rig.client.send("0\r\n\r\n").await;
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        let records = records.lock().unwrap();
        assert_eq!(records[0].body, b"xxxxxxxx");
    }

    /// An origin-form request with no `Host` is named by the connection's
    /// target, written as a URL can carry it (`design 8.3`): the port only
    /// when it is not the scheme's default, an IPv6 address in brackets.
    #[test]
    fn a_request_without_host_is_named_by_its_target() {
        for (host, port, want) in [
            ("target.test", 80, "http://target.test/n"),
            ("target.test", 8080, "http://target.test:8080/n"),
            ("::1", 8080, "http://[::1]:8080/n"),
            ("::1", 80, "http://[::1]/n"),
        ] {
            let req = Request::builder().uri("/n").body(()).unwrap();
            let (url, http_host) = form_of(&req, (&HostName::parse(host), port), "http");
            assert_eq!(url, want, "{host}:{port}");
            assert_eq!(http_host, None, "{host}:{port}");
        }
    }

    /// A decrypted connection's URLs are `https://` ones, and a port is left
    /// out only when it is 443 (`phase 4 M2 design 9.1`, P13): a `Host` header
    /// keeps whatever port it writes, as on a plain connection, and an
    /// absolute-form request line is no exception to the scheme.
    #[test]
    fn a_decrypted_url_leaves_out_port_443_only() {
        for (host, url, http_host) in [
            ("target.test", "https://target.test/", "target.test"),
            (
                "target.test:8443",
                "https://target.test:8443/",
                "target.test",
            ),
            ("target.test:443", "https://target.test:443/", "target.test"),
        ] {
            let req = Request::builder()
                .uri("/")
                .header(header::HOST, host)
                .body(())
                .unwrap();
            let (named, seen) = form_of(&req, (&HostName::parse("target.test"), 443), "https");
            assert_eq!(named, url, "{host}");
            assert_eq!(seen.as_deref(), Some(http_host), "{host}");
        }

        // with no `Host`, the connection's target names the request
        for (port, url) in [
            (443, "https://target.test/"),
            (8443, "https://target.test:8443/"),
        ] {
            let req = Request::builder().uri("/").body(()).unwrap();
            let (named, seen) = form_of(&req, (&HostName::parse("target.test"), port), "https");
            assert_eq!(named, url, "{port}");
            assert_eq!(seen, None, "{port}");
        }

        // the request line's own scheme does not name a decrypted request
        let req = Request::builder()
            .uri("http://other.test/x?y=1")
            .header(header::HOST, "other.test")
            .body(())
            .unwrap();
        let (url, http_host) = form_of(&req, (&HostName::parse("target.test"), 443), "https");
        assert_eq!(url, "https://other.test/x?y=1");
        assert_eq!(http_host.as_deref(), Some("other.test"));
    }

    /// A client that takes the answer and then stops reading it: hyper stops
    /// polling the body once its write buffer is full, so `kill`, a stop and
    /// the idle timeout could not be seen from the body — the watchdog is what
    /// ends such a request (`design 8.10`, 8.11).
    #[tokio::test]
    async fn a_client_that_stops_reading_fails_after_idle() {
        let origin = streaming_origin().await;
        let mut rig = rig_timed(
            Entry::Sniffed,
            origin.addr,
            Duration::from_millis(300),
            Duration::from_secs(5),
        )
        .await;
        rig.client
            .send("GET /big HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        // the client reads nothing at all
        let handle = rig.fake.handle(0).await;
        wait_until(|| handle.status() == Some(200) && handle.bytes().1 > 0).await;
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("client stopped reading".into()))
        );
        assert_eq!(handle.status(), Some(200));
        let served = rig.served().await;
        assert_eq!(served.routed, 1);
        assert_eq!(
            served.error, None,
            "the engine dropped the connection itself"
        );
        wait_until(|| origin.closed.load(Ordering::Relaxed) > 0).await;
        assert_eq!(origin.accepted.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn a_killed_response_whose_client_does_not_read_is_closed() {
        let origin = streaming_origin().await;
        let mut rig = rig_timed(
            Entry::Sniffed,
            origin.addr,
            // long enough that the idle deadline is not the one that ends it
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        rig.client
            .send("GET /big HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let handle = rig.fake.handle(0).await;
        wait_until(|| handle.status() == Some(200) && handle.bytes().1 > 0).await;
        handle.kill();
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("killed".into()))
        );
        let served = rig.served().await;
        assert_eq!(served.routed, 1);
    }

    /// A body with nothing in it, for a request built directly.
    fn no_body() -> ReqBody {
        http_body_util::Empty::<Bytes>::new()
            .map_err(|never| -> BoxError { match never {} })
            .boxed()
    }

    #[tokio::test]
    async fn a_websocket_upgrade_is_relayed_and_counted_once() {
        let answer = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\nhello websocket";
        let (addr, read, written, heads) = upgrading_origin(answer).await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.client
            .send(
                "GET /ws HTTP/1.1\r\nHost: target.test\r\n\
                 Upgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
            )
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        let lower = head.to_ascii_lowercase();
        assert!(lower.contains("upgrade: websocket"), "{head}");
        assert!(lower.contains("connection: upgrade"), "{head}");
        // the greeting was written with the 101, and may already be in `buf`
        assert_eq!(rig.client.take(15).await, b"hello websocket");
        rig.client.send("ping").await.unwrap();
        assert_eq!(rig.client.take(4).await, b"ping");
        rig.client.stream.shutdown().await.unwrap();
        while rig.client.fill().await {}
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(101));
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        // what the origin was sent: the upgrade went on, and `Connection`
        // came back naming exactly it (design 8.7, 8.9)
        let heads = heads.lock().unwrap().clone();
        assert_eq!(heads.len(), 1, "one request reached the origin");
        let received = heads[0].to_ascii_lowercase();
        assert!(received.contains("upgrade: websocket"), "{received}");
        let connection = heads[0]
            .lines()
            .find_map(|l| {
                l.split_once(':')
                    .filter(|(k, _)| k.eq_ignore_ascii_case("connection"))
                    .map(|(_, v)| v.trim())
            })
            .expect("the origin was told the connection upgrades");
        assert!(
            connection.eq_ignore_ascii_case("upgrade"),
            "connection: {connection}"
        );
        let (up, down) = handle.bytes();
        assert_eq!(
            (up, down),
            (
                read.load(Ordering::Relaxed) as u64,
                written.load(Ordering::Relaxed) as u64
            ),
            "the bytes of the request and of the tunnel, each counted once"
        );
    }

    /// The bytes that followed a `101` are the tunnel's, not the answer's
    /// body: none of them is counted as a body (`phase 4 M4 design 10.1`), and
    /// the handle's `up` and `down` have them.
    #[tokio::test]
    async fn an_upgrade_counts_no_body() {
        let answer =
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n";
        let (addr, _, _, _) = upgrading_origin(answer).await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.client
            .send(
                "GET /ws HTTP/1.1\r\nHost: target.test\r\n\
                 Upgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
            )
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        rig.client.send("ping").await.unwrap();
        assert_eq!(rig.client.take(4).await, b"ping");
        rig.client.stream.shutdown().await.unwrap();
        while rig.client.fill().await {}
        let handle = rig.fake.finished(0).await;
        let (up, down) = handle.bytes();
        assert!(up > 0 && down > 0, "the tunnel moved bytes: {up} / {down}");
        assert_eq!(rig.fake.body_at_finish(0).await, (0, 0));
    }

    /// A client that walks away in the middle of an answer counts the bytes of
    /// the body handed to it up to then, and no more than the origin wrote
    /// (`phase 4 M4 design 10.1`).
    #[tokio::test]
    async fn a_client_that_leaves_mid_body_counts_what_was_handed_over() {
        let origin =
            holding_origin(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n0123456789").await;
        let rig = connected(Entry::Sniffed, origin.addr).await;
        let Rig {
            mut client,
            fake,
            token: _token,
            served,
        } = rig;
        client
            .send("GET /held HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let head = client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let handed = client.take(10).await;
        assert_eq!(handed, b"0123456789");
        // the client goes with the answer still coming: the engine's next
        // write to it fails and the record ends where it stands
        drop(client);
        let _ = tokio::time::timeout(Duration::from_secs(5), served)
            .await
            .expect("the connection ended within 5 s")
            .expect("the serving task did not panic");
        let (request, answer) = fake.body_at_finish(0).await;
        assert_eq!(request, 0);
        assert_eq!(answer, handed.len() as u64, "what went by so far");
        assert_eq!(origin.accepted.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn a_connect_on_a_sniffed_connection_goes_to_its_target() {
        let (addr, _, _, heads) =
            upgrading_origin(b"HTTP/1.1 200 Connection Established\r\nContent-Length: 0\r\n\r\n")
                .await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.client
            .send("CONNECT x.test:443 HTTP/1.1\r\nHost: x.test:443\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        rig.client.send("ping").await.unwrap();
        assert_eq!(rig.client.take(4).await, b"ping");
        rig.client.stream.shutdown().await.unwrap();
        while rig.client.fill().await {}
        let seen = rig.fake.seen();
        let s = &seen[0];
        // the target is still the connection's; the request line names the
        // client's own proxy, and it has no URL (design 8.9)
        assert_eq!(s.session.dst_host, HostName::parse("target.test"));
        assert_eq!(s.session.dst_port, 80);
        assert_eq!(s.session.url, None);
        assert_eq!(s.session.http_host.as_deref(), Some("x.test"));
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(200));
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        // the `CONNECT` reached the connection's target as it came (design
        // 8.9)
        let heads = heads.lock().unwrap().clone();
        assert_eq!(heads.len(), 1, "one request reached the origin");
        assert!(
            heads[0].starts_with("CONNECT x.test:443 HTTP/1.1"),
            "{}",
            heads[0]
        );
    }

    #[tokio::test]
    async fn a_connect_refused_by_the_target_is_answered_as_it_is() {
        let origin =
            holding_origin(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 4\r\n\r\nnope").await;
        let mut rig = connected(Entry::Sniffed, origin.addr).await;
        rig.client
            .send("CONNECT x.test:443 HTTP/1.1\r\nHost: x.test:443\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 403"), "{head}");
        assert_eq!(body, b"nope");
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(403));
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
    }

    #[tokio::test]
    async fn a_101_the_request_did_not_ask_for_is_a_502() {
        let origin = holding_origin(
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
        )
        .await;
        let mut rig = connected(Entry::Sniffed, origin.addr).await;
        rig.client
            .send("GET /plain HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            String::from_utf8_lossy(&body).contains(
                "Upstream answered 101 Switching Protocols to a request that did not ask to upgrade"
            ),
            "{}",
            String::from_utf8_lossy(&body)
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(502));
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "upstream answered 101 Switching Protocols unasked".into()
            ))
        );
    }

    #[tokio::test]
    async fn a_request_not_yet_written_is_sent_again_on_a_new_connection() {
        // A connection nobody polls: its dispatch is gone, so `try_send`
        // refuses the request on the spot and hands it back whole. That is
        // the `NotWritten` a second attempt is built on (design 8.6).
        let (server, _client) = tokio::io::duplex(64);
        let (sender, conn) = hyper::client::conn::http1::Builder::new()
            .handshake(TokioIo::new(server))
            .await
            .unwrap();
        drop(conn);
        let req = Request::builder()
            .method("POST")
            .uri("http://target.test/x")
            .body(no_body())
            .unwrap();
        match Sender::H1(sender).send(req).await {
            Sent::NotWritten(req, e) => {
                assert_eq!(req.method(), http::Method::POST);
                assert_eq!(req.uri(), &"http://target.test/x".parse::<Uri>().unwrap());
                assert!(e.is_canceled(), "{e}");
            }
            Sent::Answered(_) => panic!("a connection nobody polled answered"),
            Sent::Failed(e) => panic!("the request was not handed back: {e}"),
        }
    }

    #[tokio::test]
    async fn an_idempotent_request_cut_off_is_sent_again_once() {
        let addr = cutting_origin().await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        for path in ["/one", "/two"] {
            rig.client
                .send(&format!("GET {path} HTTP/1.1\r\nHost: target.test\r\n\r\n"))
                .await
                .unwrap();
            let (head, body) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            assert_eq!(body, b"ok");
        }
        assert_eq!(rig.fake.dials(), 2, "the cut-off request dials again");
        let second = rig.fake.finished(1).await;
        assert_eq!(second.outcome(), Some(SessionOutcome::Completed));
    }

    #[tokio::test]
    async fn a_post_cut_off_after_it_was_written_is_a_502() {
        let addr = cutting_origin().await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.client
            .send("GET /one HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        rig.client
            .send(
                "POST /two HTTP/1.1\r\nHost: target.test\r\n\
                 Content-Length: 5\r\n\r\nabcde",
            )
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert_eq!(rig.fake.dials(), 1, "a request with a body goes again");
        let second = rig.fake.finished(1).await;
        assert!(matches!(second.outcome(), Some(SessionOutcome::Failed(_))));
    }

    #[tokio::test]
    async fn a_request_on_a_new_connection_is_not_sent_again() {
        let addr = cuts_after_reading().await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.client
            .send("GET /once HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert_eq!(rig.fake.dials(), 1, "a fresh connection gets one send");
        let handle = rig.fake.finished(0).await;
        assert!(matches!(handle.outcome(), Some(SessionOutcome::Failed(_))));
    }

    /// Roots that trust a CA made by rcgen under `cn` and nothing else. The
    /// name matters: webpki looks a trust anchor up by subject first, so a
    /// root named like the fixture's own CA would fail on the signature
    /// instead of the issuer.
    fn roots_of(cn: &str) -> Arc<RootCertStore> {
        let ca = generated(&PKCS_ECDSA_P256_SHA256, cn);
        let mut roots = RootCertStore::empty();
        roots.add(ca.cert.clone()).expect("a trust anchor");
        Arc::new(roots)
    }

    /// A TLS origin of the case's own, over `acceptor`: it takes one
    /// connection through `fixture` (so its `seen` records the handshake),
    /// reads the request head, writes `answer`, and then echoes with a flush
    /// after every write (`echo`) or holds the connection until the client
    /// goes. It gives back its address and the task that serves it.
    async fn tls_origin(
        fixture: &Arc<TlsFixture>,
        acceptor: tokio_rustls::TlsAcceptor,
        answer: &'static [u8],
        echo: bool,
    ) -> (SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let fixture = fixture.clone();
        let served = tokio::spawn(async move {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let Ok(mut stream) = fixture.accept(&acceptor, tcp).await else {
                return;
            };
            let mut buf: Vec<u8> = Vec::new();
            if read_head(&mut buf, &mut stream).await.is_none() {
                return;
            }
            if stream.write_all(answer).await.is_err() {
                return;
            }
            if echo {
                let mut chunk = [0u8; 4096];
                loop {
                    match stream.read(&mut chunk).await {
                        Ok(0) => break,
                        Err(_) => return,
                        Ok(n) => {
                            // `flush`: tokio-rustls reports a write as done
                            // while ciphertext may still sit in its buffer
                            if stream.write_all(&chunk[..n]).await.is_err()
                                || stream.flush().await.is_err()
                            {
                                return;
                            }
                        }
                    }
                }
                // a `close_notify` first: a TLS stream that just ends reads
                // as an error on the other side
                let _ = stream.shutdown().await;
                return;
            }
            let mut chunk = [0u8; 1024];
            while matches!(stream.read(&mut chunk).await, Ok(n) if n > 0) {}
        });
        (addr, served)
    }

    /// A decrypted connection's request reaches the origin over TLS, and its
    /// record names it as `https://` and `HTTPS` (`phase 4 M2 design 9.1`,
    /// 9.2).
    #[tokio::test]
    async fn a_decrypted_request_goes_to_the_origin_over_tls() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/a", "secret");
        let mut rig = rig_tls(
            origin_tls(
                fixture.roots(),
                "target.test",
                false,
                Duration::from_secs(5),
            ),
            addr_of(&origin),
        )
        .await;
        rig.client
            .send("GET /a HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"secret");
        assert_eq!(origin.hits("/a"), 1);
        let seen = rig.fake.seen();
        let s = &seen[0];
        assert_eq!(s.session.url.as_deref(), Some("https://target.test/a"));
        assert_eq!(s.session.protocol, Some(ProtocolKind::Https));
        assert!(!s.forwardable, "a decrypted request is never forwarded on");
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(handle.status(), Some(200));
        let (up, down) = handle.bytes();
        assert!(up > 0 && down > 0, "up {up}, down {down}");
    }

    /// An origin the roots do not trust is not reached: the request fails
    /// with rustls' reason in the page and in the record, and the upstream is
    /// not counted as failed for the proxy's own account (`phase 4 M2 design
    /// 9.2`, P14).
    #[tokio::test]
    async fn an_origin_the_roots_do_not_trust_is_a_502_with_the_reason() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/a", "secret");
        let mut rig = rig_tls(
            origin_tls(
                roots_of("rurge test unrelated CA"),
                "target.test",
                false,
                Duration::from_secs(5),
            ),
            addr_of(&origin),
        )
        .await;
        rig.client
            .send("GET /a HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        let page = String::from_utf8_lossy(&body);
        assert!(page.contains("Upstream TLS handshake failed"), "{page}");
        assert!(page.contains("UnknownIssuer"), "{page}");
        let handle = rig.fake.finished(0).await;
        match handle.outcome() {
            Some(SessionOutcome::Failed(reason)) => {
                assert!(
                    reason.starts_with("upstream TLS handshake failed: "),
                    "{reason}"
                );
                assert!(reason.contains("UnknownIssuer"), "{reason}");
            }
            other => panic!("expected a failure, got {other:?}"),
        }
        assert!(
            !handle.upstream_failed(),
            "the origin's certificate is not the proxy's own failure"
        );
        assert_eq!(origin.hits("/a"), 0, "the request never reached it");
    }

    /// `skip-server-cert-verify` is what lets an untrusted origin through:
    /// the chain and the name are not verified (`phase 4 M2 design 9.2`).
    #[tokio::test]
    async fn skip_server_cert_verify_reaches_an_untrusted_origin() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/a", "secret");
        let mut rig = rig_tls(
            origin_tls(
                roots_of("rurge test unrelated CA"),
                "target.test",
                true,
                Duration::from_secs(5),
            ),
            addr_of(&origin),
        )
        .await;
        rig.client
            .send("GET /a HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"secret");
        assert_eq!(origin.hits("/a"), 1);
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
    }

    /// The origin hears the connection's SNI, and an address gets none: rustls
    /// sends one for a name only (`phase 4 M2 design 9.2`).
    #[tokio::test]
    async fn the_origin_hears_the_client_sni_and_an_ip_hears_none() {
        for (name, wants_sni) in [("target.test", true), ("127.0.0.1", false)] {
            let fixture = TlsFixture::new(&[name]);
            let (addr, served) = tls_origin(
                &fixture,
                fixture.acceptor(false),
                b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n",
                false,
            )
            .await;
            let mut rig = rig_tls(
                origin_tls(fixture.roots(), name, false, Duration::from_secs(5)),
                addr,
            )
            .await;
            rig.client
                .send(&format!("GET /a HTTP/1.1\r\nHost: {name}\r\n\r\n"))
                .await
                .unwrap();
            let (head, _) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 200"), "{name}: {head}");
            let seen = fixture.seen_at_least(1).await;
            assert_eq!(
                seen[0].sni.as_deref(),
                wants_sni.then_some(name),
                "{name}: {:?}",
                seen[0]
            );
            served.abort();
        }
    }

    /// A handshake that does not finish within `OriginTls::wait` fails the
    /// request, and does so in that time (`phase 4 M2 design 9.2`).
    #[tokio::test]
    async fn a_slow_origin_handshake_is_a_502_after_its_wait() {
        let fixture = TlsFixture::new(&["target.test"]);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        // the origin takes the connection and says nothing: the handshake
        // never gets its ServerHello, and the stream stays open until the
        // case is over
        let held = tokio::spawn(async move {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            tokio::time::sleep(Duration::from_secs(10)).await;
            drop(stream);
        });
        let mut rig = rig_tls(
            origin_tls(
                fixture.roots(),
                "target.test",
                false,
                Duration::from_millis(300),
            ),
            addr,
        )
        .await;
        rig.client
            .send("GET /a HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let started = std::time::Instant::now();
        let answered = tokio::time::timeout(Duration::from_secs(3), rig.client.response()).await;
        let (head, body) = answered.expect("an answer within 3 s");
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            String::from_utf8_lossy(&body).contains("Upstream TLS handshake failed: timed out"),
            "{}",
            String::from_utf8_lossy(&body)
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "upstream TLS handshake failed: timed out".into()
            ))
        );
        held.abort();
    }

    /// An upgraded exchange crosses the TLS to the origin, and its bytes are
    /// counted once: the relay's, not the meter's as well (`phase 4 M2 design
    /// 9.5`). The two ends are 10 000 bytes apart, far enough from the
    /// handshake and the headers that a count doubled on either side shows.
    #[tokio::test]
    async fn a_websocket_upgrade_goes_through_tls_and_is_counted_once() {
        let fixture = TlsFixture::new(&["target.test"]);
        let (addr, served) = tls_origin(
            &fixture,
            fixture.acceptor(false),
            b"HTTP/1.1 101 Switching Protocols\r\nconnection: upgrade\r\n\
              upgrade: websocket\r\n\r\n",
            true,
        )
        .await;
        let mut rig = rig_tls(
            origin_tls(
                fixture.roots(),
                "target.test",
                false,
                Duration::from_secs(5),
            ),
            addr,
        )
        .await;
        rig.client
            .send(
                "GET /ws HTTP/1.1\r\nHost: target.test\r\n\
                 Upgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
            )
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        let lower = head.to_ascii_lowercase();
        assert!(lower.contains("upgrade: websocket"), "{head}");
        let payload = vec![b'x'; 10_000];
        rig.client.stream.write_all(&payload).await.unwrap();
        assert_eq!(rig.client.take(payload.len()).await, payload);
        rig.client.stream.shutdown().await.unwrap();
        while rig.client.fill().await {}
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(101));
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        let (up, down) = handle.bytes();
        assert!((10_000..15_000).contains(&up), "up {up}, down {down}");
        assert!((10_000..15_000).contains(&down), "up {up}, down {down}");
        served.abort();
    }

    /// A connection the engine serves over a duplex stream that speaks HTTP/2
    /// (`phase 4 / M2b plan P18`): the client's end is the test's to drive —
    /// through `h2_client`, or by writing nothing at all.
    struct H2Rig {
        client: DuplexStream,
        fake: Fake,
        token: CancellationToken,
        served: tokio::task::JoinHandle<Served>,
    }

    /// As `rig_head_wait`, for an HTTP/2 connection (`phase 4 M2 design 10.1`).
    /// Its origin is dialled as plain HTTP/1.1, so the URLs of its requests are
    /// `http://` ones.
    async fn rig_h2(target: SocketAddr, idle: Duration, drop_hold: Duration) -> H2Rig {
        let token = CancellationToken::new();
        let fake = Fake::new(token.clone(), target);
        let conn = Conn {
            session: SessionInfo::tcp(HostName::parse("target.test"), 80),
            entry: Entry::Sniffed,
            origin: None,
            idle,
            head_wait: Duration::from_secs(5),
            drop_hold,
            abort: CancellationToken::new(),
            token: token.clone(),
            tracker: TaskTracker::new(),
            h2: true,
        };
        let requests = Requests::new(conn, fake.clone());
        let (server_end, client) = tokio::io::duplex(64 * 1024);
        let served = tokio::spawn(serve_connection(Box::new(server_end), requests));
        H2Rig {
            client,
            fake,
            token,
            served,
        }
    }

    /// hyper's HTTP/2 client over `stream` (`phase 4 / M2b plan P18`): the
    /// sender, and the task that has to keep running for the connection to
    /// move.
    async fn h2_client(
        stream: DuplexStream,
    ) -> (
        http2::SendRequest<Full<Bytes>>,
        tokio::task::JoinHandle<hyper::Result<()>>,
    ) {
        let (sender, conn) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
            .handshake(TokioIo::new(stream))
            .await
            .expect("an HTTP/2 handshake");
        (sender, tokio::spawn(conn))
    }

    /// A request as hyper's HTTP/2 client takes it: the absolute URI goes into
    /// `:scheme` and `:authority`, so that `handle` sees the request line it
    /// would see on HTTP/1.1 (`phase 4 / M2b plan P18`).
    fn h2_request(method: http::Method, url: &str) -> Request<Full<Bytes>> {
        Request::builder()
            .method(method)
            .uri(url)
            .body(Full::new(Bytes::new()))
            .expect("a request")
    }

    /// The serving task's answer, waiting at most `within` for it.
    async fn served_within(served: tokio::task::JoinHandle<Served>, within: Duration) -> Served {
        tokio::time::timeout(within, served)
            .await
            .expect("the connection ended in time")
            .expect("the serving task did not panic")
    }

    /// A response body, read to its end.
    async fn body_of(resp: Response<Incoming>) -> Vec<u8> {
        resp.into_body()
            .collect()
            .await
            .expect("a response body")
            .to_bytes()
            .to_vec()
    }

    /// A response body read to its end: the bytes it gave, and the error it
    /// ended with — `None` for a body that ended normally.
    async fn read_body(mut body: Incoming) -> (usize, Option<hyper::Error>) {
        let mut read = 0;
        loop {
            match tokio::time::timeout(Duration::from_secs(5), body.frame()).await {
                Ok(Some(Ok(frame))) => read += frame.data_ref().map_or(0, |data| data.len()),
                Ok(None) => return (read, None),
                Ok(Some(Err(e))) => return (read, Some(e)),
                Err(_) => panic!("the body ended within 5 s, after {read} bytes"),
            }
        }
    }

    /// The HTTP/2 reason of the first `h2::Error` in an error's cause chain:
    /// `None` when there is none, or when that one carries no reason (an I/O
    /// error, say).
    fn h2_reason_of(error: &(dyn StdError + 'static)) -> Option<h2::Reason> {
        let mut source: Option<&(dyn StdError + 'static)> = Some(error);
        while let Some(err) = source {
            if let Some(h2) = err.downcast_ref::<h2::Error>() {
                return h2.reason();
            }
            source = err.source();
        }
        None
    }

    /// What an HTTP/2 origin does with its first connection (`phase 4 / M2b
    /// plan P18`).
    #[derive(Clone, Copy)]
    enum OriginScript {
        /// Answer the first stream, then send a GOAWAY and let the connection
        /// end.
        GoAwayAfterOne,
        /// Answer the first stream and refuse every later one.
        RefuseAfterOne,
        /// Answer the first stream's head and a part of its body, then reset
        /// it before its end (`the phase 4 / M2b plan's execution record row
        /// 52`).
        ResetMidBody,
        /// Answer the first stream's head and a part of its body, then close
        /// the whole connection before its end (`the phase 4 / M6 plan's
        /// execution record row 21`, recheck report item 7).
        CloseMidBody,
        /// Answer every stream with its path and a `content-length`, then a
        /// trailer `x-t: 1` (`the phase 4 / M3b plan's execution record row
        /// 20`).
        Trailers,
    }

    /// An HTTP/2 origin of the case's own (`phase 4 / M2b plan P18`): it takes
    /// TLS connections that offer `h2` alone, follows `script` on its first
    /// connection, answers every stream of every later one with its path, says
    /// when its first connection ended, and — when the case tells it the part
    /// of the body has arrived — resets the first stream of `ResetMidBody` or
    /// closes the whole connection of `CloseMidBody`.
    struct H2Origin {
        addr: SocketAddr,
        connections: Arc<AtomicUsize>,
        ended: Arc<tokio::sync::Notify>,
        /// Fired by the case once it has read the part `ResetMidBody` or
        /// `CloseMidBody` sent; only then does the origin reset the stream, or
        /// close the whole connection (`the phase 4 / M2b plan's execution
        /// record row 52`, `the phase 4 / M6 plan's execution record row 21`).
        reset: Arc<tokio::sync::Notify>,
    }

    async fn h2_origin(fixture: &Arc<TlsFixture>, script: OriginScript) -> H2Origin {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = fixture.acceptor_with_alpn(false, &[b"h2"]);
        let connections = Arc::new(AtomicUsize::new(0));
        let ended = Arc::new(tokio::sync::Notify::new());
        let reset = Arc::new(tokio::sync::Notify::new());
        let fixture = fixture.clone();
        let count = connections.clone();
        let said = ended.clone();
        let told = reset.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let first = count.fetch_add(1, Ordering::SeqCst) == 0;
                let (fixture, acceptor, ended, reset) = (
                    fixture.clone(),
                    acceptor.clone(),
                    said.clone(),
                    told.clone(),
                );
                tokio::spawn(async move {
                    let Ok(stream) = fixture.accept(&acceptor, tcp).await else {
                        return;
                    };
                    if let Ok(mut conn) = h2::server::handshake(stream).await {
                        let mut accepted: usize = 0;
                        // `accept` drives the connection too: PINGs are
                        // answered, and the last GOAWAY is written
                        while let Some(Ok((request, mut respond))) = conn.accept().await {
                            accepted += 1;
                            if first && accepted > 1 {
                                match script {
                                    OriginScript::GoAwayAfterOne
                                    | OriginScript::ResetMidBody
                                    | OriginScript::CloseMidBody
                                    | OriginScript::Trailers => {}
                                    OriginScript::RefuseAfterOne => {
                                        respond.send_reset(h2::Reason::REFUSED_STREAM);
                                        continue;
                                    }
                                }
                            }
                            if first
                                && accepted == 1
                                && matches!(
                                    script,
                                    OriginScript::ResetMidBody | OriginScript::CloseMidBody
                                )
                            {
                                // a head with no `content-length`, a part of the
                                // body, and then a reset, or a closed connection,
                                // before the end
                                let answer = Response::builder().body(()).expect("a response");
                                if let Ok(mut send) = respond.send_response(answer, false) {
                                    let _ = send.send_data(Bytes::from_static(b"part"), false);
                                    // h2's reset drops whatever of the stream is still
                                    // queued to go out (`h2-0.4.19/src/proto/streams/
                                    // send.rs`), on this side and on rurge's way to the
                                    // client alike, so the connection is driven first
                                    // — which is what writes the head and the part —
                                    // and the reset waits for the case to say it has
                                    // read the part (`the phase 4 / M2b plan's execution
                                    // record row 52`). `accept` returns only when the
                                    // connection ended or the peer opened another
                                    // stream, and the case has neither before the
                                    // reset; its own 5 s read is the limit.
                                    tokio::select! {
                                        _ = reset.notified() => {}
                                        _ = conn.accept() => {}
                                    }
                                    // `the phase 4 / M6 plan's execution record
                                    // row 21`: the case has read the part, so
                                    // leaving the loop here ends the connection
                                    // with the head and the part already written
                                    if matches!(script, OriginScript::CloseMidBody) {
                                        // leaving the loop ends the `if let Ok(mut conn)`
                                        // block, which drops `conn`; the lines after
                                        // that block then say once that the first
                                        // connection ended — the same place the other
                                        // scripts say it from (`the phase 4 / M6
                                        // plan's execution record row 67`)
                                        break;
                                    }
                                    send.send_reset(h2::Reason::REFUSED_STREAM);
                                }
                                continue;
                            }
                            let path = request.uri().path().as_bytes().to_vec();
                            let answer = Response::builder()
                                .header(header::CONTENT_LENGTH, path.len())
                                .body(())
                                .expect("a response");
                            if let Ok(mut send) = respond.send_response(answer, false) {
                                let _ = send.send_data(
                                    Bytes::from(path),
                                    !matches!(script, OriginScript::Trailers),
                                );
                                if matches!(script, OriginScript::Trailers) {
                                    // the data, then one trailer (`the phase 4 /
                                    // M3b plan's execution record row 20`)
                                    let mut trailers = http::HeaderMap::new();
                                    trailers.insert(
                                        header::HeaderName::from_static("x-t"),
                                        HeaderValue::from_static("1"),
                                    );
                                    let _ = send.send_trailers(trailers);
                                }
                            }
                            if first
                                && accepted == 1
                                && matches!(script, OriginScript::GoAwayAfterOne)
                            {
                                conn.graceful_shutdown();
                            }
                        }
                    }
                    // the connection is over: the stream goes, and the TCP
                    // connection with it
                    if first {
                        ended.notify_one();
                    }
                });
            }
        });
        H2Origin {
            addr,
            connections,
            ended,
            reset,
        }
    }

    #[tokio::test]
    async fn an_h2_client_is_served_over_an_http1_upstream() {
        let origin = TestServer::spawn().await;
        origin.set("/hello", "hi there");
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client).await;
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/hello"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 200);
        assert_eq!(body_of(resp).await, b"hi there");
        let requests = origin.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].version, "HTTP/1.1", "the origin is HTTP/1.1");
        assert_eq!(requests[0].path, "/hello");
        assert_eq!(requests[0].header("host"), Some("target.test"));
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.session().url.as_deref(),
            Some("http://target.test/hello")
        );
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(handle.status(), Some(200));
        let (up, down) = handle.bytes();
        assert!(up > 0 && down > 0, "up {up}, down {down}");
        // the client leaves: the connection ends and the serving task with it
        drop(sender);
        conn.abort();
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 1);
    }

    #[tokio::test]
    async fn the_authority_of_an_h2_request_names_it_and_becomes_host() {
        let origin = TestServer::spawn().await;
        origin.set("/a", "one");
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client).await;
        // no `Host`: the request names itself in `:authority` only
        let resp = sender
            .send_request(h2_request(
                http::Method::GET,
                "http://target.test:8443/a?q=1",
            ))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 200);
        let _ = body_of(resp).await;
        let seen = rig.fake.seen();
        assert_eq!(
            seen[0].session.url.as_deref(),
            Some("http://target.test:8443/a?q=1")
        );
        assert_eq!(seen[0].session.http_host.as_deref(), Some("target.test"));
        // `TestServer` records the path alone; the query is the URL's above
        let requests = origin.requests();
        assert_eq!(requests[0].path, "/a");
        assert_eq!(requests[0].header("host"), Some("target.test:8443"));
        drop(sender);
        conn.abort();
        served_within(rig.served, Duration::from_secs(5)).await;
    }

    #[tokio::test]
    async fn the_cookies_of_an_h2_request_are_joined_for_an_http1_upstream() {
        let origin = TestServer::spawn().await;
        origin.set("/cookies", "ok");
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client).await;
        let mut req = h2_request(http::Method::GET, "http://target.test/cookies");
        req.headers_mut()
            .append(header::COOKIE, HeaderValue::from_static("a=1"));
        req.headers_mut()
            .append(header::COOKIE, HeaderValue::from_static("b=2"));
        req.headers_mut()
            .insert(header::TE, HeaderValue::from_static("trailers"));
        let resp = sender.send_request(req).await.expect("an answer");
        assert_eq!(resp.status(), 200);
        let _ = body_of(resp).await;
        let requests = origin.requests();
        let cookies: Vec<&str> = requests[0]
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("cookie"))
            .map(|(_, value)| value.as_str())
            .collect();
        assert_eq!(cookies, vec!["a=1; b=2"], "one joined field");
        assert_eq!(requests[0].header("te"), None);
        drop(sender);
        conn.abort();
        served_within(rig.served, Duration::from_secs(5)).await;
    }

    #[tokio::test]
    async fn the_h2_server_offers_100_streams_and_no_extended_connect() {
        let origin = TestServer::spawn().await;
        origin.set("/hello", "hi there");
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        // h2's own client, not hyper's: the SETTINGS it read are what the
        // engine promised (`phase 4 / M2b plan P18`)
        let (mut sender, mut conn) = h2::client::handshake(rig.client)
            .await
            .expect("an HTTP/2 handshake");
        let req = Request::builder()
            .method(http::Method::GET)
            .uri("http://target.test/hello")
            .body(())
            .expect("a request");
        let (answered, _body) = sender.send_request(req, true).expect("a stream");
        // the peer's SETTINGS are confirmed by the time an answer comes back
        let answered = tokio::select! {
            answered = answered => answered.expect("an answer"),
            res = &mut conn => panic!("the connection ended before an answer: {res:?}"),
        };
        assert_eq!(answered.status(), 200);
        assert_eq!(conn.max_concurrent_send_streams(), 100);
        assert!(!sender.is_extended_connect_protocol_enabled());
    }

    #[tokio::test]
    async fn a_connect_over_h2_is_a_501_with_a_record() {
        let origin = TestServer::spawn().await;
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client).await;
        let resp = sender
            .send_request(h2_request(http::Method::CONNECT, "target.test:443"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 501);
        assert_eq!(body_of(resp).await, b"CONNECT over HTTP/2 is not supported");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "CONNECT over HTTP/2 is not supported".into()
            ))
        );
        assert_eq!(handle.method().as_deref(), Some("CONNECT"));
        assert_eq!(handle.status(), Some(501));
        assert!(rig.fake.seen().is_empty(), "a `CONNECT` is not routed");
        assert_eq!(rig.fake.dials(), 0, "and not dialled");
        drop(sender);
        conn.abort();
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 1, "its record is its own");
    }

    /// The 501 an HTTP/2 `CONNECT` gets counts its page on the handle before
    /// the record is made (`phase 4 M4 design 10.1`). HTTP/2 sends the body of
    /// the answer it was given (`hyper-1.11.1/src/proto/h2/server.rs`), so the
    /// page is what the client is handed, and it is what counts.
    #[tokio::test]
    async fn an_h2_connect_501_counts_its_page() {
        let origin = TestServer::spawn().await;
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client).await;
        let resp = sender
            .send_request(h2_request(http::Method::CONNECT, "target.test:443"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 501);
        let body = body_of(resp).await;
        assert!(!body.is_empty());
        assert_eq!(rig.fake.body_at_finish(0).await.1, body.len() as u64);
        drop(sender);
        conn.abort();
        let _ = served_within(rig.served, Duration::from_secs(5)).await;
    }

    /// An HTTP/2 request counts its own body and the answer's on the handle
    /// too (`phase 4 M4 design 10.1`): what the connection's `Meter` counts is
    /// not the record's count.
    #[tokio::test]
    async fn an_h2_client_counts_its_bodies_too() {
        let origin = TestServer::spawn().await;
        origin.set("/up", "1234567");
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client).await;
        let sent = Bytes::from(vec![b'z'; 100]);
        let req = Request::builder()
            .method(http::Method::POST)
            .uri("http://target.test/up")
            .body(Full::new(sent.clone()))
            .expect("a request");
        let resp = sender.send_request(req).await.expect("an answer");
        assert_eq!(resp.status(), 200);
        assert_eq!(body_of(resp).await, b"1234567");
        let (request, answer) = rig.fake.body_at_finish(0).await;
        assert_eq!(request, sent.len() as u64);
        assert_eq!(answer, 7);
        drop(sender);
        conn.abort();
        let _ = served_within(rig.served, Duration::from_secs(5)).await;
    }

    #[tokio::test]
    async fn a_stream_the_client_resets_is_cancelled_and_the_connection_stays() {
        let origin = TestServer::spawn().await;
        origin.set("/hang", "late");
        origin.set_delay("/hang", Duration::from_secs(10));
        origin.set("/ok", "fine");
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client).await;
        // dropping the future of a request resets its stream (`CANCEL`); the
        // connection goes on
        let hang = tokio::spawn(
            sender.send_request(h2_request(http::Method::GET, "http://target.test/hang")),
        );
        let _ = rig.fake.handle(0).await;
        hang.abort();
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "client cancelled the request".into()
            ))
        );
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/ok"))
            .await
            .expect("an answer on the same connection");
        assert_eq!(resp.status(), 200);
        assert_eq!(body_of(resp).await, b"fine");
        assert!(!rig.served.is_finished(), "the connection is still open");
        drop(sender);
        conn.abort();
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 2);
    }

    #[tokio::test]
    async fn an_idle_h2_connection_is_sent_goaway() {
        let origin = TestServer::spawn().await;
        origin.set("/hello", "hi there");
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_millis(300),
            Duration::from_secs(5),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client).await;
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/hello"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 200);
        assert_eq!(body_of(resp).await, b"hi there");
        assert!(!sender.is_closed(), "the connection is still open");
        // 300 ms of nothing is a GOAWAY: the client's connection ends
        tokio::time::timeout(Duration::from_secs(3), async {
            while !sender.is_closed() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("a GOAWAY within 3 s");
        // whether the client's connection ended `Ok` or by the peer closing it
        // is not this test's to say
        let _ = tokio::time::timeout(Duration::from_secs(3), conn)
            .await
            .expect("the client's connection ended within 3 s");
        let served = served_within(rig.served, Duration::from_secs(3)).await;
        assert_eq!(served.routed, 1);
    }

    #[tokio::test]
    async fn a_silent_h2_client_is_dropped_after_idle_and_the_grace() {
        let origin = TestServer::spawn().await;
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_millis(300),
            Duration::from_secs(5),
        )
        .await;
        // the client says nothing at all: no preface, no frame. The connection
        // is up, so it has to be held, not dropped
        let _client = rig.client;
        let started = tokio::time::Instant::now();
        let served = served_within(rig.served, Duration::from_secs(3)).await;
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(1_200),
            "the idle timeout and the grace, with 100 ms of margin: {took:?}"
        );
        assert_eq!(served.routed, 0);
        assert_eq!(served.error, None, "the engine dropped the connection");
    }

    #[tokio::test]
    async fn a_stop_ends_an_h2_connection_with_goaway() {
        let origin = TestServer::spawn().await;
        origin.set("/hang", "late");
        origin.set_delay("/hang", Duration::from_secs(10));
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(30),
            Duration::from_secs(5),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client).await;
        let hang = tokio::spawn(
            sender.send_request(h2_request(http::Method::GET, "http://target.test/hang")),
        );
        let _ = rig.fake.handle(0).await;
        rig.token.cancel();
        let answered = tokio::time::timeout(Duration::from_secs(5), hang)
            .await
            .expect("the stream ended within 5 s")
            .expect("the task did not panic");
        assert!(answered.is_err(), "the stream was reset");
        let _ = tokio::time::timeout(Duration::from_secs(5), conn)
            .await
            .expect("the client's connection ended within 5 s");
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 1);
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed), "stopped");
    }

    #[tokio::test]
    async fn an_h2_origin_is_spoken_to_in_h2() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/a", "over h2");
        let mut rig = rig_tls(
            origin_tls_h2(fixture.roots(), "target.test"),
            addr_of(&origin),
        )
        .await;
        rig.client
            .send("GET /a HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"over h2");
        let requests = origin.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].version, "HTTP/2.0", "the origin speaks h2");
        assert_eq!(requests[0].authority.as_deref(), Some("target.test"));
        assert_eq!(requests[0].header("host"), None, "h2 has no `Host`");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.session().url.as_deref(),
            Some("https://target.test/a")
        );
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(handle.status(), Some(200));
        assert!(handle.connect_time().is_some());
        assert!(handle.first_byte_time().is_some());
    }

    #[tokio::test]
    async fn requests_of_one_key_share_one_h2_connection() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/first", "one");
        origin.set("/slow", "slow");
        origin.set_delay("/slow", Duration::from_millis(200));
        let rig = rig_tls_h2(
            origin_tls_h2(fixture.roots(), "target.test"),
            addr_of(&origin),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client.stream).await;
        // the first request is the one that dials
        let resp = sender
            .send_request(h2_request(http::Method::GET, "https://target.test/first"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 200);
        assert_eq!(body_of(resp).await, b"one");
        // five more at once: the streams of one connection, not five dials
        let mut slow = Vec::new();
        for _ in 0..5 {
            let mut one = sender.clone();
            slow.push(tokio::spawn(async move {
                let resp = one
                    .send_request(h2_request(http::Method::GET, "https://target.test/slow"))
                    .await
                    .expect("an answer");
                (resp.status(), body_of(resp).await)
            }));
        }
        for task in slow {
            let (status, body) = tokio::time::timeout(Duration::from_secs(5), task)
                .await
                .expect("an answer within 5 s")
                .expect("the task did not panic");
            assert_eq!(status, 200);
            assert_eq!(body, b"slow");
        }
        assert_eq!(rig.fake.dials(), 1, "one dial for the whole connection");
        assert_eq!(origin.connections(), 1, "and one connection to the origin");
        drop(sender);
        conn.abort();
        served_within(rig.served, Duration::from_secs(5)).await;

        // a client that speaks HTTP/1.1 shares the same way, one request
        // after another
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/one", "first");
        origin.set("/two", "second");
        let mut rig = rig_tls(
            origin_tls_h2(fixture.roots(), "target.test"),
            addr_of(&origin),
        )
        .await;
        for path in ["/one", "/two"] {
            rig.client
                .send(&format!("GET {path} HTTP/1.1\r\nHost: target.test\r\n\r\n"))
                .await
                .unwrap();
            let (head, _) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        }
        assert_eq!(rig.fake.dials(), 1, "the second request borrows");
        assert_eq!(origin.connections(), 1);
    }

    #[tokio::test]
    async fn a_request_the_origin_refuses_is_sent_again_once() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = h2_origin(&fixture, OriginScript::RefuseAfterOne).await;
        let mut rig = rig_tls(origin_tls_h2(fixture.roots(), "target.test"), origin.addr).await;
        // the first request dials the connection; the second borrows it and
        // is refused on it (`phase 4 / M2b plan P13`)
        rig.client
            .send("GET /one HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"/one");
        rig.client
            .send("GET /two HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"/two", "the request went again, whole");
        assert_eq!(rig.fake.dials(), 2, "a second connection for the retry");
        assert_eq!(origin.connections.load(Ordering::SeqCst), 2);

        // a request with a body may have been handled: 502, no second try
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = h2_origin(&fixture, OriginScript::RefuseAfterOne).await;
        let mut rig = rig_tls(origin_tls_h2(fixture.roots(), "target.test"), origin.addr).await;
        rig.client
            .send("GET /one HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        rig.client
            .send(
                "POST /two HTTP/1.1\r\nHost: target.test\r\n\
                 Content-Length: 5\r\n\r\nabcde",
            )
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            String::from_utf8_lossy(&body).contains("Upstream request failed"),
            "{}",
            String::from_utf8_lossy(&body)
        );
        assert_eq!(
            rig.fake.dials(),
            1,
            "a request with a body is not sent again"
        );
        let second = rig.fake.finished(1).await;
        match second.outcome() {
            Some(SessionOutcome::Failed(reason)) => {
                assert!(reason.starts_with("upstream request failed: "), "{reason}")
            }
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    /// A shared HTTP/2 connection counts each request's own body and answer,
    /// and the request that dialled it carries the handshake
    /// (`phase 4 M2 design 10.2`, `the phase 4 / M2b plan's P11`).
    #[tokio::test]
    async fn the_bytes_of_requests_on_a_shared_h2_connection_are_their_bodies() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/first", "first");
        origin.set("/second", "second");
        // the origin does not read a request's body, and answers only after
        // this delay: the 100 bytes are on the wire by then
        origin.set_delay("/second", Duration::from_millis(100));
        let mut rig = rig_tls(
            origin_tls_h2(fixture.roots(), "target.test"),
            addr_of(&origin),
        )
        .await;
        rig.client
            .send("GET /first HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"first");
        let first = rig.fake.finished(0).await;
        let (_, down) = first.bytes();
        assert!(
            down >= 5,
            "the request that dialled carries the handshake: down {down}"
        );
        // the body goes in the same write as the head
        let payload = vec![b'x'; 100];
        let mut wire =
            b"POST /second HTTP/1.1\r\nHost: target.test\r\nContent-Length: 100\r\n\r\n".to_vec();
        wire.extend_from_slice(&payload);
        rig.client.stream.write_all(&wire).await.unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"second");
        let second = rig.fake.finished(1).await;
        assert_eq!(
            second.bytes(),
            (100, 6),
            "the body sent and the answer, and nothing of the connection"
        );
        assert!(second.first_byte_time().is_some());
        assert_eq!(rig.fake.dials(), 1, "the second request borrows");
    }

    #[tokio::test]
    async fn another_key_gets_another_h2_connection() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/a", "one");
        origin.set("/b", "two");
        let mut rig = rig_tls(
            origin_tls_h2(fixture.roots(), "target.test"),
            addr_of(&origin),
        )
        .await;
        rig.fake.script("/a", Step::Go(7)).script("/b", Step::Go(8));
        for path in ["/a", "/b"] {
            rig.client
                .send(&format!("GET {path} HTTP/1.1\r\nHost: target.test\r\n\r\n"))
                .await
                .unwrap();
            let (head, _) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        }
        assert_eq!(rig.fake.dials(), 2, "a connection per key");
        assert_eq!(origin.connections(), 2);
    }

    /// A shared connection the origin has finished with is not lent again
    /// (`phase 4 M2 design 10.2`, `the phase 4 / M2b plan's P10`).
    #[tokio::test]
    async fn an_h2_connection_that_went_away_is_not_lent_again() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = h2_origin(&fixture, OriginScript::GoAwayAfterOne).await;
        let mut rig = rig_tls(origin_tls_h2(fixture.roots(), "target.test"), origin.addr).await;
        rig.client
            .send("GET /one HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"/one");
        // the connection is over before the next request: whether the item is
        // gone or only closed, the request must not go on it
        tokio::time::timeout(Duration::from_secs(5), origin.ended.notified())
            .await
            .expect("the origin's first connection ended within 5 s");
        rig.client
            .send("GET /two HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"/two");
        assert_eq!(rig.fake.dials(), 2, "a new connection for the new request");
        assert_eq!(origin.connections.load(Ordering::SeqCst), 2);
    }

    /// An upgrade takes the configuration that offers `http/1.1` alone, even
    /// where the origin would speak HTTP/2 (`phase 4 M2 design 10.4`, `the
    /// phase 4 / M2b plan's P12`).
    #[tokio::test]
    async fn an_upgrade_dials_http1_where_the_origin_speaks_h2() {
        let fixture = TlsFixture::new(&["target.test"]);
        let (addr, served) = tls_origin(
            &fixture,
            fixture.acceptor(false),
            b"HTTP/1.1 101 Switching Protocols\r\nconnection: upgrade\r\n\
              upgrade: websocket\r\n\r\n",
            true,
        )
        .await;
        let mut rig = rig_tls(origin_tls_h2(fixture.roots(), "target.test"), addr).await;
        rig.client
            .send(
                "GET /ws HTTP/1.1\r\nHost: target.test\r\n\
                 Upgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
            )
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        let payload = vec![b'x'; 1_000];
        rig.client.stream.write_all(&payload).await.unwrap();
        assert_eq!(rig.client.take(payload.len()).await, payload);
        rig.client.stream.shutdown().await.unwrap();
        while rig.client.fill().await {}
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(101));
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        let seen = fixture.seen();
        assert_eq!(
            seen.last().and_then(|seen| seen.alpn.clone()).as_deref(),
            Some("http/1.1"),
            "the upgrade offered HTTP/1.1 alone"
        );
        served.abort();
    }

    #[tokio::test]
    async fn an_h2_request_keeps_its_authority_and_te_trailers_to_an_h2_origin() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/x", "ok");
        let rig = rig_tls_h2(
            origin_tls_h2(fixture.roots(), "target.test"),
            addr_of(&origin),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client.stream).await;
        let mut req = h2_request(http::Method::GET, "https://target.test:8443/x");
        req.headers_mut()
            .insert(header::TE, HeaderValue::from_static("trailers"));
        let resp = sender.send_request(req).await.expect("an answer");
        assert_eq!(resp.status(), 200);
        let _ = body_of(resp).await;
        let requests = origin.requests();
        assert_eq!(requests[0].authority.as_deref(), Some("target.test:8443"));
        assert_eq!(requests[0].header("te"), Some("trailers"));
        assert_eq!(requests[0].header("host"), None);
        drop(sender);
        conn.abort();
        served_within(rig.served, Duration::from_secs(5)).await;
    }

    /// A stream killed while its answer waits for the upstream is reset alone
    /// (`phase 4 M2 design 10.5`, `the phase 4 / M2b plan's P14`): the
    /// connection and its next request go on.
    #[tokio::test]
    async fn a_killed_h2_stream_is_reset_and_the_others_go_on() {
        let origin = TestServer::spawn().await;
        origin.set("/slow", "late");
        origin.set_delay("/slow", Duration::from_secs(10));
        origin.set("/ok", "fine");
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client).await;
        let hang = tokio::spawn(
            sender.send_request(h2_request(http::Method::GET, "http://target.test/slow")),
        );
        let handle = rig.fake.handle(0).await;
        handle.kill();
        let answered = tokio::time::timeout(Duration::from_secs(5), hang)
            .await
            .expect("the stream ended within 5 s")
            .expect("the task did not panic");
        let error = answered.expect_err("the stream was reset");
        assert_eq!(
            h2_reason_of(&error),
            Some(h2::Reason::INTERNAL_ERROR),
            "{error}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("killed".into()))
        );
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/ok"))
            .await
            .expect("an answer on the same connection");
        assert_eq!(resp.status(), 200);
        assert_eq!(body_of(resp).await, b"fine");
        assert!(!rig.served.is_finished(), "the connection is still open");
        drop(sender);
        conn.abort();
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 2);
    }

    /// A stream killed while its answer flows is reset alone, and its upstream
    /// is let go (`phase 4 M2 design 10.5`, `the phase 4 / M2b plan's P14`): on
    /// HTTP/2 a kill must not take the client's whole connection with it, as
    /// it does on HTTP/1.1.
    #[tokio::test]
    async fn a_killed_h2_stream_whose_body_flows_is_reset_and_its_upstream_let_go() {
        let origin = streaming_origin().await;
        let rig = rig_h2(origin.addr, Duration::from_secs(5), Duration::from_secs(5)).await;
        let (mut sender, conn) = h2_client(rig.client).await;
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/big"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 200);
        let mut body = resp.into_body();
        // a part of the answer first: the kill comes while the body flows
        let first = tokio::time::timeout(Duration::from_secs(5), body.frame())
            .await
            .expect("a frame within 5 s")
            .expect("a frame, not the end")
            .expect("the body did not fail yet");
        assert!(first.data_ref().is_some_and(|data| !data.is_empty()));
        let handle = rig.fake.handle(0).await;
        handle.kill();
        let (_, ended) = read_body(body).await;
        let error = ended.expect("the body was reset, not read to its end");
        assert_eq!(
            h2_reason_of(&error),
            Some(h2::Reason::INTERNAL_ERROR),
            "{error}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("killed".into()))
        );
        // the upstream connection was let go, not lent again
        tokio::time::timeout(Duration::from_secs(3), async {
            while origin.closed.load(Ordering::Relaxed) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the upstream connection was closed within 3 s");
        assert!(origin.accepted.load(Ordering::Relaxed) == 1);
        assert!(!rig.served.is_finished(), "the connection is still open");
        drop(sender);
        conn.abort();
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 1);
    }

    /// A client that stops reading one stream on HTTP/2 fails only that
    /// request (`phase 4 M2 design 10.5`, `the phase 4 / M2b plan's P14`): its
    /// upstream is let go, its record says the client stopped reading, and the
    /// connection serves another request in full.
    #[tokio::test]
    async fn an_h2_client_that_stops_reading_one_stream_fails_only_that_request() {
        let origin = streaming_origin().await;
        let rig = rig_h2(
            origin.addr,
            Duration::from_millis(300),
            Duration::from_secs(5),
        )
        .await;
        // the windows are the case's own: the first stream stops at 1 MiB, so
        // its answer is held, while the second's 4 MiB still fit in the
        // connection's
        let (mut sender, conn) = hyper::client::conn::http2::Builder::new(TokioExecutor::new())
            .initial_stream_window_size(1 << 20)
            .initial_connection_window_size(16 << 20)
            .handshake::<_, Full<Bytes>>(TokioIo::new(rig.client))
            .await
            .expect("an HTTP/2 handshake");
        let conn = tokio::spawn(conn);
        let held = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/big"))
            .await
            .expect("an answer");
        assert_eq!(held.status(), 200);
        // nothing of it is read: the idle timeout ends the request, and the
        // origin sees its connection go
        let handle = tokio::time::timeout(Duration::from_secs(3), rig.fake.finished(0))
            .await
            .expect("the first request ended within 3 s");
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("client stopped reading".into()))
        );
        assert_eq!(handle.status(), Some(200));
        tokio::time::timeout(Duration::from_secs(3), async {
            while origin.closed.load(Ordering::Relaxed) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the upstream connection was closed within 3 s");
        // the next request on the same connection is served in full
        let second = tokio::time::timeout(Duration::from_secs(5), async {
            let resp = sender
                .send_request(h2_request(http::Method::GET, "http://target.test/big"))
                .await
                .expect("an answer");
            assert_eq!(resp.status(), 200);
            body_of(resp).await
        })
        .await
        .expect("the second answer within 5 s");
        assert_eq!(second.len(), BIG_BODY);
        assert_eq!(
            rig.fake.finished(1).await.outcome(),
            Some(SessionOutcome::Completed)
        );
        assert!(!rig.served.is_finished(), "the connection is still open");
        // the first stream is reset when hyper polls it again, after what the
        // client's window took (`phase 4 M2 design 10.5`)
        let (read, ended) = read_body(held.into_body()).await;
        assert!(read > 0, "the window's worth was buffered");
        let error = ended.expect("the stream was reset, not read to its end");
        assert_eq!(
            h2_reason_of(&error),
            Some(h2::Reason::INTERNAL_ERROR),
            "{error}"
        );
        drop(sender);
        conn.abort();
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 2);
    }

    /// A stop while an HTTP/2 client does not read one stream still ends the
    /// connection in time (`phase 4 M2 design 10.5`, `the phase 4 / M2b plan's
    /// P14`): a stop takes the whole connection anyway, so the watchdog cancels
    /// `abort` as it does on HTTP/1.1.
    #[tokio::test]
    async fn a_stop_while_an_h2_client_does_not_read_ends_the_connection() {
        let origin = streaming_origin().await;
        let rig = rig_h2(
            origin.addr,
            // long enough that the idle deadline is not the one that ends it
            Duration::from_secs(30),
            Duration::from_secs(5),
        )
        .await;
        let (mut sender, conn) = h2_client(rig.client).await;
        let held = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/big"))
            .await
            .expect("an answer");
        assert_eq!(held.status(), 200);
        let handle = rig.fake.handle(0).await;
        wait_until(|| handle.status() == Some(200) && handle.bytes().1 > 0).await;
        rig.token.cancel();
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 1);
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed), "stopped");
        drop(held);
        drop(sender);
        conn.abort();
    }

    /// A `REJECT` with no page resets only its own stream on HTTP/2 (`phase 4
    /// M2 design 10.5`, `the phase 4 / M2b plan's P14`).
    #[tokio::test]
    async fn a_rejected_h2_request_without_a_page_resets_only_its_stream() {
        let origin = TestServer::spawn().await;
        origin.set("/ok", "fine");
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        rig.fake.script(
            "/reject",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::Reject),
                pages: Pages {
                    error: true,
                    reject: false,
                },
            },
        );
        let (mut sender, conn) = h2_client(rig.client).await;
        let refused = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/reject"))
            .await;
        let error = refused.expect_err("the stream was reset");
        assert_eq!(
            h2_reason_of(&error),
            Some(h2::Reason::INTERNAL_ERROR),
            "{error}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Rejected(RejectKind::Reject))
        );
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/ok"))
            .await
            .expect("an answer on the same connection");
        assert_eq!(resp.status(), 200);
        assert_eq!(body_of(resp).await, b"fine");
        assert!(!rig.served.is_finished(), "the connection is still open");
        drop(sender);
        conn.abort();
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 2);
    }

    /// `REJECT-DROP` on HTTP/2 holds the stream for `Conn::drop_hold` and then
    /// resets it, and the connection goes on (`phase 4 M2 design 10.5`, `the
    /// phase 4 / M2b plan's P14`).
    #[tokio::test]
    async fn a_dropped_h2_request_is_held_then_reset() {
        let origin = TestServer::spawn().await;
        origin.set("/ok", "fine");
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_millis(300),
        )
        .await;
        rig.fake.script(
            "/drop",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::Drop),
                pages: Pages {
                    error: true,
                    reject: true,
                },
            },
        );
        let (mut sender, conn) = h2_client(rig.client).await;
        let started = std::time::Instant::now();
        let dropped = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/drop"))
            .await;
        let held = started.elapsed();
        let error = dropped.expect_err("the stream was reset");
        assert_eq!(
            h2_reason_of(&error),
            Some(h2::Reason::INTERNAL_ERROR),
            "{error}"
        );
        assert!(
            held >= Duration::from_millis(300) && held < Duration::from_secs(3),
            "held {held:?}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Rejected(RejectKind::Drop))
        );
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/ok"))
            .await
            .expect("an answer on the same connection");
        assert_eq!(resp.status(), 200);
        assert_eq!(body_of(resp).await, b"fine");
        drop(sender);
        conn.abort();
        served_within(rig.served, Duration::from_secs(5)).await;
    }

    /// An upstream HTTP/2 stream reset in the middle of its answer reaches the
    /// client as `INTERNAL_ERROR`, not with the origin's own reason (`the phase
    /// 4 / M2b plan's execution record row 48`): `REFUSED_STREAM` says the
    /// request was not handled and may be sent again (RFC 9113 §8.7), and by
    /// now its answer has begun.
    #[tokio::test]
    async fn an_upstream_h2_stream_reset_mid_body_reaches_the_client_as_internal_error() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = h2_origin(&fixture, OriginScript::ResetMidBody).await;
        let rig = rig_tls_h2(origin_tls_h2(fixture.roots(), "target.test"), origin.addr).await;
        let (mut sender, conn) = h2_client(rig.client.stream).await;
        let resp = sender
            .send_request(h2_request(http::Method::GET, "https://target.test/one"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 200);
        let mut body = resp.into_body();
        // the part first: the origin resets the stream only once the case has it
        let mut read = 0;
        while read < 4 {
            let frame = tokio::time::timeout(Duration::from_secs(5), body.frame())
                .await
                .expect("a frame within 5 s")
                .expect("a frame, not the end")
                .expect("the part, not an error");
            read += frame.data_ref().map_or(0, |data| data.len());
        }
        assert_eq!(read, 4, "the part the origin sent before the reset");
        origin.reset.notify_one();
        let (rest, ended) = read_body(body).await;
        assert_eq!(rest, 0, "nothing after the part");
        let error = ended.expect("the body failed");
        assert_eq!(
            h2_reason_of(&error),
            Some(h2::Reason::INTERNAL_ERROR),
            "{error}"
        );
        let handle = rig.fake.finished(0).await;
        match handle.outcome() {
            Some(SessionOutcome::Failed(reason)) => {
                assert!(reason.starts_with("upstream body failed: "), "{reason}")
            }
            other => panic!("expected a failure, got {other:?}"),
        }
        // the shared upstream connection is still there for the next request
        let resp = sender
            .send_request(h2_request(http::Method::GET, "https://target.test/two"))
            .await
            .expect("an answer on the same connection");
        assert_eq!(resp.status(), 200);
        assert_eq!(body_of(resp).await, b"/two");
        assert_eq!(
            origin.connections.load(Ordering::SeqCst),
            1,
            "one upstream connection"
        );
        assert!(
            !rig.served.is_finished(),
            "the client's connection is still open"
        );
        drop(sender);
        conn.abort();
        served_within(rig.served, Duration::from_secs(5)).await;
    }

    /// An upstream HTTP/2 connection that closes after the answer head and a
    /// part of the body truncates the client's stream and is not recorded as a
    /// completion (`the phase 4 / M6 plan's execution record row 21`; recheck
    /// report item 7). The same failure as an upstream stream reset mid-body,
    /// but the connection, not the stream, is what ends.
    #[tokio::test]
    async fn an_upstream_h2_connection_that_ends_mid_body_truncates_the_client() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = h2_origin(&fixture, OriginScript::CloseMidBody).await;
        let rig = rig_tls_h2(origin_tls_h2(fixture.roots(), "target.test"), origin.addr).await;
        let (mut sender, conn) = h2_client(rig.client.stream).await;
        let resp = sender
            .send_request(h2_request(http::Method::GET, "https://target.test/one"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 200);
        let mut body = resp.into_body();
        // the part first: the origin closes the connection only once the case
        // has it
        let mut read = 0;
        while read < 4 {
            let frame = tokio::time::timeout(Duration::from_secs(5), body.frame())
                .await
                .expect("a frame within 5 s")
                .expect("a frame, not the end")
                .expect("the part, not an error");
            read += frame.data_ref().map_or(0, |data| data.len());
        }
        assert_eq!(
            read, 4,
            "the part the origin sent before the connection ended"
        );
        origin.reset.notify_one();
        // the origin ends its first connection once the case has the part;
        // waiting for that here is what says the connection is dropped before
        // the case goes on (`the phase 4 / M6 plan's execution record row 67`)
        tokio::time::timeout(Duration::from_secs(5), origin.ended.notified())
            .await
            .expect("the origin's first connection ended within 5 s");
        let (rest, ended) = read_body(body).await;
        assert_eq!(rest, 0, "nothing after the part");
        assert!(ended.is_some(), "the body failed, it did not end");
        let handle = rig.fake.finished(0).await;
        match handle.outcome() {
            Some(SessionOutcome::Failed(reason)) => {
                assert!(reason.starts_with("upstream body failed: "), "{reason}")
            }
            other => panic!("expected a failure, got {other:?}"),
        }
        assert!(
            !matches!(handle.outcome(), Some(SessionOutcome::Completed)),
            "a truncated answer was recorded as complete"
        );
        drop(sender);
        conn.abort();
        served_within(rig.served, Duration::from_secs(5)).await;
    }

    /// The key of the pool and of the shared HTTP/2 connections says whether
    /// the upstream is plain or under TLS, and which name the TLS went to
    /// (`phase 4 M3 design 8.3`, `the phase 4 / M3a plan's P14`): a rewrite
    /// can change the scheme and the name, so a key without them would lend a
    /// plain connection where TLS is needed and one name's for another.
    ///
    /// The configuration is not in the key: every TLS connection of one
    /// client connection is dialled with one configuration, and `K` tells the
    /// generations apart (`phase 4 M3 design 8.3`, `M3-D31`).
    #[test]
    fn origin_keys_tell_plain_from_tls_and_names_apart() {
        let name = |text: &str| ServerName::try_from(text.to_string()).expect("a server name");
        // `insecure`, so that an empty root store is enough: webpki wants an
        // anchor otherwise
        let tls = |text: &str, alpn: &[&[u8]]| {
            let config = origin_client_config(Arc::new(RootCertStore::empty()), true, alpn)
                .expect("a client configuration");
            OriginTls {
                h1: Arc::clone(&config),
                config,
                name: name(text),
                wait: Duration::from_secs(5),
            }
        };
        assert_eq!(OriginKey::of(None), OriginKey::Plain);
        let a = tls("a.test", &[b"h2", b"http/1.1"]);
        let b = tls("b.test", &[b"h2", b"http/1.1"]);
        assert_eq!(OriginKey::of(Some(&a)), OriginKey::Tls(name("a.test")));
        assert_ne!(OriginKey::of(Some(&a)), OriginKey::of(Some(&b)));
        assert_ne!(OriginKey::of(Some(&a)), OriginKey::Plain);
        // the same name, dialled with another configuration: still one key
        let other = tls("a.test", &[b"http/1.1"]);
        assert_eq!(OriginKey::of(Some(&a)), OriginKey::of(Some(&other)));
    }

    /// The rewrite rules of `lines` as one generation, trusted by `roots`, with
    /// the counters a case checks. A generation needs a store of roots even
    /// when no request of the case uses TLS (`the phase 4 / M3a plan's
    /// execution record row 20`), which is why every case hands one in.
    fn rewrite_of(
        lines: &str,
        roots: Arc<RootCertStore>,
    ) -> (Arc<Rewrite>, Arc<crate::rewrite::RewriteCounters>) {
        rewrite_from(
            &crate::rewrite::config_of(lines),
            roots,
            &crate::rewrite::no_url_data,
        )
    }

    /// As `rewrite_of`, from rules already read — a `[Map Local]` line whose
    /// file is relative to `base_dir` needs `crate::rewrite::config_in` — and
    /// with the data a `[Map Local]` URL holds, which no resource manager
    /// hands in here (`the phase 4 / M3b plan's P19`).
    fn rewrite_from(
        cfg: &rurge_config::rewrite::RewriteConfig,
        roots: Arc<RootCertStore>,
        url_data: &dyn Fn(&str) -> crate::rewrite::UrlData,
    ) -> (Arc<Rewrite>, Arc<crate::rewrite::RewriteCounters>) {
        let counters = Arc::new(crate::rewrite::RewriteCounters::default());
        let rules = Rewrite::build(
            cfg,
            &MitmConfig::default(),
            roots,
            Arc::clone(&counters),
            url_data,
        )
        .expect("a generation")
        .expect("the lines make rules");
        (Arc::new(rules), counters)
    }

    /// What a case expects `/v1/rurge/http` to say it counted: the URL and
    /// header rewrites, the skipped and the failed. `body` and `map_local` are
    /// zero here, and a case that asserts either writes the count it expects
    /// over this one with a struct update (`the phase 4 / M3b plan's P18`).
    fn counted(url: u64, header: u64, skipped: u64, failed: u64) -> RewriteCounts {
        RewriteCounts {
            url,
            header,
            body: 0,
            map_local: 0,
            skipped,
            failed,
        }
    }

    /// The notes the request's record keeps that a rewrite left.
    fn rewrite_notes(handle: &SessionHandle) -> Vec<String> {
        handle
            .notes()
            .into_iter()
            .filter(|note| {
                note.starts_with("URL Rewrite")
                    || note.starts_with("Header Rewrite")
                    || note.starts_with("Body Rewrite")
                    || note.starts_with("Map Local")
            })
            .collect()
    }

    /// The value of the first `name` line of a recorded request head.
    fn header_value(head: &str, name: &str) -> Option<String> {
        head.lines().skip(1).find_map(|line| {
            line.split_once(':')
                .filter(|(field, _)| field.trim().eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim().to_string())
        })
    }

    /// An origin that accepts a connection and ends it at once: a handshake
    /// with one fails instead of waiting for an answer that never comes.
    async fn closing_origin() -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
        });
        addr
    }

    /// The request's headers are rewritten before the hop-by-hop ones go
    /// (`phase 4 M3 design 8.1`, `the phase 4 / M3a plan's P15`): a rule that
    /// adds `Keep-Alive` adds it, `strip` takes it again, and the record says
    /// the rule acted.
    #[tokio::test]
    async fn request_headers_are_rewritten_before_the_hop_by_hop_ones_go() {
        let (addr, records) = recording_origin().await;
        let (rules, counters) = rewrite_of(
            "[Header Rewrite]\n\
             ^http://target\\.test header-add X-A 1\n\
             ^http://target\\.test header-add Keep-Alive x",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /a HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one request reached the origin");
        assert_eq!(
            header_value(&seen[0].head, "x-a").as_deref(),
            Some("1"),
            "{}",
            seen[0].head
        );
        assert_eq!(
            header_value(&seen[0].head, "keep-alive"),
            None,
            "a hop-by-hop header the rule added was forwarded: {}",
            seen[0].head
        );
        let handle = rig.fake.finished(0).await;
        let notes = rewrite_notes(&handle);
        assert!(
            notes.contains(
                &"Header Rewrite: request header-add X-A by ^http://target\\.test".to_string()
            ),
            "{notes:?}"
        );
        assert_eq!(counters.snapshot(), counted(0, 1, 0, 0));
    }

    /// A `302` and a `307` are answered by rurge itself, and the request is
    /// never dialled (`the phase 4 / M3a plan's P13`); so is one whose
    /// `Location` names `{{{GATEWAY_ADDRESS}}}` (`M3-D10`).
    #[tokio::test]
    async fn a_redirect_is_answered_without_a_dial() {
        let origin = TestServer::spawn().await;
        for mode in ["302", "307"] {
            let (rules, counters) = rewrite_of(
                &format!("[URL Rewrite]\n^http://target\\.test/a http://b.test/login {mode}"),
                roots_of("rurge test rewrite CA"),
            );
            let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
            rig.fake.rewrite(rules);
            rig.client
                .send("GET /a HTTP/1.1\r\nHost: target.test\r\n\r\n")
                .await
                .unwrap();
            let (head, body) = rig.client.response().await;
            assert!(head.starts_with(&format!("HTTP/1.1 {mode}")), "{head}");
            assert_eq!(
                header_value(&head, "location").as_deref(),
                Some("http://b.test/login"),
                "{head}"
            );
            assert_eq!(header_value(&head, "content-length").as_deref(), Some("0"));
            assert!(body.is_empty(), "a redirect carries no body");
            assert_eq!(rig.fake.dials(), 0, "a redirect is not dialled");
            let handle = rig.fake.finished(0).await;
            assert_eq!(handle.status(), Some(mode.parse().unwrap()));
            assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
            assert!(
                rewrite_notes(&handle)
                    .contains(&format!("URL Rewrite: {mode} by ^http://target\\.test/a")),
                "{:?}",
                rewrite_notes(&handle)
            );
            assert_eq!(counters.snapshot(), counted(1, 0, 0, 0));
        }

        // the gateway is the network's IPv4 one, and only a `302` / `307` rule
        // asks for it
        let (rules, counters) = rewrite_of(
            "[URL Rewrite]\n\
             ^http://target\\.test/gw http://{{{GATEWAY_ADDRESS}}}/login 302",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.gateway(Ipv4Addr::new(127, 0, 0, 2));
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /gw HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 302"), "{head}");
        assert_eq!(
            header_value(&head, "location").as_deref(),
            Some("http://127.0.0.2/login"),
            "{head}"
        );
        assert!(body.is_empty());
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(302));
        assert_eq!(rig.fake.dials(), 0);
        assert_eq!(counters.snapshot(), counted(1, 0, 0, 0));
    }

    /// A `reject` rule answers as the `REJECT` policy does, with a page that
    /// says a URL Rewrite rule rejected the request (`the phase 4 / M3a plan's
    /// P12`).
    #[tokio::test]
    async fn a_url_rewrite_reject_answers_like_reject() {
        let origin = TestServer::spawn().await;
        let lines = "[URL Rewrite]\n^http://target\\.test/no http://b.test/ reject";

        let (rules, counters) = rewrite_of(lines, roots_of("rurge test rewrite CA"));
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /no HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 403"), "{head}");
        let page = String::from_utf8_lossy(&body);
        assert!(
            page.contains("Request rejected")
                && page.contains("The request was rejected by a URL Rewrite rule."),
            "{page}"
        );
        assert_eq!(rig.fake.dials(), 0, "a rejected request is not dialled");
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(403));
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Rejected(RejectKind::Reject))
        );
        assert_eq!(counters.snapshot(), counted(1, 0, 0, 0));

        // no rejection page: the connection closes with no answer at all
        let (rules, counters) = rewrite_of(lines, roots_of("rurge test rewrite CA"));
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.go_pages(Pages {
            error: true,
            reject: false,
        });
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /no HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "");
        assert_eq!(rig.fake.dials(), 0);
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), None, "no answer, no status");
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Rejected(RejectKind::Reject))
        );
        assert_eq!(counters.snapshot(), counted(1, 0, 0, 0));
    }

    /// A `header` rule sends the request to the new target without choosing
    /// the policy again (`phase 4 M3 design 8.2`, `M3-D15`): the request line
    /// and `Host` follow it, and the record keeps the URL the rules saw.
    #[tokio::test]
    async fn header_mode_sends_the_request_to_the_new_target() {
        let (addr, records) = recording_origin().await;
        let port = addr.port();
        let (rules, counters) = rewrite_of(
            &format!("[URL Rewrite]\n^http://a\\.test http://b.test:{port} header"),
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /a HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        assert_eq!(
            rig.fake.retargets(),
            [(Target::new(HostName::parse("b.test"), port), false)],
            "a sniffed request may never be forwarded in absolute form"
        );
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one request reached the origin");
        assert!(
            seen[0].head.starts_with("GET /a HTTP/1.1"),
            "{}",
            seen[0].head
        );
        assert_eq!(
            header_value(&seen[0].head, "host").as_deref(),
            Some(format!("b.test:{port}").as_str()),
            "{}",
            seen[0].head
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.session().url.as_deref(), Some("http://a.test/a"));
        assert_eq!(counters.snapshot(), counted(1, 0, 0, 0));
    }

    /// A listener request keeps the absolute form it came in when a rewrite
    /// retargets it, and only a plain target stays forwardable to an upstream
    /// HTTP proxy (`phase 4 M3 design 6.3`, `8.2`).
    #[tokio::test]
    async fn a_listener_request_keeps_its_absolute_uri_when_retargeted() {
        let (addr, records) = recording_origin().await;
        let port = addr.port();
        let line = "GET http://a.test/a HTTP/1.1\r\nHost: a.test\r\n\r\n";

        let (rules, counters) = rewrite_of(
            &format!("[URL Rewrite]\n^http://a\\.test http://b.test:{port} header"),
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Listener, addr).await;
        rig.fake.rewrite(rules);
        rig.client.send(line).await.unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        assert_eq!(
            rig.fake.retargets(),
            [(Target::new(HostName::parse("b.test"), port), true)],
            "a plain target of a listener request may be forwarded"
        );
        assert_eq!(counters.snapshot(), counted(1, 0, 0, 0));
        assert_eq!(rig.fake.finished(0).await.status(), Some(200));
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one request reached the origin");

        // to a target under TLS: no upstream HTTP proxy may take it in
        // absolute form, and the origin that ends the connection at once is
        // no TLS server, so the request fails
        let closing = closing_origin().await;
        let (rules, _counters) = rewrite_of(
            &format!(
                "[URL Rewrite]\n^http://a\\.test https://b.test:{}/ header",
                closing.port()
            ),
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Listener, closing).await;
        rig.fake.rewrite(rules);
        rig.client.send(line).await.unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert_eq!(
            rig.fake.retargets(),
            [(
                Target::new(HostName::parse("b.test"), closing.port()),
                false
            )],
            "a target under TLS may not be forwarded"
        );
    }

    /// A request a rewrite retargeted drops `Proxy-Authorization`: the
    /// credentials rurge's client gave its proxy are for that proxy, not for a
    /// target the rules chose (`phase 4 M3 design 8.1`, `the phase 4 / M3a
    /// plan's P15`).
    #[tokio::test]
    async fn a_retargeted_sniffed_request_drops_proxy_authorization() {
        let (addr, records) = recording_origin().await;
        let port = addr.port();
        let (rules, counters) = rewrite_of(
            &format!("[URL Rewrite]\n^http://target\\.test/p http://b.test:{port}/q header"),
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        for path in ["/p", "/kept"] {
            rig.client
                .send(&format!(
                    "GET {path} HTTP/1.1\r\nHost: target.test\r\n\
                     Proxy-Authorization: Basic dXA=\r\n\r\n"
                ))
                .await
                .unwrap();
            let (head, _) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        }
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "two requests reached the origin");
        assert_eq!(
            header_value(&seen[0].head, "proxy-authorization").as_deref(),
            None,
            "a retargeted request kept the proxy's credentials: {}",
            seen[0].head
        );
        assert_eq!(
            header_value(&seen[1].head, "proxy-authorization").as_deref(),
            Some("Basic dXA="),
            "a request that stayed kept them: {}",
            seen[1].head
        );
        assert_eq!(counters.snapshot(), counted(1, 0, 0, 0));
        assert_eq!(rig.fake.finished(1).await.status(), Some(200));
    }

    /// The `Host` a header rule rewrote is written back once the request's form
    /// is settled (`phase 4 M3 design 7.4`, `the phase 4 / M3a plan's P15`),
    /// except for a request an upstream HTTP proxy takes in absolute form, whose
    /// `Host` is the authority of its request line.
    #[tokio::test]
    async fn a_changed_host_is_written_back() {
        let (addr, records) = recording_origin().await;
        let port = addr.port();
        let line = format!("GET http://a.test:{port}/a HTTP/1.1\r\nHost: a.test:{port}\r\n\r\n");
        let lines = "[Header Rewrite]\n^http://a\\.test header-replace Host h.test";

        let (rules, counters) = rewrite_of(lines, roots_of("rurge test rewrite CA"));
        let mut rig = connected(Entry::Listener, addr).await;
        rig.fake.rewrite(rules);
        rig.client.send(&line).await.unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one request reached the origin");
        assert_eq!(
            header_value(&seen[0].head, "host").as_deref(),
            Some("h.test"),
            "the rewritten Host was not written back: {}",
            seen[0].head
        );
        assert_eq!(counters.snapshot(), counted(0, 1, 0, 0));
        assert_eq!(rig.fake.finished(0).await.status(), Some(200));

        // an upstream HTTP proxy names the target in the request line: `Host`
        // follows it, and the rewritten one is not written back
        let (rules, counters) = rewrite_of(lines, roots_of("rurge test rewrite CA"));
        let mut rig = connected(Entry::Listener, addr).await;
        rig.fake.rewrite(rules);
        rig.fake.forward(Vec::new());
        rig.client.send(&line).await.unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = records.lock().unwrap().clone();
        let forwarded = seen.last().expect("a forwarded request");
        assert_eq!(
            header_value(&forwarded.head, "host").as_deref(),
            Some(format!("a.test:{port}").as_str()),
            "a forwarded request kept the rewritten Host: {}",
            forwarded.head
        );
        assert_eq!(counters.snapshot(), counted(0, 1, 0, 0));
        assert_eq!(rig.fake.finished(0).await.status(), Some(200));
    }

    /// A rule that would leave a request without `Host` does not take: the
    /// lines come back and the record says why (`the phase 4 / M3a plan's
    /// P9`, execution record row 36).
    #[tokio::test]
    async fn deleting_host_does_not_take() {
        let (addr, records) = recording_origin().await;
        let (rules, counters) = rewrite_of(
            "[Header Rewrite]\n^http://target\\.test header-del Host",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /a HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let seen = records.lock().unwrap().clone();
        assert_eq!(
            header_value(&seen[0].head, "host").as_deref(),
            Some("target.test"),
            "the request was left without Host: {}",
            seen[0].head
        );
        let handle = rig.fake.finished(0).await;
        let notes = rewrite_notes(&handle);
        assert!(
            notes.contains(&"Header Rewrite skipped: Host cannot be removed".to_string()),
            "{notes:?}"
        );
        // the rule took effect and one rewrite was skipped (execution record
        // row 36)
        assert_eq!(counters.snapshot(), counted(0, 1, 1, 0));
    }

    /// A rewrite that changes how the request is framed fails it before the
    /// dial, with the page or with no answer at all (`phase 4 M3 design 7.3`,
    /// `the phase 4 / M3a plan's P15`).
    #[tokio::test]
    async fn a_request_whose_framing_changes_fails_before_the_dial() {
        let origin = TestServer::spawn().await;
        let lines = "[Header Rewrite]\n\
                     ^http://target\\.test header-replace Content-Length 1";
        let request = "POST /a HTTP/1.1\r\nHost: target.test\r\nContent-Length: 4\r\n\r\nbody";

        let (rules, counters) = rewrite_of(lines, roots_of("rurge test rewrite CA"));
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.client.send(request).await.unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        let page = String::from_utf8_lossy(&body);
        assert!(
            page.contains("Connection failed")
                && page.contains(
                    "A Header Rewrite rule changed Content-Length or Transfer-Encoding, so the request was not sent."
                ),
            "{page}"
        );
        assert_eq!(rig.fake.dials(), 0, "the request was not dialled");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "Header Rewrite changed Content-Length or Transfer-Encoding".to_string()
            ))
        );
        assert_eq!(handle.status(), Some(502));
        let notes = rewrite_notes(&handle);
        assert!(
            notes
                .iter()
                .any(|note| note.starts_with("Header Rewrite failed: ")),
            "{notes:?}"
        );
        assert_eq!(counters.snapshot(), counted(0, 1, 0, 1));

        // no failure page: the connection closes with no answer
        let (rules, counters) = rewrite_of(lines, roots_of("rurge test rewrite CA"));
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.go_pages(Pages {
            error: false,
            reject: true,
        });
        rig.fake.rewrite(rules);
        rig.client.send(request).await.unwrap();
        assert_eq!(rig.client.until_eof().await, "");
        assert_eq!(rig.fake.dials(), 0);
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "Header Rewrite changed Content-Length or Transfer-Encoding".to_string()
            ))
        );
        assert_eq!(handle.status(), None, "no answer, no status");
        assert_eq!(counters.snapshot(), counted(0, 1, 0, 1));
    }

    /// A `CONNECT` on a sniffed connection is a tunnel and an absolute request
    /// line there is the request the client already made: neither is rewritten
    /// (`phase 4 M3 design 8.1`, `M3-D29`).
    #[tokio::test]
    async fn connect_and_absolute_form_on_a_sniffed_connection_are_not_rewritten() {
        let lines = "[URL Rewrite]\n^http://a\\.test http://b.test/ reject\n\
                     [Header Rewrite]\n^http://a\\.test header-add X-A 1";

        let (addr, _, _, heads) =
            upgrading_origin(b"HTTP/1.1 200 Connection Established\r\nContent-Length: 0\r\n\r\n")
                .await;
        let (rules, counters) = rewrite_of(lines, roots_of("rurge test rewrite CA"));
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("CONNECT a.test:443 HTTP/1.1\r\nHost: a.test:443\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        rig.client.stream.shutdown().await.unwrap();
        while rig.client.fill().await {}
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert!(
            rewrite_notes(&handle).is_empty(),
            "a tunnel was rewritten: {:?}",
            rewrite_notes(&handle)
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 0, 0));
        let heads = heads.lock().unwrap().clone();
        assert_eq!(header_value(&heads[0], "x-a"), None, "{}", heads[0]);

        // an absolute request line on a sniffed connection came in that way
        let (addr, records) = recording_origin().await;
        let (rules, counters) = rewrite_of(lines, roots_of("rurge test rewrite CA"));
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET http://a.test/a HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let handle = rig.fake.finished(0).await;
        assert!(
            rewrite_notes(&handle).is_empty(),
            "an absolute request line was rewritten: {:?}",
            rewrite_notes(&handle)
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 0, 0));
        let seen = records.lock().unwrap().clone();
        assert_eq!(header_value(&seen[0].head, "x-a"), None, "{}", seen[0].head);
    }

    /// `wants_upgrade` is read after the rewrite (`the phase 4 / M3a plan's
    /// P15`): a rule that deletes `Upgrade` leaves a request with no upgrade at
    /// all.
    #[tokio::test]
    async fn deleting_upgrade_makes_a_plain_request() {
        let (addr, records) = recording_origin().await;
        let (rules, counters) = rewrite_of(
            "[Header Rewrite]\n^http://target\\.test header-del Upgrade",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send(
                "GET /a HTTP/1.1\r\nHost: target.test\r\n\
                 Upgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
            )
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(
            head.starts_with("HTTP/1.1 200"),
            "the answer of a plain request: {head}"
        );
        assert_eq!(body, b"ok");
        let seen = records.lock().unwrap().clone();
        assert_eq!(
            header_value(&seen[0].head, "upgrade"),
            None,
            "{}",
            seen[0].head
        );
        assert_eq!(counters.snapshot(), counted(0, 1, 0, 0));
        assert_eq!(rig.fake.finished(0).await.status(), Some(200));
    }

    /// A plain connection's request a rewrite sends to `https` is dialled and
    /// verified with the generation's own TLS (`phase 4 M3 design 8.2`).
    #[tokio::test]
    async fn https_on_a_plain_connection_uses_the_rewrite_tls() {
        let fixture = TlsFixture::new(&["localhost"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/secure", "secret");
        let port = addr_of(&origin).port();
        let (rules, counters) = rewrite_of(
            &format!(
                "[URL Rewrite]\n^http://target\\.test/a https://localhost:{port}/secure header"
            ),
            fixture.roots(),
        );
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /a HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"secret");
        assert_eq!(origin.hits("/secure"), 1, "the request reached the origin");
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(counters.snapshot(), counted(1, 0, 0, 0));
    }

    /// The pool keeps a plain connection and one under TLS apart, so a request
    /// a rewrite sent to `https` does not borrow the plain connection of the
    /// request before it (`phase 4 M3 design 8.3`, `the phase 4 / M3a plan's
    /// P14`).
    #[tokio::test]
    async fn the_pool_keeps_plain_and_tls_apart() {
        let origin = TestServer::spawn().await;
        origin.set("/plain", "plain");
        let port = addr_of(&origin).port();
        let (rules, counters) = rewrite_of(
            &format!(
                "[URL Rewrite]\n^http://target\\.test/tls https://target.test:{port}/plain header"
            ),
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /plain HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"plain");
        rig.client
            .send("GET /tls HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        let page = String::from_utf8_lossy(&body);
        assert!(page.contains("Upstream TLS handshake failed"), "{page}");
        assert_eq!(
            origin.connections(),
            2,
            "the plain connection was lent to the request that needs TLS"
        );
        let handle = rig.fake.finished(1).await;
        match handle.outcome() {
            Some(SessionOutcome::Failed(reason)) => assert!(
                reason.starts_with("upstream TLS handshake failed: "),
                "{reason}"
            ),
            other => panic!("expected a failure, got {other:?}"),
        }
        assert_eq!(counters.snapshot(), counted(1, 0, 0, 0));
    }

    /// A rule whose expression backtracks too long is skipped with a note, and
    /// the request goes on (`phase 4 M3 design 5.5`, `the phase 4 / M3a plan's
    /// P11`).
    #[tokio::test]
    async fn a_backtracking_rule_does_not_stop_the_request() {
        let origin = TestServer::spawn().await;
        let path = format!("/{}", "ab".repeat(40));
        origin.set(&path, "ok");
        let (rules, counters) = rewrite_of(
            "[URL Rewrite]\n(?i)(a|b|ab)*(?=c) http://b.test header",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.client
            .send(&format!("GET {path} HTTP/1.1\r\nHost: x.test\r\n\r\n"))
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let handle = rig.fake.finished(0).await;
        let notes = rewrite_notes(&handle);
        assert_eq!(
            notes,
            [
                "URL Rewrite skipped: (?i)(a|b|ab)*(?=c): the regular expression hit its backtracking limit"
            ],
            "{notes:?}"
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 1, 0));
    }

    /// The head of a 101 is rewritten before the tunnel opens (`phase 4 M3
    /// design 7.2`, `the phase 4 / M3a plan's P15`), and the exchange that
    /// follows it is left alone.
    #[tokio::test]
    async fn the_101_head_is_rewritten() {
        let answer = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\nhello websocket";
        let (addr, _, _, _heads) = upgrading_origin(answer).await;
        let (rules, counters) = rewrite_of(
            "[Header Rewrite]\nhttp-response ^http://target\\.test header-add X-W 1",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send(
                "GET /ws HTTP/1.1\r\nHost: target.test\r\n\
                 Upgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
            )
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        assert_eq!(
            header_value(&head, "x-w").as_deref(),
            Some("1"),
            "the 101's head was not rewritten: {head}"
        );
        // what follows the head is the tunnel, as it was
        assert_eq!(rig.client.take(15).await, b"hello websocket");
        rig.client.send("ping").await.unwrap();
        assert_eq!(rig.client.take(4).await, b"ping");
        rig.client.stream.shutdown().await.unwrap();
        while rig.client.fill().await {}
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(101));
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(counters.snapshot(), counted(0, 1, 0, 0));
    }

    /// A rewrite that changes how the answer is framed fails it, and the
    /// upstream connection is not put back (`phase 4 M3 design 7.3`, `the
    /// phase 4 / M3a plan's P15`): the request after it dials anew.
    #[tokio::test]
    async fn a_response_whose_framing_changes_fails() {
        let origin = TestServer::spawn().await;
        origin.set("/a", "one");
        origin.set("/b", "two");
        let (rules, counters) = rewrite_of(
            "[Header Rewrite]\nhttp-response ^http://target\\.test/a header-del Content-Length",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /a HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        let page = String::from_utf8_lossy(&body);
        assert!(
            page.contains(
                "A Header Rewrite rule changed Content-Length or Transfer-Encoding of the response, so the response was not passed on."
            ),
            "{page}"
        );
        // the request went out and the origin answered: what did not is the
        // response
        assert!(
            !page.contains("so the request was not sent"),
            "a lost response says the request was not sent: {page}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(502));
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "Header Rewrite changed Content-Length or Transfer-Encoding".to_string()
            ))
        );
        // the answer of the failed request is dropped, so its connection is
        // not one the next request is lent
        rig.client
            .send("GET /b HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"two");
        assert_eq!(
            rig.fake.dials(),
            2,
            "the connection of the failed answer was handed back"
        );
        assert_eq!(counters.snapshot(), counted(0, 1, 0, 1));
    }

    /// A rewritten `Host` that cannot be an HTTP/2 authority leaves the request
    /// its own target and one note, however many times it is sent (`phase 4 M3
    /// design 7.4`, `the phase 4 / M3a plan's P15`, execution record row 44).
    ///
    /// `a/b` is a value a header carries and no authority: `/` ends an
    /// authority, so parsing the whole value as one fails. `Form::of` falls
    /// back to the connection's target, `fit` succeeds, and only the write-back
    /// fails — on the first send and on the one that follows the origin's
    /// refusal.
    #[tokio::test]
    async fn a_host_that_is_no_authority_is_noted_once_across_a_resend() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = h2_origin(&fixture, OriginScript::RefuseAfterOne).await;
        let mut rig = rig_tls(origin_tls_h2(fixture.roots(), "target.test"), origin.addr).await;
        let (rules, counters) = rewrite_of(
            "[Header Rewrite]\n\
             http-request ^https://target\\.test/two header-replace Host a/b",
            roots_of("rurge test rewrite CA"),
        );
        rig.fake.rewrite(rules);
        // the first request dials the connection and the rule does not reach it
        rig.client
            .send("GET /one HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"/one");
        // the second borrows it, is refused on it, and goes again on a
        // connection of its own (`phase 4 / M2b plan P13`)
        rig.client
            .send("GET /two HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"/two", "the request went again, whole");
        assert_eq!(rig.fake.dials(), 2, "a second connection for the retry");
        let second = rig.fake.finished(1).await;
        // two notes and no more: the rule acted, and the one write-back that
        // could not be made was noted once although the request went twice
        assert_eq!(
            rewrite_notes(&second),
            [
                "Header Rewrite: request header-replace Host by ^https://target\\.test/two",
                "Header Rewrite skipped: the rewritten Host is not a valid HTTP/2 authority"
            ],
            "the value no authority is leaves one note, not one per send"
        );
        let first = rig.fake.finished(0).await;
        assert!(
            rewrite_notes(&first).is_empty(),
            "a request the rule does not reach leaves none"
        );
        assert_eq!(counters.snapshot(), counted(0, 1, 1, 0));
    }

    /// A generation of `lines` whose relative `[Map Local]` files are under
    /// `dir` (`the phase 4 / M3b plan's P5`), trusted by a CA made in memory.
    fn map_local_rules(
        lines: &str,
        dir: &std::path::Path,
    ) -> (Arc<Rewrite>, Arc<crate::rewrite::RewriteCounters>) {
        rewrite_from(
            &crate::rewrite::config_in(lines, dir),
            roots_of("rurge test rewrite CA"),
            &crate::rewrite::no_url_data,
        )
    }

    /// A `[Map Local]` rule answers the request itself (`phase 4 M3 design
    /// 10.2`, the phase 4 / M3b plan's P15): its status, its headers with a
    /// `Content-Type` and the length of its data, and its data — and nothing is
    /// dialled.
    #[tokio::test]
    async fn map_local_answers_without_a_dial() {
        let dir = tempfile::tempdir().unwrap();
        let guarded = guarded_origin().await;
        let (rules, counters) = map_local_rules(
            "[Map Local]\n\
             ^http://m\\.test/ data-type=text data=\"{}\" status-code=500 header=\"X-A:1\"",
            dir.path(),
        );
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 500"), "{head}");
        assert_eq!(header_value(&head, "x-a").as_deref(), Some("1"), "{head}");
        assert_eq!(
            header_value(&head, "content-type").as_deref(),
            Some("text/plain"),
            "{head}"
        );
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("2"),
            "{head}"
        );
        assert_eq!(body, b"{}");
        assert_eq!(rig.fake.dials(), 0, "a Map Local answer is not dialled");
        assert_eq!(
            guarded.accepted.load(Ordering::Relaxed),
            0,
            "nothing reached the origin"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(500));
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert!(
            handle.connect_time().is_none(),
            "Map Local has no remote address"
        );
        assert_eq!(
            rewrite_notes(&handle),
            ["Map Local: text by ^http://m\\.test/"]
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                map_local: 1,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    /// A file is read as the client takes it: the length is the file's, the
    /// type its name's, the bytes its own, and the request ends when it was
    /// read to its end (`phase 4 M3 design 10.3`, the phase 4 / M3b plan's
    /// P16). hyper asks the body for more while its write buffer holds fewer
    /// than `max_buf_size` bytes (417,792 by default in hyper 1.11, and the
    /// engine keeps the default), and the duplex holds 64 KiB more: a file
    /// that fits in them can be read to its end before the client takes a
    /// byte of it, held back by nothing but the order the runtime polls in.
    /// So this one is 1 MiB (the phase 4 / M6 plan's execution record row
    /// 72).
    #[tokio::test]
    async fn map_local_streams_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let content: Vec<u8> = (0..1_048_576u32).map(|i| b'a' + (i % 26) as u8).collect();
        std::fs::write(dir.path().join("big.json"), &content).unwrap();
        let guarded = guarded_origin().await;
        let (rules, counters) = map_local_rules(
            "[Map Local]\n^http://m\\.test/big data-type=file data=\"big.json\"",
            dir.path(),
        );
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /big HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("1048576"),
            "{head}"
        );
        assert_eq!(
            header_value(&head, "content-type").as_deref(),
            Some("application/json"),
            "{head}"
        );
        // the client has read the head alone: the engine reads on until
        // hyper's buffer and the duplex are full, and then waits for the
        // client. The 200 ms are for it to get there (a 200 KiB file is read
        // to its end within them, the same row); the record has not ended
        tokio::time::sleep(Duration::from_millis(200)).await;
        let handle = rig.fake.handle(0).await;
        assert!(!handle.is_finished(), "the record ends with the body");
        assert_eq!(rig.client.take(1_048_576).await, content);
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                map_local: 1,
                ..counted(0, 0, 0, 0)
            }
        );
        assert_eq!(guarded.accepted.load(Ordering::Relaxed), 0);
    }

    /// A `[Map Local]` answer counts the bytes of its data, or those of its
    /// file, on the handle before the record is made (`phase 4 M4 design
    /// 10.1`).
    #[tokio::test]
    async fn map_local_answers_count_their_length() {
        let dir = tempfile::tempdir().unwrap();
        let content = b"a file of its own".to_vec();
        std::fs::write(dir.path().join("small.txt"), &content).unwrap();
        let guarded = guarded_origin().await;
        let (rules, _) = map_local_rules(
            "[Map Local]\n\
             ^http://m\\.test/text data-type=text data=\"{}\"\n\
             ^http://m\\.test/file data-type=file data=\"small.txt\"",
            dir.path(),
        );
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /text HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"{}");
        assert_eq!(rig.fake.body_at_finish(0).await, (0, body.len() as u64));
        rig.client
            .send("GET /file HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, content);
        assert_eq!(rig.fake.body_at_finish(1).await, (0, body.len() as u64));
        assert_eq!(guarded.accepted.load(Ordering::Relaxed), 0);
    }

    /// A `HEAD` a `[Map Local]` rule answers gets the length of the data and
    /// no body (`phase 4 M3 design 10.3`, the phase 4 / M3b plan's P15).
    #[tokio::test]
    async fn map_local_answers_head_with_the_length_and_no_body() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ten.txt"), b"0123456789").unwrap();
        let guarded = guarded_origin().await;
        let (rules, counters) = map_local_rules(
            "[Map Local]\n^http://m\\.test/ten data-type=file data=\"ten.txt\"",
            dir.path(),
        );
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("HEAD /ten HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("10"),
            "{head}"
        );
        // nothing of the file follows: the next answer's head starts where
        // this one ended
        rig.client
            .send("GET /ten HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let next = rig.client.response_head().await;
        assert!(
            next.starts_with("HTTP/1.1 200"),
            "a body came after the HEAD: {next}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.method().as_deref(), Some("HEAD"));
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                map_local: 2,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    /// A 204 and a 304 have no body and no length, and their data is not read
    /// at all (`M3-D19`, the phase 4 / M3b plan's P15).
    #[tokio::test]
    async fn map_local_204_and_304_send_no_body() {
        let dir = tempfile::tempdir().unwrap();
        let guarded = guarded_origin().await;
        for code in ["204", "304"] {
            let (rules, counters) = map_local_rules(
                &format!(
                    "[Map Local]\n^http://m\\.test/ data-type=text data=abc status-code={code}"
                ),
                dir.path(),
            );
            let mut rig = connected(Entry::Sniffed, guarded.addr).await;
            rig.fake.rewrite(rules);
            rig.client
                .send("GET /s HTTP/1.1\r\nHost: m.test\r\n\r\n")
                .await
                .unwrap();
            let head = rig.client.response_head().await;
            assert!(head.starts_with(&format!("HTTP/1.1 {code}")), "{head}");
            assert_eq!(
                header_value(&head, "content-length"),
                None,
                "{code}: {head}"
            );
            // nothing follows the head: the next answer's head starts where
            // this one ended
            rig.client
                .send("GET /t HTTP/1.1\r\nHost: m.test\r\n\r\n")
                .await
                .unwrap();
            let next = rig.client.response_head().await;
            assert!(
                next.starts_with(&format!("HTTP/1.1 {code}")),
                "{code}: a body came after the head: {next}"
            );
            let handle = rig.fake.finished(0).await;
            assert_eq!(handle.status(), Some(code.parse().unwrap()));
            assert_eq!(
                counters.snapshot(),
                RewriteCounts {
                    map_local: 2,
                    ..counted(0, 0, 0, 0)
                }
            );
        }

        // the data of a 204 is not read at all: a file that is not there
        // answers 204 all the same, and that is no failure
        let (rules, counters) = map_local_rules(
            "[Map Local]\n\
             ^http://m\\.test/ data-type=file data=\"missing.json\" status-code=204",
            dir.path(),
        );
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /s HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 204"), "{head}");
        assert_eq!(header_value(&head, "content-length"), None, "{head}");
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(
            rewrite_notes(&handle),
            ["Map Local: file by ^http://m\\.test/"]
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                map_local: 1,
                ..counted(0, 0, 0, 0)
            }
        );
        assert_eq!(guarded.accepted.load(Ordering::Relaxed), 0);
    }

    /// A file that is not there answers 502 (or closes when the generation
    /// says no page), is recorded, and counts as failed rather than answered
    /// (`phase 4 M3 design 10.3`, the phase 4 / M3b plan's P15, P18).
    #[tokio::test]
    async fn a_missing_file_answers_502() {
        let dir = tempfile::tempdir().unwrap();
        let guarded = guarded_origin().await;
        let lines = "[Map Local]\n^http://m\\.test/m data-type=file data=\"missing.json\"";
        let record = format!(
            "Map Local: cannot read {}",
            dir.path().join("missing.json").display()
        );

        let (rules, counters) = map_local_rules(lines, dir.path());
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /m HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        let page = String::from_utf8_lossy(&body);
        assert!(page.contains("Connection failed"), "{page}");
        assert!(
            page.contains("The file a Map Local rule names cannot be read."),
            "{page}"
        );
        assert_eq!(rig.fake.body_at_finish(0).await.1, body.len() as u64);
        assert_eq!(rig.fake.dials(), 0);
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(502));
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(record.clone()))
        );
        assert_eq!(
            rewrite_notes(&handle),
            ["Map Local failed: ^http://m\\.test/m: the file cannot be read"]
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                failed: 1,
                ..counted(0, 0, 0, 0)
            }
        );
        assert_eq!(guarded.accepted.load(Ordering::Relaxed), 0);

        // no error page: the connection goes and nothing is said
        let (rules, counters) = map_local_rules(lines, dir.path());
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.go_pages(Pages {
            error: false,
            reject: true,
        });
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /m HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "");
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), None, "no answer, no status");
        assert_eq!(handle.outcome(), Some(SessionOutcome::Failed(record)));
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                failed: 1,
                ..counted(0, 0, 0, 0)
            }
        );
        assert_eq!(guarded.accepted.load(Ordering::Relaxed), 0);
    }

    /// A directory is no file to answer with, on any of the three platforms
    /// (`phase 4 M3 design 10.3`, the phase 4 / M3b plan's P15).
    #[tokio::test]
    async fn a_file_that_is_a_directory_answers_502() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("folder")).unwrap();
        let guarded = guarded_origin().await;
        let (rules, counters) = map_local_rules(
            "[Map Local]\n^http://m\\.test/m data-type=file data=\"folder\"",
            dir.path(),
        );
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /m HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            String::from_utf8_lossy(&body).contains("Connection failed"),
            "{}",
            String::from_utf8_lossy(&body)
        );
        assert_eq!(rig.fake.body_at_finish(0).await.1, body.len() as u64);
        assert_eq!(rig.fake.dials(), 0);
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(format!(
                "Map Local: cannot read {}",
                dir.path().join("folder").display()
            )))
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                failed: 1,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    /// A file that becomes shorter between the head and the end of the answer
    /// ends it with an error, is recorded, and still counts as answered
    /// (`phase 4 M3 design 10.3`, the phase 4 / M3b plan's P15, P16).
    #[tokio::test]
    async fn a_file_that_becomes_shorter_ends_the_answer_with_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("eight.bin");
        std::fs::write(&path, vec![b'x'; 8 << 20]).unwrap();
        let guarded = guarded_origin().await;
        let (rules, counters) = map_local_rules(
            "[Map Local]\n^http://m\\.test/eight data-type=file data=\"eight.bin\"",
            dir.path(),
        );
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /eight HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("8388608"),
            "{head}"
        );
        // the client has taken nothing yet, so the file is only part way read
        let shorter = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .await
            .unwrap();
        shorter.set_len(0).await.unwrap();
        drop(shorter);
        let body = rig.client.until_close().await;
        assert!(
            body.len() < 8 << 20,
            "the answer was cut short: {} bytes",
            body.len()
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(format!(
                "Map Local: {} became shorter while it was read",
                path.display()
            )))
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                map_local: 1,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    /// A URL whose data has not been downloaded answers 502, and the record
    /// names where the data was to come from, not the path it would be read at
    /// (`phase 4 M3 design 10.3`, the phase 4 / M3b plan's P18, P19).
    #[tokio::test]
    async fn url_data_that_is_not_there_answers_502() {
        let dir = tempfile::tempdir().unwrap();
        let guarded = guarded_origin().await;
        let (rules, counters) = rewrite_from(
            &crate::rewrite::config_in(
                "[Map Local]\n\
                 ^http://m\\.test/d data-type=file data=\"https://d.test/data.json\"",
                dir.path(),
            ),
            roots_of("rurge test rewrite CA"),
            &crate::rewrite::no_url_data,
        );
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /d HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            String::from_utf8_lossy(&body)
                .contains("The data a Map Local rule names has not been downloaded yet."),
            "{}",
            String::from_utf8_lossy(&body)
        );
        assert_eq!(rig.fake.dials(), 0);
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "Map Local: the data from https://d.test/… is not available yet".to_string()
            ))
        );
        assert_eq!(
            rewrite_notes(&handle),
            ["Map Local failed: ^http://m\\.test/d: the data is not available yet"]
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                failed: 1,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    /// A URL's data answers with its bytes, and its type comes from the last
    /// part of the URL's path (`phase 4 M3 design 10.3`, the phase 4 / M3b
    /// plan's P15, P17, P19).
    #[tokio::test]
    async fn url_data_answers_from_what_the_engine_gives() {
        let dir = tempfile::tempdir().unwrap();
        let guarded = guarded_origin().await;
        let data = |_url: &str| -> crate::rewrite::UrlData {
            Arc::new(|| Some(Bytes::from_static(b"abc")))
        };
        let (rules, counters) = rewrite_from(
            &crate::rewrite::config_in(
                "[Map Local]\n\
                 ^http://m\\.test/d data-type=file data=\"https://d.test/data.json\"",
                dir.path(),
            ),
            roots_of("rurge test rewrite CA"),
            &data,
        );
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /d HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-type").as_deref(),
            Some("application/json"),
            "{head}"
        );
        assert_eq!(body, b"abc");
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                map_local: 1,
                ..counted(0, 0, 0, 0)
            }
        );
        assert_eq!(guarded.accepted.load(Ordering::Relaxed), 0);
    }

    /// A client that reads nothing of a `[Map Local]` file: the watchdog lets
    /// the answer go after the idle timeout, as it does for an upstream body
    /// (`design 8.10`, 8.11; the phase 4 / M3b plan's P16).
    #[tokio::test]
    async fn a_local_file_nobody_reads_is_let_go() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("big.bin"), vec![b'x'; 8 << 20]).unwrap();
        let guarded = guarded_origin().await;
        let (rules, counters) = map_local_rules(
            "[Map Local]\n^http://m\\.test/big data-type=file data=\"big.bin\"",
            dir.path(),
        );
        let mut rig = rig_timed(
            Entry::Sniffed,
            guarded.addr,
            Duration::from_millis(300),
            Duration::from_secs(5),
        )
        .await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /big HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        // the head arrives, and the client reads nothing more of the file. A
        // Map Local answer has no upstream connection to count its bytes on,
        // so the head is what says the answer began.
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("8388608"),
            "{head}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("client stopped reading".into()))
        );
        assert_eq!(handle.status(), Some(200));
        let served = rig.served().await;
        assert_eq!(served.routed, 1);
        assert_eq!(
            served.error, None,
            "the engine dropped the connection itself"
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                map_local: 1,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    /// A request killed while its `[Map Local]` file is still being read ends
    /// as killed and takes the connection with it (`design 8.10`, 8.11; the
    /// phase 4 / M3b plan's P16).
    #[tokio::test]
    async fn kill_ends_a_local_file_answer() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("big.bin"), vec![b'x'; 8 << 20]).unwrap();
        let guarded = guarded_origin().await;
        let (rules, counters) = map_local_rules(
            "[Map Local]\n^http://m\\.test/big data-type=file data=\"big.bin\"",
            dir.path(),
        );
        let mut rig = rig_timed(
            Entry::Sniffed,
            guarded.addr,
            // long enough that the idle deadline is not the one that ends it
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /big HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let handle = rig.fake.handle(0).await;
        handle.kill();
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("killed".into()))
        );
        let served = rig.served().await;
        assert_eq!(served.routed, 1);
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                map_local: 1,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    /// A request's body is rewritten before anything is dialled, and the
    /// origin gets the new bytes and their length (`phase 4 M3 design 9.5`,
    /// the phase 4 / M3b plan's P13, P14).
    #[tokio::test]
    async fn a_request_body_is_rewritten_before_the_dial() {
        let (addr, records) = recording_origin().await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://b\\.test/ value abc",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send(
                "POST /x HTTP/1.1\r\nHost: b.test\r\nContent-Length: 17\r\n\r\n\
                 key=value&value=1",
            )
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one request reached the origin");
        assert_eq!(seen[0].body, b"key=abc&abc=1");
        assert_eq!(
            header_value(&seen[0].head, "content-length").as_deref(),
            Some("13"),
            "{}",
            seen[0].head
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(
            rewrite_notes(&handle),
            ["Body Rewrite: request by ^http://b\\.test/"]
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                body: 1,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    /// A body pattern of `^$` gives a request that had no body one (`phase 4
    /// M3 design 9.5`; the manual's own example is a `GET`).
    #[tokio::test]
    async fn an_empty_get_can_get_a_body() {
        let (addr, records) = recording_origin().await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://b\\.test/ ^$ generated",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /g HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen[0].body, b"generated");
        assert_eq!(
            header_value(&seen[0].head, "content-length").as_deref(),
            Some("9"),
            "{}",
            seen[0].head
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            rewrite_notes(&handle),
            ["Body Rewrite: request by ^http://b\\.test/"]
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                body: 1,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    /// A request whose own length is over the limit is closed before it is
    /// dialled and not a byte of it is read (`phase 4 M3 design 9.3`, the
    /// phase 4 / M3b plan's P14).
    #[tokio::test]
    async fn a_request_whose_length_is_over_the_limit_closes_before_the_dial() {
        let (addr, records) = recording_origin().await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://b\\.test/ x y",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        // the length alone says it is over: the bytes are never sent
        rig.client
            .send(
                "POST /big HTTP/1.1\r\nHost: b.test\r\n\
                 Content-Length: 33554433\r\n\r\n",
            )
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "");
        assert_eq!(rig.fake.dials(), 0, "nothing is dialled");
        assert!(
            records.lock().unwrap().is_empty(),
            "nothing reached the origin"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "Body Rewrite: the request body is over 32 MiB".to_string()
            ))
        );
        assert_eq!(
            rewrite_notes(&handle),
            ["Body Rewrite failed: ^http://b\\.test/: the request body is over 32 MiB"]
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                failed: 1,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    /// A chunked body and one expected with `100-continue` are forwarded as
    /// they came, and every rule that matched says why it did nothing
    /// (`phase 4 M3 design 9.2`, the phase 4 / M3b plan's P10, P18).
    #[tokio::test]
    async fn chunked_and_expect_requests_are_not_buffered() {
        let (addr, records) = recording_origin().await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://b\\.test/ value abc",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send(
                "POST /c HTTP/1.1\r\nHost: b.test\r\nTransfer-Encoding: chunked\r\n\r\n\
                 5\r\nvalue\r\n0\r\n\r\n",
            )
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        rig.client
            .send(
                "POST /e HTTP/1.1\r\nHost: b.test\r\nContent-Length: 5\r\n\
                 Expect: 100-continue\r\n\r\nvalue",
            )
            .await
            .unwrap();
        // hyper's server writes the interim 100 when the body is read
        let head = rig.client.response_head().await;
        let head = if head.starts_with("HTTP/1.1 100") {
            rig.client.response_head().await
        } else {
            head
        };
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].body, b"value");
        assert_eq!(seen[1].body, b"value");
        let first = rig.fake.finished(0).await;
        assert_eq!(
            rewrite_notes(&first),
            ["Body Rewrite skipped: ^http://b\\.test/: the request body is chunked"]
        );
        let second = rig.fake.finished(1).await;
        assert_eq!(
            rewrite_notes(&second),
            ["Body Rewrite skipped: ^http://b\\.test/: the request expects 100-continue"]
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 2, 0));
    }

    /// A request body that stops part way is not waited for longer than the
    /// idle timeout (`phase 4 M3 design 9.3`, the phase 4 / M3b plan's P14).
    #[tokio::test]
    async fn a_request_body_that_stalls_while_buffered_closes() {
        let (addr, records) = recording_origin().await;
        let (rules, _counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://b\\.test/ x y",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = rig_timed(
            Entry::Sniffed,
            addr,
            Duration::from_millis(200),
            Duration::from_secs(5),
        )
        .await;
        rig.fake.rewrite(rules);
        // ten bytes promised, five sent, and then nothing
        rig.client
            .send("POST /slow HTTP/1.1\r\nHost: b.test\r\nContent-Length: 10\r\n\r\nxxxxx")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "");
        assert_eq!(rig.fake.dials(), 0, "nothing is dialled");
        assert!(records.lock().unwrap().is_empty());
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("request body stalled".to_string()))
        );
    }

    /// A request body that fails part way (the client closed before the length
    /// it promised) is not a rewrite failure either: the connection closes with
    /// the reason `request body failed: …`, nothing is dialled, and no note or
    /// count is left (`phase 4 M3 design 9.3`, the phase 4 / M3b plan's P14).
    #[tokio::test]
    async fn a_request_body_that_fails_while_buffered_closes() {
        let (addr, records) = recording_origin().await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://b\\.test/ x y",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        // ten bytes promised, five sent, and then the write side closes
        rig.client
            .send("POST /fail HTTP/1.1\r\nHost: b.test\r\nContent-Length: 10\r\n\r\nxxxxx")
            .await
            .unwrap();
        rig.client.shutdown().await;
        assert_eq!(rig.client.until_eof().await, "");
        assert_eq!(rig.fake.dials(), 0, "nothing is dialled");
        assert!(records.lock().unwrap().is_empty());
        let handle = rig.fake.finished(0).await;
        let outcome = handle.outcome();
        assert!(
            matches!(&outcome, Some(SessionOutcome::Failed(reason)) if reason.starts_with("request body failed: ")),
            "{outcome:?}"
        );
        assert!(
            rewrite_notes(&handle).is_empty(),
            "{:?}",
            rewrite_notes(&handle)
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 0, 0));
    }

    /// A request killed while its body is buffered stops at once (`phase 4 M3
    /// design 9.3`, the phase 4 / M3b plan's P14).
    #[tokio::test]
    async fn a_killed_request_stops_buffering() {
        let (addr, records) = recording_origin().await;
        let (rules, _counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://b\\.test/ x y",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("POST /k HTTP/1.1\r\nHost: b.test\r\nContent-Length: 10\r\n\r\nxxxxx")
            .await
            .unwrap();
        let handle = rig.fake.handle(0).await;
        handle.kill();
        assert_eq!(rig.client.until_eof().await, "");
        assert_eq!(rig.fake.dials(), 0, "nothing is dialled");
        assert!(records.lock().unwrap().is_empty());
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("killed".to_string()))
        );
    }

    /// A rewritten answer loses its chunked framing and its trailers and gets
    /// the length of what it became, and so does one rewritten to nothing
    /// (`phase 4 M3 design 9.5` – `9.6`, the phase 4 / M3b plan's P13).
    #[tokio::test]
    async fn a_rewritten_chunked_response_gets_a_length() {
        let addr = chunked_origin(b"<p>documents</p>".to_vec()).await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://b\\.test/ documents Surge",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /doc HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"<p>Surge</p>");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("12"),
            "{head}"
        );
        assert_eq!(header_value(&head, "transfer-encoding"), None, "{head}");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            rewrite_notes(&handle),
            ["Body Rewrite: response by ^http://b\\.test/"]
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                body: 1,
                ..counted(0, 0, 0, 0)
            }
        );
        // the origin's trailer does not follow the body: the next answer's head
        // starts where this one ended
        rig.client
            .send("GET /doc HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let next = rig.client.response_head().await;
        assert!(
            next.starts_with("HTTP/1.1 200"),
            "a trailer came after the body: {next}"
        );

        // a body rewritten to nothing is framed by `Content-Length: 0`
        let addr = chunked_origin(b"documents".to_vec()).await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://e\\.test/ documents \"\"",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /e HTTP/1.1\r\nHost: e.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("0"),
            "{head}"
        );
        assert!(body.is_empty());
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                body: 1,
                ..counted(0, 0, 0, 0)
            }
        );

        // both directions changed one request's body: `body` counts it once
        let (addr, records) = recording_origin().await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\n\
             http-request ^http://b\\.test/ documents Q\n\
             http-response ^http://b\\.test/ ok gone",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("POST /both HTTP/1.1\r\nHost: b.test\r\nContent-Length: 9\r\n\r\ndocuments")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"gone", "the answer was rewritten too");
        assert_eq!(records.lock().unwrap()[0].body, b"Q");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            rewrite_notes(&handle),
            [
                "Body Rewrite: request by ^http://b\\.test/",
                "Body Rewrite: response by ^http://b\\.test/",
            ]
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                body: 1,
                ..counted(0, 0, 0, 0)
            },
            "one request, one count, both directions"
        );
    }

    /// An answer no pair changed keeps its bytes and its framing, and a body
    /// read whole keeps the trailers it came with (`phase 4 M3 design 8.4`,
    /// `9.6`).
    ///
    /// The phase 4 / M3b plan's execution record row 20 halved this case: the
    /// engine drops `Trailer` with the hop-by-hop headers, so hyper's HTTP/1.1
    /// server never writes a trailer to a client. Only the HTTP/2 half can
    /// assert one; the HTTP/1.1 half asserts the body, the chunked framing and
    /// a plain header of the origin's, and no trailer.
    #[tokio::test]
    async fn an_unchanged_response_keeps_its_bytes_and_trailers() {
        // HTTP/2: the data and the trailer the origin sent
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = h2_origin(&fixture, OriginScript::Trailers).await;
        let rig = rig_tls_h2(origin_tls_h2(fixture.roots(), "target.test"), origin.addr).await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^https://target\\.test/ nothing here",
            roots_of("rurge test rewrite CA"),
        );
        rig.fake.rewrite(rules);
        let (mut sender, conn) = h2_client(rig.client.stream).await;
        let resp = sender
            .send_request(h2_request(http::Method::GET, "https://target.test/one"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 200);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_LENGTH)
                .map(|value| value.as_bytes()),
            Some(&b"4"[..]),
            "the origin's own length"
        );
        let (data, trailers) = body_and_trailers(resp).await;
        assert_eq!(data, b"/one", "the origin's own bytes");
        assert_eq!(
            trailers.as_ref().and_then(|t| t.get("x-t")),
            Some(&HeaderValue::from_static("1")),
            "the trailer the origin sent"
        );
        let handle = rig.fake.finished(0).await;
        assert!(
            rewrite_notes(&handle).is_empty(),
            "nothing was skipped and nothing was done: {:?}",
            rewrite_notes(&handle)
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 0, 0));
        drop(sender);
        conn.abort();
        served_within(rig.served, Duration::from_secs(5)).await;

        // HTTP/1.1: the body, the framing the origin chose, and a plain header,
        // but no trailer: `Trailer` is hop-by-hop
        let addr = chunked_origin(b"documents".to_vec()).await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://b\\.test/ nothing here",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /doc HTTP/1.1\r\nHost: b.test\r\nTE: trailers\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response_chunked().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"documents");
        assert_eq!(
            header_value(&head, "transfer-encoding").as_deref(),
            Some("chunked"),
            "{head}"
        );
        assert_eq!(header_value(&head, "content-length"), None, "{head}");
        assert_eq!(header_value(&head, "x-o").as_deref(), Some("1"), "{head}");
        let handle = rig.fake.finished(0).await;
        assert!(
            rewrite_notes(&handle).is_empty(),
            "{:?}",
            rewrite_notes(&handle)
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 0, 0));
    }

    /// A compressed answer is decoded for the rule and sent plain, and the
    /// `Content-Encoding` goes with the framing (`phase 4 M3 design 9.4`,
    /// `9.6`).
    #[tokio::test]
    async fn a_rewritten_gzip_response_is_sent_plain() {
        let gz = gzipped(b"documents");
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
             Content-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
            gz.len()
        )
        .into_bytes();
        answer.extend_from_slice(&gz);
        let addr = origin_answering(answer).await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://b\\.test/ documents Surge",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /gz HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"Surge");
        assert_eq!(header_value(&head, "content-encoding"), None, "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("5"),
            "{head}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            rewrite_notes(&handle),
            ["Body Rewrite: response by ^http://b\\.test/"]
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                body: 1,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    /// An answer whose decoding goes over 10 MiB is not rewritten: the client
    /// gets the compressed bytes as they came, with a note that names the
    /// decoded limit (`phase 4 M3 design 9.3`, `9.4`; the manual's
    /// "Limitations" on the response side). The body is a few gzip members,
    /// each decoding to 1 MiB, so the case compresses little.
    #[tokio::test]
    async fn a_decoded_response_over_ten_mib_is_not_rewritten() {
        let gz = gzipped(&vec![b'a'; 1024 * 1024]).repeat(11);
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Encoding: gzip\r\n\
             Content-Length: {}\r\n\r\n",
            gz.len()
        )
        .into_bytes();
        answer.extend_from_slice(&gz);
        let addr = origin_answering(answer).await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://b\\.test/ a b",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /big HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, gz, "the compressed bytes, as they came");
        assert_eq!(
            header_value(&head, "content-encoding").as_deref(),
            Some("gzip"),
            "{head}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            rewrite_notes(&handle),
            ["Body Rewrite skipped: ^http://b\\.test/: the decoded body is over 10 MiB"]
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 1, 0));
    }

    /// A request body whose decoding goes over 32 MiB is not rewritten either:
    /// the origin gets the compressed bytes as they came, with a note that
    /// names the decoded limit (`phase 4 M3 design 9.3`, `9.4`).
    #[tokio::test]
    async fn a_decoded_request_over_thirty_two_mib_is_not_rewritten() {
        let (addr, records) = recording_origin().await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://b\\.test/ a b",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        // each member decodes to 1 MiB; 33 of them are 33 MiB decoded
        let gz = gzipped(&vec![b'a'; 1024 * 1024]).repeat(33);
        let mut request = format!(
            "POST /big HTTP/1.1\r\nHost: b.test\r\nContent-Encoding: gzip\r\n\
             Content-Length: {}\r\n\r\n",
            gz.len()
        )
        .into_bytes();
        // the head and the body go in one write, as `CLAUDE.md` asks of every
        // request a case writes by hand
        request.extend_from_slice(&gz);
        rig.client
            .stream
            .write_all(&request)
            .await
            .expect("the request");
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one request reached the origin");
        assert_eq!(seen[0].body, gz, "the compressed bytes, as they came");
        assert_eq!(
            header_value(&seen[0].head, "content-encoding").as_deref(),
            Some("gzip"),
            "{}",
            seen[0].head
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(
            rewrite_notes(&handle),
            ["Body Rewrite skipped: ^http://b\\.test/: the decoded body is over 32 MiB"]
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 1, 0));
    }

    /// An answer over the limit is not rewritten: what was read goes out first
    /// and the rest as it comes, and the client gets the origin's bytes
    /// (`phase 4 M3 design 9.3`, the phase 4 / M3b plan's P14).
    #[tokio::test]
    async fn a_response_over_the_limit_streams_through() {
        let big = {
            let mut body = vec![b'x'; 10 * 1024 * 1024 + 1];
            body[..9].copy_from_slice(b"documents");
            body
        };
        let note = "Body Rewrite skipped: ^http://b\\.test/: the body is over 10 MiB";

        // chunked: read as far as the limit, then the rest as it comes
        let addr = chunked_origin(big.clone()).await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://b\\.test/ documents Surge",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /big HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response_any().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body.len(), big.len());
        assert_eq!(body, big);
        let handle = rig.fake.finished(0).await;
        assert_eq!(rewrite_notes(&handle), [note]);
        assert_eq!(
            counters.snapshot(),
            counted(0, 0, 1, 0),
            "the reason is a skip, not a failure"
        );

        // with a length: not a frame is read before the answer streams
        let addr = fixed_origin(big.clone()).await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://b\\.test/ documents Surge",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /big HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response_any().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, big);
        let handle = rig.fake.finished(0).await;
        assert_eq!(rewrite_notes(&handle), [note]);
        assert_eq!(counters.snapshot(), counted(0, 0, 1, 0));
    }

    /// An upstream that stops sending a body being buffered answers 502, and
    /// the connection it came on is not lent again (`phase 4 M3 design 9.3`,
    /// the phase 4 / M3b plan's P14).
    #[tokio::test]
    async fn a_response_that_stalls_while_buffered_answers_502() {
        let addr = stalled_origin().await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://b\\.test/ x y",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = rig_timed(
            Entry::Sniffed,
            addr,
            Duration::from_millis(200),
            Duration::from_secs(5),
        )
        .await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /s HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            String::from_utf8_lossy(&body)
                .contains("The upstream server stopped sending the response body."),
            "{}",
            String::from_utf8_lossy(&body)
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed("upstream body stalled".to_string()))
        );
        assert_eq!(
            counters.snapshot(),
            counted(0, 0, 0, 0),
            "a stalled answer is no rewrite failure (`the phase 4 / M3b plan's P18`)"
        );
        rig.client
            .send("GET /s HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert_eq!(
            rig.fake.dials(),
            2,
            "a connection whose body stalled is not lent again"
        );
    }

    /// An upstream that fails while a body is being buffered (it closes before
    /// the length it promised) answers 502 with the failure's own page, and
    /// neither is a rewrite count (`phase 4 M3 design 9.3`, the phase 4 / M3b
    /// plan's P14).
    #[tokio::test]
    async fn a_response_that_fails_while_buffered_answers_502() {
        let addr = short_body_origin(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nxxxxx").await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://b\\.test/ x y",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /f HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            String::from_utf8_lossy(&body).contains("The upstream server's response body failed."),
            "{}",
            String::from_utf8_lossy(&body)
        );
        let handle = rig.fake.finished(0).await;
        let outcome = handle.outcome();
        assert!(
            matches!(&outcome, Some(SessionOutcome::Failed(reason)) if reason.starts_with("upstream body failed: ")),
            "{outcome:?}"
        );
        assert_eq!(
            counters.snapshot(),
            counted(0, 0, 0, 0),
            "a failed answer is no rewrite failure (`the phase 4 / M3b plan's P18`)"
        );
    }

    /// A `HEAD` answer and a 204 are not buffered at all (`M3-D19`, the phase 4
    /// / M3b plan's P10): a rule that would give an empty body one does not.
    #[tokio::test]
    async fn head_and_204_answers_are_not_buffered() {
        // a HEAD: the length is the origin's and no body follows
        let addr = origin_answering(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n".to_vec()).await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://b\\.test/ ^$ generated",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("HEAD /h HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("2"),
            "{head}"
        );
        let handle = rig.fake.finished(0).await;
        assert!(
            rewrite_notes(&handle).is_empty(),
            "{:?}",
            rewrite_notes(&handle)
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 0, 0));

        // a 204 has no body, and no length either
        let addr = origin_answering(b"HTTP/1.1 204 No Content\r\n\r\n".to_vec()).await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://b\\.test/ ^$ generated",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /n HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 204"), "{head}");
        assert_eq!(header_value(&head, "content-length"), None, "{head}");
        // nothing follows the head: the next answer's head starts where this
        // one ended
        rig.client
            .send("GET /n HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let next = rig.client.response_head().await;
        assert!(
            next.starts_with("HTTP/1.1 204"),
            "a body came after the 204: {next}"
        );
        let handle = rig.fake.finished(0).await;
        assert!(
            rewrite_notes(&handle).is_empty(),
            "{:?}",
            rewrite_notes(&handle)
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 0, 0));
    }

    /// A 304, a 204 and a `HEAD` answer over an HTTP/2 client are not buffered
    /// either (`M3-D19`; the recheck report's item 8): the rule that would give
    /// an empty body one does not, the origin's own length stays, and no note
    /// or count is left. The `HEAD` and the 204 over HTTP/1.1 are
    /// `head_and_204_answers_are_not_buffered` above; both versions take the
    /// same `response_buffer` decision.
    #[tokio::test]
    async fn a_bodyless_answer_is_not_rewritten() {
        // HTTP/1.1: the 304 the case above does not cover
        let addr = origin_answering(b"HTTP/1.1 304 Not Modified\r\n\r\n".to_vec()).await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://b\\.test/ ^$ generated",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /n HTTP/1.1\r\nHost: b.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 304"), "{head}");
        assert_eq!(header_value(&head, "content-length"), None, "{head}");
        let handle = rig.fake.finished(0).await;
        assert!(
            rewrite_notes(&handle).is_empty(),
            "{:?}",
            rewrite_notes(&handle)
        );
        assert_eq!(counters.snapshot(), counted(0, 0, 0, 0));

        // HTTP/2: a 304, a 204 and a HEAD, over an HTTP/1.1 origin
        for (method, raw, status, length) in [
            (
                http::Method::GET,
                &b"HTTP/1.1 304 Not Modified\r\n\r\n"[..],
                304,
                None,
            ),
            (
                http::Method::GET,
                &b"HTTP/1.1 204 No Content\r\n\r\n"[..],
                204,
                None,
            ),
            (
                http::Method::HEAD,
                &b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n"[..],
                200,
                Some("2"),
            ),
        ] {
            let addr = origin_answering(raw.to_vec()).await;
            let (rules, counters) = rewrite_of(
                "[Body Rewrite]\nhttp-response ^http://b\\.test/ ^$ generated",
                roots_of("rurge test rewrite CA"),
            );
            let rig = rig_h2(addr, Duration::from_secs(5), Duration::from_secs(5)).await;
            rig.fake.rewrite(rules);
            let (mut sender, conn) = h2_client(rig.client).await;
            let resp = sender
                .send_request(h2_request(method, "http://b.test/p"))
                .await
                .expect("an answer");
            assert_eq!(resp.status().as_u16(), status);
            assert_eq!(
                resp.headers()
                    .get(header::CONTENT_LENGTH)
                    .map(|value| value.to_str().unwrap()),
                length,
                "the origin's own length, not a generated body's"
            );
            assert_eq!(body_of(resp).await, b"");
            let handle = rig.fake.finished(0).await;
            assert!(
                rewrite_notes(&handle).is_empty(),
                "{:?}",
                rewrite_notes(&handle)
            );
            assert_eq!(counters.snapshot(), counted(0, 0, 0, 0));
            drop(sender);
            conn.abort();
        }
    }

    /// A shared HTTP/2 connection has no meter of its own: the bytes a buffered
    /// answer was read with count onto the request once, and not again when
    /// they go out (`phase 4 M2 design 10.2`, the phase 4 / M2b plan's P11; the
    /// phase 4 / M3b plan's P14).
    #[tokio::test]
    async fn the_down_bytes_of_a_buffered_response_count_once() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/first", "first");
        origin.set("/second", "second");
        // the origin does not read a request's body, and answers only after
        // this delay: the 100 bytes are on the wire by then
        origin.set_delay("/second", Duration::from_millis(100));
        let mut rig = rig_tls(
            origin_tls_h2(fixture.roots(), "target.test"),
            addr_of(&origin),
        )
        .await;
        let (rules, counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^https://target\\.test/second second X",
            roots_of("rurge test rewrite CA"),
        );
        rig.fake.rewrite(rules);
        rig.client
            .send("GET /first HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"first", "the rule does not reach it");
        let first = rig.fake.finished(0).await;
        let (_, down) = first.bytes();
        assert!(
            down >= 5,
            "the request that dialled carries the handshake: down {down}"
        );
        // the body goes in the same write as the head
        let payload = vec![b'x'; 100];
        let mut wire =
            b"POST /second HTTP/1.1\r\nHost: target.test\r\nContent-Length: 100\r\n\r\n".to_vec();
        wire.extend_from_slice(&payload);
        rig.client.stream.write_all(&wire).await.unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"X", "the rule rewrote the answer");
        let second = rig.fake.finished(1).await;
        assert_eq!(
            second.bytes(),
            (100, 6),
            "the origin's six bytes, counted once and not the one sent"
        );
        assert_eq!(
            counters.snapshot(),
            RewriteCounts {
                body: 1,
                ..counted(0, 0, 0, 0)
            }
        );
    }

    // The captured entries (`phase 4 M4 design 6`, the phase 4 / M4a plan's
    // task 3).

    /// The first value of `name` in a captured head, as text.
    fn captured_header(headers: &http::HeaderMap, name: &str) -> Option<String> {
        headers
            .get(name)
            .map(|value| String::from_utf8_lossy(value.as_bytes()).to_string())
    }

    /// A request and its answer as they were: the id of its record, its
    /// session, what it carried, what came back and when (`phase 4 M4 design
    /// 6`).
    #[tokio::test]
    async fn a_request_and_its_answer_are_captured() {
        let (addr, _records) = recording_origin().await;
        let mut rig = connected(Entry::Listener, addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.client
            .send(
                "GET http://a.test/x?y=1 HTTP/1.1\r\n\
                 Host: a.test\r\n\
                 X-A: 1\r\n\
                 Connection: keep-alive\r\n\
                 \r\n",
            )
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let handle = rig.fake.finished(0).await;

        let entry = one_entry(&store).await;
        assert_eq!(entry.id, handle.id());
        assert_eq!(entry.session.as_ref(), "t");
        assert_eq!(entry.request.method, Method::GET);
        assert_eq!(entry.request.url, "http://a.test/x?y=1");
        assert_eq!(entry.request.version, http::Version::HTTP_11);
        assert_eq!(
            captured_header(&entry.request.headers, "x-a").as_deref(),
            Some("1")
        );
        assert_eq!(
            captured_header(&entry.request.headers, "host").as_deref(),
            Some("a.test")
        );
        assert_eq!(captured_header(&entry.request.headers, "connection"), None);

        let response = entry.response.as_ref().expect("the answer was captured");
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.version, http::Version::HTTP_11);
        assert_eq!(
            captured_header(&response.headers, "content-length").as_deref(),
            Some("2")
        );
        assert_eq!(entry.response_body.data, Bytes::from_static(b"ok"));
        assert_eq!(entry.response_body.size, 2);
        assert_eq!(entry.response_body.truncated, None);
        assert_eq!(entry.request_body.size, 0);

        assert_eq!(entry.outcome, crate::capture::Outcome::Completed);
        assert_eq!(entry.error, None);
        let timings = &entry.timings;
        let connect = timings.connect.expect("a dial was captured");
        let wait = timings.wait.expect("a first byte was captured");
        let receive = timings.receive.expect("the answer's body was captured");
        assert_eq!(connect + wait + receive, timings.total);
        assert!(!timings.reused);
        assert_eq!(entry.remote, Some(addr));
    }

    /// A second request on a kept connection borrows the upstream one and says
    /// so (`phase 4 M4 design 6.5`).
    #[tokio::test]
    async fn a_second_request_on_a_kept_connection_is_captured_as_reused() {
        let (addr, _records) = recording_origin().await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        for path in ["/one", "/two"] {
            rig.client
                .send(&format!("GET {path} HTTP/1.1\r\nHost: target.test\r\n\r\n"))
                .await
                .unwrap();
            let (head, body) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            assert_eq!(body, b"ok", "{path}");
        }
        wait_until(|| store.session("t").len() == 2).await;
        let entries = store.session("t");
        assert_eq!(rig.fake.dials(), 1, "one connection served both");
        assert!(!entries[0].timings.reused, "the first one dialled");
        assert!(entries[1].timings.reused, "the second one was lent it");
    }

    /// What is captured is the request as it leaves: with what a header rule
    /// added, and without the credentials rurge adds for an upstream proxy of
    /// its own (`phase 4 M4 design 6.1`, `M4-D15`).
    #[tokio::test]
    async fn the_captured_request_is_the_one_that_leaves_without_rurges_forward_headers() {
        let (addr, records) = recording_origin().await;
        let (rules, _counters) = rewrite_of(
            "[Header Rewrite]\n^http://a\\.test header-add X-Added 1",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Listener, addr).await;
        rig.fake.rewrite(rules);
        rig.fake.forward(vec![(
            "Proxy-Authorization".to_string(),
            "Basic cnVyZ2U6c2VjcmV0".to_string(),
        )]);
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.client
            .send("GET http://a.test/x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");

        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one request reached the origin");
        assert_eq!(
            header_value(&seen[0].head, "proxy-authorization").as_deref(),
            Some("Basic cnVyZ2U6c2VjcmV0"),
            "rurge's own credential went to the proxy: {}",
            seen[0].head
        );

        let entry = one_entry(&store).await;
        assert_eq!(
            captured_header(&entry.request.headers, "x-added").as_deref(),
            Some("1"),
            "the rule's header is what left"
        );
        assert_eq!(
            captured_header(&entry.request.headers, "proxy-authorization"),
            None,
            "rurge's own credential was captured"
        );
    }

    /// A request that never left is captured as it was routed
    /// (`phase 4 M4 design 5.3`): the hop-by-hop headers are gone, the answer
    /// is the page, and there is no dial to time.
    #[tokio::test]
    async fn a_request_that_never_left_is_captured_as_it_was_routed() {
        let origin = TestServer::spawn().await;
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.fake.script(
            "/no",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::Reject),
                pages: Pages {
                    error: true,
                    reject: true,
                },
            },
        );
        rig.client
            .send(
                "GET /no HTTP/1.1\r\n\
                 Host: target.test\r\n\
                 Connection: keep-alive\r\n\
                 Keep-Alive: timeout=5\r\n\
                 X-A: 1\r\n\
                 \r\n",
            )
            .await
            .unwrap();
        let (head, _body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 403"), "{head}");

        let entry = one_entry(&store).await;
        assert_eq!(
            captured_header(&entry.request.headers, "x-a").as_deref(),
            Some("1")
        );
        assert_eq!(captured_header(&entry.request.headers, "connection"), None);
        assert_eq!(captured_header(&entry.request.headers, "keep-alive"), None);
        assert_eq!(
            entry.response.as_ref().expect("a page").status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            entry.outcome,
            crate::capture::Outcome::Rejected(RejectKind::Reject)
        );
        assert_eq!(entry.timings.connect, None);
        assert_eq!(entry.remote, None);
        assert_eq!(entry.request_body.size, 0);
    }

    /// The answer put into the store is the one the client gets: its length
    /// and its last frame are not lost on the way (`phase 4 M4 design 6.3`).
    #[tokio::test]
    async fn the_wrapped_answer_keeps_its_length_and_its_last_frame() {
        let addr = fixed_origin(b"0123456789".to_vec()).await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.client
            .send("GET /ten HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(header_value(&head, "content-length").as_deref(), Some("10"));
        assert_eq!(body, b"0123456789");

        let entry = one_entry(&store).await;
        assert_eq!(entry.response_body.data, Bytes::from_static(b"0123456789"));
        assert_eq!(entry.response_body.size, 10);
        assert_eq!(entry.response_body.truncated, None);
    }

    /// A chunked answer is captured whole, and its trailers are not part of
    /// what is kept of its head (`phase 4 M4 design 6.3`).
    #[tokio::test]
    async fn a_chunked_answer_is_captured_with_separate_trailers() {
        let addr = chunked_origin(b"chunked body".to_vec()).await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.client
            .send("GET /chunks HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response_chunked().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"chunked body");

        let entry = one_entry(&store).await;
        assert_eq!(
            entry.response_body.data,
            Bytes::from_static(b"chunked body")
        );
        assert_eq!(entry.response_body.size, 12);
        let response = entry.response.as_ref().expect("an answer");
        assert_eq!(captured_header(&response.headers, "x-t"), None);
        assert_eq!(response.trailers.as_ref().unwrap()["x-t"], "1");
        assert_eq!(
            captured_header(&response.headers, "x-o").as_deref(),
            Some("1"),
            "the origin's own headers are kept"
        );
    }

    /// A body over the per-body limit keeps its beginning, counts every byte
    /// and the client gets it whole (`phase 4 M4 design 4.4`).
    #[tokio::test]
    async fn a_body_over_the_limit_is_captured_truncated() {
        let addr = fixed_origin(b"0123456789".to_vec()).await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::new(1_000_000, 4));
        rig.client
            .send("GET /ten HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"0123456789", "the client takes what it always did");

        let entry = one_entry(&store).await;
        assert_eq!(entry.response_body.data, Bytes::from_static(b"0123"));
        assert_eq!(entry.response_body.size, 10);
        assert_eq!(
            entry.response_body.truncated,
            Some(crate::capture::Truncated::Limit)
        );
        assert_eq!(store.status().truncated, 1);
    }

    /// An answer the client walks away from mid-body is stored as failed,
    /// with what went by so far, and what it reserved goes back
    /// (`phase 4 M4 design 6.4`).
    #[tokio::test]
    async fn a_client_that_leaves_mid_body_is_captured_as_failed() {
        let origin =
            holding_origin(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n0123456789").await;
        let rig = connected(Entry::Sniffed, origin.addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        let Rig {
            mut client,
            fake,
            token: _token,
            served,
        } = rig;
        client
            .send("GET /held HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let head = client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(client.take(10).await, b"0123456789");
        // the client goes with the answer still coming: the engine's next
        // write to it fails and the record ends where it stands
        drop(client);
        let served = tokio::time::timeout(Duration::from_secs(5), served)
            .await
            .expect("the connection ended within 5 s")
            .expect("the serving task did not panic");
        assert_eq!(served.routed, 1);
        assert!(fake.finished(0).await.is_finished());

        let entry = one_entry(&store).await;
        assert_eq!(entry.outcome, crate::capture::Outcome::Failed);
        assert_eq!(
            entry.response.as_ref().expect("the answer's head").status,
            StatusCode::OK
        );
        assert_eq!(entry.response_body.data, Bytes::from_static(b"0123456789"));
        assert_eq!(entry.response_body.size, 10);

        store.clear(None);
        assert_eq!(store.status().used, 0, "the reservation went back");
    }

    /// A request whose handle is killed while its body is coming leaves an
    /// entry, and nothing reserved (`phase 4 M4 design 6.4`).
    #[tokio::test]
    async fn a_killed_request_leaves_no_reservation_behind() {
        let origin =
            holding_origin(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n0123456789").await;
        let rig = connected(Entry::Sniffed, origin.addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        let Rig {
            mut client,
            fake,
            token: _token,
            served,
        } = rig;
        client
            .send("GET /held HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let head = client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        client.take(10).await;
        let handle = fake.handle(0).await;
        handle.kill();
        let _ = tokio::time::timeout(Duration::from_secs(5), served).await;

        let entry = one_entry(&store).await;
        assert_eq!(entry.outcome, crate::capture::Outcome::Failed);

        store.clear(None);
        assert_eq!(store.status().used, 0, "the reservation went back");
    }

    /// An upgrade is captured at its `101`, before the tunnel ends, and the
    /// bytes after it are nobody's body (`phase 4 M4 design 6.4`).
    #[tokio::test]
    async fn an_upgrade_is_captured_at_its_101() {
        let (addr, _read, _written, _heads) = upgrading_origin(
            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
        )
        .await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.client
            .send(
                "GET /ws HTTP/1.1\r\nHost: target.test\r\n\
                 Upgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
            )
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");

        // the entry is there while the tunnel is still open
        let entry = one_entry(&store).await;
        assert_eq!(entry.outcome, crate::capture::Outcome::Upgraded);
        assert_eq!(
            entry.response.as_ref().expect("the 101").status,
            StatusCode::SWITCHING_PROTOCOLS
        );
        assert_eq!(entry.response_body.size, 0);
        assert_eq!(
            captured_header(&entry.request.headers, "upgrade").as_deref(),
            Some("websocket")
        );
        assert!(
            captured_header(&entry.request.headers, "connection").is_some(),
            "an upgrade keeps its connection header"
        );
        let id = entry.id;

        rig.client.stream.shutdown().await.unwrap();
        while rig.client.fill().await {}
        // a second entry can only come from a second store; this waits past
        // the 10 ms that one would need, and finds none
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(store.status().entries, 1, "no entry came after the tunnel");
        assert_eq!(store.session("t")[0].id, id);
    }

    /// A `CONNECT` tunnel is captured at its 2xx, named by the authority of
    /// its request line (`phase 4 M4 design 6.1`, `M4-D26`).
    #[tokio::test]
    async fn a_connect_tunnel_is_captured_at_its_2xx_with_host_and_port_as_its_url() {
        let (addr, _read, _written, _heads) =
            upgrading_origin(b"HTTP/1.1 200 Connection Established\r\nContent-Length: 0\r\n\r\n")
                .await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.client
            .send("CONNECT a.test:443 HTTP/1.1\r\nHost: a.test:443\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");

        let entry = one_entry(&store).await;
        assert_eq!(entry.request.method, Method::CONNECT);
        assert_eq!(entry.request.url, "a.test:443");
        assert_eq!(entry.outcome, crate::capture::Outcome::Upgraded);
        assert_eq!(
            entry.response.as_ref().expect("the 2xx").status,
            StatusCode::OK
        );
    }

    /// An answer that is a closed connection is captured with no response
    /// (`phase 4 M4 design 6.4`).
    #[tokio::test]
    async fn a_closed_answer_is_captured_with_no_response() {
        let origin = TestServer::spawn().await;
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.fake.script(
            "/closed",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::Reject),
                pages: Pages {
                    error: true,
                    reject: false,
                },
            },
        );
        rig.client
            .send("GET /closed HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(
            rig.client.until_eof().await,
            "",
            "a closed answer says nothing"
        );

        let entry = one_entry(&store).await;
        assert!(entry.response.is_none());
        assert_eq!(entry.response_body.size, 0);
        assert_eq!(
            entry.outcome,
            crate::capture::Outcome::Rejected(RejectKind::Reject)
        );
    }

    /// A dropped request is captured when its record ends, not when its hold
    /// does (`phase 4 M4 design 6.4`, `M4-D29`).
    #[tokio::test]
    async fn a_dropped_request_is_captured_before_its_hold_ends() {
        let origin = TestServer::spawn().await;
        let mut rig = rig_timed(
            Entry::Sniffed,
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(60),
        )
        .await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.fake.script(
            "/drop",
            Step::Refused {
                refusal: Refusal::Reject(RejectKind::Drop),
                pages: Pages {
                    error: true,
                    reject: true,
                },
            },
        );
        rig.client
            .send("GET /drop HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        // the five seconds `one_entry` waits are the assertion: the entry is
        // there long before the sixty-second hold ends
        let entry = one_entry(&store).await;
        assert!(entry.response.is_none());
        assert_eq!(
            entry.outcome,
            crate::capture::Outcome::Rejected(RejectKind::Drop)
        );
        assert!(
            entry.timings.total < Duration::from_secs(5),
            "the entry waited for the hold: {:?}",
            entry.timings.total
        );
        rig.stop();
    }

    /// A stream a client resets before its answer leaves an entry with no
    /// response (`phase 4 M4 design 6.4`).
    #[tokio::test]
    async fn an_http2_stream_reset_before_its_answer_is_captured_with_no_response() {
        // an origin that takes the request and says nothing: the reset has to
        // come before any answer, and `stalled_origin` answers the head at
        // once, which would race it
        let origin = holding_origin(b"").await;
        let rig = rig_h2(origin.addr, Duration::from_secs(5), Duration::from_secs(5)).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        let (mut sender, conn) = h2_client(rig.client).await;
        let hang = tokio::spawn(
            sender.send_request(h2_request(http::Method::GET, "http://target.test/hang")),
        );
        let _ = rig.fake.handle(0).await;
        hang.abort();

        let entry = one_entry(&store).await;
        assert!(entry.response.is_none());
        assert_eq!(entry.outcome, crate::capture::Outcome::Failed);

        drop(sender);
        conn.abort();
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 1);
    }

    /// A stream a client resets while its answer's body is coming is stored
    /// as soon as hyper drops the body, with the answer's head and what went
    /// by (`phase 4 M4 design 6.4`): the reset wakes the stream, no timeout
    /// ends it.
    #[tokio::test]
    async fn an_http2_stream_reset_mid_body_is_captured_with_what_went_by() {
        // the head of a ten-byte body and five of its bytes, then nothing
        let origin = stalled_origin().await;
        // a minute of idle: an entry within the five seconds `one_entry`
        // waits came from the reset, not from the idle limit ending the body
        let rig = rig_h2(origin, Duration::from_secs(60), Duration::from_secs(5)).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        let (mut sender, conn) = h2_client(rig.client).await;
        let mut resp = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/stall"))
            .await
            .expect("the answer's head");
        assert_eq!(resp.status(), 200);
        let mut got = Vec::new();
        while got.len() < 5 {
            let frame = tokio::time::timeout(Duration::from_secs(5), resp.body_mut().frame())
                .await
                .expect("five bytes within 5 s")
                .expect("a frame")
                .expect("no error");
            if let Some(data) = frame.data_ref() {
                got.extend_from_slice(data);
            }
        }
        assert_eq!(got, b"xxxxx");
        // dropping the answer before its end resets the stream (`CANCEL`)
        drop(resp);

        let entry = one_entry(&store).await;
        assert_eq!(
            entry.response.as_ref().expect("the answer's head").status,
            StatusCode::OK
        );
        assert_eq!(entry.response_body.data, Bytes::from_static(b"xxxxx"));
        assert_eq!(entry.response_body.size, 5);
        assert_eq!(entry.response_body.truncated, None);
        assert_eq!(entry.outcome, crate::capture::Outcome::Failed);

        drop(sender);
        conn.abort();
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 1);
    }

    /// An HTTP/2 client over an HTTP/1.1 origin is captured as HTTP/2 on both
    /// sides (`phase 4 M4 design 6.3`, `M4-D28`).
    #[tokio::test]
    async fn an_http2_client_over_an_http1_upstream_is_captured_as_http2() {
        let origin = TestServer::spawn().await;
        origin.set("/hello", "hi there");
        let rig = rig_h2(
            addr_of(&origin),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        let (mut sender, conn) = h2_client(rig.client).await;
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://target.test/hello"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 200);
        assert_eq!(body_of(resp).await, b"hi there");

        let entry = one_entry(&store).await;
        assert_eq!(entry.request.version, http::Version::HTTP_2);
        assert_eq!(
            entry.response.as_ref().expect("an answer").version,
            http::Version::HTTP_2,
            "the client's side of the answer is what was captured"
        );
        assert_eq!(entry.response_body.data, Bytes::from_static(b"hi there"));

        drop(sender);
        conn.abort();
        let served = served_within(rig.served, Duration::from_secs(5)).await;
        assert_eq!(served.routed, 1);
    }

    /// A request body a rule rewrote is captured as it was sent
    /// (`phase 4 M4 design 6.1`).
    #[tokio::test]
    async fn a_rewritten_request_body_is_captured_as_sent() {
        let (addr, records) = recording_origin().await;
        let (rules, _counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://b\\.test/ a b",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: b.test\r\nContent-Length: 3\r\n\r\naaa")
            .await
            .unwrap();
        let (head, _body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one request reached the origin");
        assert_eq!(seen[0].body, b"bbb", "the rule's body is what left");

        let entry = one_entry(&store).await;
        assert_eq!(entry.request_body.data, Bytes::from_static(b"bbb"));
        assert_eq!(entry.request_body.size, 3);
        assert_eq!(entry.request_body.truncated, None);
    }

    /// An answer `[Map Local]` gives is captured like any other, with no dial
    /// behind it (`phase 4 M4 design 5.3`).
    #[tokio::test]
    async fn a_map_local_answer_is_captured() {
        let guarded = guarded_origin().await;
        let (rules, _counters) = rewrite_of(
            "[Map Local]\n^http://m\\.test/ data-type=text data=hello",
            roots_of("rurge test rewrite CA"),
        );
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.rewrite(rules);
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: m.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"hello");
        assert_eq!(
            guarded.accepted.load(Ordering::Relaxed),
            0,
            "Map Local dials nothing"
        );

        let entry = one_entry(&store).await;
        assert_eq!(
            entry.response.as_ref().expect("an answer").status,
            StatusCode::OK
        );
        assert_eq!(entry.response_body.data, Bytes::from_static(b"hello"));
        assert_eq!(entry.timings.connect, None);
        assert_eq!(entry.remote, None);
    }

    /// A body that never hands a frame on and never ends. `Idle::poll_frame`
    /// checks `is_end_stream` before it starts its clock, so a body that says
    /// it is not ended is the one that reaches the timing code.
    struct Never;

    impl Body for Never {
        type Data = Bytes;
        type Error = std::convert::Infallible;

        fn poll_frame(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
            Poll::Pending
        }
    }

    /// `Idle` starts its clock at the first poll, not when it was built
    /// (`phase 4 M1 design 8.6`): a body that waited ten seconds before its
    /// first poll, with a five second idle, is not late at that poll.
    #[tokio::test(start_paused = true)]
    async fn idle_starts_its_clock_at_the_first_poll() {
        const IDLE: Duration = Duration::from_secs(5);
        let handle = SessionHandle::new(1, SessionInfo::tcp(HostName::parse("origin.test"), 80));
        let mut body = Idle::new(Never, IDLE, Progress::new(), Meter::new(), None, handle);
        tokio::time::advance(IDLE * 2).await;
        let first_poll = tokio::time::Instant::now();
        let polled =
            std::future::poll_fn(|cx| Poll::Ready(Pin::new(&mut body).poll_frame(cx))).await;
        assert!(
            polled.is_pending(),
            "the clock starts at the first poll: a body built ten seconds ago is not late yet"
        );
        let stalled = body
            .frame()
            .await
            .expect("a stalled body fails rather than ends")
            .expect_err("the body stalls");
        assert_eq!(stalled.to_string(), "request body stalled");
        assert!(
            first_poll.elapsed() >= IDLE,
            "the first poll waits the whole idle before it stalls"
        );
    }

    /// `Progress::restart` gives a request sent again on a new connection its
    /// whole idle from scratch (`phase 4 M1 design 8.6`): twelve seconds after
    /// the start, with a move at three, one second of ten is left; `restart`
    /// makes it ten again and clears the wait on the source.
    #[tokio::test(start_paused = true)]
    async fn restart_gives_the_resent_request_its_whole_wait() {
        const IDLE: Duration = Duration::from_secs(10);
        let progress = Progress::new();
        tokio::time::advance(Duration::from_secs(3)).await;
        progress.moved();
        tokio::time::advance(Duration::from_secs(9)).await;
        progress.waiting();
        assert_eq!(
            progress.remaining(IDLE),
            Duration::from_secs(1),
            "twelve seconds after the start, one second of ten is left"
        );
        assert!(progress.is_waiting(), "the source was found empty");
        progress.restart();
        assert_eq!(
            progress.remaining(IDLE),
            IDLE,
            "the new connection starts the wait over"
        );
        assert!(!progress.is_waiting(), "the new attempt is not waiting");
    }

    /// The value of `name` in `headers`, as text.
    fn header_of(headers: &http::HeaderMap, name: &str) -> Option<String> {
        headers
            .get(name)
            .map(|value| String::from_utf8_lossy(value.as_bytes()).to_string())
    }

    /// The `[Script]` line of the request-side cases, which matches a request
    /// for `a.test` (`the phase 5 / M3a plan's P5`, its cases).
    const REQUEST_SCRIPT: &str = "[Script]\ns = type=http-request, pattern=^http://a\\.test/, script-path=http://127.0.0.1/s.js";

    /// The `[Script]` line of the response-side cases (`the phase 5 / M3a
    /// plan's P6`, its cases).
    const RESPONSE_SCRIPT: &str = "[Script]\ns = type=http-response, pattern=^http://a\\.test/, script-path=http://127.0.0.1/s.js";

    /// The answer the response-side cases' origin gives unless a case says
    /// otherwise: a body of `abc` and a header of its own (`the phase 5 / M3a
    /// plan's P6`, its cases).
    const ABC_ANSWER: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nX-R: 1\r\n\r\nabc";

    /// A request script sees the request as it will leave rurge (`phase 5 M3
    /// design 7.4`): the end-to-end headers without the hop-by-hop ones, the
    /// body it requires, the URL, the method and the record's id.
    #[tokio::test]
    async fn request_scripts_see_the_request() {
        let (addr, records) = recording_origin().await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-request, pattern=^http://a\\.test/, \
             script-path=http://127.0.0.1/s.js, requires-body=true",
            &fake,
        ));
        rig.client
            .send(
                "POST /x HTTP/1.1\r\n\
                 Host: a.test\r\n\
                 Content-Length: 3\r\n\
                 X-E2e: 1\r\n\
                 Proxy-Authorization: Basic S3CR3T\r\n\
                 Connection: keep-alive, X-Hop\r\n\
                 X-Hop: 1\r\n\
                 Keep-Alive: timeout=5\r\n\
                 \r\n\
                 abc",
            )
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "the script ran once");
        let (name, input) = &calls[0];
        assert_eq!(name, "s");
        assert_eq!(input.url, "http://a.test/x");
        assert_eq!(input.method, Method::POST);
        assert_eq!(input.body.as_deref(), Some(&b"abc"[..]));
        assert_eq!(header_of(&input.headers, "host").as_deref(), Some("a.test"));
        assert_eq!(
            header_of(&input.headers, "content-length").as_deref(),
            Some("3")
        );
        assert_eq!(header_of(&input.headers, "x-e2e").as_deref(), Some("1"));
        for gone in ["proxy-authorization", "connection", "keep-alive", "x-hop"] {
            assert!(
                input.headers.get(gone).is_none(),
                "{gone} is no end-to-end header"
            );
        }
        let handle = rig.fake.finished(0).await;
        assert_eq!(input.id, handle.id(), "the record's id");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "the request reached the origin");
        assert_eq!(
            header_value(&seen[0].head, "proxy-authorization").as_deref(),
            Some("Basic S3CR3T"),
            "a sniffed request's credentials still go upstream"
        );
        assert_eq!(seen[0].body, b"abc");
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert!(
            !handle
                .notes()
                .iter()
                .any(|note| note.starts_with("http-request script")),
            "{:?}",
            handle.notes()
        );
    }

    /// The first `http-request` script of the generation whose pattern matches
    /// one of the URL's three candidates runs, and only it (`phase 5 M3 design
    /// 7.2`).
    #[tokio::test]
    async fn only_the_first_matching_request_script_runs() {
        let origin = TestServer::spawn().await;
        origin.set("/x", "ok");
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.scripts(scripting(
            "[Script]\ns1 = type=http-request, pattern=^http://nothing\\.test/, script-path=http://127.0.0.1/s1.js\n\
             s2 = type=http-request, pattern=^http://target\\.test/, script-path=http://127.0.0.1/s2.js\n\
             s3 = type=http-request, pattern=^http://a\\.test/, script-path=http://127.0.0.1/s3.js",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "one script ran");
        assert_eq!(calls[0].0, "s2", "the one matching the connection's target");
    }

    /// A URL Rewrite `header` leaves the request going to the new URL, and that
    /// is the URL the scripts compare (`phase 5 M3 design 7.2`, the phase 5 /
    /// M3a plan's P5, its second step).
    #[tokio::test]
    async fn request_scripts_match_the_url_after_url_rewrite() {
        let origin = TestServer::spawn().await;
        origin.set("/x", "ok");
        let (rules, _counters) = rewrite_of(
            "[URL Rewrite]\n^http://a\\.test/ http://c.test/ header",
            roots_of("rurge test rewrite CA"),
        );
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(
            "[Script]\nsa = type=http-request, pattern=^http://a\\.test/, script-path=http://127.0.0.1/sa.js\n\
             sc = type=http-request, pattern=^http://c\\.test/, script-path=http://127.0.0.1/sc.js",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "one script ran");
        assert_eq!(calls[0].0, "sc", "the one matching the URL it goes to");
        assert_eq!(calls[0].1.url, "http://c.test/x");
    }

    /// The requests that are not a script's (`phase 5 M3 design 7.1`): a tunnel
    /// on a sniffed connection, an absolute request line on one, an upgrade, a
    /// request `[Map Local]` answered and one a `302` answered.
    #[tokio::test]
    async fn requests_that_are_not_scripted() {
        // a pattern that matches every URL: only the request itself keeps a
        // script from running
        let everything =
            "[Script]\ns = type=http-request, pattern=., script-path=http://127.0.0.1/s.js";
        let fake = FakeHttp::new();
        let (addr, _read, _written, _heads) =
            upgrading_origin(b"HTTP/1.1 200 Connection Established\r\nContent-Length: 0\r\n\r\n")
                .await;
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(everything, &fake));
        rig.client
            .send("CONNECT a.test:443 HTTP/1.1\r\nHost: a.test:443\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(fake.calls().is_empty(), "a tunnel runs no script");

        // an absolute request line on a sniffed connection: the client's own
        // request to its own proxy
        let origin = TestServer::spawn().await;
        origin.set("/x", "ok");
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.scripts(scripting(everything, &fake));
        rig.client
            .send("GET http://a.test/x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(
            fake.calls().is_empty(),
            "an absolute request line runs no script"
        );

        // an upgrade
        let (addr, _read, _written, _heads) = upgrading_origin(
            b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
        )
        .await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(everything, &fake));
        rig.client
            .send(
                "GET /x HTTP/1.1\r\nHost: a.test\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
            )
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        assert!(fake.calls().is_empty(), "an upgrade runs no script");

        // a request Map Local answers
        let (rules, _counters) = rewrite_of(
            "[Map Local]\n^http://a\\.test/m data-type=text data=\"m\"",
            roots_of("rurge test rewrite CA"),
        );
        let origin = TestServer::spawn().await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(everything, &fake));
        rig.client
            .send("GET /m HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"m");
        assert!(fake.calls().is_empty(), "a Map Local answer runs no script");

        // a request a 302 answered
        let (rules, _counters) = rewrite_of(
            "[URL Rewrite]\n^http://a\\.test/r http://c.test/ 302",
            roots_of("rurge test rewrite CA"),
        );
        let origin = TestServer::spawn().await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(everything, &fake));
        rig.client
            .send("GET /r HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 302"), "{head}");
        assert!(fake.calls().is_empty(), "a 302 runs no script");
    }

    /// A script's pattern that hits the backtracking limit is skipped with a
    /// note, and the next script is asked (`the phase 5 / M3a plan's P5`, its
    /// second step; `phase 5 M3 design 7.2`, the design's nineteenth section,
    /// its sixth item).
    #[tokio::test]
    async fn a_request_script_pattern_hitting_the_backtracking_limit_is_skipped() {
        let origin = TestServer::spawn().await;
        let path = format!("/{}", "ab".repeat(40));
        origin.set(&path, "ok");
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.scripts(scripting(
            "[Script]\ns1 = type=http-request, pattern=(?i)(a|b|ab)*(?=c), script-path=http://127.0.0.1/s1.js\n\
             s2 = type=http-request, pattern=^http://, script-path=http://127.0.0.1/s2.js",
            &fake,
        ));
        rig.client
            .send(&format!("GET {path} HTTP/1.1\r\nHost: a.test\r\n\r\n"))
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "one script ran");
        assert_eq!(calls[0].0, "s2");
        let handle = rig.fake.finished(0).await;
        let notes: Vec<String> = handle
            .notes()
            .into_iter()
            .filter(|note| note.starts_with("http-request script"))
            .collect();
        assert_eq!(
            notes,
            ["http-request script `s1` skipped: the regular expression hit its backtracking limit"],
            "{notes:?}"
        );
    }

    /// A request waits at the hook until its script answers, and a request
    /// stopped while it waits ends, dropping the host's future (`phase 5 M3
    /// design 7.4`, 4.1).
    #[tokio::test]
    async fn requests_wait_for_their_request_script_and_end_when_stopped() {
        let origin = TestServer::spawn().await;
        let fake = FakeHttp::new();
        fake.hold();
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        fake.called(1).await;
        assert_eq!(rig.fake.dials(), 0, "the request waits before the dial");
        rig.stop();
        tokio::time::timeout(Duration::from_secs(2), rig.fake.finished(0))
            .await
            .expect("the record ended within 2 s");
        rig.served().await;
        assert_eq!(fake.dropped(), 1, "the host's future was dropped");
    }

    /// A request's body is buffered for a script only when it requires one,
    /// and an empty body is none (`phase 5 M3 design 7.3`, its fifth step).
    #[tokio::test]
    async fn request_bodies_are_buffered_only_when_a_request_script_requires_them() {
        let (addr, records) = recording_origin().await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\r\nabc")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert!(
            calls[0].1.body.is_none(),
            "a script that requires no body is given none"
        );
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].body, b"abc", "the body still went upstream");

        // an empty body: buffered, and no `$request.body`
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-request, pattern=^http://a\\.test/, \
             script-path=http://127.0.0.1/s.js, requires-body=true",
            &fake,
        ));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert!(calls[0].1.body.is_none(), "an empty body is no body");
        let handle = rig.fake.finished(0).await;
        assert!(handle.notes().is_empty(), "{:?}", handle.notes());
    }

    /// A body that cannot be read whole is not given to a script, and a note
    /// says why (`phase 5 M3 design 7.3`, its first step).
    #[tokio::test]
    async fn unbufferable_request_bodies_are_not_given_to_request_scripts() {
        let (addr, records) = recording_origin().await;
        let fake = FakeHttp::new();
        fake.answer(|input| {
            let mut headers: scripts::Fields = input
                .headers
                .iter()
                .map(|(name, value)| (name.as_str().to_string(), value.as_bytes().to_vec()))
                .collect();
            headers.push(("x-a".to_string(), b"1".to_vec()));
            Answered {
                answer: RequestAnswer::Change {
                    url: None,
                    headers: Some(headers),
                    body: Some(Bytes::from_static(b"zzz")),
                },
                log: Vec::new(),
                dropped: 0,
            }
        });
        let requires_body = "[Script]\ns = type=http-request, pattern=^http://a\\.test/, \
                             script-path=http://127.0.0.1/s.js, requires-body=true";
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(requires_body, &fake));
        rig.client
            .send(
                "POST /x HTTP/1.1\r\nHost: a.test\r\nTransfer-Encoding: chunked\r\n\r\n\
                 3\r\nabc\r\n0\r\n\r\n",
            )
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        rig.client
            .send(
                "POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\
                 Expect: 100-continue\r\n\r\nabc",
            )
            .await
            .unwrap();
        // hyper's server says `100 Continue` before the answer
        let mut head = rig.client.response().await.0;
        if head.starts_with("HTTP/1.1 100") {
            head = rig.client.response().await.0;
        }
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let calls = fake.calls();
        assert_eq!(calls.len(), 2, "the script ran for both");
        for (_, input) in &calls {
            assert!(input.body.is_none(), "neither body could be buffered");
        }
        let notes = |n: usize| -> Vec<String> {
            let handle = rig.fake.0.handles.lock().unwrap()[n].clone();
            script_notes(&handle)
        };
        assert_eq!(
            notes(0),
            [
                "http-request script `s`: the request body is chunked, so the body was not given to the script",
                "http-request script `s`: the body it gave back was not applied, because the body was not buffered for it",
                "http-request script `s` changed the headers"
            ],
            "{:?}",
            notes(0)
        );
        assert_eq!(
            notes(1),
            [
                "http-request script `s`: the request expects 100-continue, so the body was not given to the script",
                "http-request script `s`: the body it gave back was not applied, because the body was not buffered for it",
                "http-request script `s` changed the headers"
            ],
            "{:?}",
            notes(1)
        );
        // the headers the script gave went out, and the bodies stayed as they
        // came
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        for recorded in &seen {
            assert_eq!(
                header_value(&recorded.head, "x-a").as_deref(),
                Some("1"),
                "{}",
                recorded.head
            );
            assert_eq!(recorded.body, b"abc");
        }
    }

    /// A body over the script's own limit ends the request before it is
    /// dialled, whether it came in that long or a rewrite made it so
    /// (`phase 5 M3 design 7.3`, its second and third steps).
    #[tokio::test]
    async fn request_bodies_over_the_request_script_limit_end_before_the_dial() {
        const SMALL: &str = "[Script]\ns = type=http-request, pattern=^http://a\\.test/, \
                             script-path=http://127.0.0.1/s.js, requires-body=true, max-size=16";
        let origin = TestServer::spawn().await;
        origin.set("/x", "ok");

        // the length alone is over it: not a byte is read
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.scripts(scripting(SMALL, &fake));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 17\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "", "the connection is closed");
        assert_eq!(rig.fake.dials(), 0, "nothing was dialled");
        assert!(fake.calls().is_empty(), "the script did not run");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-request script `s`: the request body is over 16 bytes"],
            "{:?}",
            handle.notes()
        );
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "http-request script `s`: the request body is over 16 bytes".to_string()
            ))
        );

        // exactly the limit: it goes through
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.scripts(scripting(SMALL, &fake));
        rig.client
            .send(&format!(
                "POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 16\r\n\r\n{}",
                "a".repeat(16)
            ))
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert_eq!(calls[0].1.body.as_deref(), Some("a".repeat(16).as_bytes()));

        // a rewrite that makes the body longer than the script's limit
        let (rules, _counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://a\\.test/ a aaaaaaaa",
            roots_of("rurge test rewrite CA"),
        );
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(SMALL, &fake));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\r\naaa")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "", "the connection is closed");
        assert_eq!(rig.fake.dials(), 0, "nothing was dialled");
        assert!(fake.calls().is_empty(), "the script did not run");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-request script `s`: the request body is over 16 bytes"],
            "{:?}",
            handle.notes()
        );

        // a script that reads no body has no limit to be over: a body a
        // rewrite matched and found over the hard limit leaves its own note
        // alone (`phase 5 M3 design 7.3`, its second step)
        let (rules, _counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://a\\.test/ a b",
            roots_of("rurge test rewrite CA"),
        );
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 33554433\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "", "the connection is closed");
        assert_eq!(rig.fake.dials(), 0, "nothing was dialled");
        assert!(fake.calls().is_empty(), "the script did not run");
        let handle = rig.fake.finished(0).await;
        assert!(
            rewrite_notes(&handle)
                .iter()
                .any(|note| note.starts_with("Body Rewrite failed: ")),
            "the rewrite's own note is there: {:?}",
            handle.notes()
        );
        assert!(
            script_notes(&handle).is_empty(),
            "a script that reads no body has no limit: {:?}",
            handle.notes()
        );
    }

    /// A script is given the body its rewrite left (`phase 5 M3 design 7.3`,
    /// its third step).
    #[tokio::test]
    async fn request_scripts_get_the_body_after_body_rewrite() {
        let (addr, _records) = recording_origin().await;
        let (rules, _counters) = rewrite_of(
            "[Body Rewrite]\nhttp-request ^http://a\\.test/ value abc",
            roots_of("rurge test rewrite CA"),
        );
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-request, pattern=^http://a\\.test/, \
             script-path=http://127.0.0.1/s.js, requires-body=true",
            &fake,
        ));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 9\r\n\r\nkey=value")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert_eq!(calls[0].1.body.as_deref(), Some(&b"key=abc"[..]));
    }

    /// A body that is not UTF-8 reaches a text-mode script as no body at all,
    /// and a binary-mode one as the bytes it is (`phase 5 M3 design 9.4`).
    #[tokio::test]
    async fn request_bodies_that_are_not_utf8_reach_request_scripts_only_in_binary_mode() {
        let (addr, records) = recording_origin().await;
        let binary = [0xff_u8, 0xfe, 0x00];
        let text_mode = "[Script]\ns = type=http-request, pattern=^http://a\\.test/, \
                         script-path=http://127.0.0.1/s.js, requires-body=true";
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: None,
                body: Some(Bytes::from_static(b"other")),
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(text_mode, &fake));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\r\n")
            .await
            .unwrap();
        rig.client.stream.write_all(&binary).await.unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert!(
            calls[0].1.body.is_none(),
            "a text-mode script is given no body it cannot read"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-request script `s`: the body is not UTF-8, so it was not given to the script",
                "http-request script `s`: the body it gave back was not applied, because the body was not buffered for it"
            ],
            "{:?}",
            handle.notes()
        );
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].body, binary, "the body went out as it came");

        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-request, pattern=^http://a\\.test/, \
             script-path=http://127.0.0.1/s.js, requires-body=true, binary-body-mode=true",
            &fake,
        ));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\r\n")
            .await
            .unwrap();
        rig.client.stream.write_all(&binary).await.unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert_eq!(calls[0].1.body.as_deref(), Some(&binary[..]));
        let handle = rig.fake.finished(0).await;
        assert!(script_notes(&handle).is_empty(), "{:?}", handle.notes());
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].body, binary);
    }

    /// The notes a script left on a record, in order.
    fn script_notes(handle: &SessionHandle) -> Vec<String> {
        handle
            .notes()
            .into_iter()
            .filter(|note| {
                note.contains("http-request script") || note.contains("http-response script")
            })
            .collect()
    }

    /// The lines of `name` in a recorded request head, in order.
    fn header_lines(head: &str, name: &str) -> Vec<String> {
        head.lines()
            .filter_map(|line| {
                line.split_once(':')
                    .filter(|(field, _)| field.trim().eq_ignore_ascii_case(name))
                    .map(|(_, value)| value.trim().to_string())
            })
            .collect()
    }

    /// A script that ends without effect leaves the request as it was
    /// (`phase 5 M3 design 7.5`).
    #[tokio::test]
    async fn request_scripts_without_effect_leave_the_request_alone() {
        let (addr, records) = recording_origin().await;
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::NoEffect("the script timed out".to_string()),
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\nX-E2e: 1\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "the request reached the origin");
        assert_eq!(header_value(&seen[0].head, "x-e2e").as_deref(), Some("1"));
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(
            script_notes(&handle),
            ["http-request script `s` ended without effect (the script timed out)"],
            "{:?}",
            handle.notes()
        );
    }

    /// A script that aborts ends the request before anything is dialled
    /// (`phase 5 M3 design 7.5`).
    #[tokio::test]
    async fn aborting_request_scripts_end_without_a_dial() {
        let origin = TestServer::spawn().await;
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Abort,
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "", "the connection is closed");
        assert_eq!(rig.fake.dials(), 0, "nothing was dialled");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "aborted by http-request script `s`".to_string()
            ))
        );
        assert_eq!(
            script_notes(&handle),
            ["aborted by http-request script `s`"],
            "{:?}",
            handle.notes()
        );
    }

    /// A script that answers the request itself: the status, the headers and
    /// the body it gave, and nothing dialled (`phase 5 M3 design 7.5`).
    #[tokio::test]
    async fn request_scripts_answer_directly() {
        let reply = || Reply {
            trailers: Some(vec![("x-end".to_string(), b"kept".to_vec())]),
            status: Some(201),
            headers: Some(vec![
                ("x-a".to_string(), b"1".to_vec()),
                ("content-length".to_string(), b"2".to_vec()),
                ("connection".to_string(), b"close".to_vec()),
            ]),
            body: Some(Bytes::from_static(b"ok")),
        };
        let guarded = guarded_origin().await;
        let fake = FakeHttp::new();
        let answer = reply();
        fake.answer(move |_| Answered {
            answer: RequestAnswer::Respond(answer.clone()),
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 201"), "{head}");
        assert_eq!(header_value(&head, "x-a").as_deref(), Some("1"));
        assert_eq!(header_value(&head, "x-end"), None);
        assert_eq!(header_value(&head, "content-length").as_deref(), Some("2"));
        assert!(
            !head.to_ascii_lowercase().contains("connection: close"),
            "a script's hop-by-hop header does not go: {head}"
        );
        assert_eq!(body, b"ok");
        let entry = one_entry(&store).await;
        let captured = entry.response.as_ref().unwrap().trailers.as_ref().unwrap();
        assert_eq!(captured["x-end"], "kept");
        assert_eq!(
            guarded.accepted.load(Ordering::Relaxed),
            0,
            "nothing was dialled"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(
            script_notes(&handle),
            ["answered by http-request script `s`"],
            "{:?}",
            handle.notes()
        );

        // a `HEAD` names the body it does not send
        let guarded = guarded_origin().await;
        let fake = FakeHttp::new();
        let answer = reply();
        fake.answer(move |_| Answered {
            answer: RequestAnswer::Respond(answer.clone()),
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("HEAD /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 201"), "{head}");
        assert_eq!(header_value(&head, "content-length").as_deref(), Some("2"));

        // a reply that says nothing at all
        let guarded = guarded_origin().await;
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Respond(Reply {
                trailers: None,
                status: None,
                headers: None,
                body: None,
            }),
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, guarded.addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(header_value(&head, "content-length").as_deref(), Some("0"));
        assert!(body.is_empty());
    }

    /// A direct answer rurge cannot write fails closed (`phase 5 M3 design
    /// 9.2`): a page says what could not be sent, nothing is dialled, and the
    /// note names no value.
    #[tokio::test]
    async fn request_script_direct_answers_that_cannot_be_written_fail_closed() {
        let cases: Vec<(Reply, &str)> = vec![
            (
                Reply {
                    trailers: None,
                    status: Some(199),
                    headers: None,
                    body: None,
                },
                "the status is not between 200 and 999",
            ),
            (
                Reply {
                    trailers: None,
                    status: Some(1000),
                    headers: None,
                    body: None,
                },
                "the status is not between 200 and 999",
            ),
            (
                Reply {
                    trailers: None,
                    status: None,
                    headers: Some(vec![("content-length".to_string(), b"3".to_vec())]),
                    body: Some(Bytes::from_static(b"ok")),
                },
                "Content-Length does not match the body",
            ),
            (
                Reply {
                    trailers: None,
                    status: None,
                    headers: Some(vec![("transfer-encoding".to_string(), b"chunked".to_vec())]),
                    body: None,
                },
                "the headers have Transfer-Encoding",
            ),
            (
                Reply {
                    trailers: None,
                    status: Some(204),
                    headers: None,
                    body: Some(Bytes::from_static(b"ok")),
                },
                "a 204 or 304 answer cannot have a body",
            ),
        ];
        for (reply, why) in cases {
            let guarded = guarded_origin().await;
            let fake = FakeHttp::new();
            let answer = reply.clone();
            fake.answer(move |_| Answered {
                answer: RequestAnswer::Respond(answer.clone()),
                log: Vec::new(),
                dropped: 0,
            });
            let mut rig = connected(Entry::Sniffed, guarded.addr).await;
            rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
            rig.client
                .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
                .await
                .unwrap();
            let (head, body) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 502"), "{why}: {head}");
            let page = String::from_utf8_lossy(&body);
            assert!(
                page.contains(
                    "An http-request script gave back something that cannot be sent, so the request was not sent."
                ),
                "{why}: {page}"
            );
            assert_eq!(rig.fake.dials(), 0, "{why}: nothing was dialled");
            assert_eq!(
                guarded.accepted.load(Ordering::Relaxed),
                0,
                "{why}: nothing was dialled"
            );
            let handle = rig.fake.finished(0).await;
            let expected = format!("http-request script `s` failed: {why}");
            assert_eq!(
                handle.outcome(),
                Some(SessionOutcome::Failed(expected.clone())),
                "{:?}",
                handle.notes()
            );
            assert_eq!(script_notes(&handle), [expected], "{:?}", handle.notes());
        }
    }

    /// A `url` a script gives moves where the request goes and keeps its
    /// `Host` (`phase 5 M3 design 7.5`).
    #[tokio::test]
    async fn request_scripts_change_the_url() {
        let (addr, records) = recording_origin().await;
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Change {
                url: Some("http://c.test/y?q=1".to_string()),
                headers: None,
                body: None,
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        let retargets = rig.fake.retargets();
        assert_eq!(retargets.len(), 1, "one target");
        assert_eq!(retargets[0].0.host.to_string(), "c.test");
        assert_eq!(retargets[0].0.port, 80);
        assert!(
            !retargets[0].1,
            "no upstream proxy takes the request in absolute form"
        );
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "the request reached the origin");
        assert!(
            seen[0].head.starts_with("GET /y?q=1 HTTP/1.1"),
            "{}",
            seen[0].head
        );
        assert_eq!(
            header_value(&seen[0].head, "host").as_deref(),
            Some("a.test"),
            "a script's url moves no Host: {}",
            seen[0].head
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.session().url.as_deref(),
            Some("http://a.test/x"),
            "the record keeps the URL the request came with"
        );
        assert_eq!(
            script_notes(&handle),
            ["http-request script `s` changed the url"],
            "{:?}",
            handle.notes()
        );

        // an `https` target is dialled with the generation's own TLS
        let fixture = TlsFixture::new(&["localhost"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/secure", "secret");
        let port = addr_of(&origin).port();
        let (rules, _counters) = rewrite_of(
            "[URL Rewrite]\n^http://nothing\\.test/ http://n.test/ header",
            fixture.roots(),
        );
        let fake = FakeHttp::new();
        let url = format!("https://localhost:{port}/secure");
        fake.answer(move |_| Answered {
            answer: RequestAnswer::Change {
                url: Some(url.clone()),
                headers: None,
                body: None,
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        let page = String::from_utf8_lossy(&body);
        assert!(head.starts_with("HTTP/1.1 200"), "{head}: {page}");
        assert_eq!(body, b"secret", "the request reached the TLS origin");
        let retargets = rig.fake.retargets();
        assert_eq!(retargets.len(), 1, "one target");
        assert_eq!(retargets[0].0.host.to_string(), "localhost");
        assert_eq!(retargets[0].0.port, port);
        assert!(!retargets[0].1);
    }

    /// An `http-request` script can retarget a plain `http://` request to
    /// `https://` even when the profile has no rewrite sections at all, using
    /// the `OriginTlsConfig` carried on `HttpScripting` (M3a deferred item #1).
    #[tokio::test]
    async fn request_script_retargets_to_https_without_any_rewrite_section() {
        let fixture = TlsFixture::new(&["localhost"]);
        let origin = TestServer::spawn_tls_with(fixture.acceptor(false)).await;
        origin.set("/secure", "from-https-without-rewrite");
        let port = addr_of(&origin).port();
        let fake = FakeHttp::new();
        let url = format!("https://localhost:{port}/secure");
        fake.answer(move |_| Answered {
            answer: RequestAnswer::Change {
                url: Some(url.clone()),
                headers: None,
                body: None,
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
        // Deliberately no `rig.fake.rewrite(...)`: only `HttpScripting::with_tls`.
        rig.fake
            .scripts(scripting_with_tls(REQUEST_SCRIPT, &fake, fixture.roots()));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        let page = String::from_utf8_lossy(&body);
        assert!(head.starts_with("HTTP/1.1 200"), "{head}: {page}");
        assert_eq!(
            body, b"from-https-without-rewrite",
            "the request reached the TLS origin without a rewrite section"
        );
        let retargets = rig.fake.retargets();
        assert_eq!(retargets.len(), 1, "one target");
        assert_eq!(retargets[0].0.host.to_string(), "localhost");
        assert_eq!(retargets[0].0.port, port);
        assert!(!retargets[0].1);
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-request script `s` changed the url"],
            "{:?}",
            handle.notes()
        );
    }

    /// A `url` that is no URL of HTTP's fails closed (`phase 5 M3 design 9.2`).
    #[tokio::test]
    async fn request_script_urls_that_are_not_http_fail_closed() {
        let cases: Vec<(&str, &str)> = vec![
            ("ws://c.test/", "the url is not http or https"),
            ("not a url", "the url cannot be read"),
            ("http:///x", "the url cannot be read"),
        ];
        for (url, why) in cases {
            let origin = TestServer::spawn().await;
            let fake = FakeHttp::new();
            let url = url.to_string();
            fake.answer(move |_| Answered {
                answer: RequestAnswer::Change {
                    url: Some(url.clone()),
                    headers: None,
                    body: None,
                },
                log: Vec::new(),
                dropped: 0,
            });
            let mut rig = connected(Entry::Sniffed, addr_of(&origin)).await;
            rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
            rig.client
                .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
                .await
                .unwrap();
            let (head, body) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 502"), "{why}: {head}");
            let page = String::from_utf8_lossy(&body);
            assert!(
                page.contains(
                    "An http-request script gave back something that cannot be sent, so the request was not sent."
                ),
                "{why}: {page}"
            );
            assert_eq!(rig.fake.dials(), 0, "{why}: nothing was dialled");
            assert!(rig.fake.retargets().is_empty(), "{why}: no new target");
            let handle = rig.fake.finished(0).await;
            let expected = format!("http-request script `s` failed: {why}");
            assert_eq!(
                handle.outcome(),
                Some(SessionOutcome::Failed(expected.clone()))
            );
            assert_eq!(script_notes(&handle), [expected], "{:?}", handle.notes());
        }
    }

    /// A `headers` a script gives replaces the end-to-end ones (`phase 5 M3
    /// design 7.5`, 9.3).
    #[tokio::test]
    async fn request_scripts_replace_the_headers() {
        let (addr, records) = recording_origin().await;
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: Some(vec![
                    ("x-a".to_string(), b"1".to_vec()),
                    ("X-A".to_string(), b"2".to_vec()),
                    ("host".to_string(), b"b.test".to_vec()),
                    ("keep-alive".to_string(), b"timeout=1".to_vec()),
                ]),
                body: None,
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\nX-E2e: 1\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(header_lines(&seen[0].head, "x-a"), ["1", "2"]);
        assert_eq!(
            header_value(&seen[0].head, "host").as_deref(),
            Some("b.test")
        );
        assert!(
            header_value(&seen[0].head, "x-e2e").is_none(),
            "{}",
            seen[0].head
        );
        assert!(
            header_value(&seen[0].head, "keep-alive").is_none(),
            "a hop-by-hop header a script wrote does not go: {}",
            seen[0].head
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-request script `s` changed the headers"],
            "{:?}",
            handle.notes()
        );

        // a `host` the script dropped comes back, with a note
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: Some(vec![("x-a".to_string(), b"1".to_vec())]),
                body: None,
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = records.lock().unwrap().clone();
        assert_eq!(
            header_value(&seen[1].head, "host").as_deref(),
            Some("a.test")
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-request script `s`: Host cannot be removed",
                "http-request script `s` changed the headers"
            ],
            "{:?}",
            handle.notes()
        );

        // a script's hop-by-hop headers do not go, and its `Connection` does
        // not name an end-to-end one away (`phase 5 M3 design 7.5`, 9.1)
        let fake = FakeHttp::new();
        fake.answer(|input| {
            let mut headers: scripts::Fields = input
                .headers
                .iter()
                .map(|(name, value)| (name.as_str().to_string(), value.as_bytes().to_vec()))
                .collect();
            headers.push(("proxy-authorization".to_string(), b"Basic S3CR3T".to_vec()));
            headers.push(("connection".to_string(), b"x-e2e".to_vec()));
            headers.push(("x-e2e".to_string(), b"1".to_vec()));
            Answered {
                answer: RequestAnswer::Change {
                    url: None,
                    headers: Some(headers),
                    body: None,
                },
                log: Vec::new(),
                dropped: 0,
            }
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = records.lock().unwrap().clone();
        let last = seen.last().expect("the request reached the origin");
        assert!(
            header_value(&last.head, "proxy-authorization").is_none(),
            "a hop-by-hop header a script wrote does not go: {}",
            last.head
        );
        assert_eq!(
            header_value(&last.head, "x-e2e").as_deref(),
            Some("1"),
            "a `Connection` a script wrote does not name an end-to-end header away: {}",
            last.head
        );
        let handle = rig.fake.finished(0).await;
        assert!(
            !handle.notes().iter().any(|note| note.contains("S3CR3T")),
            "{:?}",
            handle.notes()
        );
    }

    /// A header a script gave that is no header fails closed, with a page when
    /// the generation has one and a closed connection when it has none
    /// (`phase 5 M3 design 9.2`).
    #[tokio::test]
    async fn request_script_headers_that_are_not_valid_fail_closed() {
        let cases: Vec<(scripts::Fields, &str)> = vec![
            (
                vec![("bad name".to_string(), b"1".to_vec())],
                "a header name is not valid",
            ),
            (
                vec![("x-a".to_string(), b"x\r\nS3CR3T: 1".to_vec())],
                "a header value is not valid",
            ),
            (
                vec![("x-a".to_string(), vec![b'x', 0, b'y'])],
                "a header value is not valid",
            ),
        ];
        for (headers, why) in cases {
            let guarded = guarded_origin().await;
            let fake = FakeHttp::new();
            let answer = headers.clone();
            fake.answer(move |_| Answered {
                answer: RequestAnswer::Change {
                    url: None,
                    headers: Some(answer.clone()),
                    body: None,
                },
                log: Vec::new(),
                dropped: 0,
            });
            let mut rig = connected(Entry::Sniffed, guarded.addr).await;
            rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
            rig.client
                .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
                .await
                .unwrap();
            let (head, body) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 502"), "{why}: {head}");
            let page = String::from_utf8_lossy(&body);
            assert!(
                page.contains(
                    "An http-request script gave back something that cannot be sent, so the request was not sent."
                ),
                "{why}: {page}"
            );
            let handle = rig.fake.finished(0).await;
            let expected = format!("http-request script `s` failed: {why}");
            assert_eq!(
                handle.outcome(),
                Some(SessionOutcome::Failed(expected.clone()))
            );
            assert_eq!(script_notes(&handle), [expected], "{:?}", handle.notes());
            assert!(
                !handle.notes().iter().any(|note| note.contains("S3CR3T")),
                "{:?}",
                handle.notes()
            );

            // the same without a page: the connection closes
            let guarded = guarded_origin().await;
            let fake = FakeHttp::new();
            let answer = headers.clone();
            fake.answer(move |_| Answered {
                answer: RequestAnswer::Change {
                    url: None,
                    headers: Some(answer.clone()),
                    body: None,
                },
                log: Vec::new(),
                dropped: 0,
            });
            let mut rig = connected(Entry::Sniffed, guarded.addr).await;
            rig.fake.go_pages(Pages {
                error: false,
                reject: true,
            });
            rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
            rig.client
                .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
                .await
                .unwrap();
            assert_eq!(
                rig.client.until_eof().await,
                "",
                "{why}: the connection is closed"
            );
            assert_eq!(rig.fake.dials(), 0, "{why}: nothing was dialled");
            let handle = rig.fake.finished(0).await;
            let expected = format!("http-request script `s` failed: {why}");
            assert_eq!(
                handle.outcome(),
                Some(SessionOutcome::Failed(expected.clone()))
            );
            assert_eq!(script_notes(&handle), [expected], "{:?}", handle.notes());
        }
    }

    /// A `body` a script gives goes out with its own length, and one that does
    /// not agree with the headers fails closed (`phase 5 M3 design 7.5`,
    /// 9.1).
    #[tokio::test]
    async fn request_scripts_change_the_body() {
        let (addr, records) = recording_origin().await;
        let requires_body = "[Script]\ns = type=http-request, pattern=^http://a\\.test/, \
                             script-path=http://127.0.0.1/s.js, requires-body=true";

        // the body alone
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: None,
                body: Some(Bytes::from_static(b"zzzz")),
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(requires_body, &fake));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\r\nabc")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen[0].body, b"zzzz");
        assert_eq!(
            header_value(&seen[0].head, "content-length").as_deref(),
            Some("4")
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-request script `s` changed the body"],
            "{:?}",
            handle.notes()
        );

        // the headers naming its length too
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: Some(vec![
                    ("host".to_string(), b"a.test".to_vec()),
                    ("content-length".to_string(), b"4".to_vec()),
                ]),
                body: Some(Bytes::from_static(b"zzzz")),
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(requires_body, &fake));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\r\nabc")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen[1].body, b"zzzz");

        // a length that does not name it
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: Some(vec![("content-length".to_string(), b"3".to_vec())]),
                body: Some(Bytes::from_static(b"zzzz")),
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(requires_body, &fake));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\r\nabc")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            String::from_utf8_lossy(&body)
                .contains("An http-request script gave back something that cannot be sent"),
            "{}",
            String::from_utf8_lossy(&body)
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-request script `s` failed: Content-Length does not match the body"],
            "{:?}",
            handle.notes()
        );

        // a framing header of its own
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: Some(vec![("transfer-encoding".to_string(), b"chunked".to_vec())]),
                body: None,
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(requires_body, &fake));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\r\nabc")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            String::from_utf8_lossy(&body)
                .contains("An http-request script gave back something that cannot be sent"),
            "{}",
            String::from_utf8_lossy(&body)
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-request script `s` failed: the headers have Transfer-Encoding"],
            "{:?}",
            handle.notes()
        );

        // a body over the hard limit
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: None,
                body: Some(Bytes::from(vec![b'x'; 33_554_433])),
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(requires_body, &fake));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\r\nabc")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            String::from_utf8_lossy(&body)
                .contains("An http-request script gave back something that cannot be sent"),
            "{}",
            String::from_utf8_lossy(&body)
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-request script `s` failed: the body is over 32 MiB"],
            "{:?}",
            handle.notes()
        );

        // a request that named no length and a script that wrote none: rurge
        // adds none either (`phase 5 M3 design 9.1`)
        let fake = FakeHttp::new();
        fake.answer(|input| {
            let mut headers: scripts::Fields = input
                .headers
                .iter()
                .map(|(name, value)| (name.as_str().to_string(), value.as_bytes().to_vec()))
                .collect();
            headers.push(("x-a".to_string(), b"1".to_vec()));
            Answered {
                answer: RequestAnswer::Change {
                    url: None,
                    headers: Some(headers),
                    body: None,
                },
                log: Vec::new(),
                dropped: 0,
            }
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(requires_body, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = records.lock().unwrap().clone();
        let last = seen.last().expect("the request reached the origin");
        assert_eq!(
            header_value(&last.head, "x-a").as_deref(),
            Some("1"),
            "{}",
            last.head
        );
        assert!(
            header_value(&last.head, "content-length").is_none(),
            "a length no one wrote is not added: {}",
            last.head
        );
    }

    /// Without the whole body, the framing headers a script gives must be the
    /// ones it was given (`phase 5 M3 design 9.1`).
    #[tokio::test]
    async fn request_framing_without_the_whole_body_must_not_change() {
        let (addr, records) = recording_origin().await;

        // the same end-to-end headers, and one more
        let fake = FakeHttp::new();
        fake.answer(|input| {
            let mut headers: scripts::Fields = input
                .headers
                .iter()
                .map(|(name, value)| (name.as_str().to_string(), value.as_bytes().to_vec()))
                .collect();
            headers.push(("x-a".to_string(), b"1".to_vec()));
            Answered {
                answer: RequestAnswer::Change {
                    url: None,
                    headers: Some(headers),
                    body: None,
                },
                log: Vec::new(),
                dropped: 0,
            }
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\r\nabc")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let seen = records.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].body, b"abc");
        assert_eq!(header_value(&seen[0].head, "x-a").as_deref(), Some("1"));

        // a length that changed
        for changed in [
            vec![("content-length".to_string(), b"4".to_vec())],
            Vec::new(),
            vec![("transfer-encoding".to_string(), b"chunked".to_vec())],
        ] {
            let guarded = guarded_origin().await;
            let fake = FakeHttp::new();
            let answer = changed.clone();
            fake.answer(move |_| Answered {
                answer: RequestAnswer::Change {
                    url: None,
                    headers: Some(answer.clone()),
                    body: None,
                },
                log: Vec::new(),
                dropped: 0,
            });
            let mut rig = connected(Entry::Sniffed, guarded.addr).await;
            rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
            rig.client
                .send("POST /x HTTP/1.1\r\nHost: a.test\r\nContent-Length: 3\r\n\r\nabc")
                .await
                .unwrap();
            let (head, body) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 502"), "{head}");
            let page = String::from_utf8_lossy(&body);
            assert!(
                page.contains("An http-request script gave back something that cannot be sent"),
                "{page}"
            );
            let expected = if changed.is_empty() || changed[0].0 == "content-length" {
                "Content-Length changed without the whole body"
            } else {
                "the headers have Transfer-Encoding"
            };
            let handle = rig.fake.finished(0).await;
            let expected = format!("http-request script `s` failed: {expected}");
            assert_eq!(
                handle.outcome(),
                Some(SessionOutcome::Failed(expected.clone()))
            );
            assert_eq!(script_notes(&handle), [expected], "{:?}", handle.notes());
        }
    }

    /// A script's `console` output goes into the record before anything else
    /// of the run, at most sixteen lines, each cut on a character's boundary
    /// (`phase 5 M3 design 9.5`).
    #[tokio::test]
    async fn request_script_debug_lines_are_noted_and_bounded() {
        let (addr, _records) = recording_origin().await;
        let mut log = vec!["é".repeat(300_000)];
        for n in 2..=18 {
            log.push(format!("line {n}"));
        }
        let fake = FakeHttp::new();
        let lines = log.clone();
        fake.answer(move |_| Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: None,
                body: None,
            },
            log: lines.clone(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let handle = rig.fake.finished(0).await;
        let notes = script_notes(&handle);
        assert_eq!(notes.len(), 17, "sixteen lines and the count of the rest");
        assert_eq!(
            notes[0],
            format!(
                "http-request script `s`: {} [truncated]",
                "é".repeat(262_144)
            ),
            "the longest start on a character's boundary"
        );
        for (i, n) in (2..=16).enumerate() {
            assert_eq!(notes[i + 1], format!("http-request script `s`: line {n}"));
        }
        assert_eq!(notes[16], "http-request script `s`: … 2 more lines");

        // what a script printed comes before what it said
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::NoEffect("x".to_string()),
            log: vec!["a".to_string(), "b".to_string()],
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-request script `s`: a",
                "http-request script `s`: b",
                "http-request script `s` ended without effect (x)"
            ],
            "{:?}",
            handle.notes()
        );
    }

    /// Lines already truncated upstream to `<= LOG_LINE_MAX + CUT.len()` ending
    /// with `CUT` are not double-truncated by `note_log`, and `Answered::dropped`
    /// is merged with any extra lines beyond `LOG_LINES` (`phase 5 M3 design 9.5`).
    #[tokio::test]
    async fn note_log_keeps_pretruncated_multibyte_lines_and_merges_dropped_count() {
        let (addr, _records) = recording_origin().await;

        // 174_762 * 3 = 524_286 bytes (<= 512 KiB) + 12 bytes (" [truncated]") = 524_298 bytes
        let pretruncated_cjk = format!("{}{}", "中".repeat(174_762), scripts::CUT);
        assert!(pretruncated_cjk.len() > scripts::LOG_LINE_MAX);
        assert!(pretruncated_cjk.len() <= scripts::LOG_LINE_MAX + scripts::CUT.len());

        // 262_144 * 2 = 524_288 bytes (== 512 KiB) + 12 bytes = 524_300 bytes
        let pretruncated_latin = format!("{}{}", "é".repeat(262_144), scripts::CUT);
        assert_eq!(
            pretruncated_latin.len(),
            scripts::LOG_LINE_MAX + scripts::CUT.len()
        );

        // Over LOG_LINE_MAX + CUT.len() even though it ends with CUT: must still be cut
        let oversized_with_suffix =
            format!("{}{}", "a".repeat(scripts::LOG_LINE_MAX + 1), scripts::CUT);
        assert!(oversized_with_suffix.len() > scripts::LOG_LINE_MAX + scripts::CUT.len());

        let mut log = vec![
            pretruncated_cjk.clone(),
            pretruncated_latin.clone(),
            oversized_with_suffix,
        ];
        for n in 4..=18 {
            log.push(format!("line {n}"));
        }

        // 18 lines + dropped=5 -> 16 lines noted + (5 + 2) = 7 more lines
        let fake = FakeHttp::new();
        let lines = log.clone();
        fake.answer(move |_| Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: None,
                body: None,
            },
            log: lines.clone(),
            dropped: 5,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let handle = rig.fake.finished(0).await;
        let notes = script_notes(&handle);
        assert_eq!(notes.len(), 17, "sixteen lines plus merged more-lines note");
        assert_eq!(
            notes[0],
            format!("http-request script `s`: {pretruncated_cjk}"),
            "pre-truncated 3-byte UTF-8 line must not be double-truncated"
        );
        assert_eq!(
            notes[1],
            format!("http-request script `s`: {pretruncated_latin}"),
            "pre-truncated 2-byte UTF-8 line must not be double-truncated"
        );
        assert_eq!(
            notes[2],
            format!(
                "http-request script `s`: {}{}",
                "a".repeat(scripts::LOG_LINE_MAX),
                scripts::CUT
            ),
            "line over LOG_LINE_MAX + CUT.len() must still be truncated"
        );
        assert_eq!(notes[16], "http-request script `s`: … 7 more lines");

        // Response side: exactly 16 lines + dropped=4 -> 16 lines + 4 more lines
        let fake = FakeHttp::new();
        let resp_lines: Vec<String> = (1..=16).map(|n| format!("r{n}")).collect();
        fake.response_answer(move |_| Answered {
            answer: ResponseAnswer::Change {
                trailers: None,
                status: None,
                headers: None,
                body: None,
            },
            log: resp_lines.clone(),
            dropped: 4,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let handle = rig.fake.finished(0).await;
        let notes = script_notes(&handle);
        assert_eq!(notes.len(), 17);
        assert_eq!(notes[16], "http-response script `s`: … 4 more lines");

        // Fewer than 16 lines with dropped > 0 still reports dropped lines
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: None,
                body: None,
            },
            log: vec!["only".to_string()],
            dropped: 3,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-request script `s`: only",
                "http-request script `s`: … 3 more lines",
            ]
        );
    }

    /// A script whose name is no name — the modern form's left side may be a
    /// link with a token in it — is named by no note, and nothing of it is
    /// written (`phase 5 M3 design 12`).
    #[tokio::test]
    async fn request_script_names_that_are_not_names_are_not_noted() {
        let (addr, _records) = recording_origin().await;
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::NoEffect("x".to_string()),
            log: vec!["l".to_string()],
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\nhttps://u:S3CR3T@h.test/x = type=http-request, pattern=^http://a\\.test/, \
             script-path=http://127.0.0.1/s.js",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let calls = fake.calls();
        assert_eq!(
            calls[0].0, "https://u:S3CR3T@h.test/x",
            "the name is the left side"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "an http-request script: l",
                "an http-request script ended without effect (x)"
            ],
            "{:?}",
            handle.notes()
        );
        assert!(
            !handle.notes().iter().any(|note| note.contains("S3CR3T")),
            "{:?}",
            handle.notes()
        );
    }

    /// An HTTP/2 client's request is scripted too (`phase 5 M3 design 7.4`):
    /// its authority is the `host` the script reads, its streams are reset one
    /// by one, and a `host` it sets is what the HTTP/1.1 upstream is told.
    #[tokio::test]
    async fn h2_request_scripts() {
        let (addr, records) = recording_origin().await;
        let rig = rig_h2(addr, Duration::from_secs(5), Duration::from_secs(5)).await;
        let fake = FakeHttp::new();
        fake.answer(|input| {
            let answer = if input.url.ends_with("/abort") {
                RequestAnswer::Abort
            } else if input.url.ends_with("/answer") {
                RequestAnswer::Respond(Reply {
                    trailers: None,
                    status: Some(201),
                    headers: None,
                    body: Some(Bytes::from_static(b"ok")),
                })
            } else if input.url.ends_with("/host") {
                RequestAnswer::Change {
                    url: None,
                    headers: Some(vec![("host".to_string(), b"b.test".to_vec())]),
                    body: None,
                }
            } else {
                RequestAnswer::Change {
                    url: None,
                    headers: None,
                    body: None,
                }
            };
            Answered {
                answer,
                log: Vec::new(),
                dropped: 0,
            }
        });
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        let (mut sender, conn) = h2_client(rig.client).await;
        // the authority of the request target is the `host` it reads
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://a.test/x"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 200);
        let _ = body_of(resp).await;
        let calls = fake.calls();
        assert_eq!(
            header_of(&calls[0].1.headers, "host").as_deref(),
            Some("a.test"),
            "an HTTP/2 request's authority is its host"
        );

        // an abort resets this stream alone
        let error = sender
            .send_request(h2_request(http::Method::GET, "http://a.test/abort"))
            .await
            .expect_err("the stream was reset");
        assert!(h2_reason_of(&error).is_some(), "{error}");
        let handle = rig.fake.finished(1).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "aborted by http-request script `s`".to_string()
            ))
        );

        // a direct answer, on the same connection
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://a.test/answer"))
            .await
            .expect("an answer on the same connection");
        assert_eq!(resp.status(), 201);
        assert_eq!(body_of(resp).await, b"ok");

        // a `host` the script set goes to the HTTP/1.1 upstream
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://a.test/host"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 200);
        let _ = body_of(resp).await;
        let seen = records.lock().unwrap().clone();
        let last = seen.last().expect("the last request reached the origin");
        assert_eq!(
            header_value(&last.head, "host").as_deref(),
            Some("b.test"),
            "{}",
            last.head
        );
        assert_eq!(rig.fake.dials(), 1, "one upstream connection for all");
        drop(sender);
        conn.abort();
        let _ = served_within(rig.served, Duration::from_secs(5)).await;
    }

    /// A response script sees the answer and the request that brought it
    /// (`phase 5 M3 design 8.3`): the URL, the method, the status, the
    /// end-to-end headers of both sides, the body it requires and the record's
    /// id.
    #[tokio::test]
    async fn response_scripts_see_the_response() {
        let addr = origin_answering(
            b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nX-R: 1\r\nConnection: close\r\n\r\nabc"
                .to_vec(),
        )
        .await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-response, pattern=^http://a\\.test/, \
             script-path=http://127.0.0.1/s.js, requires-body=true",
            &fake,
        ));
        rig.client
            .send(
                "GET /x HTTP/1.1\r\n\
                 Host: a.test\r\n\
                 X-E2e: 1\r\n\
                 Proxy-Authorization: Basic S3CR3T\r\n\r\n",
            )
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"abc");
        assert_eq!(header_value(&head, "x-r").as_deref(), Some("1"));
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "the script ran once");
        let (name, input) = &calls[0];
        assert_eq!(name, "s");
        assert_eq!(input.url, "http://a.test/x");
        assert_eq!(input.method, Method::GET);
        assert_eq!(input.status, 200);
        assert_eq!(
            input.body.as_deref(),
            Some(&b"abc"[..]),
            "the body it requires"
        );
        assert_eq!(
            header_of(&input.request_headers, "host").as_deref(),
            Some("a.test")
        );
        assert_eq!(
            header_of(&input.request_headers, "x-e2e").as_deref(),
            Some("1")
        );
        assert!(
            input.request_headers.get("proxy-authorization").is_none(),
            "the client's credentials for its own proxy are no end-to-end header"
        );
        assert_eq!(header_of(&input.headers, "x-r").as_deref(), Some("1"));
        assert_eq!(
            header_of(&input.headers, "content-length").as_deref(),
            Some("3")
        );
        assert!(
            input.headers.get("connection").is_none(),
            "an answer's hop-by-hop header is not the script's"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(input.id, handle.id(), "the record's id");
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert!(script_notes(&handle).is_empty(), "{:?}", handle.notes());
    }

    /// The first `http-response` script whose pattern matches one of the URL's
    /// candidates answers, and only it; one that hits its backtracking limit is
    /// skipped with a note (`phase 5 M3 design 8.1`, the phase 5 / M3a plan's
    /// P6, its first step).
    #[tokio::test]
    async fn only_the_first_matching_response_script_runs() {
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\ns1 = type=http-response, pattern=^http://nothing\\.test/, script-path=http://127.0.0.1/s1.js\n\
             s2 = type=http-response, pattern=^http://target\\.test/, script-path=http://127.0.0.1/s2.js\n\
             s3 = type=http-response, pattern=^http://a\\.test/, script-path=http://127.0.0.1/s3.js",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"abc");
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "one script ran");
        assert_eq!(calls[0].0, "s2", "the one matching the connection's target");

        // a pattern that hits its backtracking limit is skipped
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\ns1 = type=http-response, pattern=(?i)(a|b|ab)*(?=c), script-path=http://127.0.0.1/s1.js\n\
             s2 = type=http-response, pattern=^http://, script-path=http://127.0.0.1/s2.js",
            &fake,
        ));
        let path = format!("/{}", "ab".repeat(40));
        rig.client
            .send(&format!("GET {path} HTTP/1.1\r\nHost: a.test\r\n\r\n"))
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "one script ran");
        assert_eq!(calls[0].0, "s2");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-response script `s1` skipped: the regular expression hit its backtracking limit"
            ],
            "{:?}",
            handle.notes()
        );
    }

    /// A response script compares the URL the request went to
    /// (`phase 5 M3 design 8.1`): the one URL Rewrite left, and the one an
    /// `http-request` script sent it to.
    #[tokio::test]
    async fn response_scripts_match_the_url_the_request_went_to() {
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        // a URL Rewrite `header` sent it to `c.test`
        let (rules, _counters) = rewrite_of(
            "[URL Rewrite]\n^http://a\\.test/ http://c.test/ header",
            roots_of("rurge test rewrite CA"),
        );
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(
            "[Script]\nsa = type=http-response, pattern=^http://a\\.test/, script-path=http://127.0.0.1/sa.js\n\
             sc = type=http-response, pattern=^http://c\\.test/, script-path=http://127.0.0.1/sc.js",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "one script ran");
        assert_eq!(calls[0].0, "sc");
        assert_eq!(calls[0].1.url, "http://c.test/x");

        // an `http-request` script sent it to `c.test/y`
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Change {
                url: Some("http://c.test/y".to_string()),
                headers: None,
                body: None,
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\nq = type=http-request, pattern=^http://a\\.test/, script-path=http://127.0.0.1/q.js\n\
             sc = type=http-response, pattern=^http://c\\.test/, script-path=http://127.0.0.1/sc.js",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "one script ran");
        assert_eq!(calls[0].0, "sc");
        assert_eq!(calls[0].1.url, "http://c.test/y");
    }

    /// The answers no response script runs for (`phase 5 M3 design 8.1`): one
    /// Map Local made, one an `http-request` script answered or aborted, one
    /// rurge's own page, and an upgrade.
    #[tokio::test]
    async fn responses_that_are_not_scripted() {
        let everything =
            "[Script]\ns = type=http-response, pattern=., script-path=http://127.0.0.1/s.js";
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;

        // a request Map Local answers
        let (rules, _counters) = rewrite_of(
            "[Map Local]\n^http://a\\.test/m data-type=text data=\"m\"",
            roots_of("rurge test rewrite CA"),
        );
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(everything, &fake));
        rig.client
            .send("GET /m HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"m");
        assert!(
            fake.response_calls().is_empty(),
            "a Map Local answer runs no script"
        );

        // a request a request script answered
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Respond(Reply {
                trailers: None,
                status: None,
                headers: None,
                body: Some(Bytes::from_static(b"ok")),
            }),
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\nq = type=http-request, pattern=^http://a\\.test/, script-path=http://127.0.0.1/q.js\n\
             s = type=http-response, pattern=., script-path=http://127.0.0.1/s.js",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"ok");
        assert!(
            fake.response_calls().is_empty(),
            "a request script's answer runs no response script"
        );

        // a request a request script aborted
        let fake = FakeHttp::new();
        fake.answer(|_| Answered {
            answer: RequestAnswer::Abort,
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\nq = type=http-request, pattern=^http://a\\.test/, script-path=http://127.0.0.1/q.js\n\
             s = type=http-response, pattern=., script-path=http://127.0.0.1/s.js",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "", "the connection is closed");
        assert!(
            fake.response_calls().is_empty(),
            "an aborted request runs no response script"
        );

        // an upstream that refused the connection: rurge's own 502
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, closing_origin().await).await;
        rig.fake.scripts(scripting(everything, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            fake.response_calls().is_empty(),
            "an answer of rurge's own runs no script"
        );

        // an upgrade: the 101 goes to the tunnel, not to the answer's side
        let (upgrade_addr, _read, _written, _heads) = upgrading_origin(
            b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
        )
        .await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, upgrade_addr).await;
        rig.fake.scripts(scripting(everything, &fake));
        rig.client
            .send(
                "GET /x HTTP/1.1\r\nHost: a.test\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
            )
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        assert!(
            fake.response_calls().is_empty(),
            "an upgrade runs no script"
        );
    }

    /// The request and the answer of one exchange share its record's id, and
    /// the answer's script sees the headers the request left with
    /// (`phase 5 M3 design 8.3`).
    #[tokio::test]
    async fn request_and_response_scripts_share_the_id() {
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        let fake = FakeHttp::new();
        fake.answer(|input| {
            let mut headers: scripts::Fields = input
                .headers
                .iter()
                .map(|(name, value)| (name.as_str().to_string(), value.as_bytes().to_vec()))
                .collect();
            headers.push(("x-a".to_string(), b"1".to_vec()));
            Answered {
                answer: RequestAnswer::Change {
                    url: None,
                    headers: Some(headers),
                    body: None,
                },
                log: Vec::new(),
                dropped: 0,
            }
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\nq = type=http-request, pattern=^http://a\\.test/, script-path=http://127.0.0.1/q.js\n\
             s = type=http-response, pattern=^http://a\\.test/, script-path=http://127.0.0.1/s.js",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, _) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let request = fake.calls();
        let response = fake.response_calls();
        assert_eq!(request.len(), 1, "the request script ran");
        assert_eq!(response.len(), 1, "the response script ran");
        let handle = rig.fake.finished(0).await;
        assert_eq!(request[0].1.id, handle.id());
        assert_eq!(response[0].1.id, handle.id());
        assert_eq!(
            header_of(&response[0].1.request_headers, "x-a").as_deref(),
            Some("1"),
            "the headers the request left with"
        );
    }

    /// A request waits for its answer's script, and a request stopped while it
    /// waits ends, dropping the host's future (`phase 5 M3 design 8.3`, 4.1).
    #[tokio::test]
    async fn responses_wait_for_their_response_script_and_end_when_stopped() {
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        let fake = FakeHttp::new();
        fake.hold();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        fake.response_called(1).await;
        rig.stop();
        tokio::time::timeout(Duration::from_secs(2), rig.fake.finished(0))
            .await
            .expect("the record ended within 2 s");
        rig.served().await;
        assert_eq!(fake.dropped(), 1, "the host's future was dropped");
    }

    /// A response body is buffered for a script only when it requires one
    /// (`phase 5 M3 design 8.2`): an empty body is buffered and still no
    /// `$response.body`.
    #[tokio::test]
    async fn response_bodies_are_buffered_only_when_a_response_script_requires_them() {
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"abc");
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert!(
            calls[0].1.body.is_none(),
            "a script that requires no body is given none"
        );
        let handle = rig.fake.finished(0).await;
        assert!(script_notes(&handle).is_empty(), "{:?}", handle.notes());

        // an empty body: buffered, and no `$response.body`
        let addr =
            origin_answering(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nX-R: 1\r\n\r\n".to_vec())
                .await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-response, pattern=^http://a\\.test/, \
             script-path=http://127.0.0.1/s.js, requires-body=true",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(body.is_empty());
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert!(calls[0].1.body.is_none(), "an empty body is no body");
        let handle = rig.fake.finished(0).await;
        assert!(script_notes(&handle).is_empty(), "{:?}", handle.notes());
    }

    /// A body over a response script's own limit streams through and the
    /// script is skipped with a note (`phase 5 M3 design 8.2`, its first and
    /// second steps).
    #[tokio::test]
    async fn response_bodies_over_the_response_script_limit_stream_through() {
        const SMALL: &str = "[Script]\ns = type=http-response, pattern=^http://a\\.test/, \
                             script-path=http://127.0.0.1/s.js, requires-body=true, max-size=16";
        // the length alone is over it: not a byte is held back
        let addr = origin_answering(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: 17\r\nX-R: 1\r\n\r\n{}",
                "a".repeat(17)
            )
            .into_bytes(),
        )
        .await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(SMALL, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("17"),
            "the answer keeps its frame: {head}"
        );
        assert_eq!(body, "a".repeat(17).as_bytes());
        assert!(
            fake.response_calls().is_empty(),
            "a body over the limit is no body the script reads"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(
            script_notes(&handle),
            ["http-response script `s` skipped: the body is over 16 bytes"],
            "{:?}",
            handle.notes()
        );

        // exactly the limit: it goes to the script
        let addr = origin_answering(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: 16\r\n\r\n{}",
                "a".repeat(16)
            )
            .into_bytes(),
        )
        .await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(SMALL, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        rig.client.response().await;
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert_eq!(calls[0].1.body.as_deref(), Some("a".repeat(16).as_bytes()));

        // a rewrite made the body longer than the script may read
        let addr =
            origin_answering(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\naaa".to_vec()).await;
        let (rules, _counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://a\\.test/ a aaaaaaaa",
            roots_of("rurge test rewrite CA"),
        );
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(SMALL, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            body,
            "a".repeat(24).as_bytes(),
            "the rewrite's body goes out"
        );
        assert!(
            fake.response_calls().is_empty(),
            "the body the rewrite made is over the limit too"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-response script `s` skipped: the body is over 16 bytes"],
            "{:?}",
            handle.notes()
        );
    }

    /// A response script sees the body decoded after Body Rewrite
    /// (`phase 5 M3 design 8.2`, its third and fourth steps).
    #[tokio::test]
    async fn response_scripts_get_the_decoded_body_after_body_rewrite() {
        let gz = gzipped(b"key=value");
        let answer = |body: &[u8]| {
            let mut out = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Encoding: gzip\r\nX-R: 1\r\n\r\n",
                body.len()
            )
            .into_bytes();
            out.extend_from_slice(body);
            out
        };
        // no rewrite: the script reads what the encoding holds, and the answer
        // still goes out compressed
        let addr = origin_answering(answer(&gz)).await;
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-response, pattern=^http://a\\.test/, \
             script-path=http://127.0.0.1/s.js, requires-body=true",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-encoding").as_deref(),
            Some("gzip"),
            "an answer the script left alone keeps its encoding: {head}"
        );
        assert_eq!(body, gz, "the bytes the origin gave");
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert_eq!(calls[0].1.body.as_deref(), Some(&b"key=value"[..]));
        assert_eq!(
            header_of(&calls[0].1.headers, "content-encoding").as_deref(),
            Some("gzip"),
            "the script sees the encoding the origin named"
        );

        // a Body Rewrite decoded it, so the script reads what the rewrite made
        let addr = origin_answering(answer(&gz)).await;
        let (rules, _counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://a\\.test/ value abc",
            roots_of("rurge test rewrite CA"),
        );
        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-response, pattern=^http://a\\.test/, \
             script-path=http://127.0.0.1/s.js, requires-body=true",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"key=abc");
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert_eq!(calls[0].1.body.as_deref(), Some(&b"key=abc"[..]));
        assert!(
            calls[0].1.headers.get("content-encoding").is_none(),
            "a rewrite's body carries no encoding"
        );
    }

    /// A body rurge cannot decode is no body the script reads, and the answer
    /// goes out as it came (`phase 5 M3 design 8.2`, its fourth step).
    #[tokio::test]
    async fn undecodable_response_bodies_skip_the_response_script() {
        let answer = |encoding: &str, body: &[u8]| {
            let mut out = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Encoding: {encoding}\r\n\r\n",
                body.len()
            )
            .into_bytes();
            out.extend_from_slice(body);
            out
        };
        let script = |max: &str| {
            format!(
                "[Script]\ns = type=http-response, pattern=^http://a\\.test/, \
                 script-path=http://127.0.0.1/s.js, requires-body=true{max}"
            )
        };
        // an encoding nobody decodes, a body that is not what it says, and a
        // decoded body over the script's limit
        for (encoding, body, max, expected) in [
            (
                "br",
                b"abc".to_vec(),
                String::new(),
                "http-response script `s` skipped: the body cannot be decoded",
            ),
            (
                "gzip",
                b"abc".to_vec(),
                String::new(),
                "http-response script `s` skipped: the body cannot be decoded",
            ),
            (
                "gzip",
                gzipped(&[b'a'; 100]),
                ", max-size=16".to_string(),
                "http-response script `s` skipped: the body is over 16 bytes",
            ),
        ] {
            let addr = origin_answering(answer(encoding, &body)).await;
            let fake = FakeHttp::new();
            let mut rig = connected(Entry::Sniffed, addr).await;
            rig.fake.scripts(scripting(&script(&max), &fake));
            rig.client
                .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
                .await
                .unwrap();
            let (head, sent) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            assert_eq!(sent, body, "the answer goes out as it came");
            assert!(
                fake.response_calls().is_empty(),
                "{encoding} with {max} runs no script"
            );
            let handle = rig.fake.finished(0).await;
            assert_eq!(script_notes(&handle), [expected], "{:?}", handle.notes());
        }
    }

    /// A body that is not UTF-8 reaches a response script in binary mode only
    /// (`phase 5 M3 design 9.4`).
    #[tokio::test]
    async fn response_bodies_that_are_not_utf8_reach_response_scripts_only_in_binary_mode() {
        let binary = [0xffu8, 0xfe, 0x00];
        let mut answer = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n".to_vec();
        answer.extend_from_slice(&binary);
        let addr = origin_answering(answer).await;
        let text = "[Script]\ns = type=http-response, pattern=^http://a\\.test/, \
                    script-path=http://127.0.0.1/s.js, requires-body=true";
        let fake = FakeHttp::new();
        fake.response_answer(|_| Answered {
            answer: ResponseAnswer::Change {
                trailers: None,
                status: None,
                headers: None,
                body: Some(Bytes::from_static(b"other")),
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(text, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, sent) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("3"),
            "{head}"
        );
        assert_eq!(
            sent, binary,
            "the body it gave back is not applied: the body was not buffered"
        );
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert!(
            calls[0].1.body.is_none(),
            "a text-mode script is given no body it cannot read"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-response script `s`: the body is not UTF-8, so it was not given to the script",
                "http-response script `s`: the body it gave back was not applied, because the body was not buffered for it"
            ],
            "{:?}",
            handle.notes()
        );

        let fake = FakeHttp::new();
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-response, pattern=^http://a\\.test/, \
             script-path=http://127.0.0.1/s.js, requires-body=true, binary-body-mode=true",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        rig.client.response().await;
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "the script ran");
        assert_eq!(calls[0].1.body.as_deref(), Some(&binary[..]));
        let handle = rig.fake.finished(0).await;
        assert!(script_notes(&handle).is_empty(), "{:?}", handle.notes());
    }

    /// An answer that cannot carry a body runs its script anyway, with no
    /// body (`phase 5 M3 design 8.2`, its fifth step).
    #[tokio::test]
    async fn bodyless_responses_run_response_scripts_without_a_body() {
        let script = "[Script]\ns = type=http-response, pattern=^http://a\\.test/, \
                      script-path=http://127.0.0.1/s.js, requires-body=true";
        // a `HEAD` names the body it does not send
        let addr =
            origin_answering(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nX-R: 1\r\n\r\n".to_vec())
                .await;
        let fake = FakeHttp::new();
        fake.response_answer(|_| Answered {
            answer: ResponseAnswer::Change {
                trailers: None,
                status: None,
                headers: None,
                body: Some(Bytes::from_static(b"zzz")),
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(script, &fake));
        rig.client
            .send("HEAD /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let head = rig.client.response_head().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("3"),
            "a HEAD's length stays: {head}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-response script `s`: the body it gave back was dropped, because this response cannot have a body"
            ],
            "{:?}",
            handle.notes()
        );

        // a `204`
        let addr = origin_answering(b"HTTP/1.1 204 No Content\r\nX-R: 1\r\n\r\n".to_vec()).await;
        let fake = FakeHttp::new();
        fake.response_answer(|_| Answered {
            answer: ResponseAnswer::Change {
                trailers: None,
                status: None,
                headers: None,
                body: Some(Bytes::from_static(b"zzz")),
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(script, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 204"), "{head}");
        assert_eq!(header_value(&head, "content-length"), None, "{head}");
        assert!(body.is_empty());
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-response script `s`: the body it gave back was dropped, because this response cannot have a body"
            ],
            "{:?}",
            handle.notes()
        );

        // a `304`
        let addr =
            origin_answering(b"HTTP/1.1 304 Not Modified\r\nETag: \"x\"\r\n\r\n".to_vec()).await;
        let fake = FakeHttp::new();
        fake.response_answer(|_| Answered {
            answer: ResponseAnswer::Change {
                trailers: None,
                status: None,
                headers: None,
                body: Some(Bytes::from_static(b"zzz")),
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(script, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 304"), "{head}");
        assert!(body.is_empty());
        assert_eq!(header_value(&head, "etag").as_deref(), Some("\"x\""));
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-response script `s`: the body it gave back was dropped, because this response cannot have a body"
            ],
            "{:?}",
            handle.notes()
        );

        // every answer's script ran, and none of them had a body
        let calls = fake.response_calls();
        assert_eq!(calls.len(), 1, "the last answer's script ran");
        assert!(calls[0].1.body.is_none(), "a 304 has no body");
    }

    /// A fake whose answer's script gives `answer`.
    fn answering(answer: ResponseAnswer) -> Arc<FakeHttp> {
        let fake = FakeHttp::new();
        fake.response_answer(move |_| Answered {
            answer: answer.clone(),
            log: Vec::new(),
            dropped: 0,
        });
        fake
    }

    /// The headers a script was given, as it would give them back.
    fn given_headers(input: &ResponseInput) -> scripts::Fields {
        input
            .headers
            .iter()
            .map(|(name, value)| (name.as_str().to_string(), value.as_bytes().to_vec()))
            .collect()
    }

    /// A script that ends without effect leaves the answer as it was
    /// (`phase 5 M3 design 8.4`).
    #[tokio::test]
    async fn response_scripts_without_effect_leave_the_response_alone() {
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        let fake = answering(ResponseAnswer::NoEffect("the script timed out".to_string()));
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"abc");
        assert_eq!(header_value(&head, "x-r").as_deref(), Some("1"));
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(
            script_notes(&handle),
            ["http-response script `s` ended without effect (the script timed out)"],
            "{:?}",
            handle.notes()
        );
    }

    /// A script that aborts ends the request without the answer
    /// (`phase 5 M3 design 8.4`), and so does one that gives back a body
    /// without `requires-body`.
    #[tokio::test]
    async fn aborting_response_scripts_end_without_the_response() {
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        let fake = answering(ResponseAnswer::Abort);
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "", "the connection is closed");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "aborted by http-response script `s`".to_string()
            ))
        );
        assert_eq!(
            script_notes(&handle),
            ["aborted by http-response script `s`"],
            "{:?}",
            handle.notes()
        );

        // a body without `requires-body` aborts the connection
        let fake = answering(ResponseAnswer::Change {
            trailers: None,
            status: None,
            headers: None,
            body: Some(Bytes::from_static(b"zzz")),
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        assert_eq!(rig.client.until_eof().await, "", "the connection is closed");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "aborted: http-response script `s` gave back a body without requires-body"
                    .to_string()
            ))
        );
        assert_eq!(
            script_notes(&handle),
            ["aborted: http-response script `s` gave back a body without requires-body"],
            "{:?}",
            handle.notes()
        );
    }

    /// A script changes the answer's status (`phase 5 M3 design 8.4`, the
    /// phase 5 / M3a plan's P6, its sixth step): a status outside `200` to
    /// `599` fails closed, and `204` or `304` carries no body.
    #[tokio::test]
    async fn response_scripts_change_the_status() {
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        // a status of the answer's
        let fake = answering(ResponseAnswer::Change {
            trailers: None,
            status: Some(404),
            headers: None,
            body: None,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 404"), "{head}");
        assert_eq!(body, b"abc");
        let handle = rig.fake.finished(0).await;
        assert_eq!(handle.status(), Some(404), "the record's status");
        assert_eq!(handle.outcome(), Some(SessionOutcome::Completed));
        assert_eq!(
            script_notes(&handle),
            ["http-response script `s` changed the status"],
            "{:?}",
            handle.notes()
        );

        // a status that is none, and one that is no end of an answer
        for status in [99u16, 600, 101, 150] {
            let addr = origin_answering(ABC_ANSWER.to_vec()).await;
            let fake = answering(ResponseAnswer::Change {
                trailers: None,
                status: Some(status),
                headers: None,
                body: None,
            });
            let mut rig = connected(Entry::Sniffed, addr).await;
            rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
            rig.client
                .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
                .await
                .unwrap();
            let (head, body) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 502"), "{status}: {head}");
            assert!(
                String::from_utf8_lossy(&body)
                    .contains("An http-response script gave back something that cannot be sent"),
                "{status}: {}",
                String::from_utf8_lossy(&body)
            );
            let handle = rig.fake.finished(0).await;
            assert_eq!(
                handle.outcome(),
                Some(SessionOutcome::Failed(
                    "http-response script `s` failed: the status is not between 200 and 599"
                        .to_string()
                ))
            );
            assert_eq!(
                script_notes(&handle),
                ["http-response script `s` failed: the status is not between 200 and 599"],
                "{status}: {:?}",
                handle.notes()
            );
        }

        // `204` drops the body and its frame, and the connection goes on
        let fake = answering(ResponseAnswer::Change {
            trailers: None,
            status: Some(204),
            headers: None,
            body: None,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 204"), "{head}");
        assert_eq!(header_value(&head, "content-length"), None, "{head}");
        assert!(body.is_empty());
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (next, _) = rig.client.response().await;
        assert!(next.starts_with("HTTP/1.1 204"), "{next}");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-response script `s`: the body was dropped, because the status is now 204",
                "http-response script `s` changed the status"
            ],
            "{:?}",
            handle.notes()
        );

        // a `204` the script makes a `200`: the answer ends where it starts
        let addr = origin_answering(b"HTTP/1.1 204 No Content\r\nX-R: 1\r\n\r\n".to_vec()).await;
        let fake = answering(ResponseAnswer::Change {
            trailers: None,
            status: Some(200),
            headers: None,
            body: None,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("0"),
            "a client reads an answer with no length until the connection closes: {head}"
        );
        assert!(body.is_empty());
    }

    /// A script replaces the answer's headers (`phase 5 M3 design 8.4`):
    /// end-to-end ones go as it wrote them, and a name or value that cannot be
    /// one fails closed with a note that names neither.
    #[tokio::test]
    async fn response_scripts_replace_the_headers() {
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        let fake = answering(ResponseAnswer::Change {
            trailers: None,
            status: None,
            headers: Some(vec![
                ("x-a".to_string(), b"1".to_vec()),
                ("X-A".to_string(), b"2".to_vec()),
                ("content-length".to_string(), b"3".to_vec()),
                ("keep-alive".to_string(), b"timeout=1".to_vec()),
            ]),
            body: None,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_lines(&head, "x-a"),
            ["1", "2"],
            "the same name twice, in its order: {head}"
        );
        assert_eq!(header_value(&head, "x-r"), None, "the script's set: {head}");
        assert_eq!(
            header_value(&head, "keep-alive"),
            None,
            "a hop-by-hop header is not a script's: {head}"
        );
        assert_eq!(body, b"abc");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-response script `s` changed the headers"],
            "{:?}",
            handle.notes()
        );

        // a name and a value that cannot be one
        for (given, why) in [
            ("bad name", "a header name is not valid"),
            ("x\r\nMARKER: 1", "a header value is not valid"),
        ] {
            let addr = origin_answering(ABC_ANSWER.to_vec()).await;
            let field = if why.contains("name") {
                (given.to_string(), b"1".to_vec())
            } else {
                ("x-a".to_string(), given.as_bytes().to_vec())
            };
            let fake = answering(ResponseAnswer::Change {
                trailers: None,
                status: None,
                headers: Some(vec![field]),
                body: None,
            });
            let mut rig = connected(Entry::Sniffed, addr).await;
            rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
            rig.client
                .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
                .await
                .unwrap();
            let (head, _) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 502"), "{why}: {head}");
            let handle = rig.fake.finished(0).await;
            let notes = script_notes(&handle);
            assert_eq!(
                notes,
                [format!("http-response script `s` failed: {why}")],
                "{notes:?}"
            );
            assert!(
                !handle.notes().join(" ").contains("MARKER"),
                "a value never reaches a note: {:?}",
                handle.notes()
            );
        }
    }

    /// A script changes the answer's body (`phase 5 M3 design 8.4`, 9.1):
    /// rurge frames what goes out, and the encoding a decoded body was read
    /// under goes with it.
    #[tokio::test]
    async fn response_scripts_change_the_body() {
        let requires_body = "[Script]\ns = type=http-response, pattern=^http://a\\.test/, \
                             script-path=http://127.0.0.1/s.js, requires-body=true";
        // a body the script made longer
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        let fake = answering(ResponseAnswer::Change {
            trailers: None,
            status: None,
            headers: None,
            body: Some(Bytes::from_static(b"zzzz")),
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(requires_body, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("4"),
            "{head}"
        );
        assert_eq!(body, b"zzzz");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-response script `s` changed the body"],
            "{:?}",
            handle.notes()
        );

        // a decoded body, and the headers it came under: the frame and the
        // encoding are rurge's
        let gz = gzipped(b"key=value");
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Encoding: gzip\r\n\r\n",
            gz.len()
        )
        .into_bytes();
        answer.extend_from_slice(&gz);
        let addr = origin_answering(answer).await;
        let fake = FakeHttp::new();
        fake.response_answer(|input| Answered {
            answer: ResponseAnswer::Change {
                trailers: None,
                status: None,
                headers: Some(given_headers(input)),
                body: Some(Bytes::from_static(b"plain")),
            },
            log: Vec::new(),
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(requires_body, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"plain");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("5"),
            "{head}"
        );
        assert_eq!(
            header_value(&head, "content-encoding"),
            None,
            "the body it gave is not the encoded one: {head}"
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-response script `s`: the framing headers it gave back were replaced",
                "http-response script `s` changed the headers, body"
            ],
            "{:?}",
            handle.notes()
        );

        // a `transfer-encoding` it wrote goes, and rurge's length takes its
        // place
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        let fake = answering(ResponseAnswer::Change {
            trailers: None,
            status: None,
            headers: Some(vec![("transfer-encoding".to_string(), b"chunked".to_vec())]),
            body: Some(Bytes::from_static(b"zzzz")),
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(requires_body, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(body, b"zzzz");
        assert_eq!(
            header_value(&head, "content-length").as_deref(),
            Some("4"),
            "{head}"
        );
        assert_eq!(header_value(&head, "transfer-encoding"), None, "{head}");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-response script `s`: the framing headers it gave back were replaced",
                "http-response script `s` changed the headers, body"
            ],
            "{:?}",
            handle.notes()
        );

        // a body over the hard limit
        let fake = answering(ResponseAnswer::Change {
            trailers: None,
            status: None,
            headers: None,
            body: Some(Bytes::from(vec![b'x'; 33_554_433])),
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(requires_body, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(
            String::from_utf8_lossy(&body)
                .contains("An http-response script gave back something that cannot be sent"),
            "{}",
            String::from_utf8_lossy(&body)
        );
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            ["http-response script `s` failed: the body is over 32 MiB"],
            "{:?}",
            handle.notes()
        );
    }

    /// A script that read no body cannot change how it is framed
    /// (`phase 5 M3 design 9.1`).
    #[tokio::test]
    async fn response_framing_without_the_whole_body_must_not_change() {
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        // the headers it was given, and one more
        let fake = FakeHttp::new();
        fake.response_answer(|input| {
            let mut headers = given_headers(input);
            headers.push(("x-a".to_string(), b"1".to_vec()));
            Answered {
                answer: ResponseAnswer::Change {
                    trailers: None,
                    status: None,
                    headers: Some(headers),
                    body: None,
                },
                log: Vec::new(),
                dropped: 0,
            }
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(header_value(&head, "x-a").as_deref(), Some("1"));
        assert_eq!(body, b"abc");

        // a length that is not the answer's, none at all, and a chunked frame
        for (field, why) in [
            (
                Some(("content-length", "4")),
                "Content-Length changed without the whole body",
            ),
            (None, "Content-Length changed without the whole body"),
            (
                Some(("transfer-encoding", "chunked")),
                "the headers have Transfer-Encoding",
            ),
        ] {
            let addr = origin_answering(ABC_ANSWER.to_vec()).await;
            let fake = FakeHttp::new();
            fake.response_answer(move |input| {
                let mut headers = given_headers(input);
                headers.retain(|(name, _)| name != "content-length");
                if let Some((name, value)) = field {
                    headers.push((name.to_string(), value.as_bytes().to_vec()));
                }
                Answered {
                    answer: ResponseAnswer::Change {
                        trailers: None,
                        status: None,
                        headers: Some(headers),
                        body: None,
                    },
                    log: Vec::new(),
                    dropped: 0,
                }
            });
            let mut rig = connected(Entry::Sniffed, addr).await;
            rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
            rig.client
                .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
                .await
                .unwrap();
            let (head, _) = rig.client.response().await;
            assert!(head.starts_with("HTTP/1.1 502"), "{why}: {head}");
            let handle = rig.fake.finished(0).await;
            assert_eq!(
                script_notes(&handle),
                [format!("http-response script `s` failed: {why}")],
                "{:?}",
                handle.notes()
            );
        }
    }

    /// What a script printed comes before what it said, once the script is
    /// named as the record's note may name it (`phase 5 M3 design 9.5`, 12).
    #[tokio::test]
    async fn response_script_debug_lines_and_unnamed_scripts_are_noted() {
        let addr = origin_answering(ABC_ANSWER.to_vec()).await;
        let fake = FakeHttp::new();
        fake.response_answer(|_| Answered {
            answer: ResponseAnswer::NoEffect("x".to_string()),
            log: vec!["a".to_string(), "b".to_string()],
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(RESPONSE_SCRIPT, &fake));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        rig.client.response().await;
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-response script `s`: a",
                "http-response script `s`: b",
                "http-response script `s` ended without effect (x)"
            ],
            "{:?}",
            handle.notes()
        );

        // a name that is no name is never written down
        let fake = FakeHttp::new();
        fake.response_answer(|_| Answered {
            answer: ResponseAnswer::NoEffect("x".to_string()),
            log: vec!["l".to_string()],
            dropped: 0,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        rig.fake.scripts(scripting(
            "[Script]\nhttps://u:S3CR3T@h.test/x = type=http-response, pattern=^http://a\\.test/, \
             script-path=http://127.0.0.1/s.js",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .await
            .unwrap();
        rig.client.response().await;
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "an http-response script: l",
                "an http-response script ended without effect (x)"
            ],
            "{:?}",
            handle.notes()
        );
        assert!(
            !handle.notes().join(" ").contains("S3CR3T"),
            "{:?}",
            handle.notes()
        );
    }

    #[tokio::test]
    async fn streaming_h2_trailers_are_captured_after_a_fixed_length_http1_answer() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = h2_origin(&fixture, OriginScript::Trailers).await;
        let mut rig = rig_tls(origin_tls_h2(fixture.roots(), "target.test"), origin.addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.client
            .send("GET /one HTTP/1.1\r\nHost: target.test\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert_eq!(header_value(&head, "content-length").as_deref(), Some("4"));
        assert_eq!(body, b"/one");
        let entry = one_entry(&store).await;
        let fields = entry.response.as_ref().unwrap().trailers.as_ref().unwrap();
        assert_eq!(fields["x-t"], "1");
        assert_eq!(entry.response_body.size, 4);
        assert_eq!(
            rig.fake.finished(0).await.outcome(),
            Some(SessionOutcome::Completed)
        );
    }

    #[tokio::test]
    async fn empty_chunked_response_trailers_are_edited_and_captured_on_http1() {
        let addr = origin_answering(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTrailer: x-t\r\n\r\n0\r\nx-t: 1\r\n\r\n"
                .to_vec(),
        )
        .await;
        let fake = answering(ResponseAnswer::Change {
            status: None,
            headers: None,
            trailers: Some(vec![
                ("x-done".to_string(), b"yes".to_vec()),
                ("content-type".to_string(), b"forbidden".to_vec()),
            ]),
            body: None,
        });
        let mut rig = connected(Entry::Sniffed, addr).await;
        let store = capturing(&rig.fake, crate::capture::Limits::default());
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-response, pattern=., script-path=http://127.0.0.1/s.js, requires-body=true",
            &fake,
        ));
        rig.client
            .send("GET /x HTTP/1.1\r\nHost: a.test\r\nTE: trailers\r\n\r\n")
            .await
            .unwrap();
        let (head, body) = rig.client.response().await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert_eq!(header_value(&head, "content-length").as_deref(), Some("0"));
        assert_eq!(header_value(&head, "x-done"), None);
        assert!(body.is_empty());
        let inputs = fake.response_calls();
        assert!(inputs[0].1.body.is_none());
        assert_eq!(inputs[0].1.trailers.as_ref().unwrap()["x-t"], "1");
        let entry = one_entry(&store).await;
        assert_eq!(entry.response_body.size, 0);
        let fields = entry.response.as_ref().unwrap().trailers.as_ref().unwrap();
        assert_eq!(fields.len(), 1);
        assert_eq!(fields["x-done"], "yes");
    }

    #[tokio::test]
    async fn h2_response_scripts_preserve_replace_and_clear_trailers() {
        let fixture = TlsFixture::new(&["target.test"]);
        let origin = h2_origin(&fixture, OriginScript::Trailers).await;
        let rig = rig_tls_h2(origin_tls_h2(fixture.roots(), "target.test"), origin.addr).await;
        let fake = FakeHttp::new();
        fake.response_answer(|input| {
            let pass = input.url.ends_with("/stream");
            if pass {
                assert!(input.body.is_none() && input.trailers.is_none());
            } else {
                assert_eq!(input.trailers.as_ref().unwrap()["x-t"], "1");
            }
            let trailers = if input.url.ends_with("/keep") {
                None
            } else if input.url.ends_with("/clear") {
                Some(Vec::new())
            } else {
                Some(vec![
                    ("grpc-status".to_string(), b"0".to_vec()),
                    ("x-end".to_string(), b"a".to_vec()),
                    ("X-End".to_string(), b"b".to_vec()),
                    ("Set-Cookie".to_string(), b"S3CR3T".to_vec()),
                ])
            };
            Answered {
                answer: ResponseAnswer::Change {
                    status: input.url.ends_with("/drop").then_some(204),
                    headers: None,
                    trailers,
                    body: (!pass).then(|| Bytes::from_static(b"patched")),
                },
                log: Vec::new(),
                dropped: 0,
            }
        });
        rig.fake.scripts(scripting(
            "[Script]\nstream = type=http-response, pattern=/stream$, script-path=http://127.0.0.1/s.js\n\
             edit = type=http-response, pattern=/(keep|replace|clear|drop)$, script-path=http://127.0.0.1/s.js, requires-body=true",
            &fake,
        ));
        let (mut sender, conn) = h2_client(rig.client.stream).await;
        for (i, path) in ["keep", "replace", "clear", "stream", "drop"]
            .iter()
            .enumerate()
        {
            let url = format!("https://target.test/{path}");
            let resp = sender
                .send_request(h2_request(http::Method::GET, &url))
                .await
                .unwrap();
            assert_eq!(resp.status(), if *path == "drop" { 204 } else { 200 });
            assert!(!resp.headers().contains_key("x-end"));
            let (data, trailers) = body_and_trailers(resp).await;
            let handle = rig.fake.finished(i).await;
            assert!(!handle.notes().join(" ").contains("S3CR3T"));
            match *path {
                "stream" => {
                    assert_eq!(data, b"/stream");
                    assert_eq!(trailers.unwrap()["x-t"], "1");
                    assert!(
                        handle
                            .notes()
                            .iter()
                            .any(|s| s.contains("trailers ignored without requires-body"))
                    );
                }
                "drop" => assert!(data.is_empty() && trailers.is_none()),
                "clear" => {
                    assert_eq!(data, b"patched");
                    assert!(trailers.is_none());
                }
                "keep" => {
                    assert_eq!(data, b"patched");
                    assert_eq!(trailers.unwrap()["x-t"], "1");
                }
                _ => {
                    assert_eq!(data, b"patched");
                    let fields = trailers.unwrap();
                    assert_eq!(fields.len(), 3);
                    assert_eq!(fields["grpc-status"], "0");
                    let values: Vec<_> = fields
                        .get_all("x-end")
                        .iter()
                        .map(|v| v.as_bytes())
                        .collect();
                    assert_eq!(values, [b"a", b"b"]);
                }
            }
        }
        drop(sender);
        conn.abort();
        served_within(rig.served, Duration::from_secs(5)).await;
    }

    #[tokio::test]
    async fn h2_direct_replies_send_trailers_even_without_data() {
        let guarded = guarded_origin().await;
        let rig = rig_h2(guarded.addr, Duration::from_secs(5), Duration::from_secs(5)).await;
        let fake = FakeHttp::new();
        fake.answer(|input| Answered {
            answer: RequestAnswer::Respond(Reply {
                status: input.url.ends_with("/empty").then_some(204),
                headers: None,
                trailers: Some(vec![("grpc-status".to_string(), b"0".to_vec())]),
                body: input
                    .url
                    .ends_with("/body")
                    .then(|| Bytes::from_static(b"ok")),
            }),
            log: Vec::new(),
            dropped: 0,
        });
        rig.fake.scripts(scripting(REQUEST_SCRIPT, &fake));
        let (mut sender, conn) = h2_client(rig.client).await;
        for (method, path, expect_fields) in [
            (http::Method::GET, "body", true),
            (http::Method::GET, "trailers", true),
            (http::Method::GET, "empty", false),
            (http::Method::HEAD, "body", false),
        ] {
            let expect_data = path == "body" && method == http::Method::GET;
            let url = format!("http://a.test/{path}");
            let resp = sender.send_request(h2_request(method, &url)).await.unwrap();
            assert_eq!(resp.status(), if path == "empty" { 204 } else { 200 });
            let (data, trailers) = body_and_trailers(resp).await;
            assert_eq!(data, if expect_data { &b"ok"[..] } else { &[] });
            if expect_fields {
                assert_eq!(trailers.unwrap()["grpc-status"], "0");
            } else {
                assert!(trailers.is_none());
            }
        }
        assert_eq!(guarded.accepted.load(Ordering::Relaxed), 0);
        drop(sender);
        conn.abort();
        served_within(rig.served, Duration::from_secs(5)).await;
    }

    /// A response script over HTTP/2 (`phase 5 M3 design 8`, 13): an abort
    /// resets its stream alone, a body it gives goes out, and an answer that
    /// cannot have a body runs its script with none.
    #[tokio::test]
    async fn h2_response_scripts() {
        let (addr, _records) = recording_origin().await;
        let rig = rig_h2(addr, Duration::from_secs(5), Duration::from_secs(5)).await;
        let fake = FakeHttp::new();
        fake.response_answer(|input| {
            let answer = if input.url.ends_with("/abort") {
                ResponseAnswer::Abort
            } else if input.url.ends_with("/body") {
                ResponseAnswer::Change {
                    trailers: None,
                    status: None,
                    headers: None,
                    body: Some(Bytes::from_static(b"zzzz")),
                }
            } else {
                ResponseAnswer::Change {
                    trailers: None,
                    status: None,
                    headers: None,
                    body: None,
                }
            };
            Answered {
                answer,
                log: Vec::new(),
                dropped: 0,
            }
        });
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-response, pattern=., script-path=http://127.0.0.1/s.js, \
             requires-body=true",
            &fake,
        ));
        let (mut sender, conn) = h2_client(rig.client).await;
        // an abort resets this stream alone
        let error = sender
            .send_request(h2_request(http::Method::GET, "http://a.test/abort"))
            .await
            .expect_err("the stream was reset");
        assert!(h2_reason_of(&error).is_some(), "{error}");
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            handle.outcome(),
            Some(SessionOutcome::Failed(
                "aborted by http-response script `s`".to_string()
            ))
        );

        // a body the script gave, on the same connection
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://a.test/body"))
            .await
            .expect("an answer on the same connection");
        assert_eq!(body_of(resp).await, b"zzzz");
        drop(sender);
        conn.abort();
        let _ = served_within(rig.served, Duration::from_secs(5)).await;

        // an answer that cannot have a body runs its script with none, even
        // when a rewrite rule matches it (`phase 5 M3 design 8.2`, its fifth
        // step)
        let addr = origin_answering(b"HTTP/1.1 204 No Content\r\n\r\n".to_vec()).await;
        let (rules, _counters) = rewrite_of(
            "[Body Rewrite]\nhttp-response ^http://a\\.test/empty ^$ x",
            roots_of("rurge test rewrite CA"),
        );
        let rig = rig_h2(addr, Duration::from_secs(5), Duration::from_secs(5)).await;
        let fake = FakeHttp::new();
        fake.response_answer(|_| Answered {
            answer: ResponseAnswer::Change {
                trailers: None,
                status: None,
                headers: None,
                body: Some(Bytes::from_static(b"zzz")),
            },
            log: Vec::new(),
            dropped: 0,
        });
        rig.fake.rewrite(rules);
        rig.fake.scripts(scripting(
            "[Script]\ns = type=http-response, pattern=., script-path=http://127.0.0.1/s.js, \
             requires-body=true",
            &fake,
        ));
        let (mut sender, conn) = h2_client(rig.client).await;
        let resp = sender
            .send_request(h2_request(http::Method::GET, "http://a.test/empty"))
            .await
            .expect("an answer");
        assert_eq!(resp.status(), 204);
        assert!(body_of(resp).await.is_empty());
        let handle = rig.fake.finished(0).await;
        assert_eq!(
            script_notes(&handle),
            [
                "http-response script `s`: the body it gave back was dropped, because this response cannot have a body"
            ],
            "{:?}",
            handle.notes()
        );
        drop(sender);
        conn.abort();
        let _ = served_within(rig.served, Duration::from_secs(5)).await;
    }
}
