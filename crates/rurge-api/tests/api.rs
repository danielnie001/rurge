//! Real engine (MockDns + TestServer + loopback listeners) behind the API,
//! driven with a hyper-util client (M4 design §9).

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::header::{self, HeaderValue};
use hyper::{HeaderMap, Method, Request, StatusCode, Version};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use rurge_api::{ApiContext, BAN_FAILURES, ServerFuture, serve, serve_tls};
use rurge_config::config::{LoadOptions, from_text};
use rurge_config::module::ModuleKind;
use rurge_config::session::ListenerKind;
use rurge_config::{RemoteRef, RemoteRole, SourceInfo};
use rurge_dns::system::StaticSystemDns;
use rurge_dns::testing::MockDns;
use rurge_engine::control::{Control, EnhancedStatus, LogLevel, ReloadReport};
use rurge_engine::modules::ModuleStore;
use rurge_engine::profile::{ProfileSources, SourcesOptions};
use rurge_engine::stack::{StackOptions, resource_client};
use rurge_engine::state::{STATE_FILE, State, StateStore};
use rurge_engine::{
    Engine, EngineShared, ListenerSpec, Running, Runtime, RuntimeOptions, TunCounters,
};
use rurge_net::BoxFuture;
use rurge_net::resource::{ResourceOptions, ResourceSource, cache_file, resource_key};
use rurge_net::testing::{TestServer, seed_cache};
use rurge_proto::testing::TlsFixture;
use rurge_rules::geoip::{ASN_FILE, COUNTRY_FILE};
use rurge_rules::{DbKind, GeoDb, GeoUrls, OutboundMode};
use rustls::pki_types::ServerName;
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;

const KEY: &str = "s3cret";

#[derive(Default)]
struct FakeControl {
    reloads: AtomicUsize,
    stops: AtomicUsize,
    levels: Mutex<Vec<LogLevel>>,
    system_proxy: AtomicBool,
    fail_system_proxy: AtomicBool,
    enhanced: Mutex<EnhancedStatus>,
    fail_enhanced: AtomicBool,
}

impl Control for FakeControl {
    fn reload(&self) -> BoxFuture<'_, ReloadReport> {
        Box::pin(async move {
            self.reloads.fetch_add(1, Ordering::SeqCst);
            ReloadReport {
                ok: true,
                errors: 0,
                warnings: 1,
                listeners_rebound: false,
            }
        })
    }
    fn stop(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.stops.fetch_add(1, Ordering::SeqCst);
        })
    }
    fn set_log_level(&self, level: LogLevel) -> Result<(), String> {
        self.levels.lock().unwrap().push(level);
        Ok(())
    }
    fn set_system_proxy(&self, enabled: bool) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            if self.fail_system_proxy.load(Ordering::SeqCst) {
                return Err("no supported desktop proxy settings were found".to_string());
            }
            self.system_proxy.store(enabled, Ordering::SeqCst);
            Ok(())
        })
    }
    fn system_proxy_enabled(&self) -> bool {
        self.system_proxy.load(Ordering::SeqCst)
    }
    fn set_enhanced_mode(&self, enabled: bool) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            if self.fail_enhanced.load(Ordering::SeqCst) {
                return Err("no virtual adapter could be made (test)".to_string());
            }
            self.enhanced.lock().unwrap().enabled = enabled;
            Ok(())
        })
    }
    fn enhanced_mode(&self) -> EnhancedStatus {
        *self.enhanced.lock().unwrap()
    }
}

struct Api {
    dir: tempfile::TempDir,
    conf: PathBuf,
    state_path: PathBuf,
    engine: Arc<Engine>,
    listeners: Vec<(ListenerSpec, Running)>,
    target: TestServer,
    dns: MockDns,
    control: Arc<FakeControl>,
    store: Arc<StateStore>,
    addr: SocketAddr,
    token: CancellationToken,
}

impl Api {
    /// A second API server over the same engine, which has the downloaded
    /// sources of the profile that the first one never has. Where it listens.
    async fn with_sources(&self, sources: Arc<ProfileSources>) -> SocketAddr {
        let (addr, server) = serve(
            "127.0.0.1:0".parse().unwrap(),
            KEY.to_string(),
            ApiContext {
                engine: self.engine.clone(),
                control: self.control.clone(),
                load_options: load_options(),
                sources: Some(sources),
                modules: None,
            },
            self.token.clone(),
        )
        .await
        .unwrap();
        tokio::spawn(server);
        addr
    }

    /// A second API server over the same engine, for the test that ends it:
    /// its future is handed back, not spawned, and the token that ends it is
    /// its own.
    async fn serve_apart(&self) -> (SocketAddr, ServerFuture, CancellationToken) {
        let token = CancellationToken::new();
        let (addr, server) = serve(
            "127.0.0.1:0".parse().unwrap(),
            KEY.to_string(),
            ApiContext {
                engine: self.engine.clone(),
                control: self.control.clone(),
                load_options: load_options(),
                sources: None,
                modules: None,
            },
            token.clone(),
        )
        .await
        .unwrap();
        (addr, server, token)
    }

    /// A second API server over the same engine, over TLS this time, spawned
    /// and not handed back: it ends with the token that ends everything here.
    async fn serve_tls_apart(&self) -> SocketAddr {
        let (addr, server) = serve_tls(
            "127.0.0.1:0".parse().unwrap(),
            KEY.to_string(),
            ApiContext {
                engine: self.engine.clone(),
                control: self.control.clone(),
                load_options: load_options(),
                sources: None,
                modules: None,
            },
            self.token.clone(),
        )
        .await
        .unwrap();
        tokio::spawn(server);
        addr
    }

    fn http(&self) -> SocketAddr {
        self.listeners
            .iter()
            .find(|(spec, _)| spec.kind == ListenerKind::Http)
            .map(|(_, r)| r.local_addr)
            .expect("http listener")
    }
    fn target_port(&self) -> u16 {
        self.target.url("/").port().unwrap()
    }
    fn target_url(&self) -> String {
        format!("http://target.test:{}/hello", self.target_port())
    }
    fn big_url(&self) -> String {
        format!("http://target.test:{}/big", self.target_port())
    }
}

/// The binary does not declare Tailscale, so dropping it from the test
/// capabilities yields the load-time W0007 warning the tests look for.
fn load_options() -> LoadOptions {
    let mut opts = LoadOptions::for_tests();
    opts.capabilities
        .policy_kinds
        .remove(&rurge_config::PolicyKind::Tailscale);
    opts
}

async fn api() -> Api {
    api_with("").await
}

/// `api` whose engine shares `shared`, for a case that sets or reads one of
/// its fields.
async fn api_sharing(shared: EngineShared) -> Api {
    api_built_with("", "", None, "", |_| {}, shared).await
}

/// `rules` are inserted before `DOMAIN,ads.test,REJECT` / `FINAL,DIRECT`.
async fn api_with(rules: &str) -> Api {
    api_in(rules, "").await
}

/// `api_with` with `extra`, a whole section put after the rules of the
/// profile (the phase 4 / M2a plan's P27): `[MITM]\n…`.
async fn api_with_extra(rules: &str, extra: &str) -> Api {
    api_built(rules, "", None, extra, |_| {}).await
}

/// `groups` go after `Pick`. A proxy would be tested at a loopback port,
/// never at the default `http://bing.com/`; no test here has one tested,
/// and none may count on what that port answers.
async fn api_in(rules: &str, groups: &str) -> Api {
    api_seeded(rules, groups, |_| {}).await
}

/// `api_in`, `seed` having filled the data directory before the engine starts.
async fn api_seeded(rules: &str, groups: &str, seed: impl FnOnce(&Path)) -> Api {
    api_built(rules, groups, None, "", seed).await
}

/// `api_seeded` with a generation that downloads, its two GeoIP databases
/// asked of `geo`. By the time it is built every first download has been
/// tried, and those `geo` cannot give have failed.
async fn api_online(rules: &str, groups: &str, geo: &TestServer, seed: impl FnOnce(&Path)) -> Api {
    api_built(rules, groups, Some(geo), "", seed).await
}

/// `geo` is the server the generation downloads its GeoIP databases from; it
/// does not go to the network without one. `extra` closes the profile, after
/// `[Rule]`: a section the test needs, such as `[MITM]`.
async fn api_built(
    rules: &str,
    groups: &str,
    geo: Option<&TestServer>,
    extra: &str,
    seed: impl FnOnce(&Path),
) -> Api {
    api_built_with(rules, groups, geo, extra, seed, EngineShared::default()).await
}

/// `api_built` with the engine's shared state given instead of a default one.
/// A case whose subject is one of its fields — the limit the capture store
/// carries, for one — has to set that field before the engine is built.
async fn api_built_with(
    rules: &str,
    groups: &str,
    geo: Option<&TestServer>,
    extra: &str,
    seed: impl FnOnce(&Path),
    shared: EngineShared,
) -> Api {
    let dns = MockDns::spawn().await;
    dns.set("target.test", &["127.0.0.1"], &[], 60);
    dns.set("cached.test", &["10.0.0.1"], &[], 300);
    let target = TestServer::spawn().await;
    target.set("/hello", "hi there");
    target.set("/big", "x".repeat(4096));
    let dir = tempfile::tempdir().unwrap();
    seed(dir.path());
    let conf = dir.path().join("t.conf");
    let profile = format!(
        "[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\ndns-server = {}\nipv6 = false\n\
internet-test-url = http://target.test:{}/hello\nproxy-test-url = http://127.0.0.1:9/\n\
[Proxy]\nHK = tailscale, section-name=ts\nBlock = reject-tinygif\n\
Locked = trojan, 1.2.3.4, 443, password=x\n\
[Proxy Group]\nPick = select, HK, DIRECT\n{groups}\n\
[Rule]\n{rules}\nDOMAIN,ads.test,REJECT\nFINAL,DIRECT\n{extra}",
        dns.addr(),
        target.url("/").port().unwrap()
    );
    std::fs::write(&conf, &profile).unwrap();
    // The data directory is the profile's directory here, so that a case that
    // installs or lists modules writes both where it reads: the state and the
    // installed files, and the profile beside them. The store downloads with a
    // client of its own, which sends nothing until something is installed
    // (the phase 5 / M1b plan's P5).
    let modules = ModuleStore::with_client(dir.path().to_path_buf(), resource_client().unwrap());
    let mut opts = load_options();
    opts.modules = Some(modules.clone());
    let loaded = from_text(&profile, &conf, &opts);
    assert!(!loaded.diagnostics.has_errors());
    let runtime = Runtime::build(
        loaded.config,
        RuntimeOptions {
            stack: StackOptions {
                data_dir: dir.path().to_path_buf(),
                no_network: geo.is_none(),
                geo_urls: geo.map_or_else(GeoUrls::default, |server| GeoUrls {
                    country: server.url("/geo/country.mmdb"),
                    asn: server.url("/geo/asn.mmdb"),
                }),
                dns_cache_size: 2000,
                system: Arc::new(StaticSystemDns::default()),
                wait: if geo.is_some() {
                    Duration::from_secs(5)
                } else {
                    Duration::ZERO
                },
                dns_connector: None,
                socket_hook: Arc::new(rurge_net::socket::NoopSocketHook),
                resource_resolve: None,
                dns_override: Default::default(),
            },
            outbound_mode: OutboundMode::Rule,
            idle_timeout: Duration::from_secs(600),
            shared,
            request_log_size: 1000,
        },
    )
    .await
    .unwrap();
    let engine = Engine::new(runtime);
    let state_path = dir.path().join(STATE_FILE);
    let (store, _) = StateStore::open(state_path.clone()).await;
    engine.attach_state(store.clone());
    engine.start_sampler();
    let listeners = engine.bind_listeners().await.unwrap();
    let control = Arc::new(FakeControl::default());
    let token = CancellationToken::new();
    let (addr, fut) = serve(
        "127.0.0.1:0".parse().unwrap(),
        KEY.to_string(),
        ApiContext {
            engine: engine.clone(),
            control: control.clone(),
            load_options: opts,
            sources: None,
            modules: Some(modules),
        },
        token.clone(),
    )
    .await
    .unwrap();
    tokio::spawn(fut);
    Api {
        dir,
        conf,
        state_path,
        engine,
        listeners,
        target,
        dns,
        control,
        store,
        addr,
        token,
    }
}

async fn call_raw(
    addr: SocketAddr,
    method: &str,
    path: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (u16, String, Bytes) {
    call_text(addr, method, path, key, body.map(|v| v.to_string())).await
}

/// `call_raw` with the body as the text it is sent as: for a body that is no
/// JSON.
async fn call_text(
    addr: SocketAddr,
    method: &str,
    path: &str,
    key: Option<&str>,
    body: Option<String>,
) -> (u16, String, Bytes) {
    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    let mut req = Request::builder()
        .method(method)
        .uri(format!("http://{addr}{path}"));
    if let Some(k) = key {
        req = req.header("x-key", k);
    }
    let body = match body {
        Some(text) => {
            req = req.header("content-type", "application/json");
            Full::new(Bytes::from(text))
        }
        None => Full::new(Bytes::new()),
    };
    let resp = client.request(req.body(body).unwrap()).await.unwrap();
    let status = resp.status().as_u16();
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, content_type, bytes)
}

/// `call_raw` with the answer's `Content-Disposition` as well, for the one
/// endpoint whose file name is part of what it gives. It sends a `GET` with no
/// body.
async fn call_download(
    addr: SocketAddr,
    path: &str,
    key: Option<&str>,
) -> (u16, String, String, Bytes) {
    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    let mut req = Request::builder()
        .method("GET")
        .uri(format!("http://{addr}{path}"));
    if let Some(k) = key {
        req = req.header("x-key", k);
    }
    let resp = client
        .request(req.body(Full::new(Bytes::new())).unwrap())
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let header = |name: &str| {
        resp.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    let content_type = header("content-type");
    let disposition = header("content-disposition");
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, content_type, disposition, bytes)
}

/// A `GET` over the API's own TLS, and what the connection it went over says:
/// the status, the body, the certificate the server presented (DER) and the
/// protocol that was negotiated. The whole exchange — the connection, the
/// handshake and the answer — is bounded, as every TLS step of these cases is
/// (phase 4 M2 design 17).
async fn https_get(
    addr: SocketAddr,
    ca_der: &[u8],
    name: ServerName<'static>,
    path: &str,
    key: Option<&str>,
) -> (u16, Vec<u8>, Vec<u8>, Option<Vec<u8>>) {
    let exchange = async {
        let tcp = TcpStream::connect(addr).await.expect("the API's port");
        let config = rurge_http::mitm::api::client_config(ca_der).expect("a client configuration");
        let tls = TlsConnector::from(config)
            .connect(name, tcp)
            .await
            .expect("the API's certificate is trusted");
        let leaf = tls.get_ref().1.peer_certificates().expect("a certificate")[0]
            .as_ref()
            .to_vec();
        let alpn = tls.get_ref().1.alpn_protocol().map(<[u8]>::to_vec);
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tls))
                .await
                .expect("an HTTP/1.1 connection");
        tokio::spawn(connection);
        // origin form and an explicit `Host`: the request line names the path
        // alone, as hyper's `client::conn` writes it
        let mut request = Request::builder()
            .method("GET")
            .uri(path)
            .header("host", addr.to_string());
        if let Some(key) = key {
            request = request.header("x-key", key);
        }
        let response = sender
            .send_request(request.body(Full::new(Bytes::new())).unwrap())
            .await
            .expect("an answer");
        let status = response.status().as_u16();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("the body")
            .to_bytes()
            .to_vec();
        (status, body, leaf, alpn)
    };
    tokio::time::timeout(Duration::from_secs(5), exchange)
        .await
        .expect("the exchange finishes within the bound")
}

/// A plain HTTP/1.1 `GET` sent to `addr`, in one write for the head and the
/// body together (`CLAUDE.md`), and everything that came back until the server
/// closed or the bound was up.
async fn plain_get(addr: SocketAddr, path: &str) -> Vec<u8> {
    let mut tcp = TcpStream::connect(addr).await.expect("the API's port");
    let request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    tcp.write_all(request.as_bytes())
        .await
        .expect("the request");
    let mut got = Vec::new();
    let mut buf = [0u8; 256];
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match tcp.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
    })
    .await;
    got
}

async fn call(
    addr: SocketAddr,
    method: &str,
    path: &str,
    key: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    let (status, _, bytes) = call_raw(addr, method, path, key, body).await;
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, value)
}

async fn get(api: &Api, path: &str) -> (u16, Value) {
    call(api.addr, "GET", path, Some(KEY), None).await
}

async fn post(api: &Api, path: &str, body: Value) -> (u16, Value) {
    call(api.addr, "POST", path, Some(KEY), Some(body)).await
}

/// Plain HTTP GET through the proxy listener; returns (status line, body).
async fn get_via_proxy(proxy: SocketAddr, url: &str) -> (String, Vec<u8>) {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    let host = url
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    s.write_all(
        format!("GET {url} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut buf)).await;
    let text = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = match text.find("\r\n\r\n") {
        Some(pos) => (text[..pos].to_string(), buf[pos + 4..].to_vec()),
        None => (text, Vec::new()),
    };
    (head.lines().next().unwrap_or("").to_string(), body)
}

/// Polls `f` every 50 ms for up to 5 s.
async fn wait_until(mut f: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !f().await {
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition not met in time"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn rejects_missing_or_wrong_key_and_bans_after_five_failures() {
    let api = api().await;
    let (status, body) = call(api.addr, "GET", "/v1/outbound", None, None).await;
    assert_eq!((status, body), (401, json!({ "error": "unauthorized" })));
    // the query form works too
    let (status, body) = call(
        api.addr,
        "GET",
        &format!("/v1/outbound?x-key={KEY}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["mode"], "rule");
    // the no-key attempt above was failure #1; three more make four
    for _ in 0..3 {
        let (status, _) = call(api.addr, "GET", "/v1/outbound", Some("wrong"), None).await;
        assert_eq!(status, 401);
    }
    let (status, _) = call(api.addr, "GET", "/v1/outbound", Some("wrong"), None).await;
    assert_eq!(
        status, 401,
        "the fifth failure still answers 401 (and starts the ban)"
    );
    let (status, body) = get(&api, "/v1/outbound").await;
    assert_eq!(
        (status, body),
        (403, json!({ "error": "banned" })),
        "even the right key is banned now"
    );
}

#[tokio::test]
async fn outbound_mode_and_global_policy_round_trip_and_persist() {
    let api = api().await;
    let (status, body) = get(&api, "/v1/outbound").await;
    assert_eq!((status, body), (200, json!({ "mode": "rule" })));
    let (status, body) = post(&api, "/v1/outbound", json!({ "mode": "proxy" })).await;
    assert_eq!(status, 400, "{body}");
    assert!(body["error"].as_str().unwrap().contains("global policy"));
    let (status, body) = post(&api, "/v1/outbound/global", json!({ "policy": "nope" })).await;
    assert_eq!(status, 400, "{body}");
    let (status, body) = post(&api, "/v1/outbound/global", json!({ "policy": "Pick" })).await;
    assert_eq!((status, body), (200, json!({})));
    let (status, body) = post(&api, "/v1/outbound", json!({ "mode": "proxy" })).await;
    assert_eq!((status, body), (200, json!({})));
    assert_eq!(
        get(&api, "/v1/outbound").await.1,
        json!({ "mode": "proxy" })
    );
    assert_eq!(
        get(&api, "/v1/outbound/global").await.1,
        json!({ "policy": "Pick" })
    );
    let on_disk: State =
        serde_json::from_str(&std::fs::read_to_string(&api.state_path).unwrap()).unwrap();
    assert_eq!(on_disk.outbound_mode.as_deref(), Some("proxy"));
    assert_eq!(on_disk.global_policy.as_deref(), Some("Pick"));
    assert_eq!(api.store.snapshot().await, on_disk);
    // bad inputs
    let (status, body) = post(&api, "/v1/outbound", json!({ "mode": "loud" })).await;
    assert_eq!(status, 400, "{body}");
    let (status, body) = post(&api, "/v1/outbound", json!({ "nope": 1 })).await;
    assert_eq!(status, 400, "{body}");
    assert!(body["error"].is_string());
    let (status, _, bytes) = call_raw(api.addr, "POST", "/v1/outbound", Some(KEY), None).await;
    assert_eq!(status, 400, "{}", String::from_utf8_lossy(&bytes));
}

#[tokio::test]
async fn the_global_policy_cannot_be_cleared_while_in_proxy_mode() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/outbound/global").await,
        (200, json!({ "policy": null }))
    );
    assert_eq!(
        post(&api, "/v1/outbound/global", json!({ "policy": "Pick" }))
            .await
            .0,
        200
    );
    assert_eq!(
        post(&api, "/v1/outbound", json!({ "mode": "proxy" }))
            .await
            .0,
        200
    );
    let (status, body) = post(&api, "/v1/outbound/global", json!({ "policy": " " })).await;
    assert_eq!(status, 400, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("while the outbound mode is proxy"),
        "{body}"
    );
    assert_eq!(
        get(&api, "/v1/outbound/global").await.1,
        json!({ "policy": "Pick" }),
        "unchanged"
    );
    // replacing it is fine, and so is clearing it once the mode moved on
    assert_eq!(
        post(&api, "/v1/outbound/global", json!({ "policy": "DIRECT" }))
            .await
            .0,
        200
    );
    assert_eq!(
        post(&api, "/v1/outbound", json!({ "mode": "rule" }))
            .await
            .0,
        200
    );
    assert_eq!(
        post(&api, "/v1/outbound/global", json!({ "policy": "" })).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/outbound/global").await.1,
        json!({ "policy": null })
    );
}

#[tokio::test]
async fn features_collections_stop_and_unknown_paths() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/features/scripting").await,
        (200, json!({ "enabled": true }))
    );
    assert_eq!(
        post(&api, "/v1/features/scripting", json!({ "enabled": true })).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/features/system_proxy").await,
        (200, json!({ "enabled": false }))
    );
    assert_eq!(
        post(
            &api,
            "/v1/features/system_proxy",
            json!({ "enabled": true })
        )
        .await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/features/system_proxy").await,
        (200, json!({ "enabled": true }))
    );
    assert_eq!(
        get(&api, "/v1/features/scripting").await,
        (200, json!({ "enabled": true })),
        "switching system_proxy leaves scripting as it was"
    );
    assert_eq!(
        post(
            &api,
            "/v1/features/system_proxy",
            json!({ "enabled": false })
        )
        .await,
        (200, json!({}))
    );
    assert!(!api.control.system_proxy.load(Ordering::SeqCst));
    api.control.fail_system_proxy.store(true, Ordering::SeqCst);
    let (status, body) = post(
        &api,
        "/v1/features/system_proxy",
        json!({ "enabled": true }),
    )
    .await;
    assert_eq!(status, 500, "{body}");
    assert_eq!(
        body["error"],
        "no supported desktop proxy settings were found"
    );
    let (status, _) = post(
        &api,
        "/v1/features/system_proxy",
        json!({ "enabled": "yes" }),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(get(&api, "/v1/features/teleport").await.0, 404);
    assert_eq!(
        get(&api, "/v1/modules").await.1,
        json!({ "enabled": [], "available": [], "modules": [] })
    );
    assert_eq!(get(&api, "/v1/scripting").await.1, json!({ "scripts": [] }));
    assert_eq!(get(&api, "/v1/events").await.1, json!({ "events": [] }));
    let (status, body) = get(&api, "/v1/nope").await;
    assert_eq!(
        (status, body),
        (404, json!({ "error": "no such endpoint" }))
    );
    // a wrong method on a registered path is a JSON error too, not axum's
    // default empty-bodied 405
    let (status, body) = call(api.addr, "DELETE", "/v1/outbound", Some(KEY), None).await;
    assert_eq!(
        (status, body),
        (405, json!({ "error": "method not allowed" }))
    );
    // the auth layer wraps the fallback: an unknown path without a key is 401,
    // not 404 (no probing the endpoint list without the key)
    let (status, body) = call(api.addr, "GET", "/v1/nope", None, None).await;
    assert_eq!((status, body), (401, json!({ "error": "unauthorized" })));
    assert_eq!(post(&api, "/v1/stop", json!({})).await, (200, json!({})));
    wait_until(async || api.control.stops.load(Ordering::SeqCst) == 1).await;
}

/// The `rewrite` switch (phase 4 M3 design 8.4, 11): on unless `state.json`
/// said otherwise, switched through the API, and what is switched is written to
/// the second version of that file.
#[tokio::test]
async fn the_rewrite_switch_is_read_switched_and_kept() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/features/rewrite").await,
        (200, json!({ "enabled": true }))
    );
    assert_eq!(
        post(&api, "/v1/features/rewrite", json!({ "enabled": false })).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/features/rewrite").await,
        (200, json!({ "enabled": false }))
    );
    let saved: Value = std::fs::read_to_string(&api.state_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    assert_eq!(saved["version"], 2);
    assert_eq!(saved["features"]["rewrite"], false);
    assert_eq!(
        post(&api, "/v1/features/rewrite", json!({ "enabled": true })).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/features/rewrite").await,
        (200, json!({ "enabled": true }))
    );
}

/// The `capture` switch (phase 4 M4 design 5.1, 7.7): off unless `state.json`
/// said otherwise, switched through the API, and what is switched is written
/// to the second version of that file.
#[tokio::test]
async fn the_capture_switch_is_read_switched_and_kept() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/features/capture").await,
        (200, json!({ "enabled": false }))
    );
    assert_eq!(
        post(&api, "/v1/features/capture", json!({ "enabled": true })).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/features/capture").await,
        (200, json!({ "enabled": true }))
    );
    let saved: Value = std::fs::read_to_string(&api.state_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    assert_eq!(saved["version"], 2);
    assert_eq!(saved["features"]["capture"], true);
    assert_eq!(
        post(&api, "/v1/features/capture", json!({ "enabled": false })).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/features/capture").await,
        (200, json!({ "enabled": false }))
    );
    let saved: Value = std::fs::read_to_string(&api.state_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    assert_eq!(saved["features"]["capture"], false);
}

/// The `scripting` switch (phase 5 M2 design 10.1): on unless `state.json`
/// said otherwise, switched through the API, and what is switched is written
/// to the second version of that file. No script runs in M2a: the switch is
/// read by `GET /v1/features/scripting`, and from M2b by the runner.
#[tokio::test]
async fn the_scripting_switch_is_read_switched_and_kept() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/features/scripting").await,
        (200, json!({ "enabled": true }))
    );
    assert_eq!(
        post(&api, "/v1/features/scripting", json!({ "enabled": false })).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/features/scripting").await,
        (200, json!({ "enabled": false }))
    );
    let saved: Value = std::fs::read_to_string(&api.state_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    assert_eq!(saved["version"], 2);
    assert_eq!(saved["features"]["scripting"], false);
    assert_eq!(
        post(&api, "/v1/features/scripting", json!({ "enabled": true })).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/features/scripting").await,
        (200, json!({ "enabled": true }))
    );
}

/// `GET /v1/scripting` lists the scripts of the generation in use in the order
/// of `[Script]`, after the modules are laid: the module's line first, then the
/// profile's, each with the keys of its type (phase 5 M2 design 10.2).
#[tokio::test]
async fn scripting_lists_the_scripts_in_order() {
    let closed = rurge_net::testing::closed_tcp_port();
    let extra = "[Script]\nnightly = type=cron, cronexp=\"0 2 * * *\", script-path=cron.js, timeout=7, debug=true\n\
resp = type=http-response, pattern=^http://a\\.test/, script-path=gone.js, requires-body=true, max-size=-1\n\
ev = type=event, script-path=http://127.0.0.1:0/e.js\n"
        .to_string()
        .replace("127.0.0.1:0", &format!("127.0.0.1:{closed}"));
    let api = api_built("", "", None, &extra, |dir| {
        std::fs::write(dir.join("cron.js"), "// a test script\n").unwrap();
        std::fs::write(
            dir.join("m.sgmodule"),
            "#!name=m\n[Script]\nfrom-m = type=generic, script-path=cron.js\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(rurge_engine::modules::STATE_FILE),
            r#"{"version": 1, "modules": {"m": {"enabled": true}}}"#,
        )
        .unwrap();
    })
    .await;
    let (status, body) = get(&api, "/v1/scripting").await;
    assert_eq!(status, 200);
    let scripts = body["scripts"]
        .as_array()
        .unwrap_or_else(|| panic!("{body}"));
    let names: Vec<&str> = scripts
        .iter()
        .map(|script| script["name"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(names, ["from-m", "nightly", "resp", "ev"], "{body}");

    let cron = api.dir.path().join("cron.js").display().to_string();
    assert_eq!(
        scripts[1],
        json!({
            "name": "nightly",
            "type": "cron",
            "path": cron,
            "local": true,
            "available": true,
            "cronexp": "0 2 * * *",
            "timeout": 7,
            "debug": true,
            "fromModule": null,
            "runs": {
                "queuedMs": 0,
                "ranMs": 0,
            },
        }),
        "{body}"
    );

    let resp = &scripts[2];
    assert_eq!(resp["type"], "http-response", "{body}");
    assert_eq!(resp["pattern"], "^http://a\\.test/", "{body}");
    assert_eq!(resp["requiresBody"], true, "{body}");
    assert_eq!(resp["maxSize"], -1, "{body}");
    assert_eq!(resp["binaryBodyMode"], false, "{body}");
    assert_eq!(resp["fullHeaderMode"], false, "{body}");
    assert_eq!(resp["available"], false, "{body}");

    let ev = &scripts[3];
    assert_eq!(ev["type"], "event", "{body}");
    assert_eq!(ev["local"], false, "{body}");
    assert_eq!(ev["available"], false, "{body}");
    assert_eq!(ev["eventName"], Value::Null, "{body}");
    let path = ev["path"].as_str().unwrap_or_default();
    assert!(path.starts_with("script "), "{path}");
    assert!(
        path.ends_with(&format!("(http://127.0.0.1:{closed}/…)")),
        "{path}"
    );

    let module = &scripts[0];
    assert_eq!(module["fromModule"], "m", "{body}");
    assert_eq!(module["available"], true, "{body}");
    assert_eq!(module["local"], true, "{body}");
    for script in scripts {
        assert!(script.get("argument").is_none(), "{script}");
        assert_eq!(
            script["runs"],
            json!({ "queuedMs": 0, "ranMs": 0 }),
            "{script}"
        );
    }
}

fn start_api_scripts(api: &Api) {
    api.engine
        .start_scripts(rurge_engine::ScriptOptions {
            data_dir: api.dir.path().to_path_buf(),
            environment: rurge_engine::ScriptEnvironment {
                system: "Windows".to_string(),
                surge_version: "5.7.0".to_string(),
                surge_build: "5007000".to_string(),
                language: "en-US".to_string(),
                device_model: "x86_64".to_string(),
            },
            concurrency: std::num::NonZeroUsize::new(1).unwrap(),
            memory_limit: 16 * 1024 * 1024,
        })
        .unwrap();
}

#[tokio::test]
async fn panels_show_static_content_in_profile_order_and_require_the_api_key() {
    let api = api_with_extra(
        "",
        r##"[Panel]
Z = title="Edge, west", content="Line 1\nLine 2", style=good
Hidden = title=skip #!REQUIREMENT CORE_VERSION>=999
A = title=Second, icon=bolt.horizontal.circle.fill, icon-color="#2880FF"
"##,
    )
    .await;
    let path = "/v1/panels";
    assert_eq!(call(api.addr, "GET", path, None, None).await.0, 401);
    let (code, data) = get(&api, path).await;
    assert_eq!(code, 200, "{data}");
    assert_eq!(
        data,
        json!({"panels":[
            {"name":"Z","title":"Edge, west","content":"Line 1\nLine 2","style":"good","dynamic":false},
            {"name":"A","title":"Second","content":"","icon":"bolt.horizontal.circle.fill","icon-color":"#2880FF","dynamic":false}
        ]})
    );
}

#[tokio::test]
async fn panels_refresh_only_the_named_panel_and_publish_display_fields() {
    let config = r#"[Script]
render = type=generic,script-path=p.js,argument=PRIVATE
[Panel]
North = content=initial,style=info,script-name=render
South = script-name=render
West = title=Static
"#;
    let api = api_built("", "", None, config, |dir| {
        std::fs::write(dir.join("p.js"), r#"
            if ($trigger === "http-api" && typeof $input === "undefined") $done();
            else if ($trigger === "button" && $input.purpose === "panel"
                     && $input.position === "policy-selection" && $script.type === "generic")
                $done({title:$input.panelName,content:$trigger,icon:"wifi","icon-color":"0088ff",extra:$argument});
            else throw Error($argument);
        "#).unwrap();
    }).await;
    start_api_scripts(&api);
    let path = "/v1/panels/refresh";
    let request = json!({"panel_name":"North"});
    assert_eq!(
        call(api.addr, "POST", path, None, Some(request.clone()))
            .await
            .0,
        401
    );
    for (bad, status) in [
        (json!({"panel_name":"PRIVATE"}), 404),
        (json!({"panel_name":"West"}), 400),
        (json!({"panel_name":["PRIVATE"]}), 400),
        (json!({"name":"PRIVATE"}), 400),
    ] {
        let (code, reply) = post(&api, path, bad).await;
        assert_eq!(code, status, "{reply}");
        assert!(!reply.to_string().contains("PRIVATE"));
    }
    let initial = get(&api, "/v1/panels").await.1;
    assert_eq!(initial["panels"][0]["content"], "initial");
    let (status, reply) = post(&api, path, request).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(
        reply,
        json!({"name":"North","dynamic":true,"title":"North","content":"button","icon":"wifi","icon-color":"#0088ff"})
    );
    let data = get(&api, "/v1/panels").await.1;
    assert_eq!(data["panels"][0], reply);
    assert_eq!(data["panels"][1], initial["panels"][1]);
    assert_eq!(
        get(&api, "/v1/scripting").await.1["scripts"][0]["runs"]["done"],
        1
    );
    assert_eq!(
        post(
            &api,
            "/v1/rurge/scripting/run",
            json!({"script_name":"render"})
        )
        .await
        .0,
        200
    );
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn panels_coalesce_due_opens_and_buttons_restart_the_interval() {
    let config = "[Script]\nrender = type=generic,script-path=p.js\n[Panel]\nClock = script-name=render,update-interval=60\n";
    let api = api_built("", "", None, config, |dir| {
        std::fs::write(
            dir.join("p.js"),
            r#"
            if ($input.panelName !== "Clock") throw Error();
            setTimeout(() => $done({title:$trigger,style:"good",icon:"wifi"}), 20);
        "#,
        )
        .unwrap();
    })
    .await;
    start_api_scripts(&api);
    let open = || get(&api, "/v1/panels");
    let (first, second) = tokio::join!(open(), open());
    assert_eq!(first, second);
    assert_eq!(
        first.1["panels"][0],
        json!({"name":"Clock","dynamic":true,"title":"auto-interval","content":"","style":"good"})
    );
    assert_eq!(
        get(&api, "/v1/scripting").await.1["scripts"][0]["runs"]["done"],
        1
    );
    assert_eq!(
        post(&api, "/v1/panels/refresh", json!({"panel_name":"Clock"}))
            .await
            .0,
        200
    );
    assert_eq!(open().await.1["panels"][0]["title"], "button");
    assert_eq!(
        get(&api, "/v1/scripting").await.1["scripts"][0]["runs"]["done"],
        2
    );
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn panels_retain_the_last_good_display_and_redact_failures() {
    let config = "[Script]\nrender = type=generic,script-path=p.js,debug=true\n[Panel]\nEdge = title=Initial,script-name=render\n";
    let api = api_built("", "", None, config, |dir| {
        std::fs::write(dir.join("p.js"), "throw Error('PRIVATE');").unwrap();
    })
    .await;
    let refresh = || post(&api, "/v1/panels/refresh", json!({"panel_name":"Edge"}));
    assert_eq!(refresh().await.0, 503);
    start_api_scripts(&api);
    let read = || get(&api, "/v1/panels");
    for enabled in [false, true] {
        assert_eq!(
            post(&api, "/v1/features/scripting", json!({"enabled":enabled}))
                .await
                .0,
            200
        );
        if !enabled {
            assert_eq!(refresh().await, (409, json!({"error":"disabled"})));
        }
    }
    assert_eq!(refresh().await, (422, json!({"error":"exception"})));
    assert_eq!(read().await.1["panels"][0]["title"], "Initial");
    let write = |js| std::fs::write(api.dir.path().join("p.js"), js).unwrap();
    write("$done({title:'Updated',content:'Text'});");
    assert_eq!(refresh().await.0, 200);
    for js in [
        "$done('PRIVATE');",
        "$done({content:'PRIVATE'});",
        "$done({title:' ',content:'PRIVATE'});",
        "$done({title:'PRIVATE',style:'invalid'});",
        "$done({title:'PRIVATE',content:1});",
        "$done({title:'PRIVATE',icon:'wifi','icon-color':'url(bad)'});",
        "$done({title:'PRIVATE',content:'x'.repeat(65537)});",
    ] {
        write(js);
        assert_eq!(
            refresh().await,
            (422, json!({"error":"invalid panel result"}))
        );
        let data = read().await.1;
        assert_eq!(
            data["panels"][0],
            json!({"name":"Edge","dynamic":true,"title":"Updated","content":"Text","error":"invalid panel result"})
        );
    }
    write("$done({title:'Recovered'});");
    assert_eq!(refresh().await.0, 200);
    assert_eq!(
        read().await.1["panels"][0],
        json!({"name":"Edge","dynamic":true,"title":"Recovered","content":""})
    );
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn panels_page_has_no_profile_data_and_cannot_be_framed() {
    let api = api_with_extra("", "[Panel]\nHome = title=PrivateDisplaySentinel\n").await;
    for (path, mime) in [
        ("/panels", "text/html"),
        ("/panels/app.js", "text/javascript"),
        ("/panels/style.css", "text/css"),
    ] {
        let (status, content_type, body) = call_raw(api.addr, "GET", path, None, None).await;
        assert_eq!(status, 200, "{path}");
        assert!(content_type.starts_with(mime), "{content_type}");
        let source = std::str::from_utf8(&body).unwrap();
        assert!(!source.contains("PrivateDisplaySentinel"));
        assert!(!source.contains(KEY));
    }
    let page = String::from_utf8(plain_get(api.addr, "/panels").await)
        .unwrap()
        .to_ascii_lowercase();
    assert!(page.contains("content-security-policy: default-src 'none'"));
    assert!(page.contains("frame-ancestors 'none'"));
    assert!(page.contains("referrer-policy: no-referrer"));
    assert_eq!(
        get(&api, "/v1/panels").await.1["panels"][0]["title"],
        "PrivateDisplaySentinel"
    );
    assert_eq!(call(api.addr, "GET", "/v1/panels", None, None).await.0, 401);
}

#[tokio::test]
async fn panels_resolve_module_and_profile_scripts_after_overlay_in_display_order() {
    let config = "[Script]\nbase = type=generic,script-path=base.js\n\
                  [Panel]\nShared = title=Shadowed\nLocal = title=Waiting,script-name=base,update-interval=60\n";
    let api = api_built("", "", None, config, |dir| {
        std::fs::write(dir.join("m.sgmodule"),
            "#!name=m\n[Script]\nmodule-script = type=generic,script-path=m.js\n\
             [Panel]\nShared = script-name=module-script,update-interval=60\nNotice = title=Static\n").unwrap();
        std::fs::write(dir.join(rurge_engine::modules::STATE_FILE),
            r#"{"version":1,"modules":{"m":{"enabled":true}}}"#).unwrap();
        std::fs::write(dir.join("m.js"), "$done({title:'Module'});").unwrap();
        std::fs::write(dir.join("base.js"), "$done({title:'Profile'});").unwrap();
    }).await;
    start_api_scripts(&api);
    assert_eq!(
        get(&api, "/v1/panels").await,
        (
            200,
            json!({"panels":[
                {"name":"Shared","dynamic":true,"title":"Module","content":""},
                {"name":"Notice","dynamic":false,"title":"Static","content":""},
                {"name":"Local","dynamic":true,"title":"Profile","content":""}
            ]})
        )
    );
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn script_http_api_get_and_post_share_the_live_group_without_a_key() {
    let api = api_built("", "A+B & C = select, DIRECT, HK", None, "", |_| {}).await;
    start_api_scripts(&api);
    let script = r#"
        let returned = false;
        const path = "/v1/policy_groups/select";
        const body = {group_name:"A+B & C"};
        $httpAPI("GET", path+"?extra=1", body, function(first) {
            if (!returned || arguments.length !== 1 || first.policy !== "DIRECT") throw Error();
            $httpAPI("POST", path, {...body, policy:"HK"}, updated => {
                if (Object.keys(updated).length) throw Error();
                $httpAPI("get", path, body, last => {
                    if (last.policy !== "HK") throw Error();
                    $done();
                });
            });
        });
        returned = true;
    "#;
    let request = json!({"script_text":script,"mock_type":"generic","timeout":3});
    let result = post(&api, "/v1/scripting/evaluate", request).await;
    assert_eq!(result, (200, json!({"outcome":"done"})));
    let path = "/v1/policy_groups/select?group_name=A%2BB+%26+C";
    assert_eq!(get(&api, path).await, (200, json!({"policy":"HK"})));
    assert_eq!(call(api.addr, "GET", path, None, None).await.0, 401);
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn script_http_api_appends_parameters_after_the_first_query_separator() {
    let api = api().await;
    start_api_scripts(&api);
    let script = r#"
        const suffixes = ["", "?", "?extra=x&", "?extra=x", "?extra=?"];
        function check() {
            if (!suffixes.length) return $done();
            const path = "/v1/policy_groups/select" + suffixes.shift();
            $httpAPI("GET", path, {group_name:"Pick"}, result => {
                if (result.policy !== "HK") throw Error();
                check();
            });
        }
        check();
    "#;
    let result = post(
        &api,
        "/v1/scripting/evaluate",
        json!({"script_text":script,"timeout":3}),
    )
    .await;
    assert_eq!(result, (200, json!({"outcome":"done"})));
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn script_http_api_rejects_recursion_and_private_data_with_fixed_errors() {
    let api = api().await;
    start_api_scripts(&api);
    let script = r#"
        const cycle = {};
        cycle.loop = cycle;
        const invalid = "invalid API request";
        const blocked = "API route unavailable";
        const calls = [
            ["GET", "http://127.0.0.1:0/v1/outbound", {}, invalid],
            ["GET", "//PRIVATE/v1/traffic", {}, invalid],
            ["POST", "/v1/features/%73ystem_proxy", {enabled:true}, invalid],
            ["GET", "/v1/traffic#PRIVATE", {}, invalid],
            ["GET", "/v1/traffic", ["PRIVATE"], invalid],
            ["GET", "/v1/traffic", cycle, invalid],
            ["GET", "/v1/traffic", {x:{token:"PRIVATE"}}, invalid],
            ["GET", "/v1/traffic", {q:"x".repeat(8200)}, invalid],
            ["DELETE", "/v1/traffic", {}, invalid],
            ["POST", "/v1/outbound", {mode:"PRIVATE"}, "API request failed"],
            ["GET", "/v1/policies/detail", {policy_name:"DIRECT"}, blocked],
            ["GET", "/v1/modules", {}, blocked],
            ["GET", "/v1/metrics", {}, blocked],
            ["GET", "/v1/traffic/speed", {}, blocked],
            ["GET", "/v1/requests/recent", {}, blocked],
            ["GET", "/v1/profiles/current?sensitive=1", {}, blocked],
            ["GET", "/v1/rurge/capture/entries/1", {}, blocked],
            ["GET", "/v1/rurge/scripting/log", {script_name:"PRIVATE"}, blocked],
            ["POST", "/v1/features/system_proxy", {enabled:true}, blocked],
            ["POST", "/v1/features/enhanced_mode", {enabled:true}, blocked],
            ["POST", "/v1/modules", {}, blocked],
            ["POST", "/v1/stop", {}, blocked],
            ["POST", "/v1/profiles/reload", {}, blocked],
            ["POST", "/v1/scripting/evaluate", {script_text:"$done()"}, blocked],
            ["POST", "/v1/scripting/cron/evaluate", {script_name:"PRIVATE"}, blocked],
            ["POST", "/v1/rurge/scripting/run", {script_name:"PRIVATE"}, blocked],
            ["POST", "/v1/panels/refresh", {panel_name:"PRIVATE"}, blocked],
            ["GET", "/v1/panels", {}, blocked]
        ];
        function step() {
            if (!calls.length) return $httpAPI("GET","/v1/outbound", result => {
                if (result.mode !== "rule") throw Error();
                $done();
            });
            const [method, path, body, expected] = calls.shift();
            $httpAPI(method, path, body, result => {
                if (JSON.stringify(result) !== JSON.stringify({error:expected})) throw Error();
                step();
            });
        }
        step();
    "#;
    let result = post(
        &api,
        "/v1/scripting/evaluate",
        json!({"mock_type":"generic","script_text":script,"timeout":3}),
    )
    .await;
    assert_eq!(result, (200, json!({"outcome":"done"})));
    assert_eq!(
        get(&api, "/v1/features/system_proxy").await.1["enabled"],
        false
    );
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 0);
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn script_http_api_local_panel_can_read_state_but_cannot_refresh_itself() {
    let config = "[Script]\nrender = type=generic,script-path=p.js,timeout=3\n[Panel]\nHome = script-name=render\n";
    let api = api_built("", "", None, config, |dir| {
        std::fs::write(
            dir.join("p.js"),
            r#"
            const checks = [
                ["/v1/requests/recent", {limit:1}, r => Array.isArray(r.requests)],
                ["/v1/modules", {}, r => Array.isArray(r.modules)],
                ["/v1/policies/detail", {policy_name:"DIRECT"}, r => r.DIRECT === "DIRECT"]
            ];
            function step() {
                if (checks.length) {
                    const [path, params, valid] = checks.shift();
                    return $httpAPI("GET",path,params,result => {
                        if (!valid(result)) throw Error();
                        step();
                    });
                }
                $httpAPI("GET","/v1/panels",{}, blocked => {
                    if (blocked.error !== "API route unavailable") throw Error();
                    $httpAPI("GET","/v1/outbound",{}, state => {
                        $done({title: state.mode, content:$input.panelName});
                    });
                });
            }
            step();
        "#,
        )
        .unwrap();
    })
    .await;
    start_api_scripts(&api);
    for mode in ["direct", "rule"] {
        assert_eq!(
            post(&api, "/v1/outbound", json!({"mode":mode})).await.0,
            200
        );
        let refreshed = post(&api, "/v1/panels/refresh", json!({"panel_name":"Home"})).await;
        assert_eq!(
            refreshed,
            (
                200,
                json!({"name":"Home","dynamic":true,"title":mode,"content":"Home"})
            )
        );
    }
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn script_http_api_bounds_pending_callbacks_and_releases_slots_before_reentry() {
    let api = api().await;
    start_api_scripts(&api);
    let script = r#"
        let ok = 0, busy = 0;
        function received(result) {
            if (result.mode === "rule") ok++;
            else if (result.error === "too many API requests") busy++;
            else throw Error();
            if (ok+busy === 5) {
                if (ok !== 4 || busy !== 1) throw Error();
                $httpAPI("get","/v1/traffic",{}, result => {
                    if (result.error) throw Error();
                    $done();
                });
            }
        }
        for(let i=0;i<5;i++) $httpAPI("GET","/v1/outbound",{},received);
    "#;
    let result = post(
        &api,
        "/v1/scripting/evaluate",
        json!({"script_text":script,"timeout":3}),
    )
    .await;
    assert_eq!(result, (200, json!({"outcome":"done"})));
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn script_http_api_downloaded_code_has_only_common_operations() {
    let source = TestServer::spawn().await;
    source.set(
        "/remote.js",
        r#"
        const paths = ["/v1/requests/recent", "/v1/modules", "/v1/policies/detail?policy_name=DIRECT"];
        function next() {
            if (!paths.length) {
                return $httpAPI("GET", "/v1/outbound", {}, publicState => {
                    if (publicState.mode !== "rule") throw Error();
                    $done();
                });
            }
            $httpAPI("GET", paths.shift(), {}, restricted => {
                if (restricted.error !== "API route unavailable") throw Error();
                next();
            });
        }
        next();
    "#,
    );
    let config = format!(
        "[Script]\nremote = type=generic,script-path={}\n",
        source.url("/remote.js")
    );
    let api = api_built("", "", Some(&source), &config, |_| {}).await;
    // URL scripts are registered after the stack's initial downloads.
    wait_until(async || api.engine.scripts()[0].available).await;
    start_api_scripts(&api);
    let result = post(
        &api,
        "/v1/rurge/scripting/run",
        json!({"script_name":"remote"}),
    )
    .await;
    assert_eq!(result, (200, json!({"outcome":"done"})));
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn script_http_api_is_independent_of_peer_bans_and_discards_callbacks_on_done() {
    let api = api().await;
    start_api_scripts(&api);
    let path = "/v1/outbound";
    for _ in 0..rurge_api::BAN_FAILURES {
        assert_eq!(call(api.addr, "GET", path, None, None).await.0, 401);
    }
    assert_eq!(get(&api, path).await.0, 403);
    for text in [
        r#"
          $httpAPI("GET", "/v1/outbound", {}, () => $persistentStore.write("late", "stale-callback"));
          $done();
        "#,
        r#"
          $httpAPI("GET", "/v1/outbound", {}, result => {
              if (result.mode !== "rule" || $persistentStore.read("stale-callback")) throw Error();
              $done();
          });
        "#,
    ] {
        let run = api
            .engine
            .evaluate_script(rurge_engine::ScriptEvaluation::Mock {
                text,
                argument: None,
                kind: "generic",
                timeout: 3,
            })
            .await;
        assert_eq!(run, Ok(rurge_engine::ScriptOutcome::Done));
    }
    assert_eq!(get(&api, path).await.0, 403);
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn scripting_evaluate_runs_every_mock_type_and_defaults_to_cron() {
    let api = api().await;
    start_api_scripts(&api);
    let path = "/v1/scripting/evaluate";
    for (kind, check) in [
        (
            "cron",
            "typeof $cronexp === 'string' && $cronexp.length > 0",
        ),
        (
            "event",
            "$event.name === 'manually' && Object.keys($event.data).length === 0",
        ),
        (
            "generic",
            "typeof $input === 'undefined' && typeof $cronexp === 'undefined'",
        ),
        ("dns", "$domain === 'example.test'"),
        ("rule", "$request.hostname === 'example.test'"),
        (
            "http-request",
            "$request.method === 'GET' && $request.url === 'https://example.test/' && typeof $response === 'undefined'",
        ),
        (
            "http-response",
            "$request.method === 'GET' && $response.status === 200 && typeof $response.headers === 'object'",
        ),
    ] {
        let text = format!(
            "if ($trigger !== 'http-api' || $script.type !== '{kind}' || !({check})) throw Error('bad input'); $done({{secret:'S3CR3T'}});"
        );
        let mut request = json!({"script_text": text});
        if kind != "cron" {
            request["mock_type"] = json!(kind);
        }
        let (status, body) = post(&api, path, request).await;
        assert_eq!(status, 200, "{kind}: {body}");
        assert_eq!(body, json!({"outcome":"done"}));
    }
    for request in [
        json!({
            "script_text":"if ($argument !== 'S3CR3T') throw Error('wrong argument'); $done({argument:$argument});",
            "mock_type":"cron",
            "argument":"S3CR3T"
        }),
        json!({"script_text":"if (typeof $argument !== 'undefined') throw Error('stale argument'); $done();"}),
    ] {
        assert_eq!(
            post(&api, path, request).await,
            (200, json!({"outcome":"done"}))
        );
    }
    assert_eq!(get(&api, "/v1/scripting").await.1, json!({"scripts":[]}));
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn script_log_reads_only_the_requested_execution_and_never_caches_it() {
    let config = "[Script]\n\
        job = type=generic, script-path=job.js, debug=true, argument=PRIVATE\n\
        other = type=generic, script-path=job.js\n";
    let api = api_built("", "", None, config, |dir| {
        std::fs::write(
            dir.join("job.js"),
            r#"console.log($script.sessionID); console.log("one\n[12345678] two"); $done({value:$argument});"#,
        ).unwrap();
    }).await;
    start_api_scripts(&api);
    const LOG: &str = "/v1/rurge/scripting/log?script_name=job";
    const RUN: &str = "/v1/rurge/scripting/run";
    assert_eq!(get(&api, LOG).await.0, 404);
    assert_eq!(
        post(&api, RUN, json!({"script_name":"job"})).await,
        (200, json!({"outcome":"done"}))
    );
    assert_eq!(call(api.addr, "GET", LOG, None, None).await.0, 401);
    let (status, result) = get(&api, LOG).await;
    assert_eq!(status, 200, "{result}");
    let id = result["sessionId"].as_str().unwrap();
    assert_eq!(id.len(), 8);
    assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(
        result,
        json!({"name":"job", "sessionId":id, "truncated":false, "text":format!("{id}\none\n[12345678] two\n")})
    );
    let wire = plain_get(api.addr, &format!("{LOG}&x-key={KEY}")).await;
    let response = String::from_utf8(wire).unwrap().to_ascii_lowercase();
    assert!(response.starts_with("http/1.1 200 "));
    assert!(response.contains("\r\ncache-control: no-store\r\n"));
    std::fs::write(api.dir.path().join("job.js"), "$done()").unwrap();
    assert_eq!(post(&api, RUN, json!({"script_name":"job"})).await.0, 200);
    let silent = get(&api, LOG).await.1;
    assert_eq!(silent["text"], "");
    assert_ne!(silent["sessionId"], id);
    std::fs::write(
        api.dir.path().join("job.js"),
        "throw Error('details in log')",
    )
    .unwrap();
    let (status, error) = post(&api, RUN, json!({"script_name":"job"})).await;
    assert_eq!(status, 422);
    assert!(!error.to_string().contains("details in log"));
    let failed = get(&api, LOG).await.1;
    assert!(failed["text"].as_str().unwrap().contains("details in log"));
    assert!(!failed.to_string().contains("PRIVATE"));
    assert_eq!(
        get(&api, &format!("{LOG}&session_id={id}")).await,
        (200, result.clone())
    );
    assert_eq!(
        get(
            &api,
            &format!("/v1/rurge/scripting/log?script_name=other&session_id={id}")
        )
        .await
        .0,
        404
    );
    for path in [
        "/v1/rurge/scripting/log",
        "/v1/rurge/scripting/log?script_name=+",
        "/v1/rurge/scripting/log?script_name=job&session_id=PRIVATE",
        "/v1/rurge/scripting/log?script_name=job&sessionId=00000000",
        "/v1/rurge/scripting/log?script_name=job&script_name=PRIVATE",
        "/v1/rurge/scripting/log?script_name=job&session_id=00000001&session_id=00000002",
    ] {
        let (status, body) = get(&api, path).await;
        assert_eq!(status, 400, "{path}: {body}");
        assert!(!body.to_string().contains("PRIVATE"));
    }
    api.engine.stop_scripts().await;
}

#[tokio::test]
async fn scripting_evaluate_named_scripts_obey_type_and_share_cron_exclusion() {
    const CRON: &str = "/v1/scripting/cron/evaluate";
    const RUN: &str = "/v1/rurge/scripting/run";
    let config = r#"[Script]
nightly = type=cron, cronexp="0 2 * * *", script-path=cron.js, argument="token=S3CR3T"
manual = type=event, event-name=network-changed, script-path=event.js
other = type=event, script-path=other.js
task = type=generic, script-path=task.js, debug=true
absent = type=generic, script-path=absent.js
held = type=cron, cronexp="1 2 * * *", script-path=held.js, timeout=60
"#;
    let api = api_built("", "", None, config, |dir| {
        for (name, text) in [
            ("cron.js", "if ($trigger === 'http-api' && $script.name === 'nightly' && $cronexp === '0 2 * * *' && $argument === 'token=S3CR3T') $done({token:$argument});"),
            ("event.js", "if ($trigger === 'http-api' && $event.name === 'manually' && Object.keys($event.data).length === 0) $done();"),
            ("other.js", "throw Error('unexpected broadcast');"),
            ("task.js", "throw Error('stale copy');"),
            ("held.js", "if (typeof $trigger === 'undefined') setTimeout(() => $done(), 50000); else $done();"),
        ] {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }).await;
    start_api_scripts(&api);
    std::fs::write(
        api.dir.path().join("task.js"),
        "if ($trigger === 'http-api' && $script.type === 'generic') $done();",
    )
    .unwrap();
    for (path, name, expected) in [
        (CRON, "nightly", 200),
        (RUN, "manual", 200),
        (RUN, "task", 200),
        (CRON, "task", 400),
        (CRON, "manual", 400),
        (RUN, "nightly", 400),
        (RUN, "absent", 503),
        (RUN, "S3CR3T", 404),
        (CRON, "  ", 400),
    ] {
        let (status, body) = post(&api, path, json!({"script_name":name})).await;
        assert_eq!(status, expected, "{name}: {body}");
        assert!(!body.to_string().contains("S3CR3T"));
        if expected == 200 {
            assert_eq!(body, json!({"outcome":"done"}));
        }
    }
    let (_, listed) = get(&api, "/v1/scripting").await;
    for (i, expected) in [(0, 1), (1, 1), (3, 1)] {
        assert_eq!(listed["scripts"][i]["runs"]["done"], expected, "{listed}");
    }
    assert!(listed["scripts"][2]["runs"].get("exception").is_none());
    let held = api.engine.submit_cron("held").unwrap();
    let (status, body) = post(&api, CRON, json!({"script_name":"held"})).await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "skipped");
    api.engine.stop_scripts().await;
    assert_eq!(held.await, rurge_engine::ScriptOutcome::Cancelled);
}

#[tokio::test]
async fn scripting_evaluate_rejects_bad_inputs_and_recovers_from_timeout() {
    let api = api().await;
    let path = "/v1/scripting/evaluate";
    let valid = json!({"script_text":"$done();"});
    for route in [
        path,
        "/v1/scripting/cron/evaluate",
        "/v1/rurge/scripting/run",
    ] {
        assert_eq!(
            call(api.addr, "POST", route, None, Some(valid.clone()))
                .await
                .0,
            401
        );
    }
    assert_eq!(post(&api, path, valid.clone()).await.0, 503);
    start_api_scripts(&api);
    for request in [
        json!({}),
        json!({"script_text":" "}),
        json!({"script_text":"$done();", "mock_type":"S3CR3T"}),
        json!({"script_text":"$done();", "timeout":0}),
        json!({"script_text":"$done();", "timeout":61}),
        json!({"script_text":"$done();", "timeout":"S3CR3T"}),
        json!({"script_text":"$done();", "argument":{"token":"S3CR3T"}}),
        json!({"script_text":{"secret":"S3CR3T"}}),
    ] {
        let (status, body) = post(&api, path, request).await;
        assert_eq!(status, 400, "{body}");
        assert!(!body.to_string().contains("S3CR3T"));
    }
    for (text, code, error) in [
        ("throw Error('S3CR3T');", 422, "exception"),
        ("let x = 1;", 422, "no-done"),
        ("while(true) {}", 504, "timeout"),
    ] {
        let (status, body) = post(&api, path, json!({"script_text":text, "timeout":1})).await;
        assert_eq!(status, code, "{body}");
        assert_eq!(body, json!({"error":error}));
    }
    api.engine.set_scripting(false).await;
    assert_eq!(
        post(&api, path, valid.clone()).await,
        (409, json!({"error":"disabled"}))
    );
    api.engine.set_scripting(true).await;
    assert_eq!(post(&api, path, valid).await.0, 200);
    api.engine.stop_scripts().await;
}

/// `GET /v1/scripting` reports per-script execution outcome counts and timings
/// after a run without listing unoccurred outcomes or leaking `argument`.
#[tokio::test]
async fn scripting_reports_run_counts_without_leaking_secrets() {
    let extra = "[Script]\nsecret-ev = type=event, event-name=engine-started, script-path=ev.js, argument=\"token=S3CR3T\"\n";
    let api = api_built("", "", None, extra, |dir| {
        std::fs::write(dir.join("ev.js"), "$done();").unwrap();
    })
    .await;
    start_api_scripts(&api);

    let mut handles = api
        .engine
        .fire_script_event(rurge_config::EventName::EngineStarted);
    assert_eq!(handles.len(), 1);
    assert_eq!(
        handles.pop().unwrap().await,
        rurge_engine::ScriptOutcome::Done
    );

    let (status, body) = get(&api, "/v1/scripting").await;
    assert_eq!(status, 200);
    let runs = &body["scripts"][0]["runs"];
    assert_eq!(runs["done"], 1, "{body}");
    assert!(runs["queuedMs"].is_u64(), "{body}");
    assert!(runs["ranMs"].is_u64(), "{body}");
    assert!(runs.get("timeout").is_none(), "{body}");
    assert!(runs.get("exception").is_none(), "{body}");
    let shown = body.to_string();
    assert!(!shown.contains("S3CR3T"), "{shown}");
    assert!(!shown.contains("argument"), "{shown}");

    api.engine.stop_scripts().await;
}

/// A `[Script]` line may carry an `argument` and a URL with a token in it
/// (`phase 5 M2 design 13`): `GET /v1/scripting` gives neither, and not whether
/// an `argument` was written at all — the URL only up to its origin.
#[tokio::test]
async fn scripting_never_shows_an_argument_or_a_token() {
    let closed = rurge_net::testing::closed_tcp_port();
    let extra = "[Script]\nt = type=generic, script-path=https://user:S3CR3T-pw@127.0.0.1:0/s.js?token=S3CR3T-q, argument=\"k=S3CR3T-a,x\"\n\
generic g argument=S3CR3T-b,script-path=g.js\n"
        .to_string()
        .replace("127.0.0.1:0", &format!("127.0.0.1:{closed}"));
    let api = api_with_extra("", &extra).await;
    let (status, body) = get(&api, "/v1/scripting").await;
    assert_eq!(status, 200);
    let scripts = body["scripts"]
        .as_array()
        .unwrap_or_else(|| panic!("{body}"));
    let names: Vec<&str> = scripts
        .iter()
        .map(|script| script["name"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(names, ["t", "g"], "{body}");
    let path = scripts[0]["path"].as_str().unwrap_or_default();
    assert!(
        path.ends_with(&format!("(https://127.0.0.1:{closed}/…)")),
        "{path}"
    );
    let shown = body.to_string();
    assert!(!shown.contains("S3CR3T"), "{shown}");
    assert!(!shown.contains("argument"), "{shown}");
}

/// The `mitm` switch (phase 4 M2 design 11.1): on unless `state.json` said
/// otherwise, switched through the API, and what is switched is written to the
/// second version of that file.
#[tokio::test]
async fn the_mitm_switch_is_read_switched_and_kept() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/features/mitm").await,
        (200, json!({ "enabled": true }))
    );
    assert_eq!(
        post(&api, "/v1/features/mitm", json!({ "enabled": false })).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/features/mitm").await,
        (200, json!({ "enabled": false }))
    );
    let saved: Value = std::fs::read_to_string(&api.state_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    assert_eq!(saved["version"], 2);
    assert_eq!(saved["features"]["mitm"], false);
    assert_eq!(
        post(&api, "/v1/features/mitm", json!({ "enabled": true })).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/features/mitm").await,
        (200, json!({ "enabled": true }))
    );
}

/// `GET /v1/mitm/ca` (phase 4 M2 design 12.2): the DER of the CA `[MITM]`
/// names, as a certificate file a client can be asked to trust. The key may
/// come in the query string, as it may for every other endpoint.
#[tokio::test]
async fn the_mitm_ca_is_given_in_der() {
    let ca = TlsFixture::new(&[]);
    let api = api_with_extra(
        "",
        &format!(
            "[MITM]\nca-p12 = {}\nca-passphrase = pw\n",
            ca.ca_p12_base64("pw")
        ),
    )
    .await;
    let (status, content_type, disposition, body) =
        call_download(api.addr, "/v1/mitm/ca", Some(KEY)).await;
    assert_eq!(status, 200);
    assert_eq!(content_type, "application/x-x509-ca-cert");
    assert_eq!(disposition, "attachment; filename=\"rurge-ca.cer\"");
    assert_eq!(body.as_ref(), ca.ca_der(), "the CA's DER, byte for byte");
    let (rest, cert) = x509_parser::parse_x509_certificate(&body).expect("a certificate");
    assert!(rest.is_empty(), "{} bytes past the certificate", rest.len());
    assert!(cert.subject().to_string().contains("rurge test CA"));
    let (status, _, _, body) =
        call_download(api.addr, &format!("/v1/mitm/ca?x-key={KEY}"), None).await;
    assert_eq!(status, 200);
    assert_eq!(body.as_ref(), ca.ca_der());
}

/// `GET /v1/mitm/ca` with no CA this generation can sign with is a 404, not an
/// empty file.
#[tokio::test]
async fn the_mitm_ca_is_a_404_without_a_usable_ca() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/mitm/ca").await,
        (404, json!({ "error": "no usable MITM CA" }))
    );
}

/// The API of `http-api-tls` is served over TLS with the MITM CA's
/// certificates (phase 4 M2 design 14.1): the answers are the same as over
/// plain HTTP, the certificate names the address the client connected to when
/// it asked for no name, and the same port never answers plain HTTP.
#[tokio::test]
async fn the_api_is_served_over_tls_with_the_mitm_ca() {
    let ca = TlsFixture::new(&[]);
    let api = api_with_extra(
        "",
        &format!(
            "[MITM]\nca-p12 = {}\nca-passphrase = pw\n",
            ca.ca_p12_base64("pw")
        ),
    )
    .await;
    let addr = api.serve_tls_apart().await;
    // rustls sends no SNI for an address, and the API names the address the
    // client connected to
    let name = ServerName::IpAddress(IpAddr::from(Ipv4Addr::LOCALHOST).into());
    let (status, body, leaf, alpn) =
        https_get(addr, ca.ca_der(), name.clone(), "/v1/outbound", Some(KEY)).await;
    assert_eq!(status, 200);
    let answer: Value = serde_json::from_slice(&body).expect("JSON");
    assert!(
        answer.get("mode").is_some(),
        "the answer of `GET /v1/outbound`: {answer}"
    );
    assert_eq!(
        alpn.as_deref(),
        Some(&b"http/1.1"[..]),
        "the API speaks HTTP/1.1"
    );
    let (_, cert) = x509_parser::parse_x509_certificate(&leaf).expect("a certificate");
    let san = cert
        .subject_alternative_name()
        .expect("the extensions parse")
        .expect("a subject alternative name");
    let names: Vec<String> = san
        .value
        .general_names
        .iter()
        .map(|name| match name {
            x509_parser::extensions::GeneralName::IPAddress(raw) => {
                let bytes = <[u8; 4]>::try_from(*raw).expect("an IPv4 address");
                IpAddr::V4(bytes.into()).to_string()
            }
            other => panic!("a name of another kind: {other:?}"),
        })
        .collect();
    assert_eq!(names, ["127.0.0.1"], "the leaf names the local address");
    let (_, ca_cert) = x509_parser::parse_x509_certificate(ca.ca_der()).expect("a certificate");
    assert_eq!(
        cert.issuer(),
        ca_cert.subject(),
        "the certificate is signed by the test CA"
    );

    // the CA over TLS is the CA of the profile, byte for byte
    let (status, body, _, _) = https_get(addr, ca.ca_der(), name, "/v1/mitm/ca", Some(KEY)).await;
    assert_eq!(status, 200);
    assert_eq!(body, ca.ca_der(), "the CA's DER, byte for byte");

    // the same port plain: a TLS record is what a client that does not speak
    // TLS is given, and an answer to the plain request is not
    let plain = plain_get(addr, "/v1/outbound").await;
    assert!(
        !plain.starts_with(b"HTTP/"),
        "the API answered plain HTTP although http-api-tls is on: {:?}",
        String::from_utf8_lossy(&plain)
    );
}

/// `serve_tls` binds even when the engine has no MITM CA, and then answers
/// nothing: every handshake fails, and there is no plain HTTP to fall back to
/// (phase 4 M2 design 14.1).
#[tokio::test]
async fn serve_tls_without_a_ca_answers_nothing() {
    let api = api().await;
    assert!(
        api.engine.api_tls().is_none(),
        "this profile names no MITM CA"
    );
    let addr = api.serve_tls_apart().await;
    let ca = TlsFixture::new(&[]);
    let tcp = TcpStream::connect(addr).await.expect("the API's port");
    let config = rurge_http::mitm::api::client_config(ca.ca_der()).expect("a client configuration");
    let handshake = tokio::time::timeout(
        Duration::from_secs(5),
        TlsConnector::from(config).connect(
            ServerName::IpAddress(IpAddr::from(Ipv4Addr::LOCALHOST).into()),
            tcp,
        ),
    )
    .await
    .expect("the handshake ends within the bound");
    assert!(
        handshake.is_err(),
        "the client was given a certificate with no CA behind it"
    );
    let plain = plain_get(addr, "/v1/outbound").await;
    assert!(
        !plain.starts_with(b"HTTP/"),
        "the API answered plain HTTP although http-api-tls is on: {:?}",
        String::from_utf8_lossy(&plain)
    );
}

/// `GET /v1/features/enhanced_mode`: the two switches it has, the eleven reasons
/// a packet is dropped, the packets `[IP Rewrite]` sent back, and the panics of
/// the TCP stacks (M3-D22, P12's names). A mode that is off says zero for all
/// of them.
#[tokio::test]
async fn enhanced_mode_get_has_the_counters_and_the_shape() {
    let api = api().await;
    let off = json!({
        "enabled": false,
        "dropped": {
            "malformed": 0,
            "fragment": 0,
            "martian": 0,
            "unsupported": 0,
            "queueFull": 0,
            "unknownFake": 0,
            "busy": 0,
            "beyondWindow": 0,
            "rstLimited": 0,
            "icmpLimited": 0,
            "ipRewrite": 0,
        },
        "stackPanics": 0,
        "reflected": 0,
    });
    assert_eq!(get(&api, "/v1/features/enhanced_mode").await, (200, off));
    {
        let mut status = api.control.enhanced.lock().unwrap();
        status.enabled = true;
        status.counters = TunCounters {
            malformed: 1,
            fragment: 2,
            martian: 3,
            unsupported: 4,
            queue_full: 5,
            unknown_fake: 6,
            busy: 7,
            beyond_window: 8,
            rst_limited: 9,
            icmp_limited: 10,
            ip_rewrite: 12,
            reflected: 13,
            stack_panics: 11,
        };
    }
    assert_eq!(
        get(&api, "/v1/features/enhanced_mode").await,
        (
            200,
            json!({
                "enabled": true,
                "dropped": {
                    "malformed": 1,
                    "fragment": 2,
                    "martian": 3,
                    "unsupported": 4,
                    "queueFull": 5,
                    "unknownFake": 6,
                    "busy": 7,
                    "beyondWindow": 8,
                    "rstLimited": 9,
                    "icmpLimited": 10,
                    "ipRewrite": 12,
                },
                "stackPanics": 11,
                "reflected": 13,
            })
        )
    );
}

/// `POST /v1/features/enhanced_mode` goes to the control, whose refusal is a
/// 500 with its reason; an open that is refused leaves the mode off, which is
/// what `GET` goes on saying.
#[tokio::test]
async fn enhanced_mode_post_goes_to_the_control_and_its_error_is_a_500() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/features/enhanced_mode").await.1["enabled"],
        false,
        "it begins off"
    );
    api.control.fail_enhanced.store(true, Ordering::SeqCst);
    let (status, body) = post(
        &api,
        "/v1/features/enhanced_mode",
        json!({ "enabled": true }),
    )
    .await;
    assert_eq!(status, 500, "{body}");
    assert_eq!(body["error"], "no virtual adapter could be made (test)");
    assert_eq!(
        get(&api, "/v1/features/enhanced_mode").await.1["enabled"],
        false,
        "the refusal left it off"
    );
    // and once it is taken, the same switch turns it off again
    api.control.fail_enhanced.store(false, Ordering::SeqCst);
    assert_eq!(
        post(
            &api,
            "/v1/features/enhanced_mode",
            json!({ "enabled": true })
        )
        .await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/features/enhanced_mode").await.1["enabled"],
        true
    );
    // the body is read as the other features' are
    let (status, _) = post(
        &api,
        "/v1/features/enhanced_mode",
        json!({ "enabled": "yes" }),
    )
    .await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn policies_and_rules_are_listed_with_hits() {
    let api = api().await;
    let (status, body) = get(&api, "/v1/policies").await;
    assert_eq!(status, 200);
    let proxies: Vec<&str> = body["proxies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        proxies.contains(&"DIRECT")
            && proxies.contains(&"REJECT-TINYGIF")
            && proxies.contains(&"HK")
            && proxies.contains(&"Block"),
        "{proxies:?}"
    );
    assert_eq!(body["policy-groups"], json!(["Pick"]));
    let (head, _) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let (_, body) = get(&api, "/v1/rules").await;
    let rules = body["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0]["index"], 0);
    assert_eq!(rules[0]["rule"], "DOMAIN,ads.test,REJECT");
    assert_eq!(rules[0]["hits"], 0);
    assert_eq!(rules[1]["rule"], "FINAL,DIRECT");
    assert!(rules[1]["hits"].as_u64().unwrap() >= 1);
}

/// Matching ends at the first `FINAL` and the last one gives the policy, so
/// the rules after the first are not in the list and the list ends with the
/// `FINAL` that gives the policy, under its position in the profile.
#[tokio::test]
async fn the_rules_after_the_first_final_are_not_listed() {
    let api = api_with("DOMAIN,before.test,DIRECT\nFINAL,Pick\nDOMAIN,between.test,REJECT").await;
    let (status, body) = get(&api, "/v1/rules").await;
    assert_eq!(status, 200);
    let rules = body["rules"].as_array().unwrap();
    let listed: Vec<(u64, &str)> = rules
        .iter()
        .map(|r| (r["index"].as_u64().unwrap(), r["rule"].as_str().unwrap()))
        .collect();
    // the profile's rules are: 0 before.test, 1 FINAL,Pick, 2 between.test,
    // 3 ads.test, 4 FINAL,DIRECT
    assert_eq!(
        listed,
        [(0, "DOMAIN,before.test,DIRECT"), (4, "FINAL,DIRECT")]
    );
}

#[tokio::test]
async fn recent_and_active_requests_and_kill() {
    fn check_dashboard_fields(r: &Value) {
        assert_eq!(r["policyName"], "DIRECT");
        assert_eq!(r["inBytes"], r["down"]);
        assert_eq!(r["outBytes"], r["up"]);
        assert_eq!(r["duration"], r["elapsedMs"]);
        let start_ms = (r["startDate"].as_f64().unwrap() * 1000.0).round() as u64;
        assert_eq!(start_ms, r["startedMs"].as_u64().unwrap());
    }

    let api = api().await;
    let (head, _) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let mut recent = Vec::new();
    wait_until(async || {
        recent = get(&api, "/v1/requests/recent").await.1["requests"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        recent.iter().any(|r| r["status"] == "completed")
    })
    .await;
    let r = recent.iter().find(|r| r["status"] == "completed").unwrap();
    assert_eq!(r["listener"], "http");
    assert_eq!(r["dst"], format!("target.test:{}", api.target_port()));
    assert_eq!(r["policy"], json!(["DIRECT"]));
    assert_eq!(r["rule"], "FINAL,DIRECT");
    assert!(r["up"].as_u64().unwrap() > 0 && r["down"].as_u64().unwrap() > 0);
    assert!(r["startedMs"].as_u64().unwrap() > 0);
    check_dashboard_fields(r);
    assert!(r["rejectKind"].is_null() && r["error"].is_null());
    // a second, distinguishable request: ads.test is REJECTed by a domain
    // rule (no DNS entry needed, since domain rules never resolve)
    let _ = get_via_proxy(api.http(), "http://ads.test/").await;
    wait_until(async || {
        recent = get(&api, "/v1/requests/recent").await.1["requests"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        recent
            .iter()
            .any(|r| r["status"] == "rejected" && r["rejectKind"] == "REJECT")
    })
    .await;
    assert!(recent.len() >= 2, "{recent:?}");
    assert_eq!(
        get(&api, "/v1/requests/recent?limit=1").await.1["requests"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (status, body) = get(&api, "/v1/requests/recent?limit=abc").await;
    assert_eq!(status, 400, "{body}");
    assert!(body["error"].is_string());
    // `limit=0` is a caller mistake, not "give me one record"
    assert_eq!(
        get(&api, "/v1/requests/recent?limit=0").await,
        (400, json!({ "error": "limit must be at least 1" }))
    );
    let (status, body) = post(&api, "/v1/requests/kill", json!({ "id": 999_999 })).await;
    assert_eq!(status, 404, "{body}");
    // a CONNECT tunnel stays active until killed
    let mut tunnel = TcpStream::connect(api.http()).await.unwrap();
    let dst = format!("target.test:{}", api.target_port());
    tunnel
        .write_all(format!("CONNECT {dst} HTTP/1.1\r\nHost: {dst}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut buf = [0u8; 256];
    let n = tunnel.read(&mut buf).await.unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
    let mut active_id = 0;
    wait_until(async || {
        let body = get(&api, "/v1/requests/active").await.1;
        let found = body["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["dst"] == dst && r["status"] == "active")
            .cloned();
        if let Some(r) = found {
            check_dashboard_fields(&r);
            active_id = r["id"].as_u64().unwrap();
        }
        active_id != 0
    })
    .await;
    assert_eq!(
        post(&api, "/v1/requests/kill", json!({ "id": active_id })).await,
        (200, json!({}))
    );
    let closed = tokio::time::timeout(Duration::from_secs(3), tunnel.read(&mut buf)).await;
    assert!(
        matches!(closed, Ok(Ok(0)) | Ok(Err(_))),
        "killed tunnel closes: {closed:?}"
    );
    wait_until(async || {
        get(&api, "/v1/requests/active").await.1["requests"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["id"] != active_id)
    })
    .await;
}

/// `notes` says which line of a set decided a request; a request no set had
/// a say in has an empty list.
#[tokio::test]
async fn requests_carry_the_notes_of_their_sessions() {
    let sets = tempfile::tempdir().unwrap();
    let list = sets.path().join("listed.list");
    std::fs::write(&list, "DOMAIN,target.test\n").unwrap();
    let api = api_with(&format!("RULE-SET,{},DIRECT", list.display())).await;
    let (head, _) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let _ = get_via_proxy(api.http(), "http://ads.test/").await;
    let mut recent = Vec::new();
    wait_until(async || {
        recent = get(&api, "/v1/requests/recent").await.1["requests"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        recent.iter().any(|r| r["status"] == "completed")
            && recent.iter().any(|r| r["status"] == "rejected")
    })
    .await;
    let listed = recent.iter().find(|r| r["status"] == "completed").unwrap();
    assert_eq!(
        listed["notes"],
        json!([format!(
            "Sub-rule matched: DOMAIN,target.test (in {})",
            list.display()
        )])
    );
    assert!(listed["error"].is_null());
    let rejected = recent.iter().find(|r| r["status"] == "rejected").unwrap();
    assert_eq!(rejected["notes"], json!([]));
}

/// A request says which port of the proxy it came in on, where the socket it
/// opened itself went and how long it waited for name lookups — in flight and
/// finished; `null` when there is none of the last two.
#[tokio::test]
async fn requests_carry_the_listen_port_the_remote_address_and_the_lookup_time() {
    let api = api().await;
    let port = api.http().port();
    let target = format!("127.0.0.1:{}", api.target_port());
    let (head, _) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    let _ = get_via_proxy(api.http(), "http://ads.test/").await;
    let mut recent = Vec::new();
    wait_until(async || {
        recent = get(&api, "/v1/requests/recent").await.1["requests"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        recent.iter().any(|r| r["status"] == "completed")
            && recent.iter().any(|r| r["status"] == "rejected")
    })
    .await;
    // target.test is looked up (the mock DNS answers it), then connected to
    let served = recent.iter().find(|r| r["status"] == "completed").unwrap();
    assert_eq!(served["listenPort"], port);
    assert_eq!(served["remoteAddr"], target);
    assert!(served["dnsMs"].is_u64(), "{served}");
    // rejected by a domain rule: no lookup, no socket
    let rejected = recent.iter().find(|r| r["status"] == "rejected").unwrap();
    assert_eq!(rejected["listenPort"], port);
    assert!(
        rejected["remoteAddr"].is_null() && rejected["dnsMs"].is_null(),
        "{rejected}"
    );
    // a tunnel still open shows the same while it runs
    let dst = format!("target.test:{}", api.target_port());
    let mut tunnel = TcpStream::connect(api.http()).await.unwrap();
    tunnel
        .write_all(format!("CONNECT {dst} HTTP/1.1\r\nHost: {dst}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut buf = [0u8; 256];
    let n = tunnel.read(&mut buf).await.unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
    let mut live = Value::Null;
    wait_until(async || {
        let body = get(&api, "/v1/requests/active").await.1;
        live = body["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["dst"] == dst && r["status"] == "active")
            .cloned()
            .unwrap_or(Value::Null);
        !live.is_null()
    })
    .await;
    assert_eq!(live["listenPort"], port);
    assert_eq!(live["remoteAddr"], target);
    assert!(live["dnsMs"].is_u64(), "{live}");
}

/// The three keys the request record gained for M4b (`phase 4 M4 design
/// 10.1`), read back from the API: the two body counts of an HTTP request,
/// and the span from the first byte back from upstream to the end. A tunnel
/// that carried bytes is no HTTP request and counts no body, and its record
/// says which far end it left by (`phase 4 M4 design 10.3`).
#[tokio::test]
async fn the_request_records_carry_the_three_new_keys() {
    let api = api().await;
    // a POST with a nine-byte body, answered by the target's eight bytes
    let host = format!("target.test:{}", api.target_port());
    let mut posted = TcpStream::connect(api.http()).await.unwrap();
    posted
        .write_all(
            format!(
                "POST {} HTTP/1.1\r\nHost: {host}\r\nContent-Length: 9\r\nConnection: close\r\n\r\n123456789",
                api.target_url()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut buf = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), posted.read_to_end(&mut buf))
        .await
        .expect("the answer in time")
        .unwrap();
    let text = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = match text.find("\r\n\r\n") {
        Some(pos) => text.split_at(pos + 4),
        None => (text.as_str(), ""),
    };
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(body, "hi there");
    let mut served = Value::Null;
    wait_until(async || {
        let body = get(&api, "/v1/requests/recent").await.1;
        served = body["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["method"] == "POST" && r["status"] == "completed")
            .cloned()
            .unwrap_or(Value::Null);
        !served.is_null()
    })
    .await;
    assert_eq!(served["requestBodyBytes"], 9, "{served}");
    assert_eq!(served["responseBodyBytes"], "hi there".len(), "{served}");
    assert!(served["receiveMs"].is_u64(), "{served}");

    // a tunnel to an echo that nothing sniffs: no body at all
    let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_addr = echo.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = echo.accept().await.unwrap();
        let mut ping = [0u8; 4];
        stream.read_exact(&mut ping).await.unwrap();
        stream.write_all(&ping).await.unwrap();
    });
    let mut tunnel = TcpStream::connect(api.http()).await.unwrap();
    tunnel
        .write_all(format!("CONNECT {echo_addr} HTTP/1.1\r\nHost: {echo_addr}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut buf = [0u8; 256];
    let n = tokio::time::timeout(Duration::from_secs(5), tunnel.read(&mut buf))
        .await
        .expect("the tunnel in time")
        .unwrap();
    let head = String::from_utf8_lossy(&buf[..n]).into_owned();
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    tunnel.write_all(b"ping").await.unwrap();
    let mut back = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(5), tunnel.read_exact(&mut back))
        .await
        .expect("the echo in time")
        .unwrap();
    assert_eq!(&back, b"ping");
    drop(tunnel);
    let dst = echo_addr.to_string();
    let mut tunneled = Value::Null;
    wait_until(async || {
        let body = get(&api, "/v1/requests/recent").await.1;
        tunneled = body["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["dst"] == dst && r["status"] == "completed")
            .cloned()
            .unwrap_or(Value::Null);
        !tunneled.is_null()
    })
    .await;
    assert!(
        tunneled["requestBodyBytes"].is_null() && tunneled["responseBodyBytes"].is_null(),
        "{tunneled}"
    );
    assert!(tunneled["receiveMs"].is_u64(), "{tunneled}");
    assert_eq!(tunneled["remoteAddr"], dst);
}

#[tokio::test]
async fn metrics_are_authenticated_prometheus_text_and_share_the_api_ban() {
    let api = api().await;
    let path = "/v1/metrics";
    let query = format!("{path}?x-key={KEY}");
    for (uri, key) in [(path, Some(KEY)), (query.as_str(), None)] {
        let (status, content_type, bytes) = call_raw(api.addr, "GET", uri, key, None).await;
        assert_eq!(status, 200);
        assert_eq!(content_type, "text/plain; version=0.0.4; charset=utf-8");
        let body = std::str::from_utf8(&bytes).unwrap();
        assert!(body.ends_with('\n') && !body.contains('\r') && !body.contains(KEY));
        assert!(body.lines().any(|s| s == "# TYPE surge_build_info gauge"));
        assert!(body.contains(&format!(
            "surge_build_info{{version=\"5.7.0\",build=\"5007000\",system=\"{}\"}} 1\n",
            std::env::consts::OS,
        )));
    }
    assert_eq!(post(&api, path, json!({})).await.0, 405);
    for _ in 0..BAN_FAILURES {
        let (status, content_type, _) = call_raw(api.addr, "GET", path, None, None).await;
        assert_eq!(status, 401);
        assert_eq!(content_type, "application/json");
    }
    assert_eq!(get(&api, path).await.0, 403);
    assert_eq!(get(&api, "/v1/traffic").await.0, 403);
}

#[tokio::test]
async fn metrics_report_the_running_engine_and_the_live_dns_cache() {
    let api = api().await;
    let initial = scrape(&api).await;
    assert!(initial.contains("surge_active_requests 0\n"));
    assert!(initial.contains("surge_active_bans 0\n"));
    assert!(initial.contains("surge_dns_cache_entries 0\n"));
    let value = |text: &str, prefix: &str| {
        text.lines()
            .find_map(|s| s.strip_prefix(prefix))
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };
    let uptime = value(&initial, "surge_uptime_seconds ");
    assert!(uptime >= 0.0 && uptime.is_finite());
    assert!(value(&initial, "surge_memory_bytes ") > 0.0);
    api.engine
        .resolver()
        .lookup("cached.test", rurge_dns::LookupOpts::default())
        .await
        .unwrap();
    let current = scrape(&api).await;
    assert!(current.contains("surge_dns_cache_entries 1\n"));
    assert!(value(&current, "surge_uptime_seconds ") >= uptime);
    assert_eq!(post(&api, "/v1/dns/flush", json!({})).await.0, 200);
    assert!(scrape(&api).await.contains("surge_dns_cache_entries 0\n"));
}

async fn scrape(api: &Api) -> String {
    let (status, _, bytes) = call_raw(api.addr, "GET", "/v1/metrics", Some(KEY), None).await;
    assert_eq!(status, 200);
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn metrics_count_live_and_finished_bytes_once_by_policy_and_interface() {
    let api = api().await;
    let host = format!("127.0.0.1:{}", api.target_port());
    let mut stream = TcpStream::connect(api.http()).await.unwrap();
    stream
        .write_all(format!("CONNECT {host} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut buf = [0; 1024];
    let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert!(buf[..n].starts_with(b"HTTP/1.1 200"));
    // A partial request keeps the tunnel open. The target sends nothing yet.
    let data = b"GET /big HTTP/1.1\r\nHost: localhost\r\n";
    stream.write_all(data).await.unwrap();
    wait_until(async || {
        get(&api, "/v1/traffic").await.1["total"]["out"]
            .as_u64()
            .unwrap()
            > 0
    })
    .await;
    let during = scrape(&api).await;
    assert!(during.contains("surge_active_requests 1\n"), "{during}");
    let expect = |text: &str, up: u64, down: u64| {
        for (kind, label) in [("policy", "DIRECT"), ("interface", "loopback")] {
            for (direction, count) in [("in", down), ("out", up)] {
                let name = format!("surge_{kind}_{direction}_bytes_total");
                let line = format!("{name}{{{kind}=\"{label}\"}} {count}");
                assert!(text.contains(&format!("# TYPE {name} counter\n")), "{text}");
                assert_eq!(text.lines().filter(|s| *s == line).count(), 1, "{text}");
            }
        }
    };
    expect(&during, data.len() as u64, 0);
    drop(stream);
    wait_until(async || get(&api, "/v1/requests/active").await.1["requests"] == json!([])).await;
    let after = scrape(&api).await;
    assert!(after.contains("surge_active_requests 0\n"));
    expect(&after, data.len() as u64, 0);
    let (_, bytes) = get_via_proxy(api.http(), &api.big_url()).await;
    assert_eq!(bytes.len(), 4096);
    wait_until(async || {
        get(&api, "/v1/traffic").await.1["connector"]["DIRECT"]["in"]
            .as_u64()
            .unwrap_or(0)
            >= 4096
    })
    .await;
    let stats = get(&api, "/v1/traffic").await.1;
    let direct = &stats["connector"]["DIRECT"];
    expect(
        &scrape(&api).await,
        direct["out"].as_u64().unwrap(),
        direct["in"].as_u64().unwrap(),
    );
}

#[tokio::test]
async fn traffic_reports_totals_by_policy_and_listener() {
    let api = api().await;
    let (head, resp_body) = get_via_proxy(api.http(), &api.big_url()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(resp_body.len(), 4096);
    let mut body = Value::Null;
    wait_until(async || {
        body = get(&api, "/v1/traffic").await.1;
        body["connector"]["DIRECT"]["in"].as_u64().unwrap_or(0) >= 4096
    })
    .await;
    assert!(body["startTime"].as_f64().unwrap() > 1.0e9);
    assert!(body["total"]["inCurrentSpeed"].is_u64() && body["total"]["outCurrentSpeed"].is_u64());
    // `in` (down) must be at least the 4 KiB body, and strictly more than
    // `out` (up, a bare GET request line + headers) — this would fail if the
    // in/out mapping were ever swapped.
    let total_in = body["total"]["in"].as_u64().unwrap();
    let total_out = body["total"]["out"].as_u64().unwrap();
    assert!(total_in >= 4096 && total_in > total_out, "{body}");
    let direct_in = body["connector"]["DIRECT"]["in"].as_u64().unwrap();
    let direct_out = body["connector"]["DIRECT"]["out"].as_u64().unwrap();
    assert!(direct_in >= 4096 && direct_in > direct_out, "{body}");
    assert_eq!(body["interface"]["loopback"], body["connector"]["DIRECT"]);
    let http_in = body["listener"]["http"]["in"].as_u64().unwrap();
    let http_out = body["listener"]["http"]["out"].as_u64().unwrap();
    assert!(http_in >= 4096 && http_in > http_out, "{body}");
    assert_eq!(body["listener"]["socks5"]["in"], 0);
    // the virtual adapter has its bucket too, and an HTTP session is not in it
    assert_eq!(body["listener"]["tun"]["in"], 0, "{body}");
    assert_eq!(body["listener"]["tun"]["out"], 0, "{body}");
}

/// `total` must include the bytes of sessions that are still running: the
/// speeds already come from `snapshot_bytes` (finished + in-flight), so a
/// `total` read from the finished-only counters shows `in 0 B (in 5 MiB/s)`
/// during a long transfer.
#[tokio::test]
async fn traffic_total_includes_in_flight_bytes() {
    let api = api().await;
    let host = format!("target.test:{}", api.target_port());
    let mut s = TcpStream::connect(api.http()).await.unwrap();
    s.write_all(format!("CONNECT {host} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut buf = vec![0u8; 1024];
    let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf))
        .await
        .expect("connect reply in time")
        .unwrap();
    let head = String::from_utf8_lossy(&buf[..n]).into_owned();
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    // A request that never ends in `\r\n\r\n`: the target never answers and the
    // tunnel stays open, so these bytes are only ever in-flight bytes.
    let payload = format!(
        "GET /hello HTTP/1.1\r\nHost: {host}\r\nX-Pad: {}\r\n",
        "p".repeat(400)
    );
    s.write_all(payload.as_bytes()).await.unwrap();
    s.flush().await.unwrap();
    let want = payload.len() as u64;
    let mut body = Value::Null;
    wait_until(async || {
        body = get(&api, "/v1/traffic").await.1;
        body["total"]["out"].as_u64().unwrap_or(0) >= want
    })
    .await;
    let active = get(&api, "/v1/requests/active").await.1;
    assert!(
        active["requests"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["dst"] == json!(host)),
        "the tunnel must still be in flight: {active}"
    );
    drop(s);
}

#[tokio::test]
async fn traffic_speed_history_tracks_real_uploads_and_downloads_newest_last() {
    let api = api().await;
    let path = "/v1/traffic/speed";
    assert_eq!(call(api.addr, "GET", path, None, None).await.0, 401);
    let (status, initial) = get(&api, path).await;
    assert_eq!(status, 200);
    assert_eq!(initial["in"], 0);
    assert_eq!(initial["out"], 0);
    let (_, bytes) = get_via_proxy(api.http(), &api.big_url()).await;
    assert_eq!(bytes.len(), 4096);
    let totals = get(&api, "/v1/traffic").await.1["total"].clone();
    let sum = |xs: &Value| {
        xs.as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap())
            .sum::<u64>()
    };
    let mut speed = Value::Null;
    wait_until(async || {
        speed = get(&api, path).await.1;
        sum(&speed["downloadSpeedHistory"]) >= 4096
    })
    .await;
    let downloads = &speed["downloadSpeedHistory"];
    let uploads = &speed["uploadSpeedHistory"];
    assert_eq!(
        downloads.as_array().unwrap().len(),
        uploads.as_array().unwrap().len()
    );
    assert_eq!(downloads.as_array().unwrap().last(), Some(&speed["in"]));
    assert_eq!(uploads.as_array().unwrap().last(), Some(&speed["out"]));
    assert_eq!(totals["in"], sum(downloads));
    assert_eq!(totals["out"], sum(uploads));
    assert!(sum(downloads) > sum(uploads) && sum(uploads) > 0);
}

/// The current speeds are the bytes that moved since the last sample, each way
/// under its own name: a tunnel that is only written to shows an upload speed
/// and no download speed, and both are back at zero once nothing moves.
#[tokio::test]
async fn the_current_speed_follows_the_bytes_that_move_and_stops_with_them() {
    let api = api().await;
    let host = format!("target.test:{}", api.target_port());
    let mut s = TcpStream::connect(api.http()).await.unwrap();
    s.write_all(format!("CONNECT {host} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut buf = vec![0u8; 1024];
    let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf))
        .await
        .expect("connect reply in time")
        .unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
    // a request that never ends: the target answers nothing, so only upload
    let payload = format!(
        "GET /hello HTTP/1.1\r\nHost: {host}\r\nX-Pad: {}\r\n",
        "p".repeat(400)
    );
    s.write_all(payload.as_bytes()).await.unwrap();
    s.flush().await.unwrap();
    let mut total = Value::Null;
    wait_until(async || {
        total = get(&api, "/v1/traffic").await.1["total"].clone();
        total["outCurrentSpeed"].as_u64().unwrap_or(0) > 0
    })
    .await;
    assert_eq!(total["inCurrentSpeed"], 0, "{total}");
    wait_until(async || {
        let total = get(&api, "/v1/traffic").await.1["total"].clone();
        total["outCurrentSpeed"] == 0 && total["inCurrentSpeed"] == 0
    })
    .await;
    drop(s);
}

/// `GET /v1/rurge/http` (phase 4 M1 design 11): the five ways a sniff ended,
/// zero until a sniffable session ends one of them. The counts are pinned on
/// the raw bytes as well as on the parsed body, because the key order is part
/// of the shape this endpoint promises.
#[tokio::test]
async fn rurge_http_counts_start_at_zero() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/rurge/http").await,
        (
            200,
            json!({
                "sniffed": {"tls": 0, "http": 0, "other": 0, "timeout": 0, "closed": 0},
                "requests": 0,
                "mitm": {"decrypted": 0, "untrusted": 0, "failed": 0, "noRequest": 0},
                "rewrite": {"url": 0, "header": 0, "body": 0, "mapLocal": 0, "skipped": 0, "failed": 0},
                "quic": {"hello": 0, "incomplete": 0, "unreadable": 0, "blocked": 0}
            })
        )
    );
    let (status, _, bytes) = call_raw(api.addr, "GET", "/v1/rurge/http", Some(KEY), None).await;
    assert_eq!(status, 200);
    assert_eq!(
        bytes.as_ref(),
        br#"{"sniffed":{"tls":0,"http":0,"other":0,"timeout":0,"closed":0},"requests":0,"mitm":{"decrypted":0,"untrusted":0,"failed":0,"noRequest":0},"rewrite":{"url":0,"header":0,"body":0,"mapLocal":0,"skipped":0,"failed":0},"quic":{"hello":0,"incomplete":0,"unreadable":0,"blocked":0}}"#
            .as_slice()
    );
    assert_eq!(
        call(api.addr, "GET", "/v1/rurge/http", None, None).await,
        (401, json!({ "error": "unauthorized" }))
    );
}

#[tokio::test]
async fn dns_cache_flush_and_delay() {
    let api = api().await;
    let resolver = api.engine.resolver();
    resolver
        .lookup("cached.test", rurge_dns::LookupOpts::default())
        .await
        .unwrap();
    let (status, body) = get(&api, "/v1/dns").await;
    assert_eq!(status, 200);
    let entry = body["dnsCache"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["domain"] == "cached.test")
        .cloned()
        .expect("cached entry");
    assert_eq!(entry["data"], json!(["10.0.0.1"]));
    assert!(entry["expiresTime"].as_f64().unwrap() > 1.0e9);
    assert!(
        entry["server"]
            .as_str()
            .unwrap()
            .contains(&api.dns.addr().to_string()),
        "{entry}"
    );
    assert_eq!(entry["stale"], false);
    let upstreams = body["upstreams"].as_array().unwrap();
    assert!(
        upstreams
            .iter()
            .any(|u| u.as_str().unwrap().contains(&api.dns.addr().to_string())),
        "{upstreams:?}"
    );
    assert!(body["bootstrap"].is_array());
    assert_eq!(
        post(&api, "/v1/dns/flush", json!({})).await,
        (200, json!({}))
    );
    assert!(
        get(&api, "/v1/dns").await.1["dnsCache"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let (status, body) = post(&api, "/v1/test/dns_delay", json!({ "name": "target.test" })).await;
    assert_eq!(status, 200, "{body}");
    let delays = body["delays"].as_array().unwrap();
    assert_eq!(delays.len(), 1, "{delays:?}");
    assert!(
        delays[0]["upstream"]
            .as_str()
            .unwrap()
            .contains(&api.dns.addr().to_string())
    );
    assert!(
        delays[0]["ms"].is_number() && delays[0]["error"].is_null(),
        "{delays:?}"
    );
    // no name → the host of internet-test-url (target.test)
    let (status, body) = post(&api, "/v1/test/dns_delay", json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert!(body["delays"][0]["ms"].is_number());
    assert!(
        api.dns
            .query_count("target.test", rurge_dns::message::Qtype::A)
            >= 2
    );
}

#[tokio::test]
async fn profiles_current_check_and_reload() {
    let api = api().await;
    let (status, content_type, bytes) =
        call_raw(api.addr, "GET", "/v1/profiles/current", Some(KEY), None).await;
    assert_eq!(status, 200);
    assert!(content_type.starts_with("text/plain"), "{content_type}");
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(
        text.contains("password=***") && !text.contains("password=x"),
        "{text}"
    );
    let (_, _, bytes) = call_raw(
        api.addr,
        "GET",
        "/v1/profiles/current?sensitive=1",
        Some(KEY),
        None,
    )
    .await;
    assert!(String::from_utf8_lossy(&bytes).contains("password=x"));
    let (status, body) = post(&api, "/v1/profiles/check", json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["errors"], 0);
    assert!(
        body["warnings"].as_u64().unwrap() >= 1,
        "W0007 for the unsupported tailscale policy: {body}"
    );
    assert!(
        body["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "W0007"),
        "{body}"
    );
    // break the file on disk: check reports it, the running config is untouched
    let broken = std::fs::read_to_string(&api.conf)
        .unwrap()
        .replace("FINAL,DIRECT", "FINAL,NoSuchPolicy");
    std::fs::write(&api.conf, broken).unwrap();
    let (status, body) = post(&api, "/v1/profiles/check", json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ok"], false);
    assert!(body["errors"].as_u64().unwrap() >= 1);
    let unknown_policy = body["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "E0007")
        .unwrap_or_else(|| panic!("{body}"));
    // what to do about it travels with the diagnostic
    assert_eq!(
        unknown_policy["hint"],
        rurge_config::codes::hint("E0007").expect("E0007 has a hint")
    );
    let (head, _) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "still serving: {head}");
    let (status, body) = post(&api, "/v1/profiles/reload", json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(
        body,
        json!({ "ok": true, "errors": 0, "warnings": 1, "listenersRebound": false })
    );
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn log_level_is_forwarded_to_control() {
    let api = api().await;
    assert_eq!(
        post(&api, "/v1/log/level", json!({ "level": "debug" })).await,
        (200, json!({}))
    );
    assert_eq!(*api.control.levels.lock().unwrap(), vec![LogLevel::Debug]);
    let (status, body) = post(&api, "/v1/log/level", json!({ "level": "loud" })).await;
    assert_eq!(status, 400, "{body}");
}

#[tokio::test]
async fn policy_groups_are_listed_and_a_policy_detail_is_redacted() {
    let api = api().await;
    let (status, body) = get(&api, "/v1/policy_groups").await;
    assert_eq!(status, 200);
    let members = body["Pick"].as_array().expect("the group's members");
    assert_eq!(members.len(), 2);
    assert_eq!(members[0]["name"], "HK");
    assert_eq!(members[0]["typeDescription"], "tailscale");
    assert_eq!(members[0]["isGroup"], false);
    assert_eq!(members[0]["enabled"], true);
    let hash = members[0]["lineHash"].as_str().unwrap();
    assert!(
        hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "{hash}"
    );
    assert_eq!(members[1]["name"], "DIRECT");
    assert_eq!(members[1]["typeDescription"], "DIRECT");

    let (status, body) = get(&api, "/v1/policies/detail?policy_name=HK").await;
    assert_eq!(
        (status, body),
        (200, json!({ "HK": "tailscale, section-name=ts" }))
    );
    let (status, body) = get(&api, "/v1/policies/detail?policy_name=Locked").await;
    assert_eq!(status, 200);
    let detail = body["Locked"].as_str().expect("the definition");
    assert!(detail.starts_with("trojan, 1.2.3.4, 443"), "{detail}");
    assert!(
        detail.contains("***") && !detail.contains("password=x"),
        "{detail}"
    );
    let (status, body) = get(&api, "/v1/policies/detail?policy_name=DIRECT").await;
    assert_eq!((status, body), (200, json!({ "DIRECT": "DIRECT" })));
    let (status, body) = get(&api, "/v1/policies/detail?policy_name=Nope").await;
    assert_eq!(
        (status, body),
        (404, json!({ "error": "unknown policy `Nope`" }))
    );
    let (status, _) = get(&api, "/v1/policies/detail").await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn a_select_group_is_switched_for_the_next_request_and_persisted() {
    let api = api_with("DOMAIN,target.test,Pick").await;
    assert_eq!(
        get(&api, "/v1/policy_groups/select?group_name=Pick").await,
        (200, json!({ "policy": "HK" }))
    );
    // HK is a protocol rurge does not speak: the request is refused
    let (head, _) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(!head.starts_with("HTTP/1.1 200"), "{head}");

    let (status, body) = post(
        &api,
        "/v1/policy_groups/select",
        json!({ "group_name": "Pick", "policy": "DIRECT" }),
    )
    .await;
    assert_eq!((status, body), (200, json!({})));
    assert_eq!(
        get(&api, "/v1/policy_groups/select?group_name=Pick").await,
        (200, json!({ "policy": "DIRECT" }))
    );
    let (head, body) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(body, b"hi there");

    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(&api.state_path).unwrap()).unwrap();
    assert_eq!(saved["group_selections"]["t.conf"]["Pick"], "DIRECT");
}

#[tokio::test]
async fn select_refuses_what_is_not_a_member_of_a_select_group() {
    let api = api().await;
    for (body, message) in [
        (
            json!({ "group_name": "Nope", "policy": "DIRECT" }),
            "unknown policy group `Nope`",
        ),
        (
            json!({ "group_name": "HK", "policy": "DIRECT" }),
            "unknown policy group `HK`",
        ),
        (
            json!({ "group_name": "Pick", "policy": "Block" }),
            "`Block` is not a member of `Pick`",
        ),
    ] {
        let (status, answer) = post(&api, "/v1/policy_groups/select", body).await;
        assert_eq!((status, answer), (400, json!({ "error": message })));
    }
    let (status, _) = post(
        &api,
        "/v1/policy_groups/select",
        json!({ "group_name": "Pick" }),
    )
    .await;
    assert_eq!(status, 400, "a body without `policy`");
    assert_eq!(
        get(&api, "/v1/policy_groups/select?group_name=Nope").await,
        (404, json!({ "error": "unknown policy group `Nope`" }))
    );
    let (status, _) = get(&api, "/v1/policy_groups/select").await;
    assert_eq!(status, 400);
    assert_eq!(
        get(&api, "/v1/policy_groups/select?group_name=Pick").await,
        (200, json!({ "policy": "HK" })),
        "nothing changed"
    );
}

/// Falls over from HK (a protocol rurge does not speak: it never passes)
/// to DIRECT, tested at `internet-test-url` on the loopback server.
const AUTO: &str = "Auto = fallback, HK, DIRECT";

#[tokio::test]
async fn policies_are_tested_on_request() {
    let api = api_in("", AUTO).await;
    // at a URL of the caller's: a one-off, nothing is kept
    let (status, body) = post(
        &api,
        "/v1/policies/test",
        json!({ "policy_names": ["DIRECT"], "url": api.target_url() }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(body["DIRECT"]["delay"].is_u64(), "{body}");
    assert!(body["DIRECT"]["time"].is_f64(), "{body}");
    let (_, results) = get(&api, "/v1/policy_groups/test_results").await;
    assert_eq!(results["Auto"]["DIRECT"], Value::Null, "{results}");
    // at each one's own test URL: kept, and the groups pick by it
    let (status, body) = post(
        &api,
        "/v1/policies/test",
        json!({ "policy_names": ["DIRECT", "Block", "HK", "Pick"] }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(body["DIRECT"]["delay"].is_u64(), "{body}");
    for name in ["Block", "HK", "Pick"] {
        assert_eq!(body[name], json!({ "error": "not testable" }), "{name}");
    }
    let (_, results) = get(&api, "/v1/policy_groups/test_results").await;
    assert!(results["Auto"]["DIRECT"]["delay"].is_u64(), "{results}");
    assert_eq!(
        post(
            &api,
            "/v1/policies/test",
            json!({ "policy_names": ["DIRECT", "Nope"] })
        )
        .await,
        (400, json!({ "error": "unknown policy `Nope`" }))
    );
    assert_eq!(
        post(
            &api,
            "/v1/policies/test",
            json!({ "policy_names": ["DIRECT"], "url": "not a url" })
        )
        .await,
        (400, json!({ "error": "`url` is not a URL" }))
    );
}

#[tokio::test]
async fn a_group_is_tested_on_request() {
    let api = api_in("", AUTO).await;
    assert_eq!(
        get(&api, "/v1/policy_groups/test_results").await,
        (200, json!({ "Auto": { "HK": null, "DIRECT": null } })),
        "the automatic groups only, nothing tested yet"
    );
    assert_eq!(
        post(
            &api,
            "/v1/policy_groups/test",
            json!({ "group_name": "Auto" })
        )
        .await,
        (200, json!({ "available": ["DIRECT"] }))
    );
    let (_, results) = get(&api, "/v1/policy_groups/test_results").await;
    assert!(results["Auto"]["DIRECT"]["delay"].is_u64(), "{results}");
    assert_eq!(results["Auto"]["HK"], Value::Null);
    assert_eq!(
        get(&api, "/v1/policy_groups/select?group_name=Auto").await,
        (200, json!({ "policy": "DIRECT" })),
        "HK fails: the group falls over to DIRECT"
    );
    assert_eq!(
        post(
            &api,
            "/v1/policy_groups/test",
            json!({ "group_name": "Nope" })
        )
        .await,
        (400, json!({ "error": "unknown policy group `Nope`" }))
    );
}

#[tokio::test]
async fn select_on_an_automatic_group_overrides_it_until_cleared() {
    let api = api_in("DOMAIN,target.test,Auto", AUTO).await;
    let select = |policy: &str| json!({ "group_name": "Auto", "policy": policy });
    assert_eq!(
        post(&api, "/v1/policy_groups/select", select("DIRECT")).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/policy_groups/select?group_name=Auto").await,
        (200, json!({ "policy": "DIRECT" }))
    );
    let (head, body) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(body, b"hi there");
    // an override is not written to state.json
    let saved: Value = std::fs::read_to_string(&api.state_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    assert_eq!(saved["group_selections"]["t.conf"]["Auto"], Value::Null);
    // an empty `policy` clears it: nothing tested yet, the first member
    assert_eq!(
        post(&api, "/v1/policy_groups/select", select("")).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/policy_groups/select?group_name=Auto").await,
        (200, json!({ "policy": "HK" }))
    );
    assert_eq!(
        post(&api, "/v1/policy_groups/select", select("Block")).await,
        (400, json!({ "error": "`Block` is not a member of `Auto`" }))
    );
}

/// A `subnet` group takes an override as an automatic group does (phase 3 M1
/// design 6.2): one of its members, which the group dials instead of what
/// the network says until an empty `policy` clears it, and which is not
/// written to state.json.
#[tokio::test]
async fn select_on_a_subnet_group_overrides_it_until_cleared() {
    let api = api_in(
        "DOMAIN,target.test,Net",
        "Net = subnet, TYPE:WIFI = DIRECT, default = HK",
    )
    .await;
    let select = |policy: &str| json!({ "group_name": "Net", "policy": policy });
    // the network is not known: the default, a protocol rurge does not speak,
    // which refuses
    assert_eq!(
        get(&api, "/v1/policy_groups/select?group_name=Net").await,
        (200, json!({ "policy": "HK" }))
    );
    let (head, _) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(!head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(
        post(&api, "/v1/policy_groups/select", select("DIRECT")).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/policy_groups/select?group_name=Net").await,
        (200, json!({ "policy": "DIRECT" }))
    );
    let (head, body) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert_eq!(body, b"hi there");
    // an override is not written to state.json
    let saved: Value = std::fs::read_to_string(&api.state_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    assert_eq!(saved["group_selections"]["t.conf"]["Net"], Value::Null);
    // an empty `policy` clears it
    assert_eq!(
        post(&api, "/v1/policy_groups/select", select("")).await,
        (200, json!({}))
    );
    assert_eq!(
        get(&api, "/v1/policy_groups/select?group_name=Net").await,
        (200, json!({ "policy": "HK" }))
    );
    assert_eq!(
        post(&api, "/v1/policy_groups/select", select("Block")).await,
        (400, json!({ "error": "`Block` is not a member of `Net`" }))
    );
}

/// The members of a `subnet` group are listed as the group is written: the
/// policies of its conditions in that order, then `default`, each once — the
/// shape every group's members have (phase 3 M1 design 6.1, 6.3; the whole
/// list is in `docs/api/phase3.md`).
#[tokio::test]
async fn the_api_lists_the_members_of_a_subnet_group_in_the_order_written() {
    let api = api_in(
        "DOMAIN,target.test,Net",
        "Net = subnet, SSID:Home = DIRECT, TYPE:WIRED = HK, SSID:Cafe = DIRECT, default = HK",
    )
    .await;
    let (status, body) = get(&api, "/v1/policy_groups").await;
    assert_eq!(status, 200, "{body}");
    let members: Vec<&str> = body["Net"]
        .as_array()
        .unwrap_or_else(|| panic!("no `Net` in {body}"))
        .iter()
        .map(|member| member["name"].as_str().unwrap())
        .collect();
    assert_eq!(members, ["DIRECT", "HK"]);
}

#[tokio::test]
async fn profile_check_includes_the_dry_build() {
    let api = api().await;
    let text = std::fs::read_to_string(&api.conf).unwrap().replace(
        "[Proxy Group]",
        "Up = https, proxy.test, 443, client-cert=cert1\n[Keystore]\ncert1 = type=p12, base64=QUJD, password=hunter2\n[Proxy Group]",
    );
    std::fs::write(&api.conf, text).unwrap();
    let (status, body) = post(&api, "/v1/profiles/check", json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(body["ok"], false);
    let codes: Vec<&str> = body["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(codes.contains(&"E0022"), "{codes:?}");
    assert!(!body.to_string().contains("hunter2"));
}

const CHECK: &str = "/v1/profiles/check";

/// The manual: "Otherwise, the `error` field is null." A script written to it
/// reads `error` to tell a valid profile, so the key is always there and, for
/// a profile with no error in it, null, whatever the request has for a body. A
/// warning is no error: the profile of the harness has one.
#[tokio::test]
async fn profile_check_says_null_in_error_for_a_valid_profile() {
    let api = api().await;
    for body in [None, Some(json!({}))] {
        let (status, _, bytes) = call_raw(api.addr, "POST", CHECK, Some(KEY), body.clone()).await;
        let answer: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(status, 200, "{answer}");
        // `answer["error"]` reads as null where there is no such key, too
        assert_eq!(
            answer.get("error"),
            Some(&Value::Null),
            "{body:?}: {answer}"
        );
        assert_eq!(answer["ok"], true, "{answer}");
        assert!(answer["warnings"].as_u64().unwrap() >= 1, "{answer}");
    }
}

/// A profile with errors in it says what is wrong in `error`: the first error
/// in the order of `diagnostics`, as a log record would write it, and how many
/// more there are. The check does not touch the profile that runs.
#[tokio::test]
async fn profile_check_says_what_is_wrong_in_error() {
    let api = api().await;
    let sound = std::fs::read_to_string(&api.conf).unwrap();
    // The warning of the harness's profile comes before all of these in
    // `diagnostics`: the first error is not the first diagnostic.
    let one = sound.replace("FINAL,DIRECT", "FINAL,NoSuchPolicy");
    let two = one.replace("DOMAIN,ads.test,REJECT", "DOMAIN,ads.test,NoSuchPolicy");
    let three = two.replace(
        "DOMAIN,ads.test,NoSuchPolicy",
        "DOMAIN,ads.test,NoSuchPolicy\nDOMAIN,more.test,NoSuchPolicy",
    );
    for (text, count) in [(one, 1), (two, 2), (three, 3)] {
        std::fs::write(&api.conf, text).unwrap();
        let (status, body) = post(&api, CHECK, json!({})).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(
            (&body["ok"], &body["errors"]),
            (&json!(false), &json!(count))
        );
        let listed = body["diagnostics"].as_array().unwrap();
        let errors: Vec<&Value> = listed.iter().filter(|d| d["severity"] == "error").collect();
        assert_eq!(errors.len(), count, "{body}");
        let place = |d: &Value| {
            format!(
                "{}:{}",
                d["span"]["file"].as_str().unwrap(),
                d["span"]["line"]
            )
        };
        let error = body["error"].as_str().unwrap_or_else(|| panic!("{body}"));
        let first = errors[0];
        assert!(
            error.contains(first["code"].as_str().unwrap())
                && error.contains(first["message"].as_str().unwrap())
                && error.contains(&place(first)),
            "not the first error: {error}"
        );
        if count == 1 {
            assert!(!error.contains(" (and "), "{error}");
        } else {
            assert!(
                error.ends_with(&format!(" (and {} more)", count - 1)),
                "{error}"
            );
            assert!(!error.contains(&place(errors[count - 1])), "{error}");
        }
    }
    let (status, rules) = get(&api, "/v1/rules").await;
    let rules = rules.to_string();
    assert!(
        status == 200 && rules.contains("FINAL,DIRECT") && !rules.contains("NoSuchPolicy"),
        "{rules}"
    );
}

/// `name` is the manual's way to pick one of the profiles Surge keeps in a
/// directory. rurge has the one that runs, the file `-c` names, so a name is
/// either that one's (the file's name, or that without its last extension) or
/// refused. A refusal is given before anything is loaded.
#[tokio::test]
async fn profile_check_takes_the_name_of_the_running_profile_and_no_other() {
    let api = api().await;
    // the harness's profile is `t.conf`
    let (status, sound) = post(&api, CHECK, json!({})).await;
    assert_eq!(status, 200, "{sound}");
    // what a body that is no name gets while the profile can be loaded
    let (status, no_name) = post(&api, CHECK, json!([])).await;
    assert_eq!(status, 400, "{no_name}");
    for body in [
        json!({ "other": 5 }),
        json!({ "name": "t.conf" }),
        json!({ "name": "t" }),
        json!({ "name": "t.conf", "other": 5 }),
    ] {
        assert_eq!(
            post(&api, CHECK, body.clone()).await,
            (200, sound.clone()),
            "{body}"
        );
    }
    let text = std::fs::read_to_string(&api.conf).unwrap();
    std::fs::write(
        &api.conf,
        text.replace("FINAL,DIRECT", "FINAL,NoSuchPolicy"),
    )
    .unwrap();
    let (_, broken) = post(&api, CHECK, json!({})).await;
    assert_eq!(broken["ok"], false, "{broken}");
    for name in ["t.conf", "t"] {
        let body = json!({ "name": name });
        assert_eq!(
            post(&api, CHECK, body.clone()).await,
            (200, broken.clone()),
            "{body}"
        );
    }
    let refused = json!({ "error": "profile not found" });
    // not a 200 with the errors of the file it was not asked about
    assert_eq!(
        post(&api, CHECK, json!({ "name": "S3CR3T-profile" })).await,
        (404, refused.clone())
    );
    // Both refusals are shown to come before the load the same way: the file
    // is gone, which a load fails on and which is a 500 for the name that is
    // the profile's, and neither a name that is refused nor a body that is no
    // name gets that far.
    std::fs::remove_file(&api.conf).unwrap();
    let (status, body) = post(&api, CHECK, json!({ "name": "t.conf" })).await;
    assert_eq!(status, 500, "{body}");
    assert_eq!(post(&api, CHECK, json!([])).await, (400, no_name));
    let absolute = api.conf.display().to_string();
    for name in [
        "S3CR3T-profile",
        "T.conf",
        "T.CONF",
        "T",
        "t.conf ",
        " t",
        "t.",
        "t.conf.bak",
        "conf",
        ".conf",
        "./t.conf",
        "dir/t.conf",
        "dir\\t.conf",
        "",
        absolute.as_str(),
    ] {
        let sent = json!({ "name": name });
        let (status, body) = post(&api, CHECK, sent.clone()).await;
        assert_eq!((status, &body), (404, &refused), "{sent}");
        assert!(!body.to_string().contains("S3CR3T"), "{body}");
    }
}

/// A body that is no JSON object, or has a `name` that is no string, is
/// refused with one text, and nothing that was sent comes back in it.
#[tokio::test]
async fn profile_check_refuses_a_body_that_is_no_name_with_one_text() {
    let api = api().await;
    let mut said = Vec::new();
    for body in [
        "[]",
        r#"["S3CR3T"]"#,
        r#""S3CR3T""#,
        "31337",
        "true",
        "null",
        r#"{"name": 31337}"#,
        r#"{"name": true}"#,
        r#"{"name": null}"#,
        r#"{"name": ["S3CR3T"]}"#,
        r#"{"name": {"S3CR3T": 1}}"#,
        "S3CR3T is no JSON",
        r#"{"name": "S3CR3T""#,
    ] {
        let (status, _, bytes) =
            call_text(api.addr, "POST", CHECK, Some(KEY), Some(body.to_string())).await;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert_eq!(status, 400, "{body}: {text}");
        for marker in ["S3CR3T", "31337"] {
            assert!(!text.contains(marker), "{body}: {text}");
        }
        said.push(text);
    }
    let first: Value = serde_json::from_str(&said[0]).unwrap();
    assert!(
        first["error"].as_str().is_some_and(|e| !e.is_empty()),
        "{first}"
    );
    assert!(said.iter().all(|text| *text == said[0]), "{said:?}");
}

/// A body of nothing but JSON whitespace is no body.
#[tokio::test]
async fn profile_check_takes_a_body_of_whitespace_for_no_body() {
    let api = api().await;
    let (status, sound) = post(&api, CHECK, json!({})).await;
    assert_eq!(status, 200, "{sound}");
    for body in [" \n", "\t\r\n ", "   "] {
        let (status, _, bytes) =
            call_text(api.addr, "POST", CHECK, Some(KEY), Some(body.to_string())).await;
        assert_eq!(status, 200, "{body:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            sound,
            "{body:?}"
        );
    }
}

/// `POST /v1/profiles/check` with the request written in one go, its head
/// saying `content_type` (nothing, for `None`).
async fn check_with_content_type(
    addr: SocketAddr,
    content_type: Option<&str>,
    body: &str,
) -> Reply {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let content_type = content_type.map_or_else(String::new, |t| format!("Content-Type: {t}\r\n"));
    let request = format!(
        "POST {CHECK} HTTP/1.1\r\nHost: {addr}\r\nX-Key: {KEY}\r\n{content_type}\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let (raw, ended_in) = read_to_the_end(&mut stream).await;
    Reply::parse(&raw, ended_in, String::new())
}

/// The content type of the request is not looked at: a script posts its body
/// as its HTTP library does, and a library may well call it a form.
#[tokio::test]
async fn profile_check_does_not_look_at_the_content_type() {
    let api = api().await;
    let (status, sound) = post(&api, CHECK, json!({})).await;
    assert_eq!(status, 200, "{sound}");
    for content_type in [
        None,
        Some("text/plain"),
        Some("application/x-www-form-urlencoded"),
        Some("application/json; charset=utf-8"),
    ] {
        check_with_content_type(api.addr, content_type, r#"{"name": "t.conf"}"#)
            .await
            .assert_answered(200, &sound);
        check_with_content_type(api.addr, content_type, r#"{"name": "S3CR3T"}"#)
            .await
            .assert_answered(404, &json!({ "error": "profile not found" }));
        check_with_content_type(api.addr, content_type, "S3CR3T")
            .await
            .assert_answered(400, &post(&api, CHECK, json!([])).await.1);
    }
}

/// The 2 MiB that a body may have for a handler to read it. A body of more is
/// refused as one that cannot be made sense of is: the same 400, for a body
/// that is nothing but whitespace as for any other. The answer is given when
/// the limit is crossed, with the rest of the body still on its way, so how the
/// connection ends is not asserted (the 64 KiB over are within what is read
/// away after the answer; a sender of much more can lose the answer, as it can
/// at any endpoint that reads its body).
///
/// The request is written in two pieces, unlike most hand-written clients
/// here: no answer can be given before more than 2 MiB of the body were read,
/// so the gap between the writes cannot lose one. The head goes first so that
/// the reading half exists while the body is written.
#[tokio::test]
async fn profile_check_refuses_a_body_too_large_to_read_with_the_same_text() {
    let api = api().await;
    let body = vec![b' '; 2 * 1024 * 1024 + 64 * 1024];
    let stream = send_a_head(api.addr, "POST", CHECK, Some(KEY), body.len()).await;
    let (mut reading, mut writing) = stream.into_split();
    let ((status, text), wrote) = tokio::join!(
        read_one_answer(&mut reading),
        tokio::time::timeout(Duration::from_secs(10), writing.write_all(&body)),
    );
    let wrote = wrote.expect("the body was neither taken nor refused within 10 s");
    assert_eq!(status, 400, "{text}; writing returned {wrote:?}");
    let (_, refused) = post(&api, CHECK, json!([])).await;
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), refused);
}

/// The test databases of the rule engine's crate.
fn geoip_fixture(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../rurge-rules/tests/fixtures")
        .join(file)
}

/// Puts the test databases where the engine looks for the ones it uses.
fn with_geoip_databases(data: &Path) {
    let dir = data.join("geoip");
    std::fs::create_dir_all(&dir).unwrap();
    for (fixture, name) in [
        ("GeoIP2-Country-Test.mmdb", COUNTRY_FILE),
        ("GeoLite2-ASN-Test.mmdb", ASN_FILE),
    ] {
        std::fs::copy(geoip_fixture(fixture), dir.join(name)).unwrap();
    }
}

/// `/v1/geoip` answers from the databases the rules use: each field from the
/// one that has it, the dates the ones the databases were built on, and
/// `null` for what an address has no entry for.
#[tokio::test]
async fn geoip_says_what_the_databases_in_use_know() {
    let api = api_seeded("", "", with_geoip_databases).await;
    let built = |fixture: &str, kind| {
        GeoDb::validate(&std::fs::read(geoip_fixture(fixture)).unwrap(), kind).unwrap()
    };
    let country_date = built("GeoIP2-Country-Test.mmdb", DbKind::Country);
    let asn_date = built("GeoLite2-ASN-Test.mmdb", DbKind::Asn);
    let ask = async |ip: &str| get(&api, &format!("/v1/geoip?ip={ip}")).await;
    // in both databases
    assert_eq!(
        ask("89.160.20.112").await,
        (
            200,
            json!({
                "address": "89.160.20.112",
                "country": "SE",
                "asn": 29518,
                "organization": "Bredband2 AB",
                "geoip-db-date": country_date,
                "asn-db-date": asn_date,
            })
        )
    );
    // an IPv4-mapped address is the IPv4 address, as everywhere else
    assert_eq!(
        ask("::ffff:89.160.20.112").await,
        ask("89.160.20.112").await
    );
    // in the country database only; the address is echoed as parsed
    assert_eq!(
        ask("2001:0218:0:0:0:0:0:1").await,
        (
            200,
            json!({
                "address": "2001:218::1",
                "country": "JP",
                "asn": null,
                "organization": null,
                "geoip-db-date": country_date,
                "asn-db-date": asn_date,
            })
        )
    );
    // in neither: nothing to say, and the dates are still there
    assert_eq!(
        ask("127.0.0.1").await,
        (
            200,
            json!({
                "address": "127.0.0.1",
                "country": null,
                "asn": null,
                "organization": null,
                "geoip-db-date": country_date,
                "asn-db-date": asn_date,
            })
        )
    );
}

/// With no database in the data directory every field is `null`.
#[tokio::test]
async fn geoip_without_databases_has_nothing_to_say() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/geoip?ip=89.160.20.112").await,
        (
            200,
            json!({
                "address": "89.160.20.112",
                "country": null,
                "asn": null,
                "organization": null,
                "geoip-db-date": null,
                "asn-db-date": null,
            })
        )
    );
}

/// An `ip` that is missing or no address is a 400 in the shape of every other
/// one; the endpoint wants the key like the rest.
#[tokio::test]
async fn geoip_wants_an_address_and_the_key() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/geoip?ip=nonsense").await,
        (400, json!({ "error": "ip is not a valid IP address" }))
    );
    assert_eq!(
        get(&api, "/v1/geoip?ip=").await,
        (400, json!({ "error": "ip is not a valid IP address" }))
    );
    let (status, body) = get(&api, "/v1/geoip").await;
    assert_eq!(status, 400, "{body}");
    assert!(body["error"].as_str().unwrap().contains("`ip`"), "{body}");
    assert_eq!(
        call(api.addr, "GET", "/v1/geoip?ip=1.0.0.1", None, None).await,
        (401, json!({ "error": "unauthorized" }))
    );
}

// ---------------------------------------------------------------------------
// external resources

/// What the links of these tests carry in their query. No answer of the two
/// endpoints holds it.
const TOKEN: &str = "S3CR3T";

/// What a rule set says before it is updated: nothing about `target.test`.
const OLD_RULES: &str = "DOMAIN,other.test\n";

/// A call of one of the two endpoints, whose answer never holds the token.
async fn resources(
    addr: SocketAddr,
    method: &str,
    path: &str,
    key: Option<&str>,
    body: Option<String>,
) -> (u16, Value) {
    let (status, _, bytes) = call_text(addr, method, path, key, body).await;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    assert!(!text.contains(TOKEN), "{text}");
    let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
    (status, value)
}

/// What `GET /v1/external_resources` lists.
async fn listed(addr: SocketAddr) -> Vec<Value> {
    let (status, body) = resources(addr, "GET", "/v1/external_resources", Some(KEY), None).await;
    assert_eq!(status, 200, "{body}");
    body["defines"].as_array().expect("a list").clone()
}

/// The answer to an update of `key`, which is a key or `all`.
async fn updated(addr: SocketAddr, key: &str) -> (u16, Value) {
    resources(
        addr,
        "POST",
        "/v1/external_resources/update",
        Some(KEY),
        Some(json!({ "key": key }).to_string()),
    )
    .await
}

fn key_of(url: &url::Url) -> String {
    resource_key(&ResourceSource::Url(url.clone()))
}

/// An API over a profile that rejects what a rule set by address names, and has
/// a rule set by file, a domain set by address and a subscription whose link has
/// a token. Their copies were checked ten minutes ago, and `served` gives the
/// same, so nothing is due. With `online` the generation downloads: its
/// databases are asked of `served`, which has none.
async fn api_with_sets(online: bool) -> (Api, TestServer, SystemTime) {
    let served = TestServer::spawn().await;
    served.set("/rules.list", OLD_RULES);
    served.set("/domains.txt", "domains.example\n");
    served.set("/nodes", "N1 = http, n1.test, 80\n");
    let rules_url = served.url("/rules.list");
    let domains_url = served.url("/domains.txt");
    let nodes_url = served.url(&format!("/nodes?token={TOKEN}"));
    let rules = format!(
        "RULE-SET,{rules_url},REJECT\nRULE-SET,local.list,DIRECT\nDOMAIN-SET,{domains_url},DIRECT"
    );
    let groups = format!("Sub = select, policy-path={nodes_url}");
    let checked = SystemTime::now() - Duration::from_secs(600);
    let seed = |dir: &Path| {
        std::fs::write(dir.join("local.list"), "DOMAIN,local.example\n").unwrap();
        seed_cache(dir, &rules_url, OLD_RULES.as_bytes(), checked);
        seed_cache(dir, &domains_url, b"domains.example\n", checked);
        seed_cache(dir, &nodes_url, b"N1 = http, n1.test, 80\n", checked);
    };
    let api = if online {
        api_online(&rules, &groups, &served, seed).await
    } else {
        api_seeded(&rules, &groups, seed).await
    };
    (api, served, checked)
}

/// The link of the managed profile of `profile_sources`. It holds the token in
/// every place a link can: user name, password, path and query.
fn managed_link(served: &TestServer) -> url::Url {
    let mut link = served.url(&format!("/{TOKEN}/managed?token={TOKEN}"));
    link.set_username(TOKEN).unwrap();
    link.set_password(Some(TOKEN)).unwrap();
    link
}

/// The link of the file the profile of `profile_sources` includes.
fn included_link(served: &TestServer) -> url::Url {
    served.url(&format!("/{TOKEN}/inc?token={TOKEN}"))
}

/// The sources of a profile that is managed from `managed_link` and includes
/// `included_link`, both on `served`, both checked ten minutes ago, followed as
/// the daemon follows them. The managed profile says `strict`, and nothing is
/// due by it.
fn profile_sources(api: &Api, served: &TestServer) -> Arc<ProfileSources> {
    let root = api.dir.path();
    let sources = ProfileSources::new(SourcesOptions {
        profile: api.conf.clone(),
        load: load_options(),
        data_dir: root.to_path_buf(),
        offline: false,
        client: resource_client().unwrap(),
        resources: ResourceOptions::default(),
    });
    let checked = SystemTime::now() - Duration::from_secs(600);
    let remote = |url: url::Url, role| {
        served.set(url.path(), "[Rule]\nFINAL,DIRECT\n");
        seed_cache(root, &url, b"[Rule]\nFINAL,DIRECT\n", checked);
        RemoteRef {
            path: Some(cache_file(root, &url)),
            url,
            role,
            interval: Duration::from_secs(3600),
            strict: role == RemoteRole::Managed,
            lacks_section: false,
        }
    };
    sources.track(&SourceInfo {
        main: api.conf.clone(),
        includes: Vec::new(),
        main_text: api.conf.clone(),
        remote: vec![
            remote(managed_link(served), RemoteRole::Managed),
            remote(included_link(served), RemoteRole::Include),
        ],
        modules: Vec::new(),
    });
    sources
}

/// One item for each kind of resource, in the shape the manual gives: a local
/// resource has no `updatedAt`, `fromModule` is there and is `null`, `error` is
/// there when the last update failed, and `suspended` is not there.
#[tokio::test]
async fn external_resources_are_listed_one_item_for_each_kind() {
    let (api, served, checked) = api_with_sets(true).await;
    let at = checked.duration_since(UNIX_EPOCH).unwrap().as_secs();
    let downloaded = |path: String, kind: &str, key: String| {
        json!({
            "path": path, "type": kind, "key": key, "local": false, "ready": true,
            "updatedAt": at, "updating": false, "fromModule": null
        })
    };
    // a set is read line by line and says how many it could not use; nothing
    // else is read that way
    let a_set = |mut item: Value| {
        item["skipped"] = json!(0);
        item["truncated"] = json!(0);
        item["unknownParams"] = json!(0);
        item
    };
    let database = |file: &str, path: &str| {
        json!({
            "path": file, "type": "geoip", "key": key_of(&served.url(path)), "local": false,
            "ready": false, "updatedAt": 0, "updating": false, "fromModule": null,
            "error": "http status 404"
        })
    };
    let file = api.dir.path().join("local.list");
    let mut expected = vec![
        a_set(downloaded(
            served.url("/rules.list").to_string(),
            "ruleset",
            key_of(&served.url("/rules.list")),
        )),
        a_set(downloaded(
            served.url("/domains.txt").to_string(),
            "domainset",
            key_of(&served.url("/domains.txt")),
        )),
        downloaded(
            "policy-path of `Sub`".to_string(),
            "policy-group",
            key_of(&served.url(&format!("/nodes?token={TOKEN}"))),
        ),
        a_set(json!({
            "path": file.display().to_string(), "type": "ruleset",
            "key": resource_key(&ResourceSource::File(file)), "local": true,
            "ready": true, "updating": false, "fromModule": null
        })),
        database("GeoLite2-Country.mmdb", "/geo/country.mmdb"),
        database("GeoLite2-ASN.mmdb", "/geo/asn.mmdb"),
    ];
    // by name
    expected.sort_by(|a, b| {
        (a["path"].as_str(), a["key"].as_str()).cmp(&(b["path"].as_str(), b["key"].as_str()))
    });
    assert_eq!(listed(api.addr).await, expected);
}

/// A rule set and a domain set say how many of their lines were not used:
/// the lines nobody could read, the lines beyond the limit, and the rules that
/// carry a parameter nobody knows. Which kind of set it is does not matter,
/// nor does whether the file is local; a set that was read whole says none.
/// The sets did load, so none of this is an `error`.
#[tokio::test]
async fn external_resources_say_how_many_lines_of_a_set_were_not_used() {
    // lines 3 and 4 cannot be read; the rules at 5 and 6 carry a parameter
    // nobody knows
    const RULES: &str = "# list\nDOMAIN,a.test\nnot a rule\nFINAL,DIRECT\nDOMAIN,b.test,bogus\nIP-CIDR,10.0.0.0/8,no-resolv\n";
    // `bad domain` and `*.wild.test` are no names
    const NAMES: &str = ".a.test\nbad domain\n*.wild.test\nb.test\n";
    // an address of this test's own: nothing is served there, and an engine
    // that asked would reach no one else
    let held = TestServer::spawn().await;
    let url_of = |path: &str| held.url(path);
    let (rules, clean, names) = (
        url_of("/rules.list"),
        url_of("/clean.list"),
        url_of("/names.txt"),
    );
    let checked = SystemTime::now() - Duration::from_secs(600);
    let api = api_seeded(
        &format!(
            "RULE-SET,{rules},DIRECT\nRULE-SET,{clean},DIRECT\nDOMAIN-SET,{names},DIRECT\nRULE-SET,local.list,DIRECT"
        ),
        "",
        |dir| {
            seed_cache(dir, &rules, RULES.as_bytes(), checked);
            seed_cache(dir, &clean, b"DOMAIN,clean.test\n", checked);
            seed_cache(dir, &names, NAMES.as_bytes(), checked);
            std::fs::write(dir.join("local.list"), RULES).unwrap();
        },
    )
    .await;
    let defines = listed(api.addr).await;
    let item_of = |key: String| {
        defines
            .iter()
            .find(|d| d["key"] == json!(key))
            .unwrap_or_else(|| panic!("no item has the key {key}: {defines:?}"))
    };
    let at = checked.duration_since(UNIX_EPOCH).unwrap().as_secs();

    // the whole item, beside the manual's fields
    assert_eq!(
        item_of(key_of(&rules)),
        &json!({
            "path": rules.to_string(), "type": "ruleset", "key": key_of(&rules),
            "local": false, "ready": true, "updatedAt": at, "updating": false,
            "fromModule": null, "skipped": 2, "truncated": 0, "unknownParams": 2
        })
    );
    let numbers =
        |item: &Value| ["skipped", "truncated", "unknownParams"].map(|field| item[field].clone());
    let file = resource_key(&ResourceSource::File(api.dir.path().join("local.list")));
    for (key, kind, expected) in [
        (key_of(&rules), "ruleset", [2, 0, 2]),
        (file, "ruleset", [2, 0, 2]),
        (key_of(&names), "domainset", [2, 0, 0]),
        (key_of(&clean), "ruleset", [0, 0, 0]),
    ] {
        let item = item_of(key);
        assert_eq!(item["type"], json!(kind), "{item}");
        assert_eq!(numbers(item), expected.map(|n| json!(n)), "{item}");
        assert!(item.get("error").is_none(), "{item}");
    }
}

/// The sources of the profile come first, the managed profile before the
/// includes; the one that is managed says it is suspended while the engine
/// refuses sessions, and everything goes on being answered.
#[tokio::test]
async fn external_resources_of_the_profile_come_first_and_the_managed_one_is_flagged() {
    let (api, served, _) = api_with_sets(true).await;
    let sources = profile_sources(&api, &served);
    let addr = api.with_sources(sources).await;
    let origin = format!("http://127.0.0.1:{}/…", served.url("/").port().unwrap());

    let defines = listed(addr).await;
    let kinds: Vec<&str> = defines
        .iter()
        .map(|d| d["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds[..2], ["profile", "include"], "{defines:?}");
    assert_eq!(defines.len(), 8);
    // the sources of the profile are no sets: no lines to say anything of
    for source in &defines[..2] {
        for field in ["skipped", "truncated", "unknownParams"] {
            assert!(source.get(field).is_none(), "{source}");
        }
    }
    assert_eq!(
        defines[0]["path"],
        json!(format!("managed profile ({origin})"))
    );
    assert_eq!(defines[0]["key"], json!(key_of(&managed_link(&served))));
    assert_eq!(defines[0]["ready"], json!(true));
    let include_key = key_of(&included_link(&served));
    assert_eq!(defines[1]["key"], json!(include_key));
    assert_eq!(
        defines[1]["path"],
        json!(format!("remote include {} ({origin})", &include_key[..8]))
    );
    assert!(defines.iter().all(|d| d.get("suspended").is_none()));

    api.engine.suspend(Some("http status 500".to_string()));
    let defines = listed(addr).await;
    assert_eq!(defines[0]["suspended"], json!(true));
    // and why, which no update of the managed profile has failed to say
    assert_eq!(defines[0]["error"], json!("http status 500"));
    assert!(defines[1..].iter().all(|d| d.get("suspended").is_none()));
    assert_eq!(
        call(addr, "GET", "/v1/outbound", Some(KEY), None).await,
        (200, json!({ "mode": "rule" }))
    );
    assert_eq!(
        updated(addr, &include_key).await,
        (200, json!({ include_key: "success" }))
    );
}

/// An update of a rule set is asked of its server and takes effect: what the
/// set says is what the rules do from then on. A server that fails says how.
#[tokio::test]
async fn external_resources_are_updated_one_key_at_a_time() {
    let (api, served, _) = api_with_sets(true).await;
    let key = key_of(&served.url("/rules.list"));
    let (head, _) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");

    served.set("/rules.list", "DOMAIN,target.test\n");
    assert_eq!(
        updated(api.addr, &key).await,
        (200, json!({ key.clone(): "success" }))
    );
    wait_until(async || {
        let (head, _) = get_via_proxy(api.http(), &api.target_url()).await;
        !head.starts_with("HTTP/1.1 200")
    })
    .await;

    // a server that answers 500
    served.set_status("/rules.list", 500);
    assert_eq!(
        updated(api.addr, &key).await,
        (200, json!({ key.clone(): "http status 500" }))
    );
    let defines = listed(api.addr).await;
    let item = defines.iter().find(|d| d["key"] == json!(key)).unwrap();
    assert_eq!(item["error"], json!("http status 500"));
    assert_eq!(item["ready"], json!(true), "the copy it had stays");

    // a file is read again
    let file = api.dir.path().join("local.list");
    let file_key = resource_key(&ResourceSource::File(file));
    assert_eq!(
        updated(api.addr, &file_key).await,
        (200, json!({ file_key: "success" }))
    );
}

/// `all` updates every resource that is downloaded, the sources of the profile
/// included, and none that is a file.
#[tokio::test]
async fn external_resources_are_all_updated_but_the_files() {
    let (api, served, _) = api_with_sets(true).await;
    let sources = profile_sources(&api, &served);
    let addr = api.with_sources(sources).await;
    let (status, body) = updated(addr, "all").await;
    assert_eq!(status, 200, "{body}");
    let file = api.dir.path().join("local.list");
    let file_key = resource_key(&ResourceSource::File(file));
    let mut expected = serde_json::Map::new();
    for link in [
        managed_link(&served),
        included_link(&served),
        served.url("/rules.list"),
        served.url("/domains.txt"),
    ] {
        expected.insert(key_of(&link), json!("success"));
    }
    expected.insert(
        key_of(&served.url(&format!("/nodes?token={TOKEN}"))),
        json!("success"),
    );
    for path in ["/geo/country.mmdb", "/geo/asn.mmdb"] {
        expected.insert(key_of(&served.url(path)), json!("http status 404"));
    }
    assert_eq!(body, Value::Object(expected));
    assert!(body.get(&file_key).is_none());
}

/// Offline nothing is downloaded, and every key that would be says so; a file
/// is read all the same.
#[tokio::test]
async fn external_resources_are_not_downloaded_offline() {
    let (api, served, _) = api_with_sets(false).await;
    let rules_key = key_of(&served.url("/rules.list"));
    let offline = "offline mode: nothing is downloaded";
    assert_eq!(
        updated(api.addr, &rules_key).await,
        (200, json!({ rules_key.clone(): offline }))
    );
    let (status, body) = updated(api.addr, "all").await;
    assert_eq!(status, 200, "{body}");
    let mut expected = serde_json::Map::new();
    for path in ["/rules.list", "/domains.txt"] {
        expected.insert(key_of(&served.url(path)), json!(offline));
    }
    expected.insert(
        key_of(&served.url(&format!("/nodes?token={TOKEN}"))),
        json!(offline),
    );
    assert_eq!(body, Value::Object(expected));
    assert_eq!(
        served.requests().len(),
        0,
        "offline asks nobody: {:?}",
        served.requests()
    );
}

/// A body that is not a JSON object with a string `key` is a 400, and so is a
/// key that names nothing: with a sentence of the endpoint's own.
#[tokio::test]
async fn external_resources_say_no_to_a_bad_body_and_to_a_key_that_names_nothing() {
    let (api, _served, _) = api_with_sets(false).await;
    let shape = json!({ "error": "the body must be a JSON object with a string \"key\"" });
    for body in [
        "S3CR3T and not JSON",
        "",
        r#"["S3CR3T"]"#,
        r#"{"S3CR3T": 1}"#,
        r#"{"key": 31337}"#,
        r#"{"key": 3.1337}"#,
        r#"{"key": true}"#,
        r#"{"key": ["S3CR3T"]}"#,
        r#"{"key": {"S3CR3T": 31337}}"#,
        r#"{"key": null}"#,
    ] {
        let (status, _, bytes) = call_text(
            api.addr,
            "POST",
            "/v1/external_resources/update",
            Some(KEY),
            Some(body.to_string()),
        )
        .await;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert_eq!(status, 400, "{body}: {text}");
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            shape,
            "{body}"
        );
    }
    // a key that names nothing, the empty string included
    for key in ["S3CR3T", "", "no-such-key"] {
        assert_eq!(
            updated(api.addr, key).await,
            (400, json!({ "error": "no external resource has this key" })),
            "{key:?}"
        );
    }
}

/// What the caller sent is not in the answer, whichever way it is wrong: as
/// the key, as a value of another type, or as the name of a field.
#[tokio::test]
async fn external_resources_do_not_repeat_what_a_bad_request_sent() {
    let (api, _served, _) = api_with_sets(false).await;
    for sent in ["S3CR3T", "31337", "true", "3.1337"] {
        for body in [
            format!(r#"{{"key": "{sent}"}}"#),
            format!(r#"{{"key": {sent}}}"#),
            format!(r#"{{"key": [{sent}]}}"#),
            format!(r#"{{"{sent}": "x"}}"#),
            format!(r#"[{sent}]"#),
            sent.to_string(),
        ] {
            let (status, _, bytes) = call_text(
                api.addr,
                "POST",
                "/v1/external_resources/update",
                Some(KEY),
                Some(body.clone()),
            )
            .await;
            let text = String::from_utf8_lossy(&bytes);
            assert_eq!(status, 400, "{body}: {text}");
            assert!(!text.contains(sent), "{body}: {text}");
        }
    }
}

/// Both endpoints want the key like the rest.
#[tokio::test]
async fn external_resources_want_the_key() {
    let api = api().await;
    for (method, path, body) in [
        ("GET", "/v1/external_resources", None),
        (
            "POST",
            "/v1/external_resources/update",
            Some(json!({ "key": "all" })),
        ),
    ] {
        assert_eq!(
            call(api.addr, method, path, None, body).await,
            (401, json!({ "error": "unauthorized" })),
            "{method} {path}"
        );
    }
}

// ---------------------------------------------------------------------------
// a body that comes after the answer

/// A connection with the head of a request that announces `body_len` bytes of
/// body sent on it, and nothing more.
async fn send_a_head(
    addr: SocketAddr,
    method: &str,
    path: &str,
    key: Option<&str>,
    body_len: usize,
) -> TcpStream {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\n");
    if let Some(key) = key {
        head.push_str(&format!("X-Key: {key}\r\n"));
    }
    head.push_str(&format!(
        "Content-Type: application/json\r\nContent-Length: {body_len}\r\n\r\n"
    ));
    stream.write_all(head.as_bytes()).await.unwrap();
    stream
}

/// Whether an answer begins to arrive on `stream` within `within`: `Some` once
/// its first byte is in this side's receive buffer, where `peek` leaves it,
/// unread; `None` if none came in time.
async fn peek_at_the_answer(stream: &TcpStream, within: Duration) -> Option<usize> {
    let mut first = [0u8; 1];
    match tokio::time::timeout(within, stream.peek(&mut first)).await {
        Err(_) => None,
        Ok(Ok(0)) => panic!("the connection ended before any answer"),
        Ok(Ok(n)) => Some(n),
        Ok(Err(e)) => panic!("{:?} ({e}) before any answer", e.kind()),
    }
}

/// `send_a_head`, and then the wait until the first byte of the answer is in
/// this side's receive buffer, where it stays: the client has not read it. A
/// server that answers on the head alone has answered by then, and this is the
/// client that loses its answer if the connection is torn down under it.
async fn begin_a_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    key: Option<&str>,
    body_len: usize,
) -> TcpStream {
    let stream = send_a_head(addr, method, path, key, body_len).await;
    assert!(
        peek_at_the_answer(&stream, Duration::from_secs(5))
            .await
            .is_some(),
        "{method} {path}: no answer began to arrive within 5 s of its head"
    );
    stream
}

/// Reads `stream` until it ends, for at most 5 s: what came, and the error
/// that ended it, which is `None` for an end of stream.
async fn read_to_the_end(
    stream: &mut (impl AsyncRead + Unpin),
) -> (Vec<u8>, Option<std::io::Error>) {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match tokio::time::timeout_at(deadline, stream.read(&mut chunk)).await {
            Err(_) => panic!(
                "the connection was still open 5 s after it was read from; it gave {:?}",
                String::from_utf8_lossy(&raw)
            ),
            Ok(Ok(0)) => return (raw, None),
            Ok(Ok(n)) => raw.extend_from_slice(&chunk[..n]),
            Ok(Err(e)) => return (raw, Some(e)),
        }
    }
}

/// What a client was answered and how its connection ended.
struct Reply {
    /// 0 when no answer came.
    status: u16,
    content_length: Option<usize>,
    body: String,
    /// How many bytes came, whole.
    read: usize,
    /// The error that ended the reading; `None` for an end of stream.
    ended_in: Option<std::io::Error>,
    /// What writing to the connection returned, for the message of a failure.
    wrote: String,
}

impl Reply {
    fn parse(raw: &[u8], ended_in: Option<std::io::Error>, wrote: String) -> Reply {
        let (head, body) = match raw.windows(4).position(|w| w == b"\r\n\r\n") {
            Some(at) => (&raw[..at], &raw[at + 4..]),
            None => (raw, &raw[raw.len()..]),
        };
        let head = String::from_utf8_lossy(head);
        let mut lines = head.lines();
        let status = lines
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        let content_length = lines
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.trim().parse().ok());
        Reply {
            status,
            content_length,
            body: String::from_utf8_lossy(body).into_owned(),
            read: raw.len(),
            ended_in,
            wrote,
        }
    }

    fn describe(&self) -> String {
        let ended = match &self.ended_in {
            None => "an end of stream".to_string(),
            Some(e) => format!("{:?} ({e})", e.kind()),
        };
        format!(
            "{} bytes were read, then {ended}; writing returned {}",
            self.read, self.wrote
        )
    }

    /// An answer that came whole: this status, and this JSON body with a
    /// `Content-Length` that says so. How the connection ended is not looked at.
    fn assert_answered(&self, status: u16, body: &Value) {
        let what = self.describe();
        assert_eq!(self.status, status, "{what}");
        let sent: Value = serde_json::from_str(&self.body)
            .unwrap_or_else(|e| panic!("the body is no JSON ({e}): {:?}; {what}", self.body));
        assert_eq!(&sent, body, "{what}");
        assert_eq!(
            self.content_length,
            Some(self.body.len()),
            "the body is not as long as its Content-Length says; {what}"
        );
    }

    /// The answer a server gives whole and then ends the connection after:
    /// `assert_answered`, and then the end of the stream.
    fn assert_whole(&self, status: u16, body: &Value) {
        self.assert_answered(status, body);
        assert!(
            self.ended_in.is_none(),
            "the connection did not end with an end of stream; {}",
            self.describe()
        );
    }
}

/// A request whose body comes after the answer, as it does from a client that
/// writes the head and the body apart (CPython's `http.client` does): the head
/// at once, and the body once the answer has begun to arrive and some time has
/// passed. Then everything the connection gives is read.
async fn send_with_a_late_body(
    addr: SocketAddr,
    method: &str,
    path: &str,
    key: Option<&str>,
    body: &str,
) -> Reply {
    let mut stream = begin_a_request(addr, method, path, key, body.len()).await;
    // These 200 ms are not what makes the test right: whenever the body comes,
    // the answer must be whole and the connection must end with its end of
    // stream, and a server that reads the body away makes it so. They are what
    // lets a server that does not do that tear the connection down first, so
    // that this test fails on it.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let wrote = stream.write_all(body.as_bytes()).await;
    let (raw, ended_in) = read_to_the_end(&mut stream).await;
    Reply::parse(&raw, ended_in, format!("{wrote:?}"))
}

/// The endpoints that do not read their body (a stop, a DNS flush and a reload)
/// answer on the head alone, and the client that sends the body late still gets
/// the answer.
#[tokio::test]
async fn a_late_body_does_not_cost_a_stop_its_answer() {
    let api = api().await;
    let reply = send_with_a_late_body(api.addr, "POST", "/v1/stop", Some(KEY), "{}").await;
    reply.assert_whole(200, &json!({}));
    wait_until(async || api.control.stops.load(Ordering::SeqCst) == 1).await;
}

async fn is_in_the_dns_cache(api: &Api, name: &str) -> bool {
    get(api, "/v1/dns").await.1["dnsCache"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["domain"] == json!(name))
}

#[tokio::test]
async fn a_late_body_does_not_cost_a_dns_flush_its_answer() {
    let api = api().await;
    api.engine
        .resolver()
        .lookup("cached.test", rurge_dns::LookupOpts::default())
        .await
        .unwrap();
    assert!(is_in_the_dns_cache(&api, "cached.test").await);
    let reply = send_with_a_late_body(api.addr, "POST", "/v1/dns/flush", Some(KEY), "{}").await;
    reply.assert_whole(200, &json!({}));
    assert!(
        !is_in_the_dns_cache(&api, "cached.test").await,
        "the flush was done"
    );
}

#[tokio::test]
async fn a_late_body_does_not_cost_a_reload_its_answer() {
    let api = api().await;
    let reply =
        send_with_a_late_body(api.addr, "POST", "/v1/profiles/reload", Some(KEY), "{}").await;
    reply.assert_whole(
        200,
        &json!({ "ok": true, "errors": 0, "warnings": 1, "listenersRebound": false }),
    );
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 1);
}

/// The profile check reads its body, as the log level endpoint does: a body
/// that comes after the head is waited for, and once it has come the check is
/// answered, the refusal of a name and the refusal of a body alike. Nothing is
/// answered on the head alone, so there is no answer to lose.
#[tokio::test]
async fn a_late_body_does_not_cost_a_profile_check_its_answer() {
    let api = api().await;
    for (body, status) in [
        ("{}", 200),
        (r#"{"name":"S3CR3T-profile"}"#, 404),
        ("[]", 400),
    ] {
        let mut stream = send_a_head(api.addr, "POST", CHECK, Some(KEY), body.len()).await;
        // The wait is one in which nothing happens, and that is what is
        // asserted: an answer cannot come before the body does, and 200 ms is
        // what a loopback leaves to an endpoint that would answer on the head.
        assert_eq!(
            peek_at_the_answer(&stream, Duration::from_millis(200)).await,
            None,
            "{body}: answered before its body came"
        );
        stream.write_all(body.as_bytes()).await.unwrap();
        let (late, text) = read_one_answer(&mut stream).await;
        // the answer the same body is given when it comes with the head
        let (whole, answer) = post(&api, CHECK, serde_json::from_str(body).unwrap()).await;
        assert_eq!((late, whole), (status, status), "{body}: {text}");
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            answer,
            "{body}"
        );
    }
}

/// A request refused before its body is read is answered on the head alone too.
#[tokio::test]
async fn a_late_body_does_not_cost_a_wrong_key_its_401() {
    let api = api().await;
    let reply = send_with_a_late_body(api.addr, "POST", "/v1/dns/flush", Some("wrong"), "{}").await;
    reply.assert_whole(401, &json!({ "error": "unauthorized" }));
}

#[tokio::test]
async fn a_late_body_does_not_cost_a_banned_source_its_403() {
    let api = api().await;
    for _ in 0..BAN_FAILURES {
        let (status, _) = call(api.addr, "GET", "/v1/outbound", Some("wrong"), None).await;
        assert_eq!(status, 401);
    }
    let reply = send_with_a_late_body(api.addr, "POST", "/v1/dns/flush", Some(KEY), "{}").await;
    reply.assert_whole(403, &json!({ "error": "banned" }));
}

#[tokio::test]
async fn a_late_body_does_not_cost_an_unknown_path_its_404() {
    let api = api().await;
    let reply = send_with_a_late_body(api.addr, "POST", "/v1/nope", Some(KEY), "{}").await;
    reply.assert_whole(404, &json!({ "error": "no such endpoint" }));
}

/// The key is checked before the route, so without it these two would both be
/// 401: this has the right key.
#[tokio::test]
async fn a_late_body_does_not_cost_a_wrong_method_its_405() {
    let api = api().await;
    let reply = send_with_a_late_body(api.addr, "DELETE", "/v1/outbound", Some(KEY), "{}").await;
    reply.assert_whole(405, &json!({ "error": "method not allowed" }));
}

/// An endpoint that reads its body waits for it, and was right before: there
/// is no answer to wait for after the head, so the body is sent after 200 ms
/// in which nothing happens, which is what is asserted.
#[tokio::test]
async fn an_endpoint_that_reads_its_body_gets_a_late_body_and_answers() {
    let api = api().await;
    let body = r#"{"level":"debug"}"#;
    let mut stream = send_a_head(api.addr, "POST", "/v1/log/level", Some(KEY), body.len()).await;
    assert_eq!(
        peek_at_the_answer(&stream, Duration::from_millis(200)).await,
        None,
        "answered before its body came"
    );
    stream.write_all(body.as_bytes()).await.unwrap();
    // The request was read whole, so the connection stays open for the next
    // one: the answer is read by its length.
    let (status, text) = read_one_answer(&mut stream).await;
    assert_eq!((status, text.as_str()), (200, "{}"));
    assert_eq!(*api.control.levels.lock().unwrap(), vec![LogLevel::Debug]);
}

/// A request that is its head and nothing else, in one write, is answered and
/// closed as it always was.
#[tokio::test]
async fn a_request_without_a_body_is_answered_and_closed_as_before() {
    let api = api().await;
    let mut stream = TcpStream::connect(api.addr).await.unwrap();
    let request = format!(
        "GET /v1/outbound HTTP/1.1\r\nHost: {}\r\nX-Key: {KEY}\r\nConnection: close\r\n\r\n",
        api.addr
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let (raw, ended_in) = read_to_the_end(&mut stream).await;
    Reply::parse(
        &raw,
        ended_in,
        "nothing was written after the request".into(),
    )
    .assert_whole(200, &json!({ "mode": "rule" }));
}

/// A late body of many reads, below the 256 KiB that are read away, is read
/// away like a short one. This does not pin how much is read away: a system
/// takes more than was read without a reset, and how much more is the
/// system's (a server that stopped at 64 KiB of these 200 was not found out
/// on Windows 11). The unit tests of the lingering pin that to the byte.
#[tokio::test]
async fn a_late_body_of_many_reads_does_not_cost_its_answer() {
    let api = api().await;
    let body = " ".repeat(200 * 1024);
    let reply = send_with_a_late_body(api.addr, "POST", "/v1/dns/flush", Some(KEY), &body).await;
    reply.assert_whole(200, &json!({}));
}

/// A body larger than what is read away, from a client that reads while it
/// sends: it has its answer, and its sending ends, taken or refused. The
/// answer is in this side's receive buffer before the first byte of the body
/// leaves, so this was so before the API closed in stages too; what is pinned
/// is that reading away does not hold such a sender up. How the connection
/// ends is not asserted.
///
/// The other order is not tested, because it is not the API's to decide: a
/// client that sends more than is read away before it has read its answer can
/// still lose the answer. The server closes with the rest unread, the system
/// answers what comes after with a reset, and whether an answer that was
/// received and not yet read survives a reset is the client's system's doing
/// (megabytes sent before a late read lose it on Windows).
#[tokio::test]
async fn a_body_larger_than_what_is_read_away_does_not_hold_its_sender_up() {
    let api = api().await;
    let garbage = vec![b'x'; 300 * 1024];
    let stream = begin_a_request(api.addr, "POST", "/v1/dns/flush", Some(KEY), garbage.len()).await;
    let (mut reading, mut writing) = stream.into_split();
    let (read, wrote) = tokio::join!(
        read_to_the_end(&mut reading),
        tokio::time::timeout(Duration::from_secs(10), writing.write_all(&garbage)),
    );
    let wrote = wrote.expect("the 300 KiB were neither taken nor refused within 10 s");
    Reply::parse(&read.0, read.1, format!("{wrote:?}")).assert_answered(200, &json!({}));
}

/// Reads one answer off a connection that stays open: the head, and then as
/// many bytes of body as its `Content-Length` says.
async fn read_one_answer(stream: &mut (impl AsyncRead + Unpin)) -> (u16, String) {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk))
            .await
            .expect("no answer within 5 s")
            .unwrap();
        assert_ne!(n, 0, "the connection ended inside an answer: {raw:?}");
        raw.extend_from_slice(&chunk[..n]);
        let reply = Reply::parse(&raw, None, String::new());
        if raw.windows(4).any(|w| w == b"\r\n\r\n")
            && reply.content_length == Some(reply.body.len())
        {
            return (reply.status, reply.body);
        }
    }
}

/// What the lingering time of the crate is: a client that does not close its
/// connection holds a stopping server this long.
const LINGER: Duration = Duration::from_secs(1);

/// A client that has had an answer and keeps its connection open: the server
/// and the client, and the token that stops the server.
async fn a_client_that_keeps_its_connection(
    api: &Api,
) -> (tokio::task::JoinHandle<()>, TcpStream, CancellationToken) {
    let (addr, server, stop) = api.serve_apart().await;
    let server = tokio::spawn(server);
    let mut client = TcpStream::connect(addr).await.unwrap();
    let request = format!("GET /v1/outbound HTTP/1.1\r\nHost: {addr}\r\nX-Key: {KEY}\r\n\r\n");
    client.write_all(request.as_bytes()).await.unwrap();
    let (status, body) = read_one_answer(&mut client).await;
    assert_eq!((status, body.as_str()), (200, r#"{"mode":"rule"}"#));
    (server, client, stop)
}

/// When the server is told to stop it closes the connections that are idle,
/// and does not finish until they have been read away: a client that closes
/// ends the wait at once.
#[tokio::test]
async fn serve_waits_for_a_closing_connection_until_the_client_closes_it() {
    let api = api().await;
    let (server, mut client, stop) = a_client_that_keeps_its_connection(&api).await;
    let stopped = Instant::now();
    stop.cancel();
    // the server closed its side: the end of the stream
    let (rest, ended_in) = read_to_the_end(&mut client).await;
    assert!(
        rest.is_empty() && ended_in.is_none(),
        "{rest:?} {ended_in:?}"
    );
    // Nothing happens here, and that is what is asserted: the client has not
    // closed, so the server is not finished. 100 ms is a tenth of the time it
    // would wait for a client that never closes, and the server had finished
    // at once before it waited at all.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !server.is_finished(),
        "the server finished with a connection open"
    );
    drop(client);
    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("the server did not finish after the client closed")
        .unwrap();
    // It was the close that ended the wait, not the end of the lingering time:
    // that time begins after the server was told to stop, so a server that
    // waited it out cannot have finished before this.
    assert!(
        stopped.elapsed() < LINGER,
        "the server finished {:?} after it was told to stop",
        stopped.elapsed()
    );
}

/// A client that never closes holds a stopping server for the lingering time
/// and no longer.
#[tokio::test]
async fn serve_stops_waiting_for_a_connection_that_never_closes_when_the_lingering_time_is_up() {
    let api = api().await;
    let (server, client, stop) = a_client_that_keeps_its_connection(&api).await;
    let stopped = Instant::now();
    stop.cancel();
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .expect("the server did not finish within 10 s")
        .unwrap();
    let waited = stopped.elapsed();
    assert!(
        waited >= LINGER.mul_f64(0.9) && waited <= LINGER * 3,
        "the server finished {waited:?} after it was told to stop"
    );
    drop(client);
}

/// The records of HTTP requests name the method, the URL and the status the
/// client was answered with (phase 4 M1 design 10.1, 11); the three keys come
/// right after `protocol`, in that order. `/v1/requests/recent` is read as
/// text for that, as `rurge_http_counts_start_at_zero` does for its keys.
#[tokio::test]
async fn requests_carry_the_method_the_url_and_the_status_code() {
    let api = api().await;
    let (head, _) = get_via_proxy(api.http(), &api.target_url()).await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    // `ads.test` is REJECTed by the profile, and a reject shows no page here:
    // the connection is closed without an answer
    let (head, body) = get_via_proxy(api.http(), "http://ads.test/").await;
    assert!(head.is_empty(), "{head}");
    assert!(body.is_empty(), "{body:?}");

    let mut recent = Vec::new();
    wait_until(async || {
        recent = get(&api, "/v1/requests/recent").await.1["requests"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        recent.iter().any(|r| r["url"] == api.target_url())
            && recent.iter().any(|r| r["url"] == "http://ads.test/")
    })
    .await;

    let done = recent
        .iter()
        .find(|r| r["url"] == api.target_url())
        .expect("the request's record");
    assert_eq!(done["method"], "GET", "{done}");
    assert_eq!(done["url"], api.target_url(), "{done}");
    assert_eq!(done["statusCode"], 200, "{done}");
    assert_eq!(done["status"], "completed", "{done}");

    let refused = recent
        .iter()
        .find(|r| r["url"] == "http://ads.test/")
        .expect("the refused request's record");
    assert_eq!(refused["method"], "GET", "{refused}");
    assert_eq!(refused["status"], "rejected", "{refused}");
    assert_eq!(
        refused["statusCode"],
        Value::Null,
        "a refusal that answered nothing has no status: {refused}"
    );

    // the three keys sit right after `protocol` in the order `RequestJson`
    // declares them
    let (status, _, bytes) =
        call_raw(api.addr, "GET", "/v1/requests/recent", Some(KEY), None).await;
    assert_eq!(status, 200);
    let text = String::from_utf8_lossy(&bytes).into_owned();
    assert!(
        text.contains(&format!(
            "\"protocol\":\"http\",\"method\":\"GET\",\"url\":\"{}\",\"statusCode\":200",
            api.target_url()
        )),
        "{text}"
    );
    assert!(
        text.contains("\"method\":\"GET\",\"url\":\"http://ads.test/\",\"statusCode\":null"),
        "{text}"
    );
}

/// An entry the tests store themselves: no request of theirs goes through the
/// engine, so the store is filled with `put`, which only the tests of other
/// crates have (the phase 4 / M4a plan's P2). Every field is set to something
/// a test can recognise; a test changes the ones it is about.
fn capture_entry(id: u64, session: &str) -> rurge_engine::capture::Entry {
    use rurge_engine::capture::{Body, Entry, Head, Outcome, ResponseHead, Timings};
    let mut request_headers = HeaderMap::new();
    request_headers.insert(header::HOST, HeaderValue::from_static("a.test"));
    request_headers.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
    let mut response_headers = HeaderMap::new();
    response_headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    Entry {
        id,
        session: Arc::from(session),
        started: UNIX_EPOCH + Duration::from_millis(1_761_984_000_000),
        request: Head {
            method: Method::GET,
            url: "http://a.test/one?x=1".to_string(),
            version: Version::HTTP_11,
            headers: request_headers,
        },
        request_body: Body::empty(),
        response: Some(ResponseHead {
            status: StatusCode::OK,
            version: Version::HTTP_11,
            headers: response_headers,
            trailers: None,
        }),
        response_body: Body {
            data: Bytes::from_static(b"hi"),
            size: 2,
            truncated: None,
        },
        timings: Timings {
            connect: Some(Duration::from_millis(3)),
            dns: None,
            wait: Some(Duration::from_millis(20)),
            receive: Some(Duration::from_millis(12)),
            total: Duration::from_millis(35),
            reused: false,
        },
        remote: Some(SocketAddr::from(([127, 0, 0, 1], 8080))),
        outcome: Outcome::Completed,
        error: None,
        rule: Some("DOMAIN,a.test,DIRECT".to_string()),
        policy: vec!["DIRECT".to_string()],
        notes: Vec::new(),
    }
}

/// What the store holds, as `GET /v1/rurge/capture` gives it (`phase 4 M4
/// design 7.1`): the two limits it was made with, what it uses, and the four
/// counts.
#[tokio::test]
async fn the_capture_status_says_the_limits_and_the_counts() {
    let api = api().await;
    assert_eq!(
        get(&api, "/v1/rurge/capture").await,
        (
            200,
            json!({
                "limits": { "total": 104857600, "body": 5242880 },
                "used": 0,
                "entries": 0,
                "stored": 0,
                "evicted": 0,
                "dropped": 0,
                "truncated": 0,
            })
        )
    );
    assert!(api.engine.capture().put(capture_entry(1, "a")));
    assert!(api.engine.capture().put(capture_entry(2, "a")));
    let (status, body) = get(&api, "/v1/rurge/capture").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["entries"], 2, "{body}");
    assert_eq!(body["stored"], 2, "{body}");
    let used = api.engine.capture().status().used;
    assert_ne!(used, 0);
    assert_eq!(body["used"].as_u64(), Some(used), "{body}");
}

/// The sessions that have entries, by name, with how many and how much they
/// cost (`phase 4 M4 design 7.2`).
#[tokio::test]
async fn capture_sessions_are_listed_by_name() {
    let api = api().await;
    assert!(api.engine.capture().put(capture_entry(1, "b")));
    assert!(api.engine.capture().put(capture_entry(2, "a")));
    assert!(api.engine.capture().put(capture_entry(3, "a")));
    let (status, body) = get(&api, "/v1/rurge/capture/sessions").await;
    assert_eq!(status, 200, "{body}");
    let listed = body.as_array().expect("an array");
    assert_eq!(listed.len(), 2, "{body}");
    assert_eq!(listed[0]["name"], "a", "{body}");
    assert_eq!(listed[1]["name"], "b", "{body}");
    assert_eq!(listed[0]["entries"], 2, "{body}");
    assert_eq!(listed[1]["entries"], 1, "{body}");
    // the two entries of `a` are the same as the one of `b`, so they cost
    // twice as much
    let one = listed[1]["bytes"].as_u64().expect("bytes");
    assert_ne!(one, 0, "{body}");
    assert_eq!(listed[0]["bytes"].as_u64(), Some(one * 2), "{body}");
}

/// The entries of a session, from the newest to the oldest, as the summary
/// line of `phase 4 M4 design 7.3` has them; `limit` as
/// `/v1/requests/recent` takes it.
#[tokio::test]
async fn a_capture_session_lists_its_entries_newest_first() {
    use rurge_engine::capture::{Body, Outcome, Truncated};
    let api = api().await;
    assert!(api.engine.capture().put(capture_entry(1, "a")));
    assert!(api.engine.capture().put(capture_entry(2, "a")));
    // the newest one failed without an answer, and its request body was
    // larger than what the store kept of it
    let mut newest = capture_entry(3, "a");
    newest.request_body = Body {
        data: Bytes::from_static(b"abc"),
        size: 900,
        truncated: Some(Truncated::Limit),
    };
    newest.response = None;
    newest.response_body = Body::empty();
    newest.outcome = Outcome::Failed;
    // 35.999 ms: the summary gives whole milliseconds, rounded down
    newest.timings.total = Duration::from_micros(35_999);
    assert!(api.engine.capture().put(newest));

    let (status, body) = get(&api, "/v1/rurge/capture/sessions/a").await;
    assert_eq!(status, 200, "{body}");
    let listed = body.as_array().expect("an array");
    assert_eq!(listed.len(), 3, "{body}");
    assert_eq!(
        listed.iter().map(|e| e["id"].clone()).collect::<Vec<_>>(),
        vec![json!(3), json!(2), json!(1)],
        "{body}"
    );
    assert_eq!(
        listed[0],
        json!({
            "id": 3,
            "startedMs": 1761984000000u64,
            "method": "GET",
            "url": "http://a.test/one?x=1",
            "status": null,
            "outcome": "failed",
            "requestBodySize": 900,
            "responseBodySize": 0,
            "truncated": true,
            "totalMs": 35,
        }),
        "{body}"
    );
    assert_eq!(listed[1]["status"], 200, "{body}");
    assert_eq!(listed[1]["outcome"], "completed", "{body}");
    assert_eq!(listed[1]["requestBodySize"], 0, "{body}");
    assert_eq!(listed[1]["responseBodySize"], 2, "{body}");
    assert_eq!(listed[1]["truncated"], false, "{body}");

    let (status, body) = get(&api, "/v1/rurge/capture/sessions/a?limit=1").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body.as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(body[0]["id"], 3, "{body}");

    assert_eq!(
        get(&api, "/v1/rurge/capture/sessions/a?limit=0").await,
        (400, json!({ "error": "limit must be at least 1" }))
    );
    assert_eq!(
        get(&api, "/v1/rurge/capture/sessions/nope").await,
        (404, json!({ "error": "unknown capture session `nope`" }))
    );
}

/// An id that is not a number is a bad request, and one that no entry has is
/// not found (`phase 4 M4 design 7.5`).
#[tokio::test]
async fn entry_ids_are_numbers_of_entries_that_are_there() {
    let api = api().await;
    assert!(api.engine.capture().put(capture_entry(7, "a")));
    assert_eq!(
        get(&api, "/v1/rurge/capture/entries/abc").await,
        (400, json!({ "error": "entry id must be a number" }))
    );
    assert_eq!(
        get(&api, "/v1/rurge/capture/entries/99").await,
        (404, json!({ "error": "unknown capture entry 99" }))
    );
    let (status, detail) = get(&api, "/v1/rurge/capture/entries/7").await;
    assert_eq!(status, 200);
    assert!(detail["response"].get("trailers").is_none());
}

/// One entry as `phase 4 M4 design 7.5` gives it: every key, the four
/// credential headers masked, a header value that is no text, and a body the
/// store kept a part of. The second entry is a refusal that answered nothing.
#[tokio::test]
async fn an_entry_is_shown_whole_with_four_headers_masked() {
    use rurge_engine::capture::{Body, Outcome, Truncated};
    use rurge_proto::RejectKind;

    /// What the answer says the value of every `name` header is.
    fn values_of(headers: &Value, name: &str) -> Vec<String> {
        headers
            .as_array()
            .expect("an array of headers")
            .iter()
            .filter(|h| h["name"] == name)
            .map(|h| h["value"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    let api = api().await;
    let mut entry = capture_entry(42, "default");
    let mut trailers = HeaderMap::new();
    trailers.append("x-end", HeaderValue::from_static("one"));
    trailers.append("x-end", HeaderValue::from_static("two"));
    trailers.append(header::SET_COOKIE, HeaderValue::from_static("S3CR3T"));
    entry.response.as_mut().unwrap().trailers = Some(Box::new(trailers));
    entry.request.headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("Basic dXNlcjpwYXNz"),
    );
    entry.request.headers.insert(
        header::PROXY_AUTHORIZATION,
        HeaderValue::from_static("Basic cHJveHk6cGFzcw=="),
    );
    entry
        .request
        .headers
        .append(header::COOKIE, HeaderValue::from_static("sid=1"));
    entry
        .request
        .headers
        .append(header::COOKIE, HeaderValue::from_static("sid=2"));
    entry
        .request
        .headers
        .insert("x-other", HeaderValue::from_static("v"));
    entry.request.headers.insert(
        "x-bytes",
        HeaderValue::from_bytes(b"a\xffb").expect("a header value may hold 0xff"),
    );
    let response = entry.response.as_mut().expect("a response");
    response.headers.append(
        header::SET_COOKIE,
        HeaderValue::from_static("sid=3; Path=/"),
    );
    entry.response_body = Body {
        data: Bytes::from_static(b"abcde"),
        size: 1234,
        truncated: Some(Truncated::Limit),
    };
    // a part of a millisecond is dropped, not rounded (`phase 4 M4 design 7.5`)
    entry.timings.receive = Some(Duration::from_micros(12_999));
    entry.timings.total = Duration::from_micros(35_999);
    let request_names: Vec<String> = entry
        .request
        .headers
        .iter()
        .map(|(name, _)| name.as_str().to_string())
        .collect();
    let response_names: Vec<String> = entry
        .response
        .as_ref()
        .expect("a response")
        .headers
        .iter()
        .map(|(name, _)| name.as_str().to_string())
        .collect();
    assert!(api.engine.capture().put(entry));

    let mut refused = capture_entry(43, "default");
    refused.response = None;
    refused.outcome = Outcome::Rejected(RejectKind::Drop);
    refused.error = Some("dropped by the rules".to_string());
    assert!(api.engine.capture().put(refused));

    let (status, body) = get(&api, "/v1/rurge/capture/entries/42").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["id"], 42, "{body}");
    let trailers = &body["response"]["trailers"];
    assert_eq!(values_of(trailers, "x-end"), ["one", "two"]);
    assert_eq!(values_of(trailers, "set-cookie"), ["***"]);
    assert!(!body.to_string().contains("S3CR3T"));
    assert_eq!(body["session"], "default", "{body}");
    assert_eq!(body["startedMs"], 1761984000000u64, "{body}");
    assert_eq!(body["request"]["method"], "GET", "{body}");
    assert_eq!(body["request"]["url"], "http://a.test/one?x=1", "{body}");
    assert_eq!(body["request"]["version"], "HTTP/1.1", "{body}");
    assert_eq!(
        body["request"]["body"],
        json!({ "size": 0, "stored": 0, "truncated": null, "base64": "" }),
        "{body}"
    );
    assert_eq!(
        body["response"]["body"],
        json!({ "size": 1234, "stored": 5, "truncated": "limit", "base64": "YWJjZGU=" }),
        "{body}"
    );
    assert_eq!(body["response"]["status"], 200, "{body}");
    assert_eq!(body["response"]["version"], "HTTP/1.1", "{body}");

    // the headers come in the order the map keeps them in, as name and value
    let request = body["request"]["headers"].as_array().expect("an array");
    assert_eq!(
        request
            .iter()
            .map(|h| h["name"].as_str().unwrap_or_default().to_string())
            .collect::<Vec<_>>(),
        request_names,
        "{body}"
    );
    let response_headers = body["response"]["headers"].as_array().expect("an array");
    assert_eq!(
        response_headers
            .iter()
            .map(|h| h["name"].as_str().unwrap_or_default().to_string())
            .collect::<Vec<_>>(),
        response_names,
        "{body}"
    );
    let headers = &body["request"]["headers"];
    assert_eq!(values_of(headers, "authorization"), ["***"], "{body}");
    assert_eq!(values_of(headers, "proxy-authorization"), ["***"], "{body}");
    assert_eq!(values_of(headers, "cookie"), ["***", "***"], "{body}");
    assert_eq!(
        values_of(&body["response"]["headers"], "set-cookie"),
        ["***"],
        "{body}"
    );
    assert_eq!(values_of(headers, "x-other"), ["v"], "{body}");
    assert_eq!(values_of(headers, "host"), ["a.test"], "{body}");
    assert_eq!(
        values_of(headers, "x-bytes"),
        ["a\u{fffd}b"],
        "a value that is no text is shown with the replacement character: {body}"
    );

    assert_eq!(
        body["timings"],
        json!({
            "connectMs": 3,
            "dnsMs": null,
            "waitMs": 20,
            "receiveMs": 12,
            "totalMs": 35,
            "reused": false,
        }),
        "{body}"
    );
    assert_eq!(body["remoteAddr"], "127.0.0.1:8080", "{body}");
    assert_eq!(body["outcome"], "completed", "{body}");
    assert_eq!(body["rejectKind"], Value::Null, "{body}");
    assert_eq!(body["error"], Value::Null, "{body}");
    assert_eq!(body["rule"], "DOMAIN,a.test,DIRECT", "{body}");
    assert_eq!(body["policy"], json!(["DIRECT"]), "{body}");
    assert_eq!(body["notes"], json!([]), "{body}");
    assert!(
        body["request"]["body"].get("decoded").is_none()
            && body["response"]["body"].get("decoded").is_none(),
        "without `decode` a body has no `decoded`: {body}"
    );

    let (status, refused) = get(&api, "/v1/rurge/capture/entries/43").await;
    assert_eq!(status, 200, "{refused}");
    assert_eq!(refused["response"], Value::Null, "{refused}");
    assert_eq!(refused["outcome"], "rejected", "{refused}");
    assert_eq!(refused["rejectKind"], "REJECT-DROP", "{refused}");
    assert_eq!(refused["error"], "dropped by the rules", "{refused}");
}

/// The two values of the two fields the other cases do not reach — an
/// `upgraded` outcome and a body truncated for the budget — and the `null`
/// remote address of a session that left by nothing (`phase 4 M4 design 7.3`,
/// `7.5`).
#[tokio::test]
async fn the_outcome_upgraded_and_the_budget_truncation_are_named() {
    use rurge_engine::capture::{Body, Outcome, Truncated};
    use rurge_proto::RejectKind;

    let api = api().await;
    // an upgrade, with a response body the store kept only part of for the
    // budget
    let mut upgraded = capture_entry(1, "a");
    upgraded.outcome = Outcome::Upgraded;
    upgraded.response_body = Body {
        data: Bytes::from_static(b"x"),
        size: 9,
        truncated: Some(Truncated::Budget),
    };
    assert!(api.engine.capture().put(upgraded));

    // a refusal that dialled nothing: no far end to write down
    let mut refused = capture_entry(2, "a");
    refused.response = None;
    refused.outcome = Outcome::Rejected(RejectKind::Reject);
    refused.remote = None;
    assert!(api.engine.capture().put(refused));

    let (status, body) = get(&api, "/v1/rurge/capture/entries/1").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "upgraded", "{body}");
    assert_eq!(body["response"]["body"]["truncated"], "budget", "{body}");

    let (status, body) = get(&api, "/v1/rurge/capture/entries/2").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "rejected", "{body}");
    assert_eq!(body["remoteAddr"], Value::Null, "{body}");

    // the summary names the same outcome and the same truncation
    let (status, body) = get(&api, "/v1/rurge/capture/sessions/a").await;
    assert_eq!(status, 200, "{body}");
    let listed = body.as_array().expect("an array of summaries");
    let upgraded = listed
        .iter()
        .find(|entry| entry["id"] == 1)
        .expect("entry 1");
    assert_eq!(upgraded["outcome"], "upgraded", "{body}");
    assert_eq!(upgraded["truncated"], true, "{body}");
}

/// `?decode=true` undoes the `content-encoding` of both bodies, and says why
/// it cannot for the ones it leaves as they are (`phase 4 M4 design 7.5`).
#[tokio::test]
async fn decode_undoes_gzip_and_says_why_it_cannot() {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use rurge_engine::capture::{Body, Truncated};
    use std::io::Write;

    fn gzipped(data: &[u8]) -> Bytes {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).expect("in memory");
        Bytes::from(encoder.finish().expect("in memory"))
    }

    /// An entry whose response is `data` behind `encoding`, if any.
    fn with_response_body(
        id: u64,
        encoding: Option<&'static str>,
        data: Bytes,
    ) -> rurge_engine::capture::Entry {
        let mut entry = capture_entry(id, "a");
        if let Some(name) = encoding {
            entry
                .response
                .as_mut()
                .expect("a response")
                .headers
                .insert(header::CONTENT_ENCODING, HeaderValue::from_static(name));
        }
        entry.response_body = Body {
            size: data.len() as u64,
            data,
            truncated: None,
        };
        entry
    }

    let api = api().await;
    let plain = b"hello hello hello".to_vec();
    let gz = gzipped(&plain);
    assert!(
        api.engine
            .capture()
            .put(with_response_body(1, Some("gzip"), gz.clone()))
    );
    assert!(api.engine.capture().put(with_response_body(
        2,
        Some("br"),
        Bytes::from_static(b"compressed stuff")
    )));
    let mut truncated =
        with_response_body(3, Some("gzip"), Bytes::copy_from_slice(&gz[..gz.len() / 2]));
    truncated.response_body.truncated = Some(Truncated::Limit);
    assert!(api.engine.capture().put(truncated));
    assert!(api.engine.capture().put(with_response_body(
        4,
        None,
        Bytes::from_static(b"plain bytes")
    )));

    let (status, body) = get(&api, "/v1/rurge/capture/entries/1?decode=true").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["response"]["body"],
        json!({
            "size": gz.len(),
            "stored": gz.len(),
            "truncated": null,
            "base64": STANDARD.encode(&plain),
            "decoded": true,
            "notDecoded": null,
        }),
        "{body}"
    );
    assert_eq!(
        body["request"]["body"],
        json!({
            "size": 0,
            "stored": 0,
            "truncated": null,
            "base64": "",
            "decoded": false,
            "notDecoded": null,
        }),
        "a request body with no encoding is not decoded: {body}"
    );

    let (status, body) = get(&api, "/v1/rurge/capture/entries/2?decode=true").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["response"]["body"]["decoded"], false, "{body}");
    assert_eq!(
        body["response"]["body"]["notDecoded"], "content-encoding br is not supported",
        "{body}"
    );
    assert_eq!(
        body["response"]["body"]["base64"],
        STANDARD.encode(b"compressed stuff"),
        "{body}"
    );

    let (status, body) = get(&api, "/v1/rurge/capture/entries/3?decode=true").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["response"]["body"]["decoded"], false, "{body}");
    assert_eq!(
        body["response"]["body"]["notDecoded"], "the body was truncated",
        "{body}"
    );

    let (status, body) = get(&api, "/v1/rurge/capture/entries/4?decode=true").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["response"]["body"],
        json!({
            "size": 11,
            "stored": 11,
            "truncated": null,
            "base64": STANDARD.encode(b"plain bytes"),
            "decoded": false,
            "notDecoded": null,
        }),
        "{body}"
    );

    // `decode=false` is the same as none
    let (status, plain_answer) = get(&api, "/v1/rurge/capture/entries/1").await;
    assert_eq!(status, 200, "{plain_answer}");
    let (status, body) = get(&api, "/v1/rurge/capture/entries/1?decode=false").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["response"]["body"], plain_answer["response"]["body"],
        "{body}"
    );
    assert_eq!(
        body["response"]["body"]["base64"],
        STANDARD.encode(&gz),
        "{body}"
    );
    assert!(body["response"]["body"].get("decoded").is_none(), "{body}");

    assert_eq!(
        get(&api, "/v1/rurge/capture/entries/1?decode=yes").await,
        (400, json!({ "error": "decode must be true or false" }))
    );
}

/// The limit a decoded body is measured against is this process's body limit
/// (`phase 4 M4 design 7.5`, `8.2`): a gzip answer that decodes to one byte
/// more says so with the limit, in the entry and in the HAR.
///
/// The case gives its engine a store whose body limit is its own, not the
/// default one: the default is the constant the code names, so a case built
/// with it reads the same number whether the answer comes from the store or
/// from that constant.
#[tokio::test]
async fn the_decode_limit_is_the_body_limit_of_this_process() {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use rurge_engine::capture::{Body, CaptureStore, DEFAULT_TOTAL, Limits};
    use std::io::Write;

    /// The body limit this case's own store carries, not the default one.
    const LIMIT: u64 = 1024;

    let shared = EngineShared {
        capture: CaptureStore::new(Limits::new(DEFAULT_TOTAL, LIMIT)),
        ..EngineShared::default()
    };
    let api = api_sharing(shared).await;
    let (_, status) = get(&api, "/v1/rurge/capture").await;
    let limit = status["limits"]["body"].as_u64().expect("a body limit");
    assert_eq!(limit, LIMIT, "the case's own body limit");
    let plain = vec![0u8; limit as usize + 1];
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&plain).expect("in memory");
    let gz = Bytes::from(encoder.finish().expect("in memory"));

    let mut entry = capture_entry(1, "a");
    entry
        .response
        .as_mut()
        .expect("a response")
        .headers
        .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    entry.response_body = Body {
        size: gz.len() as u64,
        data: gz.clone(),
        truncated: None,
    };
    assert!(api.engine.capture().put(entry));

    let (status, body) = get(&api, "/v1/rurge/capture/entries/1?decode=true").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["response"]["body"]["decoded"], false, "{body}");
    assert_eq!(
        body["response"]["body"]["notDecoded"],
        format!("the decoded body is over {limit} bytes"),
        "{body}"
    );
    assert_eq!(
        body["response"]["body"]["base64"],
        STANDARD.encode(&gz),
        "{body}"
    );

    let doc = har_of_a(&api).await;
    let content = &har_entry(&doc, 1)["response"]["content"];
    assert_eq!(
        content["comment"],
        format!("not decoded: the decoded body is over {limit} bytes"),
        "{doc}"
    );
    assert_eq!(content["size"], gz.len(), "{doc}");
}

/// `POST /v1/rurge/capture/clear` takes one session or all of them, and the
/// four counts stay (`phase 4 M4 design 7.6`).
#[tokio::test]
async fn clearing_takes_one_session_or_all() {
    /// The body the endpoint takes nothing from, fixed.
    const BAD_BODY: &str =
        "the body must be a JSON object; \"session\", when given, must be a string";

    let api = api().await;
    let fill = || {
        let store = api.engine.capture();
        assert!(store.put(capture_entry(1, "a")));
        assert!(store.put(capture_entry(2, "a")));
        assert!(store.put(capture_entry(3, "b")));
    };

    // no body at all is every session
    fill();
    let (status, _, bytes) =
        call_text(api.addr, "POST", "/v1/rurge/capture/clear", Some(KEY), None).await;
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).expect("a JSON answer"),
        json!({ "cleared": 3 })
    );
    assert!(api.engine.capture().sessions().is_empty());
    assert_eq!(
        api.engine.capture().status().stored,
        3,
        "clearing does not reset the counts"
    );

    fill();
    assert_eq!(
        post(&api, "/v1/rurge/capture/clear", json!({})).await,
        (200, json!({ "cleared": 3 }))
    );
    assert_eq!(api.engine.capture().status().entries, 0);

    fill();
    assert_eq!(
        post(&api, "/v1/rurge/capture/clear", json!({ "session": "a" })).await,
        (200, json!({ "cleared": 2 }))
    );
    assert_eq!(
        api.engine
            .capture()
            .sessions()
            .iter()
            .map(|s| s.name.to_string())
            .collect::<Vec<_>>(),
        ["b"]
    );
    assert_eq!(
        post(
            &api,
            "/v1/rurge/capture/clear",
            json!({ "session": "nope" })
        )
        .await,
        (200, json!({ "cleared": 0 })),
        "a session no entry has clears nothing, and is no 404"
    );

    for body in [json!({ "session": 5 }), json!([])] {
        let (status, answer) = post(&api, "/v1/rurge/capture/clear", body).await;
        assert_eq!((status, answer), (400, json!({ "error": BAD_BODY })));
    }
    let (status, _, bytes) = call_text(
        api.addr,
        "POST",
        "/v1/rurge/capture/clear",
        Some(KEY),
        Some("x".to_string()),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).expect("a JSON answer"),
        json!({ "error": BAD_BODY })
    );
    assert_eq!(
        api.engine.capture().status().stored,
        9,
        "nothing cleared the counts"
    );
}

/// A session name with a space, a slash or characters outside ASCII reaches
/// its session through the path, percent-encoded (`phase 4 M4 design 7.3`).
#[tokio::test]
async fn odd_session_names_are_reached_through_the_path() {
    let api = api().await;
    assert!(api.engine.capture().put(capture_entry(1, "a b/c")));
    assert!(api.engine.capture().put(capture_entry(2, "调试")));

    let (status, body) = get(&api, "/v1/rurge/capture/sessions/a%20b%2Fc").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body.as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(body[0]["id"], 1, "{body}");

    let (status, body) = get(&api, "/v1/rurge/capture/sessions/%E8%B0%83%E8%AF%95").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body.as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(body[0]["id"], 2, "{body}");
}

/// The HAR document of session `a`, parsed: every case here stores into that
/// session and reads it back through the endpoint (`phase 4 M4 design 7.4`).
async fn har_of_a(api: &Api) -> Value {
    let (status, content_type, bytes) = call_raw(
        api.addr,
        "GET",
        "/v1/rurge/capture/sessions/a/har",
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&bytes));
    assert_eq!(content_type, "application/json");
    serde_json::from_slice(&bytes).expect("a JSON document")
}

/// The exported entry whose `_rurgeId` is `id`.
fn har_entry(doc: &Value, id: u64) -> &Value {
    doc["log"]["entries"]
        .as_array()
        .expect("the document lists entries")
        .iter()
        .find(|entry| entry["_rurgeId"] == id)
        .unwrap_or_else(|| panic!("entry {id} in {doc}"))
}

/// A session is exported as a HAR 1.2 document, its entries oldest first
/// (`phase 4 M4 design 7.4`, `8.1`): the document's own keys, the start of
/// each entry, and rurge's four keys beside the standard ones.
#[tokio::test]
async fn a_session_is_exported_as_har_oldest_first() {
    let api = api().await;
    assert!(api.engine.capture().put(capture_entry(1, "a")));
    assert!(api.engine.capture().put(capture_entry(2, "a")));

    let doc = har_of_a(&api).await;
    assert_eq!(doc["log"]["version"], "1.2", "{doc}");
    assert_eq!(
        doc["log"]["creator"],
        json!({ "name": "rurge", "version": env!("CARGO_PKG_VERSION") }),
        "{doc}"
    );
    assert_eq!(doc["log"]["pages"], json!([]), "{doc}");
    let entries = doc["log"]["entries"]
        .as_array()
        .expect("the document lists entries");
    assert_eq!(entries.len(), 2, "{doc}");
    assert_eq!(
        (
            entries[0]["_rurgeId"].as_u64(),
            entries[1]["_rurgeId"].as_u64()
        ),
        (Some(1), Some(2)),
        "oldest first: {doc}"
    );
    let first = &entries[0];
    assert_eq!(
        first["startedDateTime"],
        capture_entry(1, "a").started_rfc3339(),
        "{doc}"
    );
    assert_eq!(first["_session"], "a", "{doc}");
    assert_eq!(first["_outcome"], "completed", "{doc}");
    assert_eq!(first["_notes"], json!([]), "{doc}");

    // a session nobody captured is the 404 the session's own endpoint gives
    assert_eq!(
        get(&api, "/v1/rurge/capture/sessions/nope/har").await,
        (404, json!({ "error": "unknown capture session `nope`" }))
    );
}

/// Bodies come out as text or as Base64, and what was left out says so in
/// `comment` (`phase 4 M4 design 8.2`): a compressed answer is shown decoded,
/// one that cannot be decoded is shown as stored with the reason, and a
/// truncated one says how much of it was kept.
#[tokio::test]
async fn har_bodies_are_text_or_base64_and_say_what_was_left_out() {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use rurge_engine::capture::{Body, Truncated};
    use std::io::Write;

    fn gzipped(data: &[u8]) -> Bytes {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).expect("in memory");
        Bytes::from(encoder.finish().expect("in memory"))
    }

    /// `capture_entry` with `body` as its response body and `encoding` on it.
    fn answered(
        id: u64,
        encoding: Option<&'static str>,
        body: rurge_engine::capture::Body,
    ) -> rurge_engine::capture::Entry {
        let mut entry = capture_entry(id, "a");
        if let Some(name) = encoding {
            entry
                .response
                .as_mut()
                .expect("a response")
                .headers
                .insert(header::CONTENT_ENCODING, HeaderValue::from_static(name));
        }
        entry.response_body = body;
        entry
    }

    let api = api().await;
    let plain = b"hello hello hello".to_vec();
    let gz = gzipped(&plain);
    assert!(api.engine.capture().put(answered(
        1,
        Some("gzip"),
        Body {
            size: gz.len() as u64,
            data: gz.clone(),
            truncated: None,
        }
    )));
    assert!(api.engine.capture().put(answered(
        2,
        None,
        Body {
            size: 3,
            data: Bytes::from_static(&[0x00, 0x9c, 0xff]),
            truncated: None,
        }
    )));
    assert!(api.engine.capture().put(answered(
        3,
        None,
        Body {
            size: 10,
            data: Bytes::from_static(b"0123"),
            truncated: Some(Truncated::Limit),
        }
    )));
    // br is not decoded: the bytes as they came, which here are no UTF-8
    let stored = Bytes::from_static(&[0x1b, 0x9c, 0xff, 0x00, 0x80]);
    assert!(api.engine.capture().put(answered(
        4,
        Some("br"),
        Body {
            size: stored.len() as u64,
            data: stored.clone(),
            truncated: None,
        }
    )));
    let half = gz.len() / 2;
    assert!(api.engine.capture().put(answered(
        5,
        Some("gzip"),
        Body {
            size: gz.len() as u64,
            data: Bytes::copy_from_slice(&gz[..half]),
            truncated: Some(Truncated::Limit),
        }
    )));

    // a request body of its own, one UTF-8 with a type and one binary
    let mut typed = capture_entry(6, "a");
    typed.request.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let sent = Bytes::from_static(b"{\"a\":1}");
    typed.request_body = Body {
        size: sent.len() as u64,
        data: sent,
        truncated: None,
    };
    assert!(api.engine.capture().put(typed));
    let mut binary = capture_entry(7, "a");
    binary.request_body = Body {
        size: 2,
        data: Bytes::from_static(&[0x80, 0x81]),
        truncated: None,
    };
    assert!(api.engine.capture().put(binary));

    let doc = har_of_a(&api).await;

    // a gzip answer is shown decoded, and what the transfer saved is the
    // difference between the two sizes
    assert_eq!(
        har_entry(&doc, 1)["response"]["content"],
        json!({
            "mimeType": "text/plain",
            "size": plain.len(),
            "compression": plain.len() as i64 - gz.len() as i64,
            "text": "hello hello hello",
        }),
        "{doc}"
    );
    assert_eq!(
        har_entry(&doc, 1)["response"]["bodySize"],
        gz.len(),
        "{doc}"
    );

    // what is no UTF-8 goes out as Base64, and says so
    assert_eq!(
        har_entry(&doc, 2)["response"]["content"],
        json!({
            "mimeType": "text/plain",
            "size": 3,
            "text": STANDARD.encode([0x00, 0x9c, 0xff]),
            "encoding": "base64",
        }),
        "{doc}"
    );

    // truncated: `bodySize` is what went by, `size` what was kept
    assert_eq!(
        har_entry(&doc, 3)["response"]["content"],
        json!({
            "mimeType": "text/plain",
            "size": 4,
            "text": "0123",
            "comment": "4 of 10 bytes stored",
        }),
        "{doc}"
    );
    assert_eq!(har_entry(&doc, 3)["response"]["bodySize"], 10, "{doc}");

    // an encoding rurge cannot undo: the bytes as they came, and why
    assert_eq!(
        har_entry(&doc, 4)["response"]["content"],
        json!({
            "mimeType": "text/plain",
            "size": stored.len(),
            "text": STANDARD.encode(&stored),
            "encoding": "base64",
            "comment": "not decoded: content-encoding br is not supported",
        }),
        "{doc}"
    );

    // both reasons, the truncation first
    assert_eq!(
        har_entry(&doc, 5)["response"]["content"],
        json!({
            "mimeType": "text/plain",
            "size": half,
            "text": STANDARD.encode(&gz[..half]),
            "encoding": "base64",
            "comment": format!(
                "{half} of {} bytes stored; not decoded: the body was truncated",
                gz.len()
            ),
        }),
        "{doc}"
    );

    // the request's side: text with its type, Base64 with `_encoding`
    assert_eq!(
        har_entry(&doc, 6)["request"]["postData"],
        json!({ "mimeType": "application/json", "text": "{\"a\":1}" }),
        "{doc}"
    );
    assert_eq!(har_entry(&doc, 6)["request"]["bodySize"], 7, "{doc}");
    assert_eq!(
        har_entry(&doc, 7)["request"]["postData"],
        json!({
            "mimeType": "",
            "text": STANDARD.encode([0x80, 0x81]),
            "_encoding": "base64",
        }),
        "{doc}"
    );
    // a request of no bytes has no `postData` at all
    assert!(
        har_entry(&doc, 1)["request"].get("postData").is_none(),
        "{doc}"
    );
    assert_eq!(har_entry(&doc, 1)["request"]["bodySize"], 0, "{doc}");
}

/// An entry the engine never answered is written the way mitmproxy writes one
/// (`phase 4 M4 design 8.2`): status 0 and nothing else; the failure's own
/// words are in `_error`, and `serverIPAddress` is there only when a remote
/// address was captured.
#[tokio::test]
async fn har_says_no_response_as_mitmproxy_does() {
    use rurge_engine::capture::{Body, Outcome};

    let api = api().await;
    let mut failed = capture_entry(1, "a");
    failed.response = None;
    failed.response_body = Body::empty();
    failed.outcome = Outcome::Failed;
    failed.error = Some("connection reset by peer".to_string());
    failed.remote = None;
    assert!(api.engine.capture().put(failed));

    let mut far = capture_entry(2, "a");
    far.remote = Some(SocketAddr::from(([10, 0, 0, 1], 8443)));
    assert!(api.engine.capture().put(far));

    let doc = har_of_a(&api).await;
    assert_eq!(
        &har_entry(&doc, 1)["response"],
        &json!({
            "status": 0,
            "statusText": "",
            "httpVersion": "",
            "cookies": [],
            "headers": [],
            "content": { "size": 0, "mimeType": "" },
            "redirectURL": "",
            "headersSize": -1,
            "bodySize": -1,
        }),
        "{doc}"
    );
    assert_eq!(
        har_entry(&doc, 1)["_error"],
        "connection reset by peer",
        "{doc}"
    );
    assert!(har_entry(&doc, 1).get("serverIPAddress").is_none(), "{doc}");
    // the address of the server, without the port of the connection
    assert_eq!(har_entry(&doc, 2)["serverIPAddress"], "10.0.0.1", "{doc}");
}

/// The four credential headers are `***` in a HAR as well and no cookie is
/// read out of one of them, `redirectURL` is the `location` header, and
/// `statusText` is the status' own reason (`phase 4 M4 design 6.6`, `8.2`).
#[tokio::test]
async fn har_masks_the_four_headers_and_leaves_cookies_empty() {
    let api = api().await;
    let mut masked = capture_entry(1, "a");
    masked.request.headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer s3cret"),
    );
    masked.request.headers.insert(
        header::PROXY_AUTHORIZATION,
        HeaderValue::from_static("Basic c2VjcmV0"),
    );
    masked
        .request
        .headers
        .insert(header::COOKIE, HeaderValue::from_static("sid=s3cret"));
    masked
        .response
        .as_mut()
        .expect("a response")
        .headers
        .insert(
            header::SET_COOKIE,
            HeaderValue::from_static("sid=s3cret; HttpOnly"),
        );
    assert!(api.engine.capture().put(masked));
    let mut moved = capture_entry(2, "a");
    {
        let response = moved.response.as_mut().expect("a response");
        response.status = StatusCode::FOUND;
        response.headers.insert(
            header::LOCATION,
            HeaderValue::from_static("https://b.test/next"),
        );
    }
    assert!(api.engine.capture().put(moved));

    let doc = har_of_a(&api).await;
    let value = |an: &Value, side: &str, name: &str| {
        an[side]["headers"]
            .as_array()
            .and_then(|headers| headers.iter().find(|h| h["name"] == name))
            .and_then(|h| h["value"].as_str())
            .map(str::to_string)
    };
    let first = har_entry(&doc, 1);
    for (side, name) in [
        ("request", "authorization"),
        ("request", "proxy-authorization"),
        ("request", "cookie"),
        ("response", "set-cookie"),
    ] {
        assert_eq!(
            value(first, side, name).as_deref(),
            Some("***"),
            "the {name} of the {side}: {doc}"
        );
    }
    assert_eq!(first["request"]["cookies"], json!([]), "{doc}");
    assert_eq!(first["response"]["cookies"], json!([]), "{doc}");
    assert_eq!(first["response"]["statusText"], "OK", "{doc}");
    assert_eq!(first["response"]["redirectURL"], "", "{doc}");
    assert_eq!(
        har_entry(&doc, 2)["response"]["redirectURL"],
        "https://b.test/next",
        "{doc}"
    );
    assert_eq!(
        har_entry(&doc, 2)["response"]["statusText"],
        "Found",
        "{doc}"
    );
}

/// The query string is split into names and values, a `CONNECT` has none to
/// split, versions are written the way `http::Version` prints them, and the
/// sizes nobody measured are `-1` (`phase 4 M4 design 8.2`, M4-D26).
#[tokio::test]
async fn har_splits_query_strings_and_gives_connect_none() {
    use rurge_engine::capture::{Body, Outcome};

    let api = api().await;
    let mut queried = capture_entry(1, "a");
    queried.request.url = "https://a.test/p?x=1&y=%20z".to_string();
    queried.request.version = Version::HTTP_2;
    assert!(api.engine.capture().put(queried));

    let mut tunnel = capture_entry(2, "a");
    tunnel.request.method = Method::CONNECT;
    tunnel.request.url = "a.test:443".to_string();
    tunnel.response = None;
    tunnel.response_body = Body::empty();
    tunnel.outcome = Outcome::Upgraded;
    assert!(api.engine.capture().put(tunnel));

    let doc = har_of_a(&api).await;
    let request = &har_entry(&doc, 1)["request"];
    assert_eq!(
        request["queryString"],
        json!([{ "name": "x", "value": "1" }, { "name": "y", "value": " z" }]),
        "{doc}"
    );
    assert_eq!(request["httpVersion"], "HTTP/2.0", "{doc}");
    assert_eq!(request["headersSize"], -1, "{doc}");
    assert_eq!(har_entry(&doc, 1)["cache"], json!({}), "{doc}");
    let tunnel = har_entry(&doc, 2);
    assert_eq!(tunnel["request"]["method"], "CONNECT", "{doc}");
    assert_eq!(tunnel["request"]["url"], "a.test:443", "{doc}");
    assert_eq!(tunnel["request"]["queryString"], json!([]), "{doc}");
    assert_eq!(tunnel["request"]["httpVersion"], "HTTP/1.1", "{doc}");
    assert_eq!(tunnel["response"]["headersSize"], -1, "{doc}");
    assert_eq!(har_entry(&doc, 1)["response"]["headersSize"], -1, "{doc}");
}

/// `GET /v1/modules`: what the load found, and the shape of an item
/// (`phase 5 M1 design 11.1`). The value of an argument is a secret and is
/// in no answer.
#[tokio::test]
async fn modules_lists_what_the_load_found() {
    let api = api_seeded("", "", |dir| {
        std::fs::write(
            dir.join("a.sgmodule"),
            "#!name=A\n#!desc=first\n#!version=1.2\n#!arguments=token\n\
#!arguments-desc=Service token\n#!system=mac\n#!requirement=CORE_VERSION>=1\n\
[Rule]\nDOMAIN,{{{token}}}.test,REJECT\n",
        )
        .unwrap();
        std::fs::write(dir.join("b.sgmodule"), "[General]\nloglevel = notify\n").unwrap();
        std::fs::write(
            dir.join(rurge_engine::modules::STATE_FILE),
            r#"{"version": 1, "modules": {"A": {"enabled": true, "arguments": {"token": "S3CR3T"}}}}"#,
        )
        .unwrap();
    })
    .await;
    let (status, body) = get(&api, "/v1/modules").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["enabled"], json!(["A"]));
    assert_eq!(body["available"], json!(["A", "b"]));
    let modules = body["modules"].as_array().expect("the modules");
    assert_eq!(modules.len(), 2, "{body}");
    assert_eq!(
        modules
            .iter()
            .map(|m| m["name"].clone())
            .collect::<Vec<_>>(),
        vec![json!("A"), json!("b")],
        "in the order of Config::modules"
    );
    let a = &modules[0];
    assert_eq!(a["enabled"], json!(true));
    assert_eq!(a["type"], json!("local"));
    assert_eq!(
        Path::new(a["path"].as_str().expect("a path")),
        api.dir.path().join("a.sgmodule")
    );
    assert_eq!(a["description"], json!("first"));
    assert_eq!(a["category"], Value::Null);
    assert_eq!(
        a["header"],
        json!({
            "arguments": "token",
            "arguments-desc": "Service token",
            "desc": "first",
            "name": "A",
            "requirement": "CORE_VERSION>=1",
            "system": "mac",
            "version": "1.2"
        }),
        "the header, key for key"
    );
    assert_eq!(a["arguments"], json!(["token"]));
    assert!(a["updated-at"].is_u64(), "{a}");
    assert_eq!(a["sections"], json!({ "Rule": 1 }));
    assert!(a.get("load-error").is_none(), "{a}");
    assert!(a.get("applied").is_none(), "{a}");
    let b = &modules[1];
    assert_eq!(b["enabled"], json!(false));
    assert_eq!(b["type"], json!("local"));
    assert_eq!(b["sections"], json!({ "General": 1 }));

    let (status, _, bytes) = call_text(api.addr, "GET", "/v1/modules", Some(KEY), None).await;
    assert_eq!(status, 200);
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("S3CR3T"), "{text}");
}

/// An enabled module the load refused is listed with the reason and without
/// `sections` (`phase 5 M1 design 11.1`).
#[tokio::test]
async fn modules_list_a_load_error() {
    let api = api_seeded("", "", |dir| {
        std::fs::write(
            dir.join("c.sgmodule"),
            "#!name=C\n#!system=ios\n[Rule]\nDOMAIN,c.test,REJECT\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(rurge_engine::modules::STATE_FILE),
            r#"{"version": 1, "modules": {"C": {"enabled": true}}}"#,
        )
        .unwrap();
    })
    .await;
    let (status, body) = get(&api, "/v1/modules").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["enabled"], json!(["C"]));
    let c = &body["modules"][0];
    assert_eq!(c["name"], json!("C"));
    assert_eq!(c["load-error"], json!("for ios only"));
    assert!(c.get("sections").is_none(), "{c}");
}

/// `GET /v1/modules/detail`: one item of the list, with its text, redacted
/// unless `sensitive` is set (`phase 5 M1 design 11.2`).
#[tokio::test]
async fn module_detail_gives_the_text_redacted_unless_sensitive() {
    const TEXT: &str = "#!name=A\n[Rule]\nDOMAIN,a.test,REJECT\n\
[Proxy]\nLocked = trojan, 1.2.3.4, 443, password=S3CR3T\n";
    let api = api_seeded("", "", |dir| {
        std::fs::write(dir.join("a.sgmodule"), TEXT).unwrap();
        std::fs::write(
            dir.join(rurge_engine::modules::STATE_FILE),
            r#"{"version": 1, "modules": {"A": {"enabled": true}}}"#,
        )
        .unwrap();
    })
    .await;
    let (status, body) = get(&api, "/v1/modules/detail?name=A").await;
    assert_eq!(status, 200, "{body}");
    let text = body["text"].as_str().expect("the text");
    assert!(text.contains("password=***"), "{text}");
    assert!(!text.contains("S3CR3T"), "{text}");
    let mut without_text = body.clone();
    without_text
        .as_object_mut()
        .expect("an item")
        .remove("text");
    assert_eq!(
        without_text,
        get(&api, "/v1/modules").await.1["modules"][0],
        "the item of the list"
    );
    let (status, body) = get(&api, "/v1/modules/detail?name=A&sensitive=1").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["text"], json!(TEXT), "the file as it is");

    let (status, _, bytes) = call_text(
        api.addr,
        "GET",
        "/v1/modules/detail?name=A",
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(status, 200);
    let raw = String::from_utf8_lossy(&bytes);
    assert!(!raw.contains("S3CR3T"), "{raw}");
}

/// A name no module of the load has is a 404, and no name at all is a 400
/// (`phase 5 M1 design 11.2`).
#[tokio::test]
async fn module_detail_of_an_unknown_name_is_404() {
    let api = api().await;
    let (status, body) = get(&api, "/v1/modules/detail?name=nope").await;
    assert_eq!(
        (status, body),
        (404, json!({ "error": "no module is named `nope`" }))
    );
    let (status, _) = get(&api, "/v1/modules/detail").await;
    assert_eq!(status, 400);
}

/// `POST /v1/modules`: the settings are written, then the daemon reloads
/// (`phase 5 M1 design 11.3`). A stored value of an argument stays where it
/// was.
#[tokio::test]
async fn post_modules_writes_the_settings_and_reloads() {
    let api = api_seeded("", "", |dir| {
        std::fs::write(
            dir.join("a.sgmodule"),
            "#!name=A\n#!arguments=token\n[Rule]\nDOMAIN,{{{token}}}.test,REJECT\n",
        )
        .unwrap();
        std::fs::write(dir.join("b.sgmodule"), "[General]\nloglevel = notify\n").unwrap();
        std::fs::write(
            dir.join(rurge_engine::modules::STATE_FILE),
            r#"{"version": 1, "modules": {"A": {"enabled": true, "arguments": {"token": "S3CR3T"}}}}"#,
        )
        .unwrap();
    })
    .await;
    let (status, body) = post(&api, "/v1/modules", json!({ "A": false, "b": true })).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        json!({ "ok": true, "errors": 0, "warnings": 1, "listenersRebound": false }),
        "the reload's result, as /v1/profiles/reload gives it"
    );
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 1);
    let state: Value = serde_json::from_slice(
        &std::fs::read(api.dir.path().join(rurge_engine::modules::STATE_FILE)).unwrap(),
    )
    .unwrap();
    assert_eq!(state["modules"]["A"]["enabled"], json!(false));
    assert_eq!(
        state["modules"]["A"]["arguments"]["token"],
        json!("S3CR3T"),
        "a stored value stays"
    );
    assert_eq!(state["modules"]["b"]["enabled"], json!(true));
}

/// `POST /v1/modules` refuses a name the load did not find and a body that is
/// not names to booleans, in fixed texts, and changes nothing
/// (`phase 5 M1 design 11.3`).
#[tokio::test]
async fn post_modules_refuses_a_name_it_does_not_list_or_a_value_that_is_not_a_boolean() {
    const BAD_BODY: &str = "the body must be a JSON object that maps module names to true or false";
    let api = api_seeded("", "", |dir| {
        std::fs::write(
            dir.join("a.sgmodule"),
            "#!name=A\n[Rule]\nDOMAIN,a.test,REJECT\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(rurge_engine::modules::STATE_FILE),
            r#"{"version": 1, "modules": {"A": {"enabled": true}}}"#,
        )
        .unwrap();
    })
    .await;
    let path = api.dir.path().join(rurge_engine::modules::STATE_FILE);
    let before = std::fs::read(&path).unwrap();

    let (status, said) = post(&api, "/v1/modules", json!({ "nope": true })).await;
    assert_eq!(status, 400, "{said}");
    assert_eq!(said, json!({ "error": "no module is named `nope`" }));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 0);

    for body in [json!({ "A": "yes" }), json!({}), json!([])] {
        let (status, said) = post(&api, "/v1/modules", body.clone()).await;
        assert_eq!(status, 400, "{said} for {body}");
        assert_eq!(said, json!({ "error": BAD_BODY }), "for {body}");
        assert_eq!(std::fs::read(&path).unwrap(), before, "after {body}");
        assert_eq!(
            api.control.reloads.load(Ordering::SeqCst),
            0,
            "after {body}"
        );
    }

    let (status, _, bytes) = call_text(
        api.addr,
        "POST",
        "/v1/modules",
        Some(KEY),
        Some("not json".to_string()),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(
        String::from_utf8_lossy(&bytes),
        format!(r#"{{"error":"{BAD_BODY}"}}"#)
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 0);
}

/// A daemon that keeps no modules cannot change them: 501, and the list still
/// answers (`phase 5 M1 plan P5`).
#[tokio::test]
async fn module_changes_need_a_store() {
    let api = api().await;
    let (addr, server, token) = api.serve_apart().await;
    tokio::spawn(server);
    let (status, body) = call(
        addr,
        "POST",
        "/v1/modules",
        Some(KEY),
        Some(json!({ "A": true })),
    )
    .await;
    assert_eq!(
        (status, body),
        (501, json!({ "error": "this rurge cannot change modules" }))
    );
    let (status, body) = call(addr, "GET", "/v1/modules", Some(KEY), None).await;
    assert_eq!(status, 200);
    assert_eq!(
        body,
        json!({ "enabled": [], "available": [], "modules": [] })
    );
    token.cancel();
}

/// The text of the module the install cases put on the loopback server: one
/// section, so that it is a module.
const ROUTER_MODULE: &str = "#!name=Router\n[Rule]\nDOMAIN,router.test,DIRECT\n";

/// The file of the module state in the data directory of `api`.
fn modules_state_path(api: &Api) -> PathBuf {
    api.dir.path().join(rurge_engine::modules::STATE_FILE)
}

/// The directory the installed modules are kept in, under `api`'s data
/// directory.
fn modules_dir(api: &Api) -> PathBuf {
    api.dir.path().join(rurge_engine::modules::MODULES_DIR)
}

/// `POST /v1/rurge/modules/install` downloads the module into the data
/// directory, where it is installed disabled, and reloads; the answer has the
/// name the text gives and the reload's result (`phase 5 M1 design 11.4`).
#[tokio::test]
async fn install_downloads_the_module_and_reloads() {
    let server = TestServer::spawn().await;
    server.set("/m.sgmodule", ROUTER_MODULE);
    let api = api().await;
    let url = server.url("/m.sgmodule");
    let key = key_of(&url);
    let (status, body) = post(
        &api,
        "/v1/rurge/modules/install",
        json!({ "url": url.as_str() }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["name"], json!("Router"));
    assert_eq!(
        body["reload"],
        json!({ "ok": true, "errors": 0, "warnings": 1, "listenersRebound": false }),
        "the reload's result"
    );
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 1);
    assert_eq!(
        std::fs::read_to_string(modules_dir(&api).join(format!("{key}.sgmodule"))).unwrap(),
        ROUTER_MODULE,
        "the bytes as they were downloaded"
    );
    let state: Value =
        serde_json::from_slice(&std::fs::read(modules_state_path(&api)).unwrap()).unwrap();
    assert_eq!(state["installed"][&key]["url"], json!(url.as_str()));
    assert!(state["installed"][&key]["installedAt"].is_u64(), "{state}");
    assert!(state["installed"][&key]["updatedAt"].is_u64(), "{state}");
    assert_eq!(state["modules"], json!({}), "a new module is not enabled");
}

/// What is not a module is refused with the text that says which it is, and
/// nothing is kept: no state file, no directory of modules, no reload
/// (`phase 5 M1 design 11.4`).
#[tokio::test]
async fn install_refuses_what_is_not_a_module_and_keeps_nothing() {
    const BAD_BODY: &str = "the body must be a JSON object with a string \"url\"";
    let server = TestServer::spawn().await;
    server.set("/index.html", "<html><body>Sign in</body></html>");
    let api = api().await;
    let missing = server.url("/missing.sgmodule");
    let (status, body) = post(
        &api,
        "/v1/rurge/modules/install",
        json!({ "url": missing.as_str() }),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    let origin = rurge_config::remote::origin(&missing);
    assert_eq!(
        body,
        json!({ "error": format!("the download from {origin} failed: http status 404") })
    );
    assert!(!body.to_string().contains("/missing"), "{body}");
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 0);

    let html = server.url("/index.html");
    let (status, body) = post(
        &api,
        "/v1/rurge/modules/install",
        json!({ "url": html.as_str() }),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(
        body,
        json!({ "error": "the text is not a module: it has no section" })
    );

    for body_sent in [json!({ "url": 1 }), json!({}), json!([])] {
        let (status, said) = post(&api, "/v1/rurge/modules/install", body_sent.clone()).await;
        assert_eq!(status, 400, "{said} for {body_sent}");
        assert_eq!(said, json!({ "error": BAD_BODY }), "for {body_sent}");
    }
    let (status, _, bytes) = call_text(
        api.addr,
        "POST",
        "/v1/rurge/modules/install",
        Some(KEY),
        Some("not json".to_string()),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(
        String::from_utf8_lossy(&bytes),
        json!({ "error": BAD_BODY }).to_string()
    );

    assert!(!modules_state_path(&api).exists(), "no state file");
    assert!(!modules_dir(&api).exists(), "no directory of modules");
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 0);
}

/// A URL that carries a token keeps it in the state file alone: not in the
/// error of a failed download, not in the answer of an install, not in what
/// the list answers (`phase 5 M1 design 14`).
#[tokio::test]
async fn an_install_url_with_a_token_never_comes_back() {
    let server = TestServer::spawn().await;
    server.set("/plain.sgmodule", "[Rule]\nDOMAIN,plain.test,DIRECT\n");
    let api = api().await;

    let missing = server.url("/missing.sgmodule?token=S3CR3T");
    let (status, _, bytes) = call_text(
        api.addr,
        "POST",
        "/v1/rurge/modules/install",
        Some(KEY),
        Some(json!({ "url": missing.as_str() }).to_string()),
    )
    .await;
    assert_eq!(status, 400);
    let said = String::from_utf8_lossy(&bytes).into_owned();
    assert!(!said.contains("S3CR3T"), "{said}");
    assert_eq!(
        said,
        format!(
            r#"{{"error":"the download from {} failed: http status 404"}}"#,
            rurge_config::remote::origin(&missing)
        )
    );

    let url = server.url("/plain.sgmodule?token=S3CR3T");
    let (status, _, bytes) = call_text(
        api.addr,
        "POST",
        "/v1/rurge/modules/install",
        Some(KEY),
        Some(json!({ "url": url.as_str() }).to_string()),
    )
    .await;
    assert_eq!(status, 200);
    let answered = String::from_utf8_lossy(&bytes).into_owned();
    assert!(!answered.contains("S3CR3T"), "{answered}");
    let reply: Value = serde_json::from_str(&answered).unwrap();
    assert_eq!(
        reply["name"],
        json!("plain"),
        "the name comes from the path, not from the query"
    );

    // The reload of this test's control does not rebuild the configuration,
    // so the module just installed is not in Config::modules and the list
    // cannot show it: this assertion is what guards the answer if a fixture
    // ever reloads for real.
    let (status, _, bytes) = call_text(api.addr, "GET", "/v1/modules", Some(KEY), None).await;
    assert_eq!(status, 200);
    let listed = String::from_utf8_lossy(&bytes).into_owned();
    assert!(!listed.contains("S3CR3T"), "{listed}");

    let state = std::fs::read_to_string(modules_state_path(&api)).unwrap();
    assert!(state.contains("S3CR3T"), "the state file is where it stays");
}

/// `update` downloads the installed module again by name and `remove` takes it
/// with its file and its setting away, each reloading once; a name that is not
/// installed is refused (`phase 5 M1 design 11.4`).
#[tokio::test]
async fn update_and_remove_go_by_the_name() {
    const A4: &str = "the body must be a JSON object with a string \"name\"";
    const NEW_TEXT: &str = "#!name=Router\n#!version=2\n[Rule]\nDOMAIN,new.test,DIRECT\n";
    let server = TestServer::spawn().await;
    server.set("/m.sgmodule", ROUTER_MODULE);
    let api = api().await;
    // a setting of the name is there before the module is, so that the remove
    // has one to take away
    std::fs::write(
        modules_state_path(&api),
        r#"{"version": 1, "modules": {"Router": {"enabled": false, "arguments": {}}}}"#,
    )
    .unwrap();
    let url = server.url("/m.sgmodule");
    let key = key_of(&url);
    let file = modules_dir(&api).join(format!("{key}.sgmodule"));
    let state = || -> Value {
        serde_json::from_slice(&std::fs::read(modules_state_path(&api)).unwrap()).unwrap()
    };
    let (status, body) = post(
        &api,
        "/v1/rurge/modules/install",
        json!({ "url": url.as_str() }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(state()["modules"]["Router"]["enabled"], json!(false));

    server.set("/m.sgmodule", NEW_TEXT);
    let (status, body) = post(
        &api,
        "/v1/rurge/modules/update",
        json!({ "name": "Router" }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["name"], json!("Router"));
    assert_eq!(
        body["reload"],
        json!({ "ok": true, "errors": 0, "warnings": 1, "listenersRebound": false })
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        NEW_TEXT,
        "the new text"
    );
    assert_eq!(state()["installed"][&key]["url"], json!(url.as_str()));
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 2);

    let (status, body) = post(
        &api,
        "/v1/rurge/modules/remove",
        json!({ "name": "Router" }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        json!({
            "reload": { "ok": true, "errors": 0, "warnings": 1, "listenersRebound": false }
        })
    );
    assert!(!file.exists(), "the file is gone");
    assert_eq!(state()["installed"], json!({}), "the install is gone");
    assert_eq!(state()["modules"], json!({}), "the setting is gone");
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 3);

    let (status, said) = post(&api, "/v1/rurge/modules/update", json!({ "name": "Nope" })).await;
    assert_eq!(status, 400, "{said}");
    assert_eq!(
        said,
        json!({ "error": "no installed module is named `Nope`" })
    );
    let (status, said) = post(&api, "/v1/rurge/modules/remove", json!({ "name": "Nope" })).await;
    assert_eq!(status, 400, "{said}");
    assert_eq!(
        said,
        json!({ "error": "no installed module is named `Nope`" })
    );
    for path in ["/v1/rurge/modules/update", "/v1/rurge/modules/remove"] {
        let (status, said) = post(&api, path, json!({ "name": 1 })).await;
        assert_eq!(status, 400, "{said} of {path}");
        assert_eq!(said, json!({ "error": A4 }), "of {path}");
    }
    assert_eq!(
        api.control.reloads.load(Ordering::SeqCst),
        3,
        "a refused change does not reload"
    );
}

/// A local module of the same name keeps the setting of the name: `remove`
/// takes away the installed one and its file, not what the local one uses
/// (`phase 5 M1 design 10.4`).
#[tokio::test]
async fn remove_keeps_the_setting_another_module_of_the_name_uses() {
    let server = TestServer::spawn().await;
    server.set("/m.sgmodule", ROUTER_MODULE);
    let api = api_seeded("", "", |dir| {
        std::fs::write(
            dir.join("local.sgmodule"),
            "#!name=Router\n[Rule]\nDOMAIN,local.test,DIRECT\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(rurge_engine::modules::STATE_FILE),
            r#"{"version": 1, "modules": {"Router": {"enabled": true}}}"#,
        )
        .unwrap();
    })
    .await;
    assert!(
        api.engine
            .runtime()
            .config
            .modules
            .iter()
            .any(|module| module.name == "Router" && module.kind == ModuleKind::Local),
        "the local module is the one the name uses"
    );
    let url = server.url("/m.sgmodule");
    let key = key_of(&url);
    let file = modules_dir(&api).join(format!("{key}.sgmodule"));
    let (status, body) = post(
        &api,
        "/v1/rurge/modules/install",
        json!({ "url": url.as_str() }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(file.exists());
    let (status, body) = post(
        &api,
        "/v1/rurge/modules/remove",
        json!({ "name": "Router" }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(!file.exists(), "the file of the installed module is gone");
    let state: Value =
        serde_json::from_slice(&std::fs::read(modules_state_path(&api)).unwrap()).unwrap();
    assert_eq!(state["installed"], json!({}));
    assert_eq!(
        state["modules"]["Router"]["enabled"],
        json!(true),
        "the setting of the name stays for the local module"
    );
}

/// The text of the module the argument cases give values to: two arguments
/// declared, one section.
const ARGUMENTS_MODULE: &str = "#!name=A\n#!arguments=a,b\n[Rule]\nDOMAIN,a.test,REJECT\n";

/// `POST /v1/rurge/modules/arguments` stores a value and forgets it again on
/// `null`, reloading once each time; neither answer carries the value
/// (`phase 5 M1 design 11.4`).
#[tokio::test]
async fn arguments_are_set_and_unset_by_name() {
    let api = api_seeded("", "", |dir| {
        std::fs::write(dir.join("a.sgmodule"), ARGUMENTS_MODULE).unwrap();
    })
    .await;
    let state = || -> Value {
        serde_json::from_slice(&std::fs::read(modules_state_path(&api)).unwrap()).unwrap()
    };
    let (status, _, bytes) = call_text(
        api.addr,
        "POST",
        "/v1/rurge/modules/arguments",
        Some(KEY),
        Some(json!({ "name": "A", "arguments": { "a": "S3CR3T" } }).to_string()),
    )
    .await;
    assert_eq!(status, 200);
    let answered = String::from_utf8_lossy(&bytes).into_owned();
    assert!(!answered.contains("S3CR3T"), "{answered}");
    assert_eq!(
        serde_json::from_str::<Value>(&answered).unwrap(),
        json!({ "reload": { "ok": true, "errors": 0, "warnings": 1, "listenersRebound": false } })
    );
    assert_eq!(state()["modules"]["A"]["arguments"]["a"], json!("S3CR3T"));
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 1);

    let (status, _, bytes) = call_text(
        api.addr,
        "POST",
        "/v1/rurge/modules/arguments",
        Some(KEY),
        Some(json!({ "name": "A", "arguments": { "a": null } }).to_string()),
    )
    .await;
    assert_eq!(status, 200);
    assert!(!String::from_utf8_lossy(&bytes).contains("S3CR3T"));
    let stored = state();
    assert!(
        stored["modules"]["A"]["arguments"].get("a").is_none(),
        "a null forgets the value: {stored}"
    );
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 2);
}

/// `POST /v1/rurge/modules/arguments` refuses an argument the module does not
/// declare, a value that has a line break and one longer than 4096 bytes, in
/// fixed texts that quote no value, and writes nothing; a value of exactly
/// 4096 bytes is kept (`phase 5 M1 design 11.4`).
#[tokio::test]
async fn arguments_refuse_what_the_module_does_not_declare_or_cannot_keep() {
    const A5: &str = "the body must be a JSON object with a string \"name\" and an object \"arguments\" that maps argument names to a string or null";
    let api = api_seeded("", "", |dir| {
        std::fs::write(dir.join("a.sgmodule"), ARGUMENTS_MODULE).unwrap();
    })
    .await;
    let path = modules_state_path(&api);
    let long = "v".repeat(4097);
    let refused = [
        (
            json!({ "name": "A", "arguments": { "c": "S3CR3T" } }),
            "module `A` declares no argument `c`",
        ),
        (
            json!({ "name": "A", "arguments": { "a": "S3CR3T\nx" } }),
            "the value of `a` has a line break",
        ),
        (
            json!({ "name": "A", "arguments": { "b": "x\rS3CR3T" } }),
            "the value of `b` has a line break",
        ),
        (
            json!({ "name": "A", "arguments": { "a": long } }),
            "the value of `a` is longer than 4096 bytes",
        ),
        (json!({ "name": "A" }), A5),
        (json!({ "name": "A", "arguments": {} }), A5),
        (json!({ "name": "A", "arguments": { "a": 1 } }), A5),
        (json!({ "arguments": { "a": "x" } }), A5),
        (
            json!({ "name": "Nope", "arguments": { "a": "S3CR3T" } }),
            "no module is named `Nope`",
        ),
    ];
    for (body, said) in refused.iter() {
        let (status, _, bytes) = call_text(
            api.addr,
            "POST",
            "/v1/rurge/modules/arguments",
            Some(KEY),
            Some(body.to_string()),
        )
        .await;
        assert_eq!(status, 400, "for {body}");
        assert_eq!(
            String::from_utf8_lossy(&bytes),
            json!({ "error": said }).to_string(),
            "for {body}"
        );
        assert!(
            !String::from_utf8_lossy(&bytes).contains("S3CR3T"),
            "for {body}"
        );
        assert!(!path.exists(), "nothing is written for {body}");
        assert_eq!(
            api.control.reloads.load(Ordering::SeqCst),
            0,
            "no reload for {body}"
        );
    }
    let (status, _, bytes) = call_text(
        api.addr,
        "POST",
        "/v1/rurge/modules/arguments",
        Some(KEY),
        Some("not json".to_string()),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(
        String::from_utf8_lossy(&bytes),
        json!({ "error": A5 }).to_string()
    );
    assert!(!path.exists());

    let kept = "v".repeat(4096);
    let (status, body) = post(
        &api,
        "/v1/rurge/modules/arguments",
        json!({ "name": "A", "arguments": { "b": kept } }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(api.control.reloads.load(Ordering::SeqCst), 1);
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        state["modules"]["A"]["arguments"]["b"]
            .as_str()
            .unwrap()
            .len(),
        4096,
        "a value of 4096 bytes is kept whole"
    );
}

/// A `modules.json` that cannot be read makes every change of `modules.json`
/// fail with a 500 that says why, and leaves the file as it is: the load still
/// lists the local module, so the name passes and the write is what fails
/// (`phase 5 M1 design 10.1`, `11.4`).
#[tokio::test]
async fn a_broken_state_answers_500_and_is_left_as_it_is() {
    const BROKEN: &str = r#"{"version": 1, "modules": {"S3CR3T": tru}}"#;
    let api = api_seeded("", "", |dir| {
        std::fs::write(
            dir.join("a.sgmodule"),
            "#!name=A\n#!arguments=a\n[Rule]\nDOMAIN,a.test,REJECT\n",
        )
        .unwrap();
        std::fs::write(dir.join(rurge_engine::modules::STATE_FILE), BROKEN).unwrap();
    })
    .await;
    let path = modules_state_path(&api);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), BROKEN);

    let calls = [
        ("/v1/modules", json!({ "A": true })),
        (
            "/v1/rurge/modules/arguments",
            json!({ "name": "A", "arguments": { "a": "x" } }),
        ),
        ("/v1/rurge/modules/remove", json!({ "name": "A" })),
    ];
    for (route, body) in calls {
        let (status, _, bytes) =
            call_text(api.addr, "POST", route, Some(KEY), Some(body.to_string())).await;
        assert_eq!(status, 500, "{route}: {}", String::from_utf8_lossy(&bytes));
        let said = serde_json::from_slice::<Value>(&bytes).unwrap();
        let text = said["error"].as_str().unwrap_or_else(|| panic!("{said}"));
        assert!(
            text.starts_with("the module state cannot be read: "),
            "{route}: {text}"
        );
        assert!(text.ends_with("; fix or remove modules.json"), "{text}");
        assert!(!text.contains("S3CR3T"), "{text}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), BROKEN, "{route}");
        assert_eq!(api.control.reloads.load(Ordering::SeqCst), 0, "{route}");
    }
}

/// Updating a module refreshes the external resources only that module uses,
/// in the background, and not one the profile uses too: `fromModule` is what
/// tells them apart. Installing the same URL again is an update and refreshes
/// them the same way (`phase 5 M1 design 13`).
#[tokio::test]
async fn an_update_refreshes_the_resources_only_the_module_uses() {
    let server = TestServer::spawn().await;
    let module_url = server.url("/m.sgmodule");
    let only_url = server.url("/only.list");
    let both_url = server.url("/both.list");
    let module_text =
        format!("#!name=Router\n[Rule]\nRULE-SET,{only_url},DIRECT\nRULE-SET,{both_url},DIRECT\n");
    server.set("/m.sgmodule", module_text.clone());
    server.set("/only.list", "DOMAIN,only.test\n");
    server.set("/both.list", "DOMAIN,both.test\n");
    let key = key_of(&module_url);
    // Both sets are cached as checked ten minutes ago, so the load downloads
    // neither of them: what the case counts is what the update asks for.
    let checked = SystemTime::now() - Duration::from_secs(600);
    let seed = |dir: &Path| {
        std::fs::create_dir_all(dir.join(rurge_engine::modules::MODULES_DIR)).unwrap();
        std::fs::write(
            dir.join(rurge_engine::modules::MODULES_DIR)
                .join(format!("{key}.sgmodule")),
            &module_text,
        )
        .unwrap();
        std::fs::write(
            dir.join(rurge_engine::modules::STATE_FILE),
            json!({
                "version": 1,
                "installed": {
                    key.clone(): {
                        "url": module_url.as_str(),
                        "installedAt": 1,
                        "updatedAt": 1,
                    }
                },
                "modules": { "Router": { "enabled": true } },
            })
            .to_string(),
        )
        .unwrap();
        seed_cache(dir, &only_url, b"DOMAIN,only.test\n", checked);
        seed_cache(dir, &both_url, b"DOMAIN,both.test\n", checked);
    };
    let api = api_online(&format!("RULE-SET,{both_url},DIRECT"), "", &server, seed).await;

    let before = listed(api.addr).await;
    let resource = |path: &url::Url| {
        before
            .iter()
            .find(|r| r["path"] == json!(path.as_str()))
            .unwrap_or_else(|| panic!("no resource of {path}"))
            .clone()
    };
    assert_eq!(resource(&only_url)["fromModule"], json!("Router"));
    assert_eq!(
        resource(&both_url)["fromModule"],
        Value::Null,
        "the profile uses this one too"
    );
    assert_eq!(server.hits("/only.list"), 0, "nothing was due at the load");
    assert_eq!(server.hits("/both.list"), 0, "nothing was due at the load");

    let (status, body) = post(
        &api,
        "/v1/rurge/modules/update",
        json!({ "name": "Router" }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["name"], json!("Router"));
    assert_eq!(
        server.hits("/m.sgmodule"),
        1,
        "the module was downloaded again"
    );

    // The update of `/only.list` is a task of its own, so this waits for it,
    // the way `wait_until` does, with ten seconds rather than five.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while server.hits("/only.list") == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "/only.list was not updated in time"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(server.hits("/only.list"), 1, "updated once");
    // This waits for `/both.list` not to be updated: it is a hundred times the
    // loopback download a request of this test takes.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        server.hits("/both.list"),
        0,
        "a resource the profile uses too is left to the profile"
    );

    // The same URL installed again is an update of that module: the store
    // says it replaced the install, and the endpoint refreshes the same
    // resources an update does (`phase 5 M1 design 13`).
    let (status, body) = post(
        &api,
        "/v1/rurge/modules/install",
        json!({ "url": module_url.as_str() }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["name"], json!("Router"));
    assert_eq!(
        server.hits("/m.sgmodule"),
        2,
        "the module was downloaded again"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while server.hits("/only.list") < 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "/only.list was not updated in time after the install"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(server.hits("/only.list"), 2, "updated once more");
    // As above: this waits for `/both.list` not to be updated.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        server.hits("/both.list"),
        0,
        "the install leaves to the profile what the profile uses too"
    );
}
