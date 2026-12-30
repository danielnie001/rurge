//! Runtime observation (M3 design §7.3): the request log (a bounded ring of
//! finished requests plus an index of the in-flight ones) and traffic stats.
//! The M4 API reads these; nothing here reaches outside the process.

use rurge_config::HostName;
use rurge_config::rule::ProtocolKind;
use rurge_config::session::{ListenerKind, Transport};
use rurge_inbound::{ProcessSlot, SessionHandle, SessionOutcome};
use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

/// How a request stands: still running, or how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordStatus {
    Active,
    Completed,
    /// Carries the outbound name, e.g. `REJECT` or `REJECT-TINYGIF`.
    Rejected(String),
    Failed,
}

/// A snapshot of one session's observable facts, for the future `active` /
/// request-log API views.
#[derive(Clone, Debug)]
pub struct RequestRecord {
    pub id: u64,
    pub listener: ListenerKind,
    /// TCP, or a UDP flow (phase 2 M5 design 5.2).
    pub transport: Transport,
    pub src: SocketAddr,
    /// The port of the listener the session came in on; `0` for a session
    /// rurge started itself, which came in on none.
    pub listen_port: u16,
    /// The process behind the session. Read when the record is read, not
    /// when it is made: a process found after the session ended is there.
    pub process: ProcessSlot,
    pub dst: String,
    /// The far end of the connection or carrier the session left rurge by
    /// (`phase 4 M4 design 10.3`): one its own dial made, one it borrowed
    /// from a pool or shares with other sessions, or a UDP flow's carrier —
    /// the first hop when the policy chains. `None` when it left by none
    /// (rejected, failed before it was dialled) or when its carrier cannot
    /// tell: the UDP carriers of `vmess`, `h2-connect` and MASQUE open their
    /// connections in another task, target by target.
    pub remote_addr: Option<SocketAddr>,
    pub rule: Option<String>,
    pub policy: Vec<String>,
    pub sni: Option<String>,
    pub protocol: Option<ProtocolKind>,
    /// The method of the HTTP request this session is: `None` for a session
    /// that is no HTTP request (`phase 4 M1 design 10.1`).
    pub method: Option<String>,
    /// The URL of an HTTP request: the one the client asked for, without the
    /// userinfo it may have carried and with the query string it had
    /// (`phase 4 M1 design 10.1`). `None` for a session that is no HTTP
    /// request. `rurge-http` forms it; nothing here rewrites it.
    pub url: Option<String>,
    /// The status the client was answered with: the upstream's, or the one
    /// rurge's own refusal or error page carries. `None` when the request got
    /// no answer (a refusal that closes the connection) or is no HTTP request
    /// (`phase 4 M1 design 10.1`).
    pub status_code: Option<u16>,
    /// The bytes of an HTTP request's body that went upstream, counted as the
    /// engine handed each frame on, up to the moment the record was made
    /// (`phase 4 M4 design 10.1`): a body still going up after the answer
    /// ended counts what went before. `None` for a session that is no HTTP
    /// request; `up` counts every byte that went upstream, the head included.
    pub request_body_bytes: Option<u64>,
    /// The bytes of the answer's body handed to the client, counted the same
    /// way: the upstream's, or the body of an answer of rurge's own — an error
    /// page, a refusal, a `[Map Local]` answer. `None` for a session that is no
    /// HTTP request. A `HEAD` answered on HTTP/1.1 counts none: hyper sends no
    /// body there.
    pub response_body_bytes: Option<u64>,
    pub up: u64,
    pub down: u64,
    pub started_ms: u64,
    pub elapsed_ms: u64,
    /// From the session's start until its outbound was ready; `None` when
    /// it never was (rejected, failed, still dialling).
    pub connect_ms: Option<u64>,
    /// From the outbound being ready until the first byte came back from
    /// upstream; `None` until one does.
    pub first_byte_ms: Option<u64>,
    /// The time the dial spent on name lookups, the rules' and the outbound's
    /// together, a lookup still under way counted up to the moment the record
    /// is read (`phase 4 M4 design 10.4`); `None` when it made none — the
    /// target is an address, or the proxy resolves the name itself.
    pub dns_ms: Option<u64>,
    /// From the first byte that came back from upstream until the session
    /// ended (`phase 4 M4 design 10.1`); `None` while the session goes on,
    /// and when no byte ever came back. With `connect_ms` and `first_byte_ms`
    /// it makes the three spans of a request: the connection, the wait for
    /// the answer, its body.
    pub receive_ms: Option<u64>,
    pub status: RecordStatus,
    pub error: Option<String>,
    /// Remarks on how the session was handled that explain no failure — which
    /// sub-rule of a set matched. `error` keeps the explanations.
    pub notes: Vec<String>,
}

/// The destination of a session as the request record and the session log
/// write it: `host:port`, or the host alone for a session that has no port, as
/// a DNS query has none (port 0).
pub(crate) fn destination(host: &HostName, port: u16) -> String {
    if port == 0 {
        host.to_string()
    } else {
        format!("{host}:{port}")
    }
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn record_of(h: &SessionHandle, outcome: Option<&SessionOutcome>) -> RequestRecord {
    let s = h.session();
    let (up, down) = h.bytes();
    let elapsed = h.elapsed();
    let elapsed_ms = elapsed.as_millis() as u64;
    let status = match outcome {
        None => RecordStatus::Active,
        Some(SessionOutcome::Completed) => RecordStatus::Completed,
        Some(SessionOutcome::Rejected(k)) => RecordStatus::Rejected(k.name().to_string()),
        Some(SessionOutcome::Failed(_)) => RecordStatus::Failed,
    };
    // `set_error` explains rejects (and anything else the engine notes); a
    // failure's own message is the error when nothing more specific was set.
    let error = h.error().or_else(|| match outcome {
        Some(SessionOutcome::Failed(m)) => Some(m.clone()),
        _ => None,
    });
    // a session that is no HTTP request has no bodies to count, whatever the
    // engine handed over on its behalf (`phase 4 M4 design 10.1`)
    let method = h.method();
    let is_http = method.is_some();
    let (request_body, response_body) = h.body_bytes();
    let receive_ms = outcome
        .and(h.first_byte_at())
        .map(|f| elapsed.saturating_sub(f).as_millis() as u64);
    RequestRecord {
        id: h.id(),
        listener: s.listener,
        transport: s.transport,
        src: s.src,
        listen_port: s.in_port,
        process: h.process().clone(),
        dst: destination(&s.dst_host, s.dst_port),
        remote_addr: h.trail().peer(),
        rule: h.rule(),
        policy: h.policy_chain(),
        // The SNI a sniff read out of a whole ClientHello is on the session,
        // and the one `relay` writes into the handle's slot comes from the
        // first 8 KiB of a session that was not sniffed: the session's is the
        // fuller of the two (phase 4 M1 design 7.2).
        sni: s.sni.clone().or_else(|| h.sni()),
        protocol: h.protocol().or(s.protocol),
        // the method and the status are the two side slots `rurge-http` sets on
        // the handle as the request goes; the URL comes from the request the
        // engine was handed (`phase 4 M1 design 10.1`, `P5`)
        method,
        url: s.url.clone(),
        status_code: h.status(),
        request_body_bytes: is_http.then_some(request_body),
        response_body_bytes: is_http.then_some(response_body),
        up,
        down,
        started_ms: unix_millis().saturating_sub(elapsed_ms),
        elapsed_ms,
        connect_ms: h.connect_time().map(|d| d.as_millis() as u64),
        first_byte_ms: h.first_byte_time().map(|d| d.as_millis() as u64),
        dns_ms: h.trail().dns().map(|d| d.as_millis() as u64),
        receive_ms,
        status,
        error,
        notes: h.notes(),
    }
}

/// A bounded ring of finished requests plus an index of the in-flight ones.
pub struct RequestLog {
    capacity: usize,
    /// `Weak`, not `Arc`: a session whose handle gets dropped without ever
    /// calling `finish` (a bug elsewhere, e.g. a listener returning early past
    /// a successful dial) must not stay listed here forever. Every read
    /// prunes entries whose `Weak` no longer upgrades (see `prune_and_lock`).
    active: Mutex<BTreeMap<u64, Weak<SessionHandle>>>,
    finished: Mutex<VecDeque<RequestRecord>>,
}

impl RequestLog {
    /// A log that keeps at most `capacity` finished records (oldest evicted first).
    pub fn new(capacity: usize) -> RequestLog {
        RequestLog {
            capacity: capacity.max(1),
            active: Mutex::new(BTreeMap::new()),
            finished: Mutex::new(VecDeque::with_capacity(capacity.max(1))),
        }
    }

    /// Indexes a session as in-flight; call before dialing.
    pub fn mark_active(&self, handle: &Arc<SessionHandle>) {
        self.active
            .lock()
            .expect("active index")
            .insert(handle.id(), Arc::downgrade(handle));
    }

    /// Locks the active index and drops entries whose handle was already
    /// dropped without going through `record_finished` — see the field doc.
    fn prune_and_lock(&self) -> MutexGuard<'_, BTreeMap<u64, Weak<SessionHandle>>> {
        let mut map = self.active.lock().expect("active index");
        map.retain(|_, w| w.upgrade().is_some());
        map
    }

    /// Moves the session out of the active index and into the ring, adding its
    /// bytes to `traffic` under the same lock so `snapshot_bytes` never sees a
    /// session in both places (M3b deferred item m2).
    pub fn record_finished(
        &self,
        handle: &SessionHandle,
        outcome: &SessionOutcome,
        traffic: &TrafficStats,
    ) {
        {
            let mut active = self.active.lock().expect("active index");
            traffic.record(handle);
            active.remove(&handle.id());
        }
        let rec = record_of(handle, Some(outcome));
        let mut ring = self.finished.lock().expect("finished ring");
        if ring.len() == self.capacity {
            ring.pop_front();
        }
        ring.push_back(rec);
    }

    /// Finished requests, newest first.
    pub fn recent(&self, n: usize) -> Vec<RequestRecord> {
        self.finished
            .lock()
            .expect("finished ring")
            .iter()
            .rev()
            .take(n)
            .cloned()
            .collect()
    }

    /// Take both sides of the handoff under the same lock as `record_finished`.
    /// Do not copy full request records (including URLs) to scrape counters.
    pub fn snapshot_traffic(&self, traffic: &TrafficStats) -> (usize, TrafficBreakdown) {
        let active = self.prune_and_lock();
        let mut snapshot = traffic.finished_breakdown();
        let mut count = 0;
        for handle in active.values().filter_map(Weak::upgrade) {
            count += 1;
            snapshot.add(&handle, handle.bytes());
        }
        (count, snapshot)
    }

    /// In-flight requests (bytes are live), newest first.
    pub fn active(&self) -> Vec<RequestRecord> {
        self.prune_and_lock()
            .values()
            .rev()
            .filter_map(Weak::upgrade)
            .map(|h| record_of(&h, None))
            .collect()
    }

    /// Cumulative (finished) plus in-flight bytes, read under the active lock.
    pub fn snapshot_bytes(&self, traffic: &TrafficStats) -> (u64, u64) {
        let active = self.prune_and_lock();
        let totals = traffic.totals();
        let (au, ad) = sum_active_bytes(&active);
        (totals.up + au, totals.down + ad)
    }

    /// Kills an in-flight session by id; false if it is not active.
    pub fn kill(&self, id: u64) -> bool {
        match self.prune_and_lock().get(&id).and_then(Weak::upgrade) {
            Some(h) => {
                h.kill();
                true
            }
            None => false,
        }
    }

    /// Number of finished records currently held.
    pub fn len(&self) -> usize {
        self.finished.lock().expect("finished ring").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Live up/down bytes of the sessions in an already-locked active index.
fn sum_active_bytes(active: &BTreeMap<u64, Weak<SessionHandle>>) -> (u64, u64) {
    active
        .values()
        .filter_map(Weak::upgrade)
        .fold((0, 0), |(u, d), h| {
            let (hu, hd) = h.bytes();
            (u + hu, d + hd)
        })
}

/// A snapshot of cumulative up/down bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrafficTotals {
    pub up: u64,
    pub down: u64,
}

/// Session bytes by final policy and egress interface, sorted by label.
#[derive(Clone, Default)]
pub struct TrafficBreakdown {
    pub policy: BTreeMap<String, TrafficTotals>,
    pub interface: BTreeMap<String, TrafficTotals>,
}

impl TrafficBreakdown {
    fn add(&mut self, h: &SessionHandle, (up, down): (u64, u64)) {
        let add = |total: &mut TrafficTotals| {
            total.up += up;
            total.down += down;
        };
        if let Some(policy) = h
            .policy_chain()
            .into_iter()
            .rev()
            .find(|p| !p.starts_with('!'))
        {
            add(self.policy.entry(policy).or_default());
        }
        let interface = h
            .trail()
            .interface()
            .unwrap_or_else(|| "unknown".to_string());
        add(self.interface.entry(interface).or_default());
    }
}

/// One sample per tick. Missed ticks do not synthesize traffic or zeroes.
#[derive(Default)]
struct SpeedSamples {
    previous: (u64, u64),
    history: VecDeque<TrafficTotals>,
}

/// Cumulative bytes (global, per listener kind, per policy and per interface)
/// plus a per-second rate derived from successive [`TrafficStats::sample`] calls.
pub struct TrafficStats {
    up: AtomicU64,
    down: AtomicU64,
    http_up: AtomicU64,
    http_down: AtomicU64,
    socks_up: AtomicU64,
    socks_down: AtomicU64,
    tun_up: AtomicU64,
    tun_down: AtomicU64,
    breakdown: Mutex<TrafficBreakdown>,
    samples: Mutex<SpeedSamples>,
}

impl Default for TrafficStats {
    fn default() -> Self {
        TrafficStats::new()
    }
}

impl TrafficStats {
    /// A fresh set of counters, all zero.
    pub fn new() -> TrafficStats {
        TrafficStats {
            up: AtomicU64::new(0),
            down: AtomicU64::new(0),
            http_up: AtomicU64::new(0),
            http_down: AtomicU64::new(0),
            socks_up: AtomicU64::new(0),
            socks_down: AtomicU64::new(0),
            tun_up: AtomicU64::new(0),
            tun_down: AtomicU64::new(0),
            breakdown: Mutex::new(TrafficBreakdown::default()),
            samples: Mutex::new(SpeedSamples::default()),
        }
    }

    /// Adds a finished session's bytes to the cumulative counters.
    pub fn record(&self, h: &SessionHandle) {
        let (up, down) = h.bytes();
        self.up.fetch_add(up, Ordering::Relaxed);
        self.down.fetch_add(down, Ordering::Relaxed);
        match h.session().listener {
            ListenerKind::Http => {
                self.http_up.fetch_add(up, Ordering::Relaxed);
                self.http_down.fetch_add(down, Ordering::Relaxed);
            }
            ListenerKind::Socks5 => {
                self.socks_up.fetch_add(up, Ordering::Relaxed);
                self.socks_down.fetch_add(down, Ordering::Relaxed);
            }
            ListenerKind::Tun => {
                self.tun_up.fetch_add(up, Ordering::Relaxed);
                self.tun_down.fetch_add(down, Ordering::Relaxed);
            }
            // Not listeners: `Internal` is the DNS pipeline's own sessions,
            // `Forward` arrives later. They count towards the global and
            // per-policy and interface totals, never into a listener bucket.
            ListenerKind::Internal | ListenerKind::Forward => {}
        }
        self.breakdown
            .lock()
            .expect("traffic breakdown")
            .add(h, (up, down));
    }

    /// Cumulative bytes across all finished sessions.
    pub fn totals(&self) -> TrafficTotals {
        TrafficTotals {
            up: self.up.load(Ordering::Relaxed),
            down: self.down.load(Ordering::Relaxed),
        }
    }

    /// Cumulative bytes broken down by listener kind (`Http`, `Socks5` and the
    /// virtual adapter's `Tun`, in this order).
    pub fn by_listener(&self) -> [(ListenerKind, u64, u64); 3] {
        [
            (
                ListenerKind::Http,
                self.http_up.load(Ordering::Relaxed),
                self.http_down.load(Ordering::Relaxed),
            ),
            (
                ListenerKind::Socks5,
                self.socks_up.load(Ordering::Relaxed),
                self.socks_down.load(Ordering::Relaxed),
            ),
            (
                ListenerKind::Tun,
                self.tun_up.load(Ordering::Relaxed),
                self.tun_down.load(Ordering::Relaxed),
            ),
        ]
    }

    /// Finished sessions only, with both dimensions taken at the same instant.
    pub fn finished_breakdown(&self) -> TrafficBreakdown {
        self.breakdown.lock().expect("traffic breakdown").clone()
    }

    /// Cumulative bytes broken down by policy name, sorted by name.
    pub fn by_policy(&self) -> Vec<(String, u64, u64)> {
        self.breakdown
            .lock()
            .expect("traffic breakdown")
            .policy
            .iter()
            .map(|(k, bytes)| (k.clone(), bytes.up, bytes.down))
            .collect()
    }

    /// Records one rate sample from a consistent total (finished + in-flight);
    /// rate is the non-negative delta since the previous sample.
    pub fn sample(&self, total: (u64, u64)) {
        let mut samples = self.samples.lock().expect("rate samples");
        let previous = std::mem::replace(&mut samples.previous, total);
        if samples.history.len() == 60 {
            samples.history.pop_front();
        }
        samples.history.push_back(TrafficTotals {
            up: total.0.saturating_sub(previous.0),
            down: total.1.saturating_sub(previous.1),
        });
    }

    /// Bytes per second from the last two samples.
    pub fn rate(&self) -> (u64, u64) {
        let samples = self.samples.lock().expect("rate samples");
        samples.history.back().map_or((0, 0), |s| (s.up, s.down))
    }

    /// Last 60 samples, oldest first. Read both directions together.
    pub fn rate_history(&self) -> Vec<TrafficTotals> {
        self.samples
            .lock()
            .expect("rate samples")
            .history
            .iter()
            .copied()
            .collect()
    }
}

#[cfg(test)]
mod memory;

#[cfg(test)]
mod tests {
    use super::*;
    use rurge_config::HostName;
    use rurge_config::session::{ListenerKind, SessionInfo};
    use rurge_inbound::{SessionHandle, SessionOutcome};
    use std::sync::Arc;

    fn handle(id: u64, host: &str) -> Arc<SessionHandle> {
        let mut s = SessionInfo::tcp(HostName::parse(host), 443);
        s.listener = ListenerKind::Http;
        let h = SessionHandle::new(id, s);
        h.set_rule(Some(format!("DOMAIN,{host},DIRECT")));
        h.set_policy_chain(vec!["DIRECT".into()]);
        h
    }

    #[test]
    fn active_then_finished_moves_into_the_ring() {
        let log = RequestLog::new(2);
        let t = TrafficStats::new();
        let a = handle(1, "a.test");
        log.mark_active(&a);
        assert_eq!(log.active().len(), 1);
        assert_eq!(log.active()[0].status, RecordStatus::Active);
        a.add_up(10);
        a.add_down(20);
        a.finish(SessionOutcome::Completed);
        log.record_finished(&a, &SessionOutcome::Completed, &t);
        assert_eq!(log.active().len(), 0);
        let recent = log.recent(10);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id, 1);
        assert_eq!((recent[0].up, recent[0].down), (10, 20));
        assert_eq!(recent[0].status, RecordStatus::Completed);
        assert_eq!(recent[0].rule.as_deref(), Some("DOMAIN,a.test,DIRECT"));
    }

    /// The notes of a session reach its record, in flight and finished, apart
    /// from the `error`.
    #[test]
    fn a_record_lists_the_notes_of_its_session() {
        let log = RequestLog::new(2);
        let t = TrafficStats::new();
        let a = handle(1, "a.test");
        log.mark_active(&a);
        assert!(log.active()[0].notes.is_empty());
        a.add_note("first");
        a.add_note("second");
        assert_eq!(log.active()[0].notes, ["first", "second"]);
        a.finish(SessionOutcome::Completed);
        log.record_finished(&a, &SessionOutcome::Completed, &t);
        let recent = log.recent(1);
        assert_eq!(recent[0].notes, ["first", "second"]);
        assert_eq!(recent[0].error, None);
    }

    /// A destination is the host and the port; one without a port, which a DNS
    /// query is, is the host alone. An IPv6 host is written as it is everywhere
    /// else, without brackets, and port 0 of it is no port either.
    #[test]
    fn a_destination_without_a_port_is_the_host_alone() {
        let host = |text: &str| HostName::parse(text);
        assert_eq!(destination(&host("a.test"), 443), "a.test:443");
        assert_eq!(destination(&host("a.test"), 1), "a.test:1");
        assert_eq!(destination(&host("a.test"), 65535), "a.test:65535");
        assert_eq!(destination(&host("192.0.2.7"), 80), "192.0.2.7:80");
        assert_eq!(destination(&host("2001:db8::1"), 80), "2001:db8::1:80");
        assert_eq!(destination(&host("x.ads.test"), 0), "x.ads.test");
        assert_eq!(destination(&host("192.0.2.7"), 0), "192.0.2.7");
        assert_eq!(destination(&host("2001:db8::1"), 0), "2001:db8::1");
    }

    /// The record of a session has its destination as `destination` writes it:
    /// a session that has no port has none in its record.
    #[test]
    fn a_record_writes_its_destination_by_destination() {
        let log = RequestLog::new(2);
        let t = TrafficStats::new();
        let mut s = SessionInfo::udp(HostName::parse("x.ads.test"), 0);
        s.listener = ListenerKind::Tun;
        let a = SessionHandle::new(1, s);
        a.finish(SessionOutcome::Completed);
        log.record_finished(&a, &SessionOutcome::Completed, &t);
        assert_eq!(log.recent(1)[0].dst, "x.ads.test");
        let b = handle(2, "a.test");
        b.finish(SessionOutcome::Completed);
        log.record_finished(&b, &SessionOutcome::Completed, &t);
        assert_eq!(log.recent(1)[0].dst, "a.test:443");
    }

    /// A record says when its session began, in milliseconds since the Unix
    /// epoch: the moment the record is made, less the time the session has run.
    #[test]
    fn a_record_says_when_its_session_began() {
        let a = handle(1, "a.test");
        // let some time pass; a busy wait, nothing is waited for
        while a.elapsed() < std::time::Duration::from_millis(3) {
            std::thread::yield_now();
        }
        let before = unix_millis();
        let record = record_of(&a, None);
        let after = unix_millis();
        assert!(record.elapsed_ms >= 3, "{record:?}");
        let made = record.started_ms + record.elapsed_ms;
        assert!(
            (before..=after).contains(&made),
            "{before} <= {made} <= {after}"
        );
    }

    /// The port a session came in on is the session's own; the address it
    /// connected to and the time it spent on lookups are read off its trail,
    /// while it runs and after.
    #[tokio::test]
    async fn a_record_tells_the_port_the_address_and_the_lookup_time_of_its_session() {
        let log = RequestLog::new(2);
        let t = TrafficStats::new();
        let mut s = SessionInfo::tcp(HostName::parse("a.test"), 443);
        s.in_port = 6152;
        let a = SessionHandle::new(1, s);
        log.mark_active(&a);
        let live = log.active().remove(0);
        assert_eq!(
            (live.listen_port, live.remote_addr, live.dns_ms),
            (6152, None, None)
        );
        let peer: SocketAddr = "192.0.2.7:443".parse().unwrap();
        a.trail()
            .follow(async {
                rurge_net::trail::connected(peer);
                rurge_net::trail::looked_up(std::time::Duration::from_millis(12));
            })
            .await;
        let live = log.active().remove(0);
        assert_eq!((live.remote_addr, live.dns_ms), (Some(peer), Some(12)));
        a.finish(SessionOutcome::Completed);
        log.record_finished(&a, &SessionOutcome::Completed, &t);
        let done = log.recent(1).remove(0);
        assert_eq!(
            (done.listen_port, done.remote_addr, done.dns_ms),
            (6152, Some(peer), Some(12))
        );
    }

    /// A flow's record reads the trail as a TCP session's does (`phase 4 M4
    /// design 10.3`): the far end of the carrier it leaves by, in flight and
    /// after. The time it waited for lookups is read the same way.
    #[tokio::test]
    async fn a_udp_record_reads_the_trail_as_a_tcp_record_does() {
        let log = RequestLog::new(2);
        let t = TrafficStats::new();
        let a = SessionHandle::new(1, SessionInfo::udp(HostName::parse("a.test"), 443));
        log.mark_active(&a);
        let peer: SocketAddr = "192.0.2.7:1080".parse().unwrap();
        a.trail()
            .follow(async {
                rurge_net::trail::connected(peer);
                rurge_net::trail::looked_up(std::time::Duration::from_millis(12));
            })
            .await;
        assert_eq!(a.trail().peer(), Some(peer), "the dial did note it");
        let live = log.active().remove(0);
        assert_eq!((live.remote_addr, live.dns_ms), (Some(peer), Some(12)));
        a.finish(SessionOutcome::Completed);
        log.record_finished(&a, &SessionOutcome::Completed, &t);
        let done = log.recent(1).remove(0);
        assert_eq!((done.remote_addr, done.dns_ms), (Some(peer), Some(12)));
    }

    /// The receive span and the two body counts (`phase 4 M4 design 10.1`):
    /// the body counts are read while the session runs and after, the receive
    /// span only once the session ended, and only when a byte came back.
    #[tokio::test]
    async fn a_finished_record_has_its_receive_time_and_its_body_bytes() {
        let log = RequestLog::new(2);
        let t = TrafficStats::new();
        let a = handle(1, "a.test");
        a.set_method("GET");
        log.mark_active(&a);
        a.mark_connected();
        a.mark_first_byte();
        a.add_request_body(5);
        a.add_response_body(11);
        let live = log.active().remove(0);
        assert_eq!(
            (
                live.receive_ms,
                live.request_body_bytes,
                live.response_body_bytes
            ),
            (None, Some(5), Some(11)),
            "a session under way has no receive span yet"
        );
        a.finish(SessionOutcome::Completed);
        log.record_finished(&a, &SessionOutcome::Completed, &t);
        let elapsed_ms = a.elapsed().as_millis() as u64;
        let done = log.recent(1).remove(0);
        let receive = done.receive_ms.expect("a first byte came back");
        assert!(receive <= elapsed_ms, "{receive} is past the session's end");
        assert_eq!(
            (done.request_body_bytes, done.response_body_bytes),
            (Some(5), Some(11))
        );
    }

    /// A session that is no HTTP request has no body counts even when bytes
    /// went over it; its receive span is there for one that got a byte back
    /// and `None` for one that did not (`phase 4 M4 design 10.1`).
    #[tokio::test]
    async fn a_session_that_is_no_http_request_has_no_body_bytes() {
        let log = RequestLog::new(2);
        let t = TrafficStats::new();
        let with = handle(1, "a.test");
        let without = handle(2, "b.test");
        log.mark_active(&with);
        log.mark_active(&without);
        with.mark_connected();
        with.mark_first_byte();
        with.add_request_body(7);
        with.add_response_body(9);
        without.mark_connected();
        let live = log.active();
        let (one, two) = (&live[0], &live[1]);
        assert_eq!(
            (one.request_body_bytes, one.response_body_bytes),
            (None, None)
        );
        assert_eq!(
            (two.request_body_bytes, two.response_body_bytes),
            (None, None)
        );
        for h in [&with, &without] {
            h.finish(SessionOutcome::Completed);
            log.record_finished(h, &SessionOutcome::Completed, &t);
        }
        let done = log.recent(2);
        assert_eq!(done[0].receive_ms, None, "no byte came back");
        assert!(done[1].receive_ms.is_some(), "a first byte came back");
        assert_eq!(
            (
                done[0].request_body_bytes,
                done[0].response_body_bytes,
                done[1].request_body_bytes,
                done[1].response_body_bytes
            ),
            (None, None, None, None)
        );
    }

    /// No upstream byte ever came back: no receive span, though the request's
    /// own bodies were counted (`phase 4 M4 design 10.1`).
    #[tokio::test]
    async fn the_receive_time_is_none_without_a_first_byte() {
        let log = RequestLog::new(2);
        let t = TrafficStats::new();
        let a = handle(1, "a.test");
        a.set_method("GET");
        log.mark_active(&a);
        a.mark_connected();
        a.finish(SessionOutcome::Completed);
        log.record_finished(&a, &SessionOutcome::Completed, &t);
        let done = log.recent(1).remove(0);
        assert_eq!(done.receive_ms, None);
        assert_eq!(
            (done.request_body_bytes, done.response_body_bytes),
            (Some(0), Some(0))
        );
    }

    #[test]
    fn ring_evicts_oldest_beyond_capacity() {
        let log = RequestLog::new(2);
        let t = TrafficStats::new();
        for id in 1..=3 {
            let h = handle(id, "x.test");
            log.mark_active(&h);
            log.record_finished(&h, &SessionOutcome::Completed, &t);
        }
        let recent = log.recent(10);
        assert_eq!(recent.len(), 2);
        // newest first
        assert_eq!(recent[0].id, 3);
        assert_eq!(recent[1].id, 2);
    }

    #[test]
    fn kill_cancels_an_active_session_only() {
        let log = RequestLog::new(4);
        let a = handle(7, "k.test");
        log.mark_active(&a);
        assert!(log.kill(7));
        assert!(a.token().is_cancelled());
        assert!(!log.kill(999));
    }

    /// A handle dropped without ever calling `finish` (a bug elsewhere, e.g.
    /// an early return past a successful dial) must not stay listed forever:
    /// the active index holds it `Weak`, so once the last `Arc` is gone the
    /// entry is pruned on the next read.
    #[test]
    fn dropped_handles_leave_the_active_index() {
        let log = RequestLog::new(4);
        let traffic = TrafficStats::new();
        let a = handle(1, "drop.test");
        a.add_up(10);
        log.mark_active(&a);
        assert_eq!(log.active().len(), 1);
        assert_eq!(log.snapshot_bytes(&traffic), (10, 0));
        drop(a);
        assert!(log.active().is_empty());
        assert_eq!(log.snapshot_bytes(&traffic), (0, 0));
        assert!(!log.kill(1));
    }

    #[test]
    fn rejected_and_failed_carry_their_status() {
        let log = RequestLog::new(4);
        let t = TrafficStats::new();
        let r = handle(1, "r.test");
        r.set_error("policy protocol not implemented: ss");
        log.mark_active(&r);
        log.record_finished(
            &r,
            &SessionOutcome::Rejected(rurge_proto::RejectKind::Reject),
            &t,
        );
        let f = handle(2, "f.test");
        log.mark_active(&f);
        log.record_finished(&f, &SessionOutcome::Failed("dns lookup failed".into()), &t);
        let recent = log.recent(10);
        assert_eq!(recent[0].status, RecordStatus::Failed);
        assert_eq!(recent[0].error.as_deref(), Some("dns lookup failed"));
        assert_eq!(recent[1].status, RecordStatus::Rejected("REJECT".into()));
        assert_eq!(
            recent[1].error.as_deref(),
            Some("policy protocol not implemented: ss")
        );
    }

    #[test]
    fn traffic_accumulates_globally_and_per_dimension() {
        let t = TrafficStats::new();
        let a = handle(1, "a.test"); // Http listener, policy DIRECT
        a.add_up(100);
        a.add_down(200);
        t.record(&a);
        assert_eq!(t.totals().up, 100);
        assert_eq!(t.totals().down, 200);
        let by_l = t.by_listener();
        let http = by_l
            .iter()
            .find(|(k, _, _)| *k == ListenerKind::Http)
            .unwrap();
        assert_eq!((http.1, http.2), (100, 200));
        let by_p = t.by_policy();
        assert_eq!(by_p, vec![("DIRECT".to_string(), 100, 200)]);

        // a SOCKS5 session routed through a group whose member is unsupported:
        // the per-policy key is the last entry that is not a `!` marker
        let mut s = SessionInfo::tcp(HostName::parse("s.test"), 443);
        s.listener = ListenerKind::Socks5;
        let b = SessionHandle::new(2, s);
        b.set_policy_chain(vec![
            "Pick".into(),
            "HK".into(),
            "!unsupported:tailscale".into(),
            "REJECT".into(),
        ]);
        b.add_up(7);
        b.add_down(11);
        t.record(&b);
        assert_eq!((t.totals().up, t.totals().down), (107, 211));
        let by_l = t.by_listener();
        let socks = by_l
            .iter()
            .find(|(k, _, _)| *k == ListenerKind::Socks5)
            .unwrap();
        assert_eq!((socks.1, socks.2), (7, 11));
        let http = by_l
            .iter()
            .find(|(k, _, _)| *k == ListenerKind::Http)
            .unwrap();
        assert_eq!(
            (http.1, http.2),
            (100, 200),
            "unchanged by the SOCKS5 session"
        );
        assert_eq!(
            t.by_policy(),
            vec![
                ("DIRECT".to_string(), 100, 200),
                ("REJECT".to_string(), 7, 11)
            ]
        );

        // a chain ending in a `!` marker: distinguishes "last entry that is
        // not a marker" from a naive `.last()`, which would wrongly key this
        // session under "!unsupported:tailscale" instead of "Block"
        let c = handle(3, "c.test");
        c.set_policy_chain(vec!["Block".into(), "!unsupported:tailscale".into()]);
        c.add_up(1);
        t.record(&c);
        assert_eq!(
            t.by_policy(),
            vec![
                ("Block".to_string(), 1, 0),
                ("DIRECT".to_string(), 100, 200),
                ("REJECT".to_string(), 7, 11),
            ]
        );
    }

    /// The virtual adapter's sessions have a bucket of their own, after the
    /// two proxy ports': their bytes count there, in the totals and under their
    /// policy, and in no other listener's bucket.
    #[test]
    fn the_adapters_sessions_have_a_listener_bucket_of_their_own() {
        let t = TrafficStats::new();
        let kinds: Vec<_> = t.by_listener().iter().map(|(kind, _, _)| *kind).collect();
        assert_eq!(
            kinds,
            [ListenerKind::Http, ListenerKind::Socks5, ListenerKind::Tun]
        );
        let mut s = SessionInfo::tcp(HostName::parse("t.test"), 443);
        s.listener = ListenerKind::Tun;
        let h = SessionHandle::new(1, s);
        h.set_policy_chain(vec!["DIRECT".into()]);
        h.add_up(30);
        h.add_down(50);
        t.record(&h);
        assert_eq!(
            t.by_listener(),
            [
                (ListenerKind::Http, 0, 0),
                (ListenerKind::Socks5, 0, 0),
                (ListenerKind::Tun, 30, 50),
            ]
        );
        assert_eq!((t.totals().up, t.totals().down), (30, 50));
        assert_eq!(t.by_policy(), vec![("DIRECT".to_string(), 30, 50)]);
    }

    /// `Internal` (the DNS pipeline's own sessions) is not a listener: its
    /// bytes must not inflate `by_listener()[Http]`, which M4 serves from
    /// `GET /v1/traffic`.
    #[test]
    fn internal_sessions_stay_out_of_the_listener_buckets() {
        let t = TrafficStats::new();
        let mut s = SessionInfo::tcp(HostName::parse("1.1.1.1"), 853);
        s.listener = ListenerKind::Internal;
        let h = SessionHandle::new(1, s);
        h.set_policy_chain(vec!["DIRECT".into()]);
        h.add_up(40);
        h.add_down(90);
        t.record(&h);
        assert_eq!((t.totals().up, t.totals().down), (40, 90));
        for (kind, up, down) in t.by_listener() {
            assert_eq!((up, down), (0, 0), "{kind:?} bucket moved");
        }
        assert_eq!(t.by_policy(), vec![("DIRECT".to_string(), 40, 90)]);
    }

    #[test]
    fn traffic_speed_history_keeps_only_the_latest_sixty_paired_deltas() {
        let t = TrafficStats::new();
        assert!(t.rate_history().is_empty());
        let mut total = 0;
        for i in 1..=63 {
            total += i;
            t.sample((total, 2 * total));
        }
        let history = t.rate_history();
        assert_eq!(history.len(), 60);
        assert_eq!(history[0], TrafficTotals { up: 4, down: 8 });
        assert_eq!(history[59], TrafficTotals { up: 63, down: 126 });
        assert_eq!(t.rate(), (63, 126));
        assert_eq!(t.rate_history(), history);
    }

    #[test]
    fn rate_is_the_delta_between_samples() {
        let t = TrafficStats::new();
        // total (finished + active) = 1000 on the first sample
        t.sample((1000, 0));
        assert_eq!(t.rate(), (1000, 0));
        t.sample((1500, 300));
        assert_eq!(t.rate(), (500, 300));
        // a sample that goes backwards (a session ended, active dropped) clamps to 0
        t.sample((1400, 300));
        assert_eq!(t.rate(), (0, 0));
    }

    #[test]
    fn snapshot_bytes_never_double_counts_a_finishing_session() {
        let log = RequestLog::new(8);
        let t = TrafficStats::new();
        let a = handle(1, "a.test");
        log.mark_active(&a);
        a.add_up(10);
        a.add_down(20);
        assert_eq!(log.snapshot_bytes(&t), (10, 20), "active bytes only");
        a.finish(SessionOutcome::Completed);
        log.record_finished(&a, &SessionOutcome::Completed, &t);
        assert_eq!(
            log.snapshot_bytes(&t),
            (10, 20),
            "moved to cumulative exactly once"
        );
        assert_eq!((t.totals().up, t.totals().down), (10, 20));
    }

    /// The M3b bug was `traffic.record` outside the active lock: a reader
    /// between the two steps saw a session's bytes twice. Every session here
    /// carries the same byte counts from the start, so a consistent snapshot
    /// must read exactly SESSIONS × BYTES at every instant, however the
    /// finishes interleave with the reads. The finishers wait on a barrier
    /// for the reader's first snapshot so the reader is provably running
    /// before any session finishes, instead of racing to complete before the
    /// reader gets to run at all.
    #[test]
    fn snapshot_bytes_is_consistent_while_sessions_finish_concurrently() {
        use std::sync::atomic::{AtomicBool, Ordering};
        const SESSIONS: u64 = 64;
        const BYTES: u64 = 1000;
        let log = Arc::new(RequestLog::new(SESSIONS as usize));
        let traffic = Arc::new(TrafficStats::new());
        let handles: Vec<Arc<SessionHandle>> = (1..=SESSIONS)
            .map(|i| {
                let h = handle(i, "a.test");
                h.add_up(BYTES);
                h.add_down(BYTES);
                log.mark_active(&h);
                h
            })
            .collect();
        let expected = (SESSIONS * BYTES, SESSIONS * BYTES);
        let stop = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let reader = {
            let (log, traffic, stop, barrier) =
                (log.clone(), traffic.clone(), stop.clone(), barrier.clone());
            std::thread::spawn(move || {
                // Take the first snapshot before waiting so the barrier is
                // always reached, even if this assertion would fail.
                let first = log.snapshot_bytes(&traffic);
                barrier.wait();
                assert_eq!(first, expected, "inconsistent snapshot");
                let check_labels = || {
                    let (_, snapshot) = log.snapshot_traffic(&traffic);
                    for bytes in [snapshot.policy["DIRECT"], snapshot.interface["unknown"]] {
                        assert_eq!((bytes.up, bytes.down), expected);
                    }
                };
                check_labels();
                let mut reads = 1u64;
                while !stop.load(Ordering::Relaxed) {
                    assert_eq!(
                        log.snapshot_bytes(&traffic),
                        expected,
                        "inconsistent snapshot"
                    );
                    check_labels();
                    reads += 1;
                }
                reads
            })
        };
        barrier.wait();
        let finishers: Vec<_> = handles
            .chunks(16)
            .map(|chunk| {
                let chunk = chunk.to_vec();
                let (log, traffic) = (log.clone(), traffic.clone());
                std::thread::spawn(move || {
                    for h in chunk {
                        h.finish(SessionOutcome::Completed);
                        log.record_finished(&h, &SessionOutcome::Completed, &traffic);
                    }
                })
            })
            .collect();
        for f in finishers {
            f.join().unwrap();
        }
        stop.store(true, Ordering::Relaxed);
        let reads = reader.join().expect("reader saw an inconsistent snapshot");
        assert!(reads > 0);
        assert_eq!(log.snapshot_bytes(&traffic), expected);
        assert_eq!((traffic.totals().up, traffic.totals().down), expected);
        assert!(log.active().is_empty());
    }
}
