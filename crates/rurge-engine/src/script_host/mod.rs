//! What a script may ask of the engine (`phase 5 M4 design 9.1`, 9.2): the one
//! `ScriptHost` behind `$network`, `$utils`, `$surge`, `$notification` and —
//! from M4a's task 5 on — `$httpClient`.
//!
//! Nothing in `rurge-script` knows an engine; this is the only thing that
//! does. It holds the engine through an `Arc` of its own and never puts itself
//! back into it, so no reference cycle forms; the control surface is held by
//! the engine as a `Weak` (`Engine::attach_control`).

pub(crate) mod http_client;
pub mod notify;
pub(crate) mod policy;
#[cfg(test)]
pub(crate) mod refusals;
#[cfg(test)]
pub(crate) mod testing;

pub use notify::{NotificationEvent, NotificationHub, NotificationSink};

use crate::control::Mode;
use crate::engine::Engine;
use rurge_config::Reach;
use rurge_script::host::{
    BoxFuture, GeoInfo, HttpError, HttpRequest, HttpResponse, HttpRunBudget, NetworkView,
    Notification, NotifyError, ScriptCaller, ScriptHost, SelectGroupDetails, V4View, V6View,
    WifiView,
};
use rurge_script::logs::{Logs, RECORD_MAX};
use std::sync::Arc;

/// What a log line may carry as a script's name (the phase 5 / M3a plan's
/// `safe_name`): a text that is no name — a URL with a token in it, most of
/// all — is written as `"<script>"`.
pub(crate) fn safe_name(name: &str) -> &str {
    if !name.is_empty() && rurge_config::policy::is_name(name) {
        name
    } else {
        "<script>"
    }
}

/// The engine behind a `ScriptHost` (design 9.2). Built by
/// `Engine::script_host`, which hands it the script log directory of the run;
/// a host whose `logs` is `None` writes no script log file.
pub struct EngineScriptHost {
    engine: Arc<Engine>,
    logs: Option<Arc<Logs>>,
}

impl EngineScriptHost {
    pub fn new(engine: Arc<Engine>, logs: Option<Arc<Logs>>) -> Self {
        EngineScriptHost { engine, logs }
    }

    /// The engine behind this host: what the `$httpClient` routing reads the
    /// generation and the registry with.
    pub(crate) fn engine(&self) -> &Arc<Engine> {
        &self.engine
    }
}

impl ScriptHost for EngineScriptHost {
    fn http_api(
        &self,
        request: crate::control::ApiRequest,
    ) -> BoxFuture<'_, Result<String, &'static str>> {
        Box::pin(async move {
            let api = self.engine.script_api().ok_or("API unavailable")?;
            IN_SCRIPT_HTTP.scope(true, api.call(request)).await
        })
    }

    fn network(&self) -> NetworkView {
        let facts = self.engine.network();
        NetworkView {
            wifi: facts
                .wifi
                .as_ref()
                .map_or_else(WifiView::default, |wifi| WifiView {
                    ssid: wifi.ssid.clone(),
                    bssid: wifi.bssid.clone(),
                }),
            v4: facts.v4.as_ref().map_or_else(V4View::default, |v4| V4View {
                primary_address: v4.address.map(|address| address.to_string()),
                primary_interface: Some(v4.interface.clone()),
                primary_router: v4.router.map(|router| router.to_string()),
            }),
            v6: facts.v6.as_ref().map_or_else(V6View::default, |v6| V6View {
                primary_address: v6.address.map(|address| address.to_string()),
                primary_interface: Some(v6.interface.clone()),
            }),
            dns: facts.dns.iter().map(ToString::to_string).collect(),
        }
    }

    fn geoip(&self, ip: &str) -> GeoInfo {
        // an address only: a name is never looked up here (design 4.1)
        let Ok(address) = ip.trim().parse::<std::net::IpAddr>() else {
            return GeoInfo::default();
        };
        let answer = self
            .engine
            .runtime()
            .stack
            .geo
            .describe(address.to_canonical());
        GeoInfo {
            country: answer.country,
            asn: answer.asn,
            organization: answer.organization,
        }
    }

    fn select_group_details(&self) -> SelectGroupDetails {
        let registry = self.engine.registry();
        let mut details = SelectGroupDetails::default();
        for name in registry.group_names() {
            let is_select = registry
                .group_spec(&name)
                .is_some_and(|spec| spec.kind == rurge_config::GroupKind::Select);
            if !is_select {
                continue;
            }
            // an empty `select` group has no decision to show (M4-D12)
            if let Some(member) = registry.current_member(&name) {
                details.decisions.insert(name.clone(), member);
            }
            details.groups.insert(
                name.clone(),
                registry.members(&name).unwrap_or_default().to_vec(),
            );
        }
        details
    }

    fn set_select_group_policy<'a>(
        &'a self,
        group: &'a str,
        policy: &'a str,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            let is_select = self
                .engine
                .registry()
                .group_spec(group)
                .is_some_and(|spec| spec.kind == rurge_config::GroupKind::Select);
            if !is_select || policy.is_empty() {
                return false;
            }
            self.engine.select_group(group, policy).await.is_ok()
        })
    }

    fn retest_group<'a>(&'a self, group: &'a str) -> BoxFuture<'a, Result<Vec<String>, String>> {
        Box::pin(async move {
            let automatic = self
                .engine
                .registry()
                .group_spec(group)
                .is_some_and(|spec| {
                    matches!(
                        spec.kind,
                        rurge_config::GroupKind::UrlTest
                            | rurge_config::GroupKind::Fallback
                            | rurge_config::GroupKind::LoadBalance
                            | rurge_config::GroupKind::Smart
                    )
                });
            if !automatic {
                return Err("not an automatic policy group".to_string());
            }
            self.engine
                .test_group(group)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn set_outbound_mode<'a>(&'a self, mode: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            match mode {
                "direct" => {
                    self.engine.set_mode(Mode::Direct).await;
                    true
                }
                "rule" => {
                    self.engine.set_mode(Mode::Rule).await;
                    true
                }
                "global-proxy" => {
                    if self.engine.global_policy().is_none() {
                        return false;
                    }
                    self.engine.set_mode(Mode::Proxy).await;
                    true
                }
                _ => false,
            }
        })
    }

    fn set_http_capture_enabled<'a>(&'a self, enabled: bool) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            self.engine.set_capture(enabled).await;
            true
        })
    }

    fn set_rewrite_enabled<'a>(&'a self, enabled: bool) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            self.engine.set_rewrite(enabled).await;
            true
        })
    }

    fn set_enhanced_mode_enabled<'a>(
        &'a self,
        caller: &'a ScriptCaller,
        enabled: bool,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            if caller.reach != Reach::Anywhere {
                tracing::warn!(
                    script = %safe_name(&caller.name),
                    "script is not allowed to toggle enhanced mode"
                );
                return false;
            }
            let Some(control) = self.engine.control() else {
                return false;
            };
            match control.set_enhanced_mode(enabled).await {
                Ok(()) => true,
                Err(_) => {
                    // the error may name a path: the script's name is all
                    // that is said of it (design 5.3)
                    tracing::warn!(
                        script = %safe_name(&caller.name),
                        "cannot switch the enhanced mode"
                    );
                    false
                }
            }
        })
    }

    fn set_cellular_mode_enabled(&self, _enabled: bool) -> bool {
        false
    }

    fn logbook(&self, caller: &ScriptCaller, content: &str) {
        let truncated = cut_logbook(content);
        tracing::info!(script = %safe_name(&caller.name), message = %truncated, "script logbook");
    }

    fn post_notification(
        &self,
        caller: &ScriptCaller,
        note: Notification,
    ) -> Result<String, NotifyError> {
        self.engine
            .shared()
            .notifications
            .post(caller, note, self.logs.as_deref())
    }

    fn http_request<'a>(
        &'a self,
        caller: &'a ScriptCaller,
        budget: &'a HttpRunBudget,
        request: HttpRequest,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        Box::pin(http_client::execute(
            self.engine(),
            caller,
            budget,
            request,
            rurge_script::host::HTTP_BODY_MAX,
        ))
    }
}

/// Whether the code now running is inside a `$httpClient` request
/// (`phase 5 M4 design 7.4`). A `SCRIPT` rule or a `[Host] script:` lookup
/// that would start another script reads this first and keeps out of the way,
/// so a script that asks the engine for a route cannot wait on itself.
pub(crate) fn in_script_http() -> bool {
    IN_SCRIPT_HTTP.try_with(|inside| *inside).unwrap_or(false)
}

tokio::task_local! {
    /// `true` for the whole of one `$httpClient` request.
    pub(crate) static IN_SCRIPT_HTTP: bool;
}

/// What is left of a logbook text over `RECORD_MAX`, cut on a character's edge
/// and marked (design 5.3: `rurge_script::logs::RECORD_MAX`).
const LOGBOOK_CUT: &str = " [truncated]";

fn cut_logbook(content: &str) -> std::borrow::Cow<'_, str> {
    if content.len() <= RECORD_MAX {
        return std::borrow::Cow::Borrowed(content);
    }
    let mut end = RECORD_MAX;
    while !content.is_char_boundary(end) {
        end -= 1;
    }
    let mut cut = String::with_capacity(end + LOGBOOK_CUT.len());
    cut.push_str(&content[..end]);
    cut.push_str(LOGBOOK_CUT);
    std::borrow::Cow::Owned(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Control, EnhancedStatus, LogLevel, ReloadReport};
    use crate::shared::EngineShared;
    use crate::stack::StackOptions;
    use crate::{Engine, Runtime, RuntimeOptions};
    use rurge_config::Reach;
    use rurge_config::config::{LoadOptions, from_text};
    use rurge_config::network::{Ipv4Facts, Ipv6Facts, NetKind, NetworkFacts, Primary, WifiLink};
    use rurge_dns::system::StaticSystemDns;
    use rurge_net::socket::NoopSocketHook;
    use rurge_rules::{GeoUrls, OutboundMode};
    use rurge_script::host::ScriptHost;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    /// An engine of `profile` in `dir`, offline: nothing is fetched and no
    /// name leaves the machine. `system` is what the resolver asks when it has
    /// no server of its own.
    async fn engine_with_system(
        dir: &Path,
        profile: &str,
        shared: EngineShared,
        system: StaticSystemDns,
    ) -> Arc<Engine> {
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
            system: Arc::new(system),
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
            request_log_size: 16,
        };
        Engine::new(Runtime::build(loaded.config, opts).await.unwrap())
    }

    async fn engine_of(dir: &Path, profile: &str, shared: EngineShared) -> Arc<Engine> {
        engine_with_system(dir, profile, shared, StaticSystemDns::default()).await
    }

    /// A profile of `general`, `proxies` and `groups`, everything else empty.
    fn profile(general: &str, proxies: &str, groups: &str) -> String {
        format!(
            "[General]\n{general}\n[Proxy]\n{proxies}\n[Proxy Group]\n{groups}\n[Rule]\nFINAL,DIRECT\n"
        )
    }

    fn caller(name: &str, reach: Reach) -> ScriptCaller {
        ScriptCaller {
            name: name.into(),
            session_id: "s1".into(),
            reach,
            is_notification_event: false,
        }
    }

    /// What this thread logs, down to DEBUG.
    struct LogCapture {
        text: Arc<Mutex<Vec<u8>>>,
        _installed: tracing::subscriber::DefaultGuard,
        _second: tracing::Dispatch,
    }

    struct Text(Arc<Mutex<Vec<u8>>>);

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
        fn start() -> LogCapture {
            let text = Arc::new(Mutex::new(Vec::new()));
            let writer = text.clone();
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::DEBUG)
                .with_ansi(false)
                .without_time()
                .with_target(false)
                .with_writer(move || Text(writer.clone()))
                .finish();
            let installed = tracing::subscriber::set_default(subscriber);
            let second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
            LogCapture {
                text,
                _installed: installed,
                _second: second,
            }
        }

        fn lines(&self) -> Vec<String> {
            String::from_utf8_lossy(&self.text.lock().unwrap())
                .lines()
                .map(|line| line.trim_start().to_string())
                .collect()
        }
    }

    /// The fixture databases of `rurge-rules`: 89.160.20.112 is in both.
    fn with_geoip(dir: &Path) {
        let fixtures =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../rurge-rules/tests/fixtures");
        let geoip = dir.join("geoip");
        std::fs::create_dir_all(&geoip).unwrap();
        for (from, to) in [
            ("GeoIP2-Country-Test.mmdb", "GeoLite2-Country.mmdb"),
            ("GeoLite2-ASN-Test.mmdb", "GeoLite2-ASN.mmdb"),
        ] {
            std::fs::copy(fixtures.join(from), geoip.join(to)).unwrap();
        }
    }

    /// `$network` (design 3.6): every field of the facts as it is, and each
    /// sub-object still there with `None` inside when the network knows
    /// nothing of it.
    #[tokio::test]
    async fn network_view_maps_all_fields_and_defaults_missing_subobjects() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(dir.path(), &profile("", "", ""), EngineShared::default()).await;
        let host = engine.script_host(None);
        assert_eq!(host.network(), NetworkView::default());

        // a primary interface alone: no Wi-Fi, no address of either family
        engine.network_changed(NetworkFacts {
            primary: Some(Primary {
                interface: "en0".to_string(),
                kind: NetKind::Wired,
                routers: Vec::new(),
            }),
            ..NetworkFacts::default()
        });
        assert_eq!(
            host.network(),
            NetworkView {
                wifi: WifiView::default(),
                v4: V4View::default(),
                v6: V6View::default(),
                dns: Vec::new(),
            }
        );

        engine.network_changed(NetworkFacts {
            primary: Some(Primary {
                interface: "en0".to_string(),
                kind: NetKind::Wifi,
                routers: vec!["192.168.1.1".parse().unwrap()],
            }),
            wifi: Some(WifiLink {
                interface: "en0".to_string(),
                ssid: Some("Home".to_string()),
                bssid: Some("aa:bb:cc:dd:ee:ff".to_string()),
            }),
            v4: Some(Ipv4Facts {
                interface: "en0".to_string(),
                address: Some("192.168.1.5".parse().unwrap()),
                router: Some("192.168.1.1".parse().unwrap()),
            }),
            v6: Some(Ipv6Facts {
                interface: "en0".to_string(),
                address: Some("2001:db8::5".parse().unwrap()),
            }),
            dns: vec![
                "192.168.1.1".parse().unwrap(),
                "2001:db8::1".parse().unwrap(),
            ],
        });
        assert_eq!(
            host.network(),
            NetworkView {
                wifi: WifiView {
                    ssid: Some("Home".to_string()),
                    bssid: Some("aa:bb:cc:dd:ee:ff".to_string()),
                },
                v4: V4View {
                    primary_address: Some("192.168.1.5".to_string()),
                    primary_interface: Some("en0".to_string()),
                    primary_router: Some("192.168.1.1".to_string()),
                },
                v6: V6View {
                    primary_address: Some("2001:db8::5".to_string()),
                    primary_interface: Some("en0".to_string()),
                },
                dns: vec!["192.168.1.1".to_string(), "2001:db8::1".to_string()],
            }
        );
    }

    /// `$utils.geoip` (design 4.1): an address is read as it is, an
    /// IPv4-mapped one as its IPv4 record, and anything that is not an address
    /// gives nothing and asks nobody. A database that is not there says
    /// nothing either.
    #[tokio::test]
    async fn geoip_resolves_ipv4_ipv6_and_ipv4_mapped_and_ignores_invalid_or_missing_db() {
        let dir = tempfile::tempdir().unwrap();
        with_geoip(dir.path());
        let system = StaticSystemDns {
            library: vec![(
                "example.com".to_string(),
                vec!["127.0.0.1".parse().unwrap()],
            )],
            ..StaticSystemDns::default()
        };
        let asked = system.library_asked.clone();
        let engine = engine_with_system(
            dir.path(),
            &profile("", "", ""),
            EngineShared::default(),
            system,
        )
        .await;
        let host = engine.script_host(None);
        let both = GeoInfo {
            country: Some("SE".to_string()),
            asn: Some(29518),
            organization: Some("Bredband2 AB".to_string()),
        };
        assert_eq!(host.geoip("89.160.20.112"), both);
        assert_eq!(host.geoip(" 89.160.20.112 "), both);
        assert_eq!(host.geoip("::ffff:89.160.20.112"), both);
        // the country database knows this one, the AS one does not
        assert_eq!(
            host.geoip("2001:218::1"),
            GeoInfo {
                country: Some("JP".to_string()),
                asn: None,
                organization: None,
            }
        );
        for text in [
            "example.com",
            "",
            "not an address",
            "1.2.3.4.5",
            "89.160.20",
        ] {
            assert_eq!(host.geoip(text), GeoInfo::default(), "{text}");
        }
        assert!(
            asked.lock().unwrap().is_empty(),
            "no name was looked up: {:?}",
            asked.lock().unwrap()
        );

        // no database at all: every field is empty, and nothing is said
        let empty = tempfile::tempdir().unwrap();
        let engine = engine_of(empty.path(), &profile("", "", ""), EngineShared::default()).await;
        let host = engine.script_host(None);
        let log = LogCapture::start();
        assert_eq!(host.geoip("89.160.20.112"), GeoInfo::default());
        let said = log.lines();
        assert!(
            said.iter()
                .all(|line| !line.contains("GeoIP") && !line.contains("geoip")),
            "{said:?}"
        );
    }

    /// `$surge.selectGroupDetails` (M4-D12): the `select` groups only, each
    /// with its members, and a decision only for a group that has one.
    #[tokio::test]
    async fn select_group_details_lists_only_select_groups_and_omits_empty_decision() {
        let dir = tempfile::tempdir().unwrap();
        let text = profile(
            "",
            "A = http, 127.0.0.1, 1\nB = http, 127.0.0.1, 2",
            "S = select, A, B\nU = url-test, A, B\nF = fallback, A, B\nE = select",
        );
        let engine = engine_of(dir.path(), &text, EngineShared::default()).await;
        let details = engine.script_host(None).select_group_details();
        // `SelectGroupDetails` keeps its maps in name order
        assert_eq!(
            details.groups.keys().cloned().collect::<Vec<_>>(),
            ["E".to_string(), "S".to_string()]
        );
        assert_eq!(details.groups["S"], ["A".to_string(), "B".to_string()]);
        assert!(details.groups["E"].is_empty());
        assert_eq!(details.decisions.get("S").map(String::as_str), Some("A"));
        assert!(
            !details.decisions.contains_key("E"),
            "an empty select group has no decision: {:?}",
            details.decisions
        );
    }

    /// `$surge.setSelectGroupPolicy` (M4-D11): a `select` group takes a member
    /// of its own, and the choice is written to `state.json`; an automatic
    /// group, an unknown group, a text that is no member and an empty text are
    /// all refused.
    #[tokio::test]
    async fn set_select_group_policy_updates_and_persists_select_only() {
        let dir = tempfile::tempdir().unwrap();
        let text = profile(
            "",
            "A = http, 127.0.0.1, 1\nB = http, 127.0.0.1, 2",
            "S = select, A, B\nU = url-test, A, B",
        );
        let engine = engine_of(dir.path(), &text, EngineShared::default()).await;
        let (store, _) = crate::state::StateStore::open(dir.path().join("state.json")).await;
        engine.attach_state(store.clone());
        let host = engine.script_host(None);
        assert!(host.set_select_group_policy("S", "B").await);
        assert_eq!(engine.registry().current_member("S").as_deref(), Some("B"));
        let state = store.snapshot().await;
        let selections = state.selections_for("t.conf");
        assert_eq!(selections.get("S"), Some("B"));
        let written = std::fs::read_to_string(store.path()).unwrap();
        assert!(
            written.contains("\"S\"") && written.contains("\"B\""),
            "{written}"
        );

        for (group, policy) in [("U", "A"), ("Gone", "A"), ("S", "Nope"), ("S", "")] {
            assert!(
                !host.set_select_group_policy(group, policy).await,
                "{group} -> {policy:?}"
            );
        }
        // a refused choice left the one that was taken alone
        assert_eq!(engine.registry().current_member("S").as_deref(), Some("B"));
    }

    /// `$surge.retestGroup` (M4-D13): an automatic group is tested now and the
    /// members that pass are the answer; a `select` group and a group that
    /// does not exist are refused in fixed words.
    #[tokio::test]
    async fn retest_group_runs_only_on_automatic_groups() {
        let dir = tempfile::tempdir().unwrap();
        let closed = rurge_net::testing::closed_tcp_port();
        let text = profile(
            &format!("proxy-test-url = http://127.0.0.1:{closed}/\ntest-timeout = 1"),
            "A = http, 127.0.0.1, 1, test-timeout=1\nB = http, 127.0.0.1, 2, test-timeout=1",
            "U = url-test, A, B\nS = select, A, B",
        );
        let engine = engine_of(dir.path(), &text, EngineShared::default()).await;
        let host = engine.script_host(None);
        // nothing answers at the test URL: the test runs and no member passes
        let tested = host.retest_group("U").await;
        assert_eq!(tested, Ok(Vec::new()));
        for group in ["S", "Gone", ""] {
            assert_eq!(
                host.retest_group(group).await,
                Err("not an automatic policy group".to_string()),
                "{group:?}"
            );
        }
    }

    /// `$surge.setOutboundMode` (M4-D14): the three exact lower-case names of
    /// the manual, `global-proxy` only while a global policy is set; everything
    /// else — the API's `proxy` included — is refused, and what was taken is
    /// written to `state.json`.
    #[tokio::test]
    async fn set_outbound_mode_accepts_exact_lowercase_and_requires_global_policy() {
        let dir = tempfile::tempdir().unwrap();
        let text = profile("", "A = http, 127.0.0.1, 1", "");
        let engine = engine_of(dir.path(), &text, EngineShared::default()).await;
        let (store, _) = crate::state::StateStore::open(dir.path().join("state.json")).await;
        engine.attach_state(store.clone());
        let host = engine.script_host(None);
        assert!(!host.set_outbound_mode("global-proxy").await);
        assert_eq!(engine.mode(), crate::control::Mode::Rule);

        assert!(host.set_outbound_mode("direct").await);
        assert_eq!(engine.mode(), crate::control::Mode::Direct);
        assert!(host.set_outbound_mode("rule").await);
        assert_eq!(engine.mode(), crate::control::Mode::Rule);

        engine.set_global_policy("A").await.unwrap();
        assert!(host.set_outbound_mode("global-proxy").await);
        assert_eq!(engine.mode(), crate::control::Mode::Proxy);
        assert_eq!(engine.global_policy().as_deref(), Some("A"));

        for mode in ["proxy", "RULE", "Direct", "unknown", "", " direct"] {
            assert!(!host.set_outbound_mode(mode).await, "{mode:?}");
        }
        assert_eq!(engine.mode(), crate::control::Mode::Proxy);
        assert_eq!(
            store.snapshot().await.outbound_mode.as_deref(),
            Some("proxy")
        );
    }

    /// `$surge.setHTTPCaptureEnabled` and `setRewriteEnabled`: each switch
    /// takes effect at once and keeps itself in `state.json`.
    #[tokio::test]
    async fn set_http_capture_and_rewrite_enabled_persist_to_state() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(dir.path(), &profile("", "", ""), EngineShared::default()).await;
        let (store, _) = crate::state::StateStore::open(dir.path().join("state.json")).await;
        engine.attach_state(store.clone());
        let host = engine.script_host(None);
        assert!(!engine.capture_on());
        assert!(engine.rewrite_on());

        assert!(host.set_http_capture_enabled(true).await);
        assert!(engine.capture_on());
        assert!(host.set_rewrite_enabled(false).await);
        assert!(!engine.rewrite_on());

        let state = store.snapshot().await;
        assert_eq!(
            (state.features.capture, state.features.rewrite),
            (Some(true), Some(false))
        );
        let written = std::fs::read_to_string(store.path()).unwrap();
        assert!(
            written.contains("\"capture\"") && written.contains("\"rewrite\""),
            "{written}"
        );
    }

    #[derive(Default)]
    struct FakeControl {
        asked: AtomicUsize,
        fail: AtomicBool,
    }

    impl Control for FakeControl {
        fn reload(&self) -> BoxFuture<'_, ReloadReport> {
            Box::pin(async {
                ReloadReport {
                    ok: true,
                    errors: 0,
                    warnings: 0,
                    listeners_rebound: false,
                }
            })
        }
        fn stop(&self) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }
        fn set_log_level(&self, _level: LogLevel) -> Result<(), String> {
            Ok(())
        }
        fn set_system_proxy(&self, _enabled: bool) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
        fn system_proxy_enabled(&self) -> bool {
            false
        }
        fn set_enhanced_mode(&self, _enabled: bool) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async {
                self.asked.fetch_add(1, Ordering::SeqCst);
                if self.fail.load(Ordering::SeqCst) {
                    Err("the adapter C:\\wintun\\S3CR3T.dll was refused".to_string())
                } else {
                    Ok(())
                }
            })
        }
        fn enhanced_mode(&self) -> EnhancedStatus {
            EnhancedStatus::default()
        }
    }

    /// `$surge.setEnhancedModeEnabled` (M4-D15): a script of the user's own
    /// text asks the control surface; a downloaded one is refused in fixed
    /// words without anything being asked for, and the refusal names no more
    /// than the script (`$surge` → `<script>` for a text that is no name). What
    /// the control says on failure is not repeated.
    #[tokio::test]
    async fn set_enhanced_mode_allows_anywhere_and_blocks_downloaded_with_warn() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(dir.path(), &profile("", "", ""), EngineShared::default()).await;
        let host = engine.script_host(None);
        let control = Arc::new(FakeControl::default());
        let as_control: Arc<dyn Control> = control.clone();
        engine.attach_control(Arc::downgrade(&as_control));

        assert!(
            host.set_enhanced_mode_enabled(&caller("mine", Reach::Anywhere), true)
                .await
        );
        assert_eq!(control.asked.load(Ordering::SeqCst), 1);

        // downloaded text, under a name that is no name: nothing is asked
        let log = LogCapture::start();
        for (name, reach) in [
            ("downloaded", Reach::ManagedCopy),
            ("https://example.com/script.js?token=S3CR3T", Reach::Nowhere),
        ] {
            assert!(
                !host
                    .set_enhanced_mode_enabled(&caller(name, reach), true)
                    .await,
                "{name}"
            );
        }
        assert_eq!(control.asked.load(Ordering::SeqCst), 1);
        let said = log.lines();
        assert_eq!(
            said.iter()
                .filter(|line| line.contains("script is not allowed to toggle enhanced mode"))
                .count(),
            2,
            "{said:?}"
        );
        assert!(
            said.iter().any(|line| line.contains("script=downloaded")),
            "{said:?}"
        );
        assert!(
            said.iter().any(|line| line.contains("script=<script>")),
            "{said:?}"
        );
        assert!(!said.iter().any(|line| line.contains("S3CR3T")), "{said:?}");

        // a control that fails says so in fixed words, without its error
        let failing = tempfile::tempdir().unwrap();
        let engine = engine_of(
            failing.path(),
            &profile("", "", ""),
            EngineShared::default(),
        )
        .await;
        let host = engine.script_host(None);
        let control = Arc::new(FakeControl {
            asked: AtomicUsize::new(0),
            fail: AtomicBool::new(true),
        });
        let as_control: Arc<dyn Control> = control.clone();
        engine.attach_control(Arc::downgrade(&as_control));
        let log = LogCapture::start();
        assert!(
            !host
                .set_enhanced_mode_enabled(&caller("mine", Reach::Anywhere), true)
                .await
        );
        assert_eq!(control.asked.load(Ordering::SeqCst), 1);
        let said = log.lines();
        assert!(
            said.iter()
                .any(|line| line.contains("cannot switch the enhanced mode")),
            "{said:?}"
        );
        assert!(!said.iter().any(|line| line.contains("S3CR3T")), "{said:?}");
    }

    /// `Engine::attach_control` keeps a weak reference (design 5.2): the
    /// attachment holds nothing alive, the control answers while the run holds
    /// it, and a host whose control has gone answers `false` instead of
    /// failing.
    #[tokio::test]
    async fn attach_control_uses_weak_reference_without_cycle() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(dir.path(), &profile("", "", ""), EngineShared::default()).await;
        let host = engine.script_host(None);
        let control = Arc::new(FakeControl::default());
        let as_control: Arc<dyn Control> = control.clone();
        let before = Arc::strong_count(&as_control);
        engine.attach_control(Arc::downgrade(&as_control));
        assert_eq!(
            Arc::strong_count(&as_control),
            before,
            "the attachment took no strong reference"
        );
        assert!(
            host.set_enhanced_mode_enabled(&caller("mine", Reach::Anywhere), true)
                .await
        );
        assert_eq!(control.asked.load(Ordering::SeqCst), 1);

        drop(as_control);
        drop(control);
        assert!(
            !host
                .set_enhanced_mode_enabled(&caller("mine", Reach::Anywhere), true)
                .await,
            "nothing is switched once the run that held the control has gone"
        );
    }

    /// `$surge.setCellularModeEnabled`: always `false` (M4-D15, the manual's
    /// `setCellularModeEnabled` has nothing on a desktop).
    #[tokio::test]
    async fn set_cellular_mode_enabled_always_returns_false() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(dir.path(), &profile("", "", ""), EngineShared::default()).await;
        let host = engine.script_host(None);
        assert!(!host.set_cellular_mode_enabled(true));
        assert!(!host.set_cellular_mode_enabled(false));
    }

    /// `$surge.logbook` (design 5.3): one `INFO` line carrying the text, cut
    /// at `RECORD_MAX` on a character's edge and marked; the script is named
    /// as `safe_name` names it, so a URL with a token in it says nothing.
    #[tokio::test]
    async fn logbook_truncates_at_512_kib_utf8_boundary_and_redacts_non_plain_script_name() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine_of(dir.path(), &profile("", "", ""), EngineShared::default()).await;
        let host = engine.script_host(None);

        // the cut falls inside a two-byte character: it goes to the character
        // before it, so the line stays UTF-8
        let mut content = "a".repeat(RECORD_MAX - 1);
        content.push('\u{e9}');
        content.push_str("the tail");
        let log = LogCapture::start();
        host.logbook(&caller("mine", Reach::Anywhere), &content);
        let said = log.lines();
        assert_eq!(said.len(), 1, "one line");
        assert!(
            said[0].starts_with("INFO script logbook script=mine "),
            "{}",
            &said[0][..40]
        );
        assert!(!said[0].contains("the tail"), "the text was cut");
        // the text is the event's `message` field: cut on the character's
        // edge and marked
        let expected = format!("{} [truncated]", "a".repeat(RECORD_MAX - 1));
        assert!(
            said[0].ends_with(&expected),
            "the cut is on the edge and marked: len={}",
            said[0].len()
        );

        // a text under the limit is written as it is, under a name that is
        // no name: `<script>`, and nothing of the URL
        let log = LogCapture::start();
        host.logbook(
            &caller("https://example.com/s.js?token=S3CR3T", Reach::Anywhere),
            "a short line",
        );
        let said = log.lines();
        assert_eq!(said.len(), 1, "one line");
        assert!(said[0].contains("script=<script>"), "{}", said[0]);
        assert!(said[0].ends_with("a short line"), "{}", said[0]);
        assert!(!said[0].contains("[truncated]"), "{}", said[0]);
        assert!(!said[0].contains("S3CR3T"), "{}", said[0]);
    }
}
