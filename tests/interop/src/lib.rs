//! A sing-box child process on the loopback, for interoperability tests
//! (M1 design §8). Nothing here downloads, installs or configures anything
//! outside a temporary directory: the rendered configuration listens on
//! 127.0.0.1 only (the UDP port of a `hysteria2` or `tuic` inbound too) —
//! but for the UDP port of a WireGuard endpoint, which sing-box opens on
//! every address — its single outbound is `direct`, and it never holds a key
//! that touches the machine (`set_system_proxy`, `tun`, `auto_route`; a
//! WireGuard endpoint runs in user space).

pub mod coredns;
pub mod dnsproxy;
pub mod masque_server;
pub mod mihomo;
pub mod shadowsocks_rust;
pub mod snell_server;
pub mod sshd;
pub mod trusttunnel;
pub mod tuic_server;
pub mod xray;

use base64::Engine;
use serde_json::{Value, json};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const BINARY_ENV: &str = "RURGE_TEST_SING_BOX";
pub const REQUIRED_ENV: &str = "RURGE_INTEROP_REQUIRED";
const READY_TIMEOUT: Duration = Duration::from_secs(15);

/// `RURGE_TEST_SING_BOX`, else the first `sing-box` on `PATH`.
pub fn locate() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(BINARY_ENV).filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let name = if cfg!(windows) {
        "sing-box.exe"
    } else {
        "sing-box"
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// The binary — or `None` after saying why `test` is skipped. With
/// `RURGE_INTEROP_REQUIRED=1` (CI) a missing binary is a failure instead.
pub fn sing_box_or_skip(test: &str) -> Option<PathBuf> {
    if let Some(path) = locate() {
        return Some(path);
    }
    if std::env::var(REQUIRED_ENV).as_deref() == Ok("1") {
        panic!("{REQUIRED_ENV}=1 but no sing-box was found ({BINARY_ENV} or PATH)");
    }
    eprintln!("skipping {test}: no sing-box ({BINARY_ENV} or PATH); see tests/interop/README.md");
    None
}

/// A number of the range `unassigned` walks, with what `take` made of it.
///
/// The number lies in 20000–29999, a range none of the three systems hands a
/// dynamic port out of: Windows (as set up by default), Linux and macOS all
/// start their ephemeral ports above it. A number the system hands out is
/// free for anyone to take again the moment it is let go — a test running in
/// parallel in this binary, another reference server —, a number of this
/// range is not.
///
/// One walk of the range is shared by the whole process, so no two calls come
/// by the same number, and every number is tried on the spot before it is
/// handed out.
fn unassigned<T>(mut take: impl FnMut(u16) -> Option<T>) -> (T, u16) {
    const PORTS: std::ops::Range<u64> = 20_000..30_000;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // this process starts somewhere else in the range than the one before it
    let start = u64::from(std::process::id()).wrapping_mul(7919);
    for _ in 0..100 {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let port = PORTS.start + start.wrapping_add(n) % (PORTS.end - PORTS.start);
        let port = u16::try_from(port).expect("a port");
        if let Some(held) = take(port) {
            return (held, port);
        }
    }
    panic!("no port of {PORTS:?} is free");
}

/// A port of `unassigned` that was free a moment ago; the listener that tried
/// it is let go, so the number is free again when it is handed out.
pub fn free_port() -> u16 {
    unassigned(|port| TcpListener::bind(("127.0.0.1", port)).ok()).1
}

/// A UDP port of `unassigned` that was free a moment ago; the socket that
/// tried it is let go, so the number is free again when it is handed out.
pub fn free_udp_port() -> u16 {
    unassigned(|port| UdpSocket::bind(("127.0.0.1", port)).ok()).1
}

/// A port of `unassigned` that was free a moment ago for TCP and for UDP
/// alike: for a server that binds both on one number.
pub fn free_tcp_and_udp_port() -> u16 {
    hold(true).1
}

/// What keeps a port's number taken: its TCP listener, and its UDP socket
/// when it is a port for both.
type Held = (TcpListener, Option<UdpSocket>);

/// A port of `unassigned` that is free for TCP — and for UDP too when
/// `udp_too` —, with the sockets that hold it.
fn hold(udp_too: bool) -> (Held, u16) {
    unassigned(|port| {
        let tcp = TcpListener::bind(("127.0.0.1", port)).ok()?;
        let udp = match udp_too {
            true => Some(UdpSocket::bind(("127.0.0.1", port)).ok()?),
            false => None,
        };
        Some((tcp, udp))
    })
}

/// One port of `hold` for each entry of `udp_too`, none of them let go
/// before the last is chosen.
fn choose<H>(udp_too: &[bool], hold: impl FnMut(bool) -> (H, u16)) -> Vec<u16> {
    let held: Vec<(H, u16)> = udp_too.iter().copied().map(hold).collect();
    held.into_iter().map(|(_, port)| port).collect()
}

/// A port for each entry of `udp_too` that was free a moment ago — for TCP,
/// and where the entry says so for UDP as well, for a server that binds both
/// on one number —, and no two of them the same. Every number comes from one
/// walk of the range `unassigned` keeps, and all of them are held until the
/// last is chosen: the numbers are let go together.
pub fn free_ports(udp_too: &[bool]) -> Vec<u16> {
    choose(udp_too, hold)
}

/// The one name the DNS references answer — dnsproxy from its hosts file,
/// CoreDNS from its templates — with one address of each family, both of
/// documentation ranges: nothing ever connects to them.
pub const DNS_NAME: &str = "interop.rurge.test";
pub const DNS_V4: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 10);
pub const DNS_V6: Ipv6Addr = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0x10);

/// A TOML basic string.
pub(crate) fn toml_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A path as a TOML basic string.
pub(crate) fn toml_path(p: &Path) -> String {
    toml_string(&p.to_string_lossy())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InboundKind {
    Http,
    Socks,
    Mixed,
    Trojan,
    Vmess,
    AnyTls,
    /// Relays the TLS handshake to `127.0.0.1:handshake_port` and hands what
    /// it unwraps to the inbound at index `detour`. `users[0]` holds the
    /// password (version 2 has no user names; the name is ignored).
    ShadowTls {
        version: u8,
        handshake_port: u16,
        detour: usize,
    },
    /// `users[0]` holds the password (the name is ignored); the further
    /// users are 2022 users, told apart by the identity header, and the
    /// password is then the server's identity key.
    Shadowsocks {
        method: &'static str,
    },
    /// Snell `version: 5`, which also accepts v4 clients (the wire format
    /// is the same); `users[0]` holds the PSK (the name is ignored). With
    /// `obfs_http`, simple-obfs `http` in front (`obfs_mode: http`).
    Snell {
        obfs_http: bool,
    },
}

pub struct TlsFiles {
    /// PEM paths.
    pub certificate: PathBuf,
    pub key: PathBuf,
    /// Require a client certificate signed by this CA (PEM path).
    pub client_ca: Option<PathBuf>,
}

pub struct Inbound {
    pub kind: InboundKind,
    /// Empty = no authentication.
    pub users: Vec<(String, String)>,
    /// sing-box's `http`, `trojan`, `vmess` and `anytls` inbounds speak TLS;
    /// `socks` and `mixed` do not.
    pub tls: Option<TlsFiles>,
    /// A V2Ray WebSocket transport on this path (`trojan` and `vmess` only).
    pub ws_path: Option<String>,
}

/// The whole configuration for `inbounds`, each on its loopback port.
pub fn render(inbounds: &[(Inbound, u16)]) -> Value {
    let rendered: Vec<Value> = inbounds
        .iter()
        .enumerate()
        .map(|(i, (inbound, port))| {
            let mut v = json!({
                "type": match inbound.kind {
                    InboundKind::Http => "http",
                    InboundKind::Socks => "socks",
                    InboundKind::Mixed => "mixed",
                    InboundKind::Trojan => "trojan",
                    InboundKind::Vmess => "vmess",
                    InboundKind::AnyTls => "anytls",
                    InboundKind::ShadowTls { .. } => "shadowtls",
                    InboundKind::Shadowsocks { .. } => "shadowsocks",
                    InboundKind::Snell { .. } => "snell",
                },
                "tag": format!("in-{i}"),
                "listen": "127.0.0.1",
                "listen_port": port,
            });
            if let InboundKind::ShadowTls {
                version,
                handshake_port,
                detour,
            } = inbound.kind
            {
                let (name, password) = inbound.users.first().expect("a Shadow TLS password");
                v["version"] = json!(version);
                if version == 3 {
                    v["users"] = json!([{ "name": name, "password": password }]);
                    v["strict_mode"] = json!(true);
                } else {
                    v["password"] = json!(password);
                }
                // a loopback IP literal: sing-box resolves nothing
                v["handshake"] = json!({ "server": "127.0.0.1", "server_port": handshake_port });
                v["detour"] = json!(format!("in-{detour}"));
            } else if let InboundKind::Shadowsocks { method } = inbound.kind {
                let (_, password) = inbound.users.first().expect("a Shadowsocks password");
                v["method"] = json!(method);
                v["password"] = json!(password);
                if inbound.users.len() > 1 {
                    v["users"] = inbound.users[1..]
                        .iter()
                        .map(|(u, p)| json!({ "name": u, "password": p }))
                        .collect();
                }
            } else if let InboundKind::Snell { obfs_http } = inbound.kind {
                let (_, psk) = inbound.users.first().expect("a Snell PSK");
                v["version"] = json!(5);
                v["psk"] = json!(psk);
                if obfs_http {
                    v["obfs_mode"] = json!("http");
                }
            } else if !inbound.users.is_empty() {
                v["users"] = inbound
                    .users
                    .iter()
                    .map(|(u, p)| match inbound.kind {
                        // sing-box's trojan and anytls users are `name` + `password`
                        InboundKind::Trojan | InboundKind::AnyTls => {
                            json!({ "name": u, "password": p })
                        }
                        // the second half is the id; `alterId: 0` selects the AEAD handshake
                        InboundKind::Vmess => json!({ "name": u, "uuid": p, "alterId": 0 }),
                        _ => json!({ "username": u, "password": p }),
                    })
                    .collect();
            }
            if let Some(tls) = &inbound.tls {
                assert!(
                    matches!(
                        inbound.kind,
                        InboundKind::Http
                            | InboundKind::Trojan
                            | InboundKind::Vmess
                            | InboundKind::AnyTls
                    ),
                    "only sing-box's http, trojan, vmess and anytls inbounds are given tls here"
                );
                let mut t = json!({
                    "enabled": true,
                    "certificate_path": tls.certificate,
                    "key_path": tls.key,
                });
                if let Some(ca) = &tls.client_ca {
                    t["client_authentication"] = json!("require-and-verify");
                    t["client_certificate_path"] = json!([ca]);
                }
                v["tls"] = t;
            }
            if let Some(path) = &inbound.ws_path {
                assert!(
                    matches!(inbound.kind, InboundKind::Trojan | InboundKind::Vmess),
                    "ws is rendered for trojan and vmess only"
                );
                v["transport"] = json!({ "type": "ws", "path": path });
            }
            v
        })
        .collect();
    json!({
        "log": { "level": "warn", "timestamp": false },
        "inbounds": rendered,
        "outbounds": [{ "type": "direct", "tag": "direct" }],
    })
}

/// sing-box's WireGuard endpoint (sing-box 1.11 and later) with one peer:
/// rurge, whose tunnel address must be in `peer_allowed_ips`, and to which
/// every message carries `reserved` (its `client-id`).
pub struct WireGuardEndpoint {
    pub private_key: [u8; 32],
    /// The endpoint's own tunnel address, as a prefix.
    pub address: String,
    pub peer_public_key: [u8; 32],
    pub peer_allowed_ips: Vec<String>,
    pub reserved: Option<[u8; 3]>,
}

/// The whole configuration for `endpoint` on UDP port `port`, in user space
/// (`system: false`: no interface, no route), and a `mixed` inbound on
/// `ready` that says when sing-box is up — a UDP port cannot be probed.
/// What comes out of the tunnel goes `direct`.
pub fn render_wireguard(endpoint: &WireGuardEndpoint, port: u16, ready: u16) -> Value {
    let key = |k: &[u8; 32]| base64::engine::general_purpose::STANDARD.encode(k);
    let mut peer = json!({
        "public_key": key(&endpoint.peer_public_key),
        "allowed_ips": endpoint.peer_allowed_ips,
    });
    if let Some(reserved) = endpoint.reserved {
        peer["reserved"] = json!(reserved);
    }
    json!({
        "log": { "level": "warn", "timestamp": false },
        "endpoints": [{
            "type": "wireguard",
            "tag": "wg",
            "system": false,
            "address": [endpoint.address],
            "private_key": key(&endpoint.private_key),
            "listen_port": port,
            "peers": [peer],
        }],
        "inbounds": [{ "type": "mixed", "tag": "ready", "listen": "127.0.0.1", "listen_port": ready }],
        "outbounds": [{ "type": "direct", "tag": "direct" }],
    })
}

/// Hysteria 2's QUIC obfuscation, as sing-box's `obfs.type` names it
/// (`gecko` since sing-box 1.14.0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hysteria2Obfs {
    Salamander,
    Gecko,
}

/// sing-box's `hysteria2` inbound: QUIC with TLS (ALPN `h3`) and one user,
/// optionally behind Salamander or Gecko.
pub struct Hysteria2Inbound {
    pub password: String,
    /// The obfuscation and its password.
    pub obfs: Option<(Hysteria2Obfs, String)>,
    /// No client certificate is asked for: `client_ca` must be `None`.
    pub tls: TlsFiles,
}

/// The whole configuration for `inbound` on UDP port `port`, and a `mixed`
/// inbound on `ready` that says when sing-box is up — a UDP port cannot be
/// probed; sing-box starts its inbounds one after another in the order
/// written, so the probe comes last. Gecko keeps sing-box's default packet
/// sizes (512–1200 bytes, rurge's too); without a `masquerade` a wrong
/// password is answered 404.
pub fn render_hysteria2(inbound: &Hysteria2Inbound, port: u16, ready: u16) -> Value {
    assert!(
        inbound.tls.client_ca.is_none(),
        "the hysteria2 inbound asks for no client certificate here"
    );
    let mut hysteria2 = json!({
        "type": "hysteria2",
        "tag": "hysteria2",
        "listen": "127.0.0.1",
        "listen_port": port,
        "users": [{ "name": "u", "password": inbound.password }],
        "tls": {
            "enabled": true,
            "alpn": ["h3"],
            "certificate_path": inbound.tls.certificate,
            "key_path": inbound.tls.key,
        },
    });
    if let Some((kind, password)) = &inbound.obfs {
        let kind = match kind {
            Hysteria2Obfs::Salamander => "salamander",
            Hysteria2Obfs::Gecko => "gecko",
        };
        hysteria2["obfs"] = json!({ "type": kind, "password": password });
    }
    json!({
        "log": { "level": "warn", "timestamp": false },
        "inbounds": [
            hysteria2,
            { "type": "mixed", "tag": "ready", "listen": "127.0.0.1", "listen_port": ready },
        ],
        "outbounds": [{ "type": "direct", "tag": "direct" }],
    })
}

/// sing-box's `tuic` inbound, which speaks TUIC v5 only: QUIC with TLS (ALPN
/// `h3`) and one user.
pub struct TuicInbound {
    /// The user's UUID, hyphenated.
    pub uuid: String,
    pub password: String,
    /// No client certificate is asked for: `client_ca` must be `None`.
    pub tls: TlsFiles,
}

/// The whole configuration for `inbound` on UDP port `port`, and a `mixed`
/// inbound on `ready` that says when sing-box is up, as for `hysteria2`.
/// sing-box's defaults stay — Cubic, a 3 s authentication timeout, a
/// heartbeat every 10 s, no 0-RTT —, and its TUIC server always takes QUIC
/// datagrams: nothing in its configuration turns them off.
pub fn render_tuic(inbound: &TuicInbound, port: u16, ready: u16) -> Value {
    assert!(
        inbound.tls.client_ca.is_none(),
        "the tuic inbound asks for no client certificate here"
    );
    json!({
        "log": { "level": "warn", "timestamp": false },
        "inbounds": [
            {
                "type": "tuic",
                "tag": "tuic",
                "listen": "127.0.0.1",
                "listen_port": port,
                "users": [{ "name": "u", "uuid": inbound.uuid, "password": inbound.password }],
                "tls": {
                    "enabled": true,
                    "alpn": ["h3"],
                    "certificate_path": inbound.tls.certificate,
                    "key_path": inbound.tls.key,
                },
            },
            { "type": "mixed", "tag": "ready", "listen": "127.0.0.1", "listen_port": ready },
        ],
        "outbounds": [{ "type": "direct", "tag": "direct" }],
    })
}

/// A reference implementation running as a child on the loopback; killed and
/// reaped on drop.
pub(crate) struct Reference {
    what: &'static str,
    child: Child,
    ports: Vec<u16>,
    log: PathBuf,
}

/// Whether a loopback TCP readiness probe connected back to itself (Linux
/// simultaneous open when the kernel's ephemeral port range overlaps `peer`).
fn is_self_connect(local: std::io::Result<SocketAddr>, peer: SocketAddr) -> bool {
    local.ok() == Some(peer)
}

impl Reference {
    /// Starts `command` with its output in `log` without waiting yet: callers
    /// that wait for a startup log line (`wait_for_output`) before probing
    /// `ports` (`wait_ready`) use this.
    pub(crate) fn spawn_unready(
        what: &'static str,
        mut command: Command,
        ports: Vec<u16>,
        log: PathBuf,
    ) -> Reference {
        let out = std::fs::File::create(&log).expect("create the log");
        let child = command
            .stdin(Stdio::null())
            .stdout(out.try_clone().expect("clone the log handle"))
            .stderr(out)
            .spawn()
            .unwrap_or_else(|e| panic!("cannot start {what}: {e}"));
        Reference {
            what,
            child,
            ports,
            log,
        }
    }

    /// Starts `command` with its output in `log` and waits until every port
    /// accepts connections.
    pub(crate) fn start(
        what: &'static str,
        command: Command,
        ports: Vec<u16>,
        log: PathBuf,
    ) -> Reference {
        let mut running = Reference::spawn_unready(what, command, ports, log);
        running.wait_ready();
        running
    }

    pub(crate) fn wait_ready(&mut self) {
        let deadline = Instant::now() + READY_TIMEOUT;
        for port in self.ports.clone() {
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            loop {
                // Before the connect, not after: if the child is already dead
                // and an unrelated process happens to hold `port`, a connect
                // that comes first reads as "ready".
                if let Ok(Some(status)) = self.child.try_wait() {
                    panic!(
                        "{} exited early ({status}):\n{}",
                        self.what,
                        self.log_text()
                    );
                }
                if let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(200))
                    && !is_self_connect(stream.local_addr(), addr)
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "{} never listened on {addr}:\n{}",
                    self.what,
                    self.log_text()
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// Waits until the child's output holds `needle`: the readiness of a
    /// reference with no TCP port to probe, which says when it listens.
    pub(crate) fn wait_for_output(&mut self, needle: &str) {
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            if self.log_text().contains(needle) {
                return;
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                panic!(
                    "{} exited early ({status}):\n{}",
                    self.what,
                    self.log_text()
                );
            }
            assert!(
                Instant::now() < deadline,
                "{} never said `{needle}`:\n{}",
                self.what,
                self.log_text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub(crate) fn port(&self, index: usize) -> u16 {
        self.ports[index]
    }

    pub(crate) fn log_text(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

/// How many of its log's last lines a failure tells: with the sentence that
/// panicked, they fit in one note of `.github/scripts/report-test-failures.py`
/// (sixty lines).
const TAIL_LINES: usize = 20;

/// How many characters of those lines a failure tells at most: with the
/// sentence that panicked, they fit in one note of
/// `.github/scripts/report-test-failures.py` (3000 characters).
const TAIL_CHARS: usize = 2000;

/// What a test's failure says about the reference beside it: whether it was
/// still running, and the end of its log — the last `TAIL_LINES` lines, cut to
/// the last `TAIL_CHARS` characters, or that the log is empty.
///
/// A log may hold anything, so the cut is on a character boundary: one made on
/// a byte would panic.
fn post_mortem(what: &str, state: &str, log: &str) -> String {
    let log = log.trim();
    if log.is_empty() {
        return format!("{what} {state}; its log is empty");
    }
    let lines: Vec<&str> = log.lines().collect();
    let tail = lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n");
    let skip = tail.chars().count().saturating_sub(TAIL_CHARS);
    let tail: String = tail.chars().skip(skip).collect();
    format!("{what} {state}; the last lines of its log:\n{tail}")
}

impl Drop for Reference {
    fn drop(&mut self) {
        // Asked before the kill: once killed and reaped it has always exited,
        // and the answer would say nothing about why the test failed. The log
        // is read after both, when everything the child wrote is in it. Only a
        // failing test tells: what a reference that may have exited on its
        // own, with a log no note held, leaves is undecidable from the note
        // alone (the phase 4 / M4b plan's execution record row 82).
        let state = std::thread::panicking().then(|| match self.child.try_wait() {
            Ok(Some(status)) => format!("had exited by itself before the test failed ({status})"),
            Ok(None) => "was still running when the test failed".to_string(),
            Err(e) => format!("could not be asked whether it had exited ({e})"),
        });
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(state) = state {
            // `eprintln!`, not `writeln!(std::io::stderr(), …)`: a test's
            // output holds what a macro printed, and only that reaches the
            // note.
            eprintln!("{}", post_mortem(self.what, &state, &self.log_text()));
        }
    }
}

/// The UDP port of a sing-box inbound that listens on UDP, and the TCP port of
/// the `mixed` inbound that says when sing-box is up, taken together so that
/// they come out different. (The UDP port is one that is free for TCP as
/// well, which nothing needs: `free_ports` holds a TCP listener for each of
/// its ports.)
fn udp_and_ready_ports() -> (u16, u16) {
    let ports = free_ports(&[true, false]);
    (ports[0], ports[1])
}

/// A running sing-box; killed and reaped on drop.
pub struct SingBox(Reference);

impl SingBox {
    /// Writes the configuration into `dir`, starts `binary` there and waits
    /// until every inbound accepts connections.
    pub fn spawn(binary: &Path, dir: &Path, inbounds: Vec<Inbound>) -> SingBox {
        // all of them before any is let go, so that no two inbounds come by
        // one number
        let ports = free_ports(&vec![false; inbounds.len()]);
        let with_ports: Vec<(Inbound, u16)> =
            inbounds.into_iter().zip(ports.iter().copied()).collect();
        SingBox::launch(binary, dir, &render(&with_ports), ports)
    }

    /// Starts `binary` with `endpoint` on a UDP port of its own; that port,
    /// once sing-box is up.
    pub fn spawn_wireguard(
        binary: &Path,
        dir: &Path,
        endpoint: &WireGuardEndpoint,
    ) -> (SingBox, u16) {
        let (port, ready) = udp_and_ready_ports();
        let config = render_wireguard(endpoint, port, ready);
        (SingBox::launch(binary, dir, &config, vec![ready]), port)
    }

    /// Starts `binary` with `inbound` on a UDP port of its own; that port,
    /// once sing-box is up.
    pub fn spawn_hysteria2(
        binary: &Path,
        dir: &Path,
        inbound: &Hysteria2Inbound,
    ) -> (SingBox, u16) {
        let (port, ready) = udp_and_ready_ports();
        let config = render_hysteria2(inbound, port, ready);
        (SingBox::launch(binary, dir, &config, vec![ready]), port)
    }

    /// Starts `binary` with `inbound` on a UDP port of its own; that port,
    /// once sing-box is up.
    pub fn spawn_tuic(binary: &Path, dir: &Path, inbound: &TuicInbound) -> (SingBox, u16) {
        let (port, ready) = udp_and_ready_ports();
        let config = render_tuic(inbound, port, ready);
        (SingBox::launch(binary, dir, &config, vec![ready]), port)
    }

    fn launch(binary: &Path, dir: &Path, config: &Value, ports: Vec<u16>) -> SingBox {
        let path = dir.join("sing-box.json");
        std::fs::write(&path, config.to_string()).expect("write the config");
        let mut command = Command::new(binary);
        command.arg("run").arg("-c").arg(&path).arg("-D").arg(dir);
        SingBox(Reference::start(
            "sing-box",
            command,
            ports,
            dir.join("sing-box.log"),
        ))
    }

    /// The loopback port of the `index`-th inbound.
    pub fn port(&self, index: usize) -> u16 {
        self.0.port(index)
    }

    pub fn log_text(&self) -> String {
        self.0.log_text()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::rc::Rc;

    fn every_kind() -> Vec<(Inbound, u16)> {
        vec![
            (
                Inbound {
                    kind: InboundKind::Http,
                    users: vec![("alice".into(), "s3cret".into())],
                    tls: Some(TlsFiles {
                        certificate: "leaf.pem".into(),
                        key: "leaf.key".into(),
                        client_ca: Some("ca.pem".into()),
                    }),
                    ws_path: None,
                },
                1001,
            ),
            (
                Inbound {
                    kind: InboundKind::Socks,
                    users: Vec::new(),
                    tls: None,
                    ws_path: None,
                },
                1002,
            ),
            (
                Inbound {
                    kind: InboundKind::Mixed,
                    users: Vec::new(),
                    tls: None,
                    ws_path: None,
                },
                1003,
            ),
            (
                Inbound {
                    kind: InboundKind::Trojan,
                    users: vec![("u".into(), "pw".into())],
                    tls: Some(TlsFiles {
                        certificate: "leaf.pem".into(),
                        key: "leaf.key".into(),
                        client_ca: None,
                    }),
                    ws_path: Some("/ws".into()),
                },
                1004,
            ),
            (
                Inbound {
                    kind: InboundKind::Vmess,
                    users: vec![("u".into(), "0233d11c-15a4-47d3-ade3-48ffca0ce119".into())],
                    tls: Some(TlsFiles {
                        certificate: "leaf.pem".into(),
                        key: "leaf.key".into(),
                        client_ca: None,
                    }),
                    ws_path: Some("/v".into()),
                },
                1005,
            ),
            (
                Inbound {
                    kind: InboundKind::AnyTls,
                    users: vec![("u".into(), "pw".into())],
                    tls: Some(TlsFiles {
                        certificate: "leaf.pem".into(),
                        key: "leaf.key".into(),
                        client_ca: None,
                    }),
                    ws_path: None,
                },
                1006,
            ),
            (
                Inbound {
                    kind: InboundKind::ShadowTls {
                        version: 3,
                        handshake_port: 1100,
                        detour: 3,
                    },
                    users: vec![("u".into(), "st-pw".into())],
                    tls: None,
                    ws_path: None,
                },
                1007,
            ),
            (
                Inbound {
                    kind: InboundKind::ShadowTls {
                        version: 2,
                        handshake_port: 1100,
                        detour: 3,
                    },
                    users: vec![("ignored".into(), "st-pw".into())],
                    tls: None,
                    ws_path: None,
                },
                1008,
            ),
            (
                Inbound {
                    kind: InboundKind::Shadowsocks {
                        method: "aes-256-gcm",
                    },
                    users: vec![("ignored".into(), "s3same".into())],
                    tls: None,
                    ws_path: None,
                },
                1009,
            ),
            (
                Inbound {
                    kind: InboundKind::Shadowsocks {
                        method: "2022-blake3-aes-128-gcm",
                    },
                    users: vec![
                        ("ignored".into(), "MDEyMzQ1Njc4OWFiY2RlZg==".into()),
                        ("u".into(), "ZmVkY2JhOTg3NjU0MzIxMA==".into()),
                    ],
                    tls: None,
                    ws_path: None,
                },
                1010,
            ),
            (
                Inbound {
                    kind: InboundKind::Snell { obfs_http: false },
                    users: vec![("ignored".into(), "sn3ll".into())],
                    tls: None,
                    ws_path: None,
                },
                1011,
            ),
            (
                Inbound {
                    kind: InboundKind::Snell { obfs_http: true },
                    users: vec![("ignored".into(), "sn3ll".into())],
                    tls: None,
                    ws_path: None,
                },
                1012,
            ),
        ]
    }

    #[test]
    fn the_configuration_never_touches_the_machine() {
        let config = render(&every_kind());
        let text = config.to_string();
        for forbidden in ["set_system_proxy", "tun", "auto_route", "0.0.0.0", "::"] {
            assert!(!text.contains(forbidden), "`{forbidden}` in {text}");
        }
        let top: Vec<&String> = config.as_object().unwrap().keys().collect();
        assert_eq!(top, ["inbounds", "log", "outbounds"]);
        for inbound in config["inbounds"].as_array().unwrap() {
            assert_eq!(inbound["listen"], "127.0.0.1");
        }
        assert_eq!(
            config["outbounds"],
            json!([{ "type": "direct", "tag": "direct" }])
        );
    }

    #[test]
    fn inbounds_are_rendered_as_sing_box_spells_them() {
        let config = render(&every_kind());
        let http = &config["inbounds"][0];
        assert_eq!(
            (&http["type"], &http["listen_port"]),
            (&json!("http"), &json!(1001))
        );
        assert_eq!(
            http["users"],
            json!([{ "username": "alice", "password": "s3cret" }])
        );
        assert_eq!(http["tls"]["enabled"], true);
        assert_eq!(http["tls"]["client_authentication"], "require-and-verify");
        assert_eq!(http["tls"]["client_certificate_path"], json!(["ca.pem"]));
        assert_eq!(config["inbounds"][1]["type"], "socks");
        assert!(config["inbounds"][1].get("users").is_none());
        assert_eq!(config["inbounds"][2]["type"], "mixed");
        let trojan = &config["inbounds"][3];
        assert_eq!(trojan["type"], "trojan");
        // trojan users are `name` + `password`, not `username`
        assert_eq!(trojan["users"], json!([{ "name": "u", "password": "pw" }]));
        assert_eq!(trojan["tls"]["enabled"], true);
        assert_eq!(trojan["transport"], json!({ "type": "ws", "path": "/ws" }));
        assert!(config["inbounds"][0].get("transport").is_none());
        let vmess = &config["inbounds"][4];
        assert_eq!(vmess["type"], "vmess");
        // `alterId: 0` is what makes sing-box expect the AEAD handshake
        assert_eq!(
            vmess["users"],
            json!([{ "name": "u", "uuid": "0233d11c-15a4-47d3-ade3-48ffca0ce119", "alterId": 0 }])
        );
        assert_eq!(vmess["transport"], json!({ "type": "ws", "path": "/v" }));
        let anytls = &config["inbounds"][5];
        assert_eq!(anytls["type"], "anytls");
        assert_eq!(anytls["users"], json!([{ "name": "u", "password": "pw" }]));
        assert_eq!(anytls["tls"]["enabled"], true);
        // version 3 has users and a strict mode, version 2 one password
        let v3 = &config["inbounds"][6];
        assert_eq!(
            (&v3["type"], &v3["version"]),
            (&json!("shadowtls"), &json!(3))
        );
        assert_eq!(v3["users"], json!([{ "name": "u", "password": "st-pw" }]));
        assert_eq!(v3["strict_mode"], true);
        assert_eq!(
            v3["handshake"],
            json!({ "server": "127.0.0.1", "server_port": 1100 })
        );
        assert_eq!(v3["detour"], "in-3");
        assert!(v3.get("password").is_none() && v3.get("tls").is_none());
        let v2 = &config["inbounds"][7];
        assert_eq!(
            (&v2["version"], &v2["password"]),
            (&json!(2), &json!("st-pw"))
        );
        assert!(v2.get("users").is_none() && v2.get("strict_mode").is_none());
        assert_eq!(v2["detour"], "in-3");
        // one password; the further users are 2022 users under the server's key
        let ss = &config["inbounds"][8];
        assert_eq!(
            (&ss["type"], &ss["method"], &ss["password"]),
            (
                &json!("shadowsocks"),
                &json!("aes-256-gcm"),
                &json!("s3same")
            )
        );
        assert!(ss.get("users").is_none() && ss.get("network").is_none());
        let multi = &config["inbounds"][9];
        assert_eq!(multi["password"], "MDEyMzQ1Njc4OWFiY2RlZg==");
        assert_eq!(
            multi["users"],
            json!([{ "name": "u", "password": "ZmVkY2JhOTg3NjU0MzIxMA==" }])
        );
        // version 5 (it takes v4 clients too), one PSK and no users
        let snell = &config["inbounds"][10];
        assert_eq!(
            (&snell["type"], &snell["version"], &snell["psk"]),
            (&json!("snell"), &json!(5), &json!("sn3ll"))
        );
        assert!(snell.get("users").is_none() && snell.get("obfs_mode").is_none());
        assert_eq!(config["inbounds"][11]["obfs_mode"], "http");
    }

    fn endpoint() -> WireGuardEndpoint {
        WireGuardEndpoint {
            private_key: [1; 32],
            address: "10.9.0.1/32".into(),
            peer_public_key: [2; 32],
            peer_allowed_ips: vec!["10.9.0.2/32".into()],
            reserved: Some([1, 2, 3]),
        }
    }

    /// In user space, nothing of the machine's; only the endpoint's UDP port
    /// is on every address.
    #[test]
    fn the_wireguard_configuration_never_touches_the_machine() {
        let config = render_wireguard(&endpoint(), 51820, 1001);
        let text = config.to_string();
        for forbidden in ["set_system_proxy", "tun", "auto_route", "0.0.0.0", "::"] {
            assert!(!text.contains(forbidden), "`{forbidden}` in {text}");
        }
        let top: Vec<&String> = config.as_object().unwrap().keys().collect();
        assert_eq!(top, ["endpoints", "inbounds", "log", "outbounds"]);
        assert_eq!(config["endpoints"][0]["system"], false);
        assert_eq!(config["inbounds"][0]["listen"], "127.0.0.1");
        assert_eq!(
            config["outbounds"],
            json!([{ "type": "direct", "tag": "direct" }])
        );
    }

    #[test]
    fn the_wireguard_endpoint_is_rendered_as_sing_box_spells_it() {
        let config = render_wireguard(&endpoint(), 51820, 1001);
        let wg = &config["endpoints"][0];
        assert_eq!(
            (&wg["type"], &wg["listen_port"]),
            (&json!("wireguard"), &json!(51820))
        );
        assert_eq!(wg["address"], json!(["10.9.0.1/32"]));
        assert_eq!(
            wg["private_key"],
            "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE="
        );
        assert_eq!(
            wg["peers"],
            json!([{
                "public_key": "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=",
                "allowed_ips": ["10.9.0.2/32"],
                "reserved": [1, 2, 3],
            }])
        );
        assert_eq!(config["inbounds"][0]["listen_port"], 1001);
    }

    fn hysteria2(obfs: Option<Hysteria2Obfs>) -> Hysteria2Inbound {
        Hysteria2Inbound {
            password: "hy-pw".into(),
            obfs: obfs.map(|kind| (kind, "obfs-pw".to_string())),
            tls: TlsFiles {
                certificate: "leaf.pem".into(),
                key: "leaf.key".into(),
                client_ca: None,
            },
        }
    }

    /// The QUIC inbound and the probe on 127.0.0.1, nothing of the machine's.
    #[test]
    fn the_hysteria2_configuration_never_touches_the_machine() {
        for obfs in [
            None,
            Some(Hysteria2Obfs::Salamander),
            Some(Hysteria2Obfs::Gecko),
        ] {
            let config = render_hysteria2(&hysteria2(obfs), 4443, 1001);
            let text = config.to_string();
            for forbidden in ["set_system_proxy", "tun", "auto_route", "0.0.0.0", "::"] {
                assert!(!text.contains(forbidden), "`{forbidden}` in {text}");
            }
            let top: Vec<&String> = config.as_object().unwrap().keys().collect();
            assert_eq!(top, ["inbounds", "log", "outbounds"]);
            for inbound in config["inbounds"].as_array().unwrap() {
                assert_eq!(inbound["listen"], "127.0.0.1");
            }
            assert_eq!(
                config["outbounds"],
                json!([{ "type": "direct", "tag": "direct" }])
            );
        }
    }

    #[test]
    fn the_hysteria2_inbound_is_rendered_as_sing_box_spells_it() {
        let config = render_hysteria2(&hysteria2(None), 4443, 1001);
        let inbound = &config["inbounds"][0];
        assert_eq!(
            (&inbound["type"], &inbound["listen_port"]),
            (&json!("hysteria2"), &json!(4443))
        );
        assert_eq!(
            inbound["users"],
            json!([{ "name": "u", "password": "hy-pw" }])
        );
        assert_eq!(
            inbound["tls"],
            json!({
                "enabled": true,
                "alpn": ["h3"],
                "certificate_path": "leaf.pem",
                "key_path": "leaf.key",
            })
        );
        // sing-box's defaults: no bandwidth limit, a 404 for a stranger
        for absent in ["obfs", "up_mbps", "down_mbps", "masquerade"] {
            assert!(inbound.get(absent).is_none(), "`{absent}` in {inbound}");
        }
        // the probe after it: sing-box starts its inbounds in order
        assert_eq!(
            config["inbounds"][1],
            json!({ "type": "mixed", "tag": "ready", "listen": "127.0.0.1", "listen_port": 1001 })
        );
        for (kind, name) in [
            (Hysteria2Obfs::Salamander, "salamander"),
            (Hysteria2Obfs::Gecko, "gecko"),
        ] {
            let config = render_hysteria2(&hysteria2(Some(kind)), 4443, 1001);
            // Gecko's packet sizes stay sing-box's defaults
            assert_eq!(
                config["inbounds"][0]["obfs"],
                json!({ "type": name, "password": "obfs-pw" })
            );
        }
    }

    fn tuic() -> TuicInbound {
        TuicInbound {
            uuid: "0233d11c-15a4-47d3-ade3-48ffca0ce119".into(),
            password: "tuic-pw".into(),
            tls: TlsFiles {
                certificate: "leaf.pem".into(),
                key: "leaf.key".into(),
                client_ca: None,
            },
        }
    }

    /// The QUIC inbound and the probe on 127.0.0.1, nothing of the machine's.
    #[test]
    fn the_tuic_configuration_never_touches_the_machine() {
        let config = render_tuic(&tuic(), 4443, 1001);
        let text = config.to_string();
        for forbidden in ["set_system_proxy", "tun", "auto_route", "0.0.0.0", "::"] {
            assert!(!text.contains(forbidden), "`{forbidden}` in {text}");
        }
        let top: Vec<&String> = config.as_object().unwrap().keys().collect();
        assert_eq!(top, ["inbounds", "log", "outbounds"]);
        for inbound in config["inbounds"].as_array().unwrap() {
            assert_eq!(inbound["listen"], "127.0.0.1");
        }
        assert_eq!(
            config["outbounds"],
            json!([{ "type": "direct", "tag": "direct" }])
        );
    }

    #[test]
    fn the_tuic_inbound_is_rendered_as_sing_box_spells_it() {
        let config = render_tuic(&tuic(), 4443, 1001);
        let inbound = &config["inbounds"][0];
        assert_eq!(
            (&inbound["type"], &inbound["listen_port"]),
            (&json!("tuic"), &json!(4443))
        );
        // a TUIC user is a name, a UUID and a password
        assert_eq!(
            inbound["users"],
            json!([{ "name": "u", "uuid": "0233d11c-15a4-47d3-ade3-48ffca0ce119", "password": "tuic-pw" }])
        );
        // rurge offers `h3` unless told otherwise, and a QUIC server that
        // picks no protocol fails its handshake (phase 2 M7 design 3.2)
        assert_eq!(
            inbound["tls"],
            json!({
                "enabled": true,
                "alpn": ["h3"],
                "certificate_path": "leaf.pem",
                "key_path": "leaf.key",
            })
        );
        // sing-box's defaults
        for absent in [
            "congestion_control",
            "auth_timeout",
            "zero_rtt_handshake",
            "heartbeat",
        ] {
            assert!(inbound.get(absent).is_none(), "`{absent}` in {inbound}");
        }
        // the probe after it: sing-box starts its inbounds in order
        assert_eq!(
            config["inbounds"][1],
            json!({ "type": "mixed", "tag": "ready", "listen": "127.0.0.1", "listen_port": 1001 })
        );
    }

    #[test]
    fn free_ports_are_usable() {
        let port = free_port();
        assert!(port > 0);
        TcpListener::bind(("127.0.0.1", port)).expect("the port is free again");
    }

    #[test]
    fn a_port_free_for_tcp_and_udp_takes_both() {
        let port = free_tcp_and_udp_port();
        let _tcp = TcpListener::bind(("127.0.0.1", port)).expect("the TCP port is free again");
        UdpSocket::bind(("127.0.0.1", port)).expect("the UDP port is free too");
    }

    /// Each differs from the others and is free again for what it was asked
    /// for, all of them at once.
    #[test]
    fn the_ports_of_one_call_differ_and_are_free_for_what_was_asked() {
        let udp_too = [false, true, true, false, true, false, false, true];
        let ports = free_ports(&udp_too);
        let mut distinct = ports.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), udp_too.len(), "{ports:?}");
        let mut taken = Vec::new();
        for (port, udp_too) in ports.iter().zip(udp_too) {
            let tcp = TcpListener::bind(("127.0.0.1", *port)).expect("the TCP port is free again");
            let udp = udp_too
                .then(|| UdpSocket::bind(("127.0.0.1", *port)).expect("the UDP port is free too"));
            taken.push((tcp, udp));
        }
        assert!(free_ports(&[]).is_empty());
    }

    /// The system of this test hands out the lowest number that nothing
    /// holds: a port released before the next one is asked for comes again.
    #[test]
    fn no_port_is_released_before_all_are_chosen() {
        struct Taken(Rc<RefCell<BTreeSet<u16>>>, u16);
        impl Drop for Taken {
            fn drop(&mut self) {
                self.0.borrow_mut().remove(&self.1);
            }
        }
        let taken = Rc::new(RefCell::new(BTreeSet::new()));
        let lowest_free = |_udp_too: bool| {
            let port = (1..)
                .find(|port| !taken.borrow().contains(port))
                .expect("a number nothing holds");
            taken.borrow_mut().insert(port);
            (Taken(taken.clone(), port), port)
        };
        assert_eq!(choose(&[false, true, false], lowest_free), [1, 2, 3]);
        assert!(taken.borrow().is_empty(), "and all are released in the end");
    }

    /// Every port a fixture is handed lies below the ranges the three systems
    /// hand out dynamic ports from.
    #[test]
    fn every_port_lies_below_the_dynamic_ranges() {
        let mut ports = vec![free_port(), free_udp_port(), free_tcp_and_udp_port()];
        ports.extend(free_ports(&[false, true]));
        for port in ports {
            assert!((20_000..30_000).contains(&port), "{port}");
        }
    }

    /// All the functions that hand out a port share one walk of the range, so
    /// no two calls, of one or another of them, come by the same number.
    #[test]
    fn no_two_calls_give_one_port() {
        let mut ports = Vec::new();
        for _ in 0..10 {
            ports.push(free_port());
            ports.push(free_udp_port());
            ports.push(free_tcp_and_udp_port());
            ports.extend(free_ports(&[true, false]));
        }
        let mut distinct = ports.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), ports.len(), "{ports:?}");
    }

    #[test]
    fn windows_paths_are_escaped() {
        assert_eq!(toml_path(Path::new(r"C:\t\x.pem")), r#""C:\\t\\x.pem""#);
        assert_eq!(toml_string("p\"w"), r#""p\"w""#);
    }

    /// A failure's post-mortem names the child's state and the last lines of
    /// its log: the last twenty of thirty, joined by a newline.
    #[test]
    fn post_mortem_tells_the_last_lines_of_the_log() {
        let log = (1..=30).map(|n| format!("<{n}>\n")).collect::<String>();
        let tail = (11..=30)
            .map(|n| format!("<{n}>"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            post_mortem("sing-box", "was still running when the test failed", &log),
            format!(
                "sing-box was still running when the test failed; the last lines of its log:\n{tail}"
            )
        );
    }

    /// A line longer than the limit is cut at the end, on a character boundary:
    /// `é` is two bytes, so a cut on a byte would panic.
    #[test]
    fn post_mortem_keeps_the_end_of_a_long_line() {
        let log = format!("{}END", "é".repeat(3000));
        let said = post_mortem("sing-box", "was still running when the test failed", &log);
        let opening =
            "sing-box was still running when the test failed; the last lines of its log:\n";
        let tail = said.strip_prefix(opening).expect("the same opening");
        assert_eq!(tail.chars().count(), TAIL_CHARS);
        assert!(tail.ends_with("END"));
    }

    /// A log of nothing but whitespace says that it is empty.
    #[test]
    fn post_mortem_of_an_empty_log() {
        let state = "had exited by itself before the test failed (exit status: 1)";
        for log in ["", "\n \n"] {
            assert_eq!(
                post_mortem("sing-box", state, log),
                "sing-box had exited by itself before the test failed (exit status: 1); its log is empty"
            );
        }
    }

    #[test]
    fn self_connect_is_rejected_by_readiness_check() {
        let peer = SocketAddr::from(([127, 0, 0, 1], 24567));
        let other = SocketAddr::from(([127, 0, 0, 1], 54321));
        assert!(is_self_connect(Ok(peer), peer));
        assert!(!is_self_connect(Ok(other), peer));
        assert!(!is_self_connect(
            Err(std::io::Error::other("unknown")),
            peer
        ));
    }
}
