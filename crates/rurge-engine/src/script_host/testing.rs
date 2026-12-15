//! What the tests of `$httpClient` and of its `policy-descriptor` share
//! (`phase 5 M4 design 12`): an offline engine, a loopback origin, and the
//! two proxies a descriptor or a rule may name. Everything here stays on the
//! loopback and on port 0.

use crate::shared::EngineShared;
use crate::stack::StackOptions;
use crate::{Engine, Runtime, RuntimeOptions};
use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rurge_config::Reach;
use rurge_config::config::{LoadOptions, from_text};
use rurge_dns::system::StaticSystemDns;
use rurge_net::socket::NoopSocketHook;
use rurge_rules::{GeoUrls, OutboundMode};
use rurge_script::host::ScriptCaller;
use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// An engine of `profile` in `dir`, offline: nothing is fetched and no name
/// leaves the machine.
pub(crate) async fn engine_of(dir: &Path, profile: &str, shared: EngineShared) -> Arc<Engine> {
    let path = dir.join("t.conf");
    std::fs::write(&path, profile).unwrap();
    let loaded = from_text(profile, &path, &LoadOptions::for_tests());
    assert!(
        !loaded.diagnostics.has_errors(),
        "{:?}",
        loaded
            .diagnostics
            .iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
    );
    let stack = StackOptions {
        data_dir: dir.to_path_buf(),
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
    let opts = RuntimeOptions {
        stack,
        outbound_mode: OutboundMode::Rule,
        idle_timeout: Duration::from_secs(60),
        shared,
        request_log_size: 32,
    };
    Engine::new(Runtime::build(loaded.config, opts).await.unwrap())
}

/// A profile of `general`, `proxies`, `groups` and `rules`.
pub(crate) fn profile(general: &str, proxies: &str, groups: &str, rules: &str) -> String {
    format!("[General]\n{general}\n[Proxy]\n{proxies}\n[Proxy Group]\n{groups}\n[Rule]\n{rules}\n")
}

pub(crate) fn caller(name: &str, reach: Reach) -> ScriptCaller {
    ScriptCaller {
        name: name.into(),
        session_id: "s1".into(),
        reach,
        is_notification_event: false,
    }
}

/// What this thread logs, down to DEBUG.
pub(crate) struct LogCapture {
    text: Arc<Mutex<Vec<u8>>>,
    _installed: tracing::subscriber::DefaultGuard,
}

pub(crate) struct Text(Arc<Mutex<Vec<u8>>>);

impl io::Write for Text {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl LogCapture {
    pub(crate) fn start() -> LogCapture {
        let text = Arc::new(Mutex::new(Vec::new()));
        let writer = text.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .without_time()
            .with_target(false)
            .with_writer(move || Text(writer.clone()))
            .finish();
        LogCapture {
            text,
            _installed: tracing::subscriber::set_default(subscriber),
        }
    }

    pub(crate) fn lines(&self) -> Vec<String> {
        String::from_utf8_lossy(&self.text.lock().unwrap())
            .lines()
            .map(|line| line.trim_start().to_string())
            .collect()
    }
}

/// One request an origin saw.
#[derive(Clone, Debug, Default)]
pub(crate) struct Served {
    pub method: String,
    /// origin form, or absolute form when a proxy passed it on untouched
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Served {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(written, _)| written.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

pub(crate) type Reply = Response<BoxBody<Bytes, Infallible>>;

pub(crate) fn reply(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Reply {
    let mut answer = Response::builder().status(status);
    for (name, value) in headers {
        answer = answer.header(*name, *value);
    }
    answer
        .body(Full::new(Bytes::from(body.to_vec())).boxed())
        .expect("an answer")
}

/// `reply` with a trailer section after the body: chunked on HTTP/1.1, a
/// second header block on HTTP/2 (design 7.1). `announce` writes the HTTP/1.1
/// `Trailer` field, which is what lets hyper chunk the answer and send the
/// section at all.
pub(crate) fn reply_with_trailers(
    status: u16,
    headers: &[(&str, &str)],
    body: &[u8],
    trailers: &[(&str, &str)],
    announce: bool,
) -> Reply {
    let mut answer = Response::builder().status(status);
    for (name, value) in headers {
        answer = answer.header(*name, *value);
    }
    let mut section = http::HeaderMap::new();
    for (name, value) in trailers {
        section.insert(
            http::HeaderName::from_bytes(name.as_bytes()).expect("a trailer name"),
            http::HeaderValue::from_str(value).expect("a trailer value"),
        );
    }
    if announce {
        let named: Vec<&str> = trailers.iter().map(|(name, _)| *name).collect();
        answer = answer.header("trailer", named.join(", "));
    }
    // a body of no known length: hyper chunks it and has room for the section
    answer
        .body(
            TrailerBody {
                data: Some(Bytes::from(body.to_vec())),
                trailers: Some(section),
            }
            .boxed(),
        )
        .expect("an answer")
}

/// The body of `reply_with_trailers`: its data, then its trailer section, with
/// no length announced — what makes hyper write the section out.
struct TrailerBody {
    data: Option<Bytes>,
    trailers: Option<http::HeaderMap>,
}

impl hyper::body::Body for TrailerBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Infallible>>> {
        let this = self.get_mut();
        if let Some(data) = this.data.take() {
            return std::task::Poll::Ready(Some(Ok(hyper::body::Frame::data(data))));
        }
        if let Some(trailers) = this.trailers.take() {
            return std::task::Poll::Ready(Some(Ok(hyper::body::Frame::trailers(trailers))));
        }
        std::task::Poll::Ready(None)
    }
}

/// A plain origin on the loopback that answers `handler`.
pub(crate) struct Origin {
    pub addr: SocketAddr,
    pub seen: Arc<Mutex<Vec<Served>>>,
}

pub(crate) async fn origin<F>(handler: F) -> Origin
where
    F: Fn(&Served) -> Reply + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let handler = handler.clone();
            let recorded = recorded.clone();
            tokio::spawn(async move {
                let service = service_fn(move |request: Request<Incoming>| {
                    let handler = handler.clone();
                    let recorded = recorded.clone();
                    async move {
                        let served = note(request, &recorded).await;
                        Ok::<_, Infallible>(handler(&served))
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    Origin { addr, seen }
}

/// A TLS origin on the loopback: HTTP/2 when the client's ALPN says `h2`,
/// HTTP/1.1 otherwise.
pub(crate) struct TlsOrigin {
    pub addr: SocketAddr,
    pub seen: Arc<Mutex<Vec<Served>>>,
}

pub(crate) async fn tls_origin<F>(
    fixture: &Arc<rurge_proto::testing::TlsFixture>,
    alpn: &[&[u8]],
    handler: F,
) -> TlsOrigin
where
    F: Fn(&Served) -> Reply + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let acceptor = fixture.acceptor_with_alpn(false, alpn);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (acceptor, handler, recorded) =
                (acceptor.clone(), handler.clone(), recorded.clone());
            tokio::spawn(async move {
                let Ok(stream) = acceptor.accept(stream).await else {
                    return;
                };
                let alpn = stream
                    .get_ref()
                    .1
                    .alpn_protocol()
                    .map(|protocol| protocol.to_vec())
                    .unwrap_or_default();
                let service = service_fn(move |request: Request<Incoming>| {
                    let handler = handler.clone();
                    let recorded = recorded.clone();
                    async move {
                        let served = note(request, &recorded).await;
                        Ok::<_, Infallible>(handler(&served))
                    }
                });
                let io = TokioIo::new(stream);
                if alpn == b"h2" {
                    let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                        .serve_connection(io, service)
                        .await;
                } else {
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(io, service)
                        .await;
                }
            });
        }
    });
    TlsOrigin { addr, seen }
}

async fn note(request: Request<Incoming>, seen: &Arc<Mutex<Vec<Served>>>) -> Served {
    let method = request.method().as_str().to_string();
    let target = request.uri().to_string();
    let headers = request
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    let body = request
        .into_body()
        .collect()
        .await
        .map(|collected| collected.to_bytes().to_vec())
        .unwrap_or_default();
    let served = Served {
        method,
        target,
        headers,
        body,
    };
    seen.lock().unwrap().push(served.clone());
    served
}

/// A proxy on the loopback of `$httpClient`'s own protocols: an HTTP proxy
/// answering absolute-form requests and `CONNECT`, and a SOCKS5 proxy
/// answering a no-auth `CONNECT`. Both pass the traffic on to the address
/// they were asked for, so a dial through one reaches a real loopback origin.
pub(crate) struct Proxy {
    pub addr: SocketAddr,
    /// what each connection asked for, in order
    pub seen: Arc<Mutex<Vec<String>>>,
}

pub(crate) async fn http_proxy() -> Proxy {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let recorded = recorded.clone();
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                let Some(head) = read_head(&mut client, &mut buffer).await else {
                    return;
                };
                let text = String::from_utf8_lossy(&head).into_owned();
                let Some(request_line) = text.lines().next() else {
                    return;
                };
                let mut parts = request_line.split(' ');
                let (Some(method), Some(target), Some(version)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return;
                };
                recorded.lock().unwrap().push(target.to_string());
                if method.eq_ignore_ascii_case("CONNECT") {
                    let Some(upstream) = connect_to(target).await else {
                        return;
                    };
                    if client
                        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        .await
                        .is_err()
                    {
                        return;
                    }
                    relay(client, upstream).await;
                    return;
                }
                // absolute form: the path alone goes to the origin
                let Ok(url) = url::Url::parse(target) else {
                    return;
                };
                let authority = match url.port() {
                    Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
                    None => url.host_str().unwrap_or_default().to_string(),
                };
                let Some(mut upstream) = connect_to(&authority).await else {
                    return;
                };
                let mut path = url.path().to_string();
                if let Some(query) = url.query() {
                    path.push('?');
                    path.push_str(query);
                }
                let rest = &text[request_line.len()..];
                let rewritten = format!("{method} {path} {version}{rest}");
                if upstream.write_all(rewritten.as_bytes()).await.is_err() {
                    return;
                }
                if buffer.len() > head.len() {
                    let _ = upstream.write_all(&buffer[head.len()..]).await;
                }
                relay(client, upstream).await;
            });
        }
    });
    Proxy { addr, seen }
}

pub(crate) async fn socks5_proxy() -> Proxy {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let recorded = recorded.clone();
            tokio::spawn(async move {
                let mut greeting = [0u8; 2];
                if client.read_exact(&mut greeting).await.is_err() || greeting[0] != 5 {
                    return;
                }
                let mut methods = vec![0u8; greeting[1] as usize];
                if client.read_exact(&mut methods).await.is_err() {
                    return;
                }
                if client.write_all(&[5, 0]).await.is_err() {
                    return;
                }
                let mut request = [0u8; 4];
                if client.read_exact(&mut request).await.is_err() || request[1] != 1 {
                    return;
                }
                let host = match request[3] {
                    1 => {
                        let mut raw = [0u8; 4];
                        if client.read_exact(&mut raw).await.is_err() {
                            return;
                        }
                        std::net::Ipv4Addr::from(raw).to_string()
                    }
                    4 => {
                        let mut raw = [0u8; 16];
                        if client.read_exact(&mut raw).await.is_err() {
                            return;
                        }
                        std::net::Ipv6Addr::from(raw).to_string()
                    }
                    3 => {
                        let mut len = [0u8; 1];
                        if client.read_exact(&mut len).await.is_err() {
                            return;
                        }
                        let mut name = vec![0u8; len[0] as usize];
                        if client.read_exact(&mut name).await.is_err() {
                            return;
                        }
                        String::from_utf8_lossy(&name).into_owned()
                    }
                    _ => return,
                };
                let mut port = [0u8; 2];
                if client.read_exact(&mut port).await.is_err() {
                    return;
                }
                let target = format!("{host}:{}", u16::from_be_bytes(port));
                recorded.lock().unwrap().push(target.clone());
                let Some(upstream) = connect_to(&target).await else {
                    return;
                };
                if client
                    .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
                    .await
                    .is_err()
                {
                    return;
                }
                relay(client, upstream).await;
            });
        }
    });
    Proxy { addr, seen }
}

/// An origin of raw TCP: it answers every request with `body` after
/// `delay`, with or without a `content-length`. A body of no announced length
/// is what a streaming origin sends, and `delay` is what makes a request hang
/// (design 7.2, 7.6).
pub(crate) struct RawOrigin {
    pub addr: SocketAddr,
    pub seen: Arc<Mutex<Vec<String>>>,
}

pub(crate) async fn raw_origin(
    delay: Duration,
    body: &'static [u8],
    with_length: bool,
) -> RawOrigin {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let recorded = recorded.clone();
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                let Some(head) = read_head(&mut stream, &mut buffer).await else {
                    return;
                };
                let text = String::from_utf8_lossy(&head).into_owned();
                if let Some(line) = text.lines().next() {
                    recorded.lock().unwrap().push(line.to_string());
                }
                tokio::time::sleep(delay).await;
                let mut answer = String::from("HTTP/1.1 200 OK\r\n");
                if with_length {
                    answer.push_str(&format!("content-length: {}\r\n", body.len()));
                }
                answer.push_str("\r\n");
                if stream.write_all(answer.as_bytes()).await.is_err() {
                    return;
                }
                let _ = stream.write_all(body).await;
                let _ = stream.flush().await;
                // the client is told the answer is over: a body of no announced
                // length ends with the connection's write half
                let _ = stream.shutdown().await;
                let _ = stream.read(&mut [0u8; 64]).await;
            });
        }
    });
    RawOrigin { addr, seen }
}

async fn connect_to(target: &str) -> Option<TcpStream> {
    let target = target.replace(['[', ']'], "");
    TcpStream::connect(target).await.ok()
}

async fn relay(mut client: TcpStream, mut upstream: TcpStream) {
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

/// Reads from `stream` until `buffer` holds a whole request head, and gives
/// that head back (the body, when it came with it, stays in `buffer` after
/// the head).
async fn read_head(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            return Some(buffer[..at + 4].to_vec());
        }
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}
