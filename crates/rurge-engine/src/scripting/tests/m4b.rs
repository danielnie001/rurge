//! Real QuickJS, engine and loopback HTTP tests with a single worker.
use super::*;
use crate::script_host::testing::{origin, raw_origin, reply, reply_with_trailers};
use tokio::time::timeout;

async fn start(dir: &Path, source: &str, extra: &str) -> Arc<Engine> {
    start_with_timeout(dir, source, extra, 10).await
}

async fn start_with_timeout(dir: &Path, source: &str, extra: &str, seconds: u32) -> Arc<Engine> {
    std::fs::write(dir.join("main.js"), source).unwrap();
    let profile = format!(
        "[General]\nipv6 = false\n[Proxy]\n[Proxy Group]\nPick = select, DIRECT, REJECT\n\
         [Rule]\nFINAL,DIRECT\n[Script]\n\
         main = type=event, event-name=engine-started, script-path=main.js, timeout={seconds}\n{extra}"
    );
    let engine = Engine::new(build_runtime(dir, &profile, EngineShared::default(), None).await);
    engine.start_scripts(test_script_options(dir, 1)).unwrap();
    engine
}

fn logs(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir.join("scripts/logs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .collect()
}

async fn run(dir: &Path, engine: &Engine) {
    let handle = engine
        .fire_script_event(EventName::EngineStarted)
        .pop()
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(15), handle)
            .await
            .expect("script worker stuck"),
        Outcome::Done,
        "{:?}",
        logs(dir)
    );
}

#[tokio::test]
async fn m5_environment_probe_selects_surge_and_uses_its_host_apis() {
    let dir = tempfile::tempdir().unwrap();
    let web = TestServer::spawn().await;
    web.set("/probe", "ready");
    // Independent sample based on the environment checks in the engine
    // survey, section 4. Exercise the branch it selects on a real host.
    let source = r#"
        function platform(g) {
            if (typeof g.Egern !== "undefined") return "Egern";
            if (g.$environment?.["surge-version"]) return "Surge";
            if (g.$environment?.["stash-version"]) return "Stash";
            if (g.module?.exports) return "Node";
            if (g.$task) return "Quantumult X";
            if (g.$loon) return "Loon";
            if (g.$rocket) return "Shadowrocket";
            return "unknown";
        }
        const name = platform(globalThis);
        if (name !== "Surge" || ["module","$task","$loon","$rocket"].some(k => k in globalThis))
            throw Error("ambiguous environment");
        if (!$persistentStore.write(name, "platform")) throw Error("write failed");
        $httpClient.get("PROBE_URL", (err, r, body) => {
            if (err || r.status !== 200 || body !== "ready") throw Error("request failed");
            $notification.post($persistentStore.read("platform"), "", body);
            $done();
        });
    "#
    .replace("PROBE_URL", web.url("/probe").as_str());
    let engine = start(dir.path(), &source, "").await;
    run(dir.path(), &engine).await;
    engine.stop_scripts().await;
    assert_eq!(web.hits("/probe"), 1);
    assert!(
        logs(dir.path())
            .iter()
            .any(|line| line.contains("Surge | ready"))
    );
}

#[tokio::test]
async fn dns_script_fetching_its_own_name_uses_standard_dns() {
    let dir = tempfile::tempdir().unwrap();
    let dns = rurge_dns::testing::MockDns::spawn().await;
    dns.set("dyn.test", &["127.0.0.1"], &[], 1);
    let web = TestServer::spawn().await;
    web.set("/probe", "answer");
    let url = web
        .url("/probe")
        .to_string()
        .replace("127.0.0.1", "dyn.test");
    std::fs::write(
        dir.path().join("dns.js"),
        format!(
            r#"
        fetch("{url}", {{timeout: 2}}).then(r => r.text()).then(t => {{
            if (t === "answer") $done({{address: "127.0.0.2"}});
        }});
    "#
        ),
    )
    .unwrap();
    let profile = format!(
        "[General]\nipv6 = false\ndns-server = {}\n[Host]\ndyn.test = script:d\n\
         [Proxy]\n[Rule]\nFINAL,DIRECT\n[Script]\nd = type=dns, script-path=dns.js, timeout=5\n",
        dns.addr()
    );
    let engine =
        Engine::new(build_runtime(dir.path(), &profile, EngineShared::default(), None).await);
    engine
        .start_scripts(test_script_options(dir.path(), 1))
        .unwrap();
    let answer = timeout(
        Duration::from_secs(8),
        engine
            .resolver()
            .lookup("dyn.test", rurge_dns::LookupOpts::default()),
    )
    .await
    .expect("DNS lookup stuck")
    .unwrap();
    engine.stop_scripts().await;
    assert_eq!(web.hits("/probe"), 1, "{:?}", logs(dir.path()));
    assert_eq!(answer.addrs(), [std::net::Ipv4Addr::new(127, 0, 0, 2)]);
}

/// Never touches system settings. Notify the test once the worker is waiting.
struct BlockedControl(tokio::sync::Notify);

impl crate::Control for BlockedControl {
    fn set_enhanced_mode(&self, _: bool) -> rurge_net::BoxFuture<'_, Result<(), String>> {
        Box::pin(async {
            self.0.notify_one();
            std::future::pending().await
        })
    }
    fn reload(&self) -> rurge_net::BoxFuture<'_, crate::ReloadReport> {
        unreachable!()
    }
    fn stop(&self) -> rurge_net::BoxFuture<'_, ()> {
        unreachable!()
    }
    fn set_log_level(&self, _: crate::LogLevel) -> Result<(), String> {
        unreachable!()
    }
    fn set_system_proxy(&self, _: bool) -> rurge_net::BoxFuture<'_, Result<(), String>> {
        unreachable!()
    }
    fn system_proxy_enabled(&self) -> bool {
        unreachable!()
    }
    fn enhanced_mode(&self) -> crate::EnhancedStatus {
        unreachable!()
    }
}

async fn interrupt_setter(close: bool) -> Outcome {
    let dir = tempfile::tempdir().unwrap();
    let engine = start_with_timeout(
        dir.path(),
        "$surge.setEnhancedModeEnabled(true); $done();",
        "",
        if close { 10 } else { 1 },
    )
    .await;
    let control = Arc::new(BlockedControl(tokio::sync::Notify::new()));
    let attached: Arc<dyn crate::Control> = control.clone();
    engine.attach_control(Arc::downgrade(&attached));
    let job = engine
        .fire_script_event(EventName::EngineStarted)
        .pop()
        .unwrap();
    timeout(Duration::from_secs(5), control.0.notified())
        .await
        .expect("setter never started");
    if close {
        engine.stop_scripts().await;
    }
    let result = timeout(Duration::from_secs(5), job)
        .await
        .expect("setter stuck");
    if !close {
        engine.stop_scripts().await;
    }
    result
}

#[tokio::test]
async fn done_after_a_timed_out_setter_cannot_publish_a_result() {
    assert_eq!(interrupt_setter(false).await, Outcome::Timeout);
}

#[tokio::test]
async fn done_after_a_cancelled_setter_cannot_publish_a_result() {
    assert_eq!(interrupt_setter(true).await, Outcome::Cancelled);
}

#[tokio::test]
async fn notification_overload_skips_whole_batches_and_frees_capacity_on_close() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("receive.js"),
        "setTimeout(() => $done(), 20000);",
    )
    .unwrap();
    let engine = start(
        dir.path(),
        r#"
            $notification.post("x".repeat(256));
            $notification.post("first");
            $notification.post("second");
            $done();
        "#,
        "a = type=event, event-name=notification, script-path=receive.js, timeout=30\n\
         b = type=event, event-name=notification, script-path=receive.js, timeout=30\n",
    )
    .await;
    let sink = Arc::new(ScriptNotifications {
        engine: Arc::downgrade(&engine),
        handlers: Arc::new(Semaphore::new(3)),
        bytes: Arc::new(Semaphore::new(200)),
    });
    engine.shared.notifications.set_sink(sink.clone());
    run(dir.path(), &engine).await;
    assert_eq!(sink.handlers.available_permits(), 1);
    assert!(sink.bytes.available_permits() < 200);
    engine.stop_scripts().await;
    assert_eq!(sink.handlers.available_permits(), 3);
    assert_eq!(sink.bytes.available_permits(), 200);
    for script in engine
        .scripts()
        .into_iter()
        .filter(|s| s.script.name != "main")
    {
        assert_eq!(script.runs.outcomes.get("cancelled"), Some(&1));
    }
}

#[tokio::test]
async fn globals_setters_retest_and_notification_delivery_do_not_block_the_only_worker() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    std::fs::write(
        path.join("receive.js"),
        r#"
        const d = $event.data;
        if ($event.name !== "notification" || d.title !== "hello" || "subtitle" in d ||
            d.body !== "" || d.identifier !== "rurge-script-1" ||
            d["script-options"].nested[1] !== 2) throw new Error("bad event");
        $event.name = "manually";
        let forbidden = false;
        try { $notification.post("loop"); } catch (e) { forbidden = e instanceof Error; }
        if (!forbidden) throw new Error("no event guard");
        $persistentStore.write("first", "order");
        $done();
    "#,
    )
    .unwrap();
    std::fs::write(
        path.join("last.js"),
        r#"
        $persistentStore.write($persistentStore.read("order") + ",last", "order");
        $done();
    "#,
    )
    .unwrap();
    let engine = start(
        path,
        r#"
        if (!Object.isFrozen($network.v4) || !Array.isArray($network.dns) ||
            $network.wifi.ssid !== null || $network.v6.primaryAddress !== null ||
            $utils.geoip("bad") !== null || $utils.ipasn("bad") !== null ||
            $utils.ipaso("bad") !== null || $utils.ungzip(new Uint8Array()) !== null)
            throw new Error("bad defaults");
        if (!$surge.setSelectGroupPolicy("Pick", "REJECT") ||
            $surge.selectGroupDetails().decisions.Pick !== "REJECT" ||
            $surge.setOutboundMode("proxy") || !$surge.setOutboundMode("direct") ||
            !$surge.setRewriteEnabled(true) || !$surge.setHTTPCaptureEnabled(true) ||
            $surge.setCellularModeEnabled(true) || $surge.setEnhancedModeEnabled(true))
            throw new Error("control");
        $surge.logbook("M4b test");
        $surge.retestGroup("Pick", result => {
            if (Object.keys(result).length) throw new Error("unexpected retest result");
            $notification.post("hello", undefined, "", {nested: [1,2]});
            $done();
            $notification.post("after done");
        });
    "#,
        "receive = type=event, event-name=notification, script-path=receive.js\n\
         last = type=event, event-name=notification, script-path=last.js\n",
    )
    .await;
    run(path, &engine).await;
    assert!(
        wait_until(Duration::from_secs(5), || {
            engine
                .scripts()
                .iter()
                .all(|s| s.runs.outcomes.get("done") == Some(&1))
        })
        .await,
        "{:?}",
        logs(path)
    );
    assert_eq!(
        Store::open(path.join("scripts/store"))
            .read(&Identity::key("order").unwrap())
            .as_deref(),
        Some("first,last")
    );
    let weak = Arc::downgrade(&engine);
    engine.stop_scripts().await;
    drop(engine);
    assert!(
        weak.upgrade().is_none(),
        "script host kept the engine alive"
    );
}

#[tokio::test]
async fn non_string_geo_arguments_are_never_coerced() {
    let dir = tempfile::tempdir().unwrap();
    let engine = start(
        dir.path(),
        r#"
        const bad = {toString() { throw Error("coerced"); }};
        for (const lookup of [$utils.geoip, $utils.ipasn, $utils.ipaso]) {
            for (const arg of [null, undefined, 42, bad, Object.create(null)]) {
                if (lookup(arg) !== null) throw Error("invalid input");
            }
        }
        $done();
    "#,
        "",
    )
    .await;
    run(dir.path(), &engine).await;
    engine.stop_scripts().await;
}

#[tokio::test]
async fn client_conversion_errors_use_one_asynchronous_callback() {
    let dir = tempfile::tempdir().unwrap();
    let engine = start(dir.path(), r#"
        const body = {};
        body.self = body;
        let sync = true;
        const calls = [0, 0, 0];
        for (const [i, options] of [{body}, {timeout: "no"}, {get headers() {throw Error("secret");}}].entries()) {
            $httpClient.post(options, (err, response, data) => {
                if (sync || typeof err !== "string" || !err || err.includes("secret") ||
                    response !== null || data !== null) throw Error("bad callback");
                calls[i]++;
            });
        }
        sync = false;
        setTimeout(() => { if (calls.join() === "1,1,1") $done(); }, 0);
    "#, "").await;
    run(dir.path(), &engine).await;
    engine.stop_scripts().await;
}

#[tokio::test]
async fn fetch_decodes_headers_as_utf8_and_rejects_invalid_json_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let service =
        origin(|_| reply(200, &[("x-label", "é"), ("x-label", "two")], &[34, 255, 34])).await;
    let source = r#"
        (async () => {
            const response = await fetch("http://ORIGIN/");
            if (response.headers.get("X-Label") !== "é, two") throw Error("wrong header encoding");
            let rejected = false;
            try { await response.json(); } catch (err) { rejected = err instanceof TypeError; }
            if (!rejected || !response.bodyUsed) throw Error("accepted invalid JSON");
            try { await response.bytes(); } catch (err) { if (err instanceof TypeError) $done(); }
        })();
    "#
    .replace("ORIGIN", &service.addr.to_string());
    let engine = start(dir.path(), &source, "").await;
    run(dir.path(), &engine).await;
    engine.stop_scripts().await;
}

#[tokio::test]
async fn http_callbacks_and_fetch_round_trip_data_and_reenter_the_event_loop() {
    let dir = tempfile::tempdir().unwrap();
    let service = origin(|request| match request.target.as_str() {
        "/bytes" => reply_with_trailers(
            200,
            &[("x-part", "a"), ("x-part", "b")],
            &request.body,
            &[("grpc-status", "0")],
            true,
        ),
        "/text" => reply(201, &[("x-part", "a"), ("x-part", "b")], &request.body),
        _ => reply(200, &[("x-yes", "1")], br#"{"ok":true}"#),
    })
    .await;
    let source = r#"
        const base = "http://ORIGIN";
        const req = (method, options) => new Promise((resolve, reject) =>
            $httpClient[method](options, (err, resp, data) => err ? reject(Error(err)) : resolve([resp,data])));
        (async () => {
            const [bin, raw] = await req("post", {url:base+"/bytes", "binary-mode":true,
                "full-header-mode":true, headers:{TE:"trailers"}, body:new Uint8Array([1,0,255,2]).subarray(1,3)});
            if (bin.headers.filter(h=>h.field==="x-part").length !== 2 ||
                bin.trailers[0].field !== "grpc-status" || !(raw instanceof Uint8Array) ||
                raw.length !== 2 || raw[0] !== 0 || raw[1] !== 255) throw Error("binary");
            const [text, data] = await req("put", {url:base+"/text", body:{hello:"世界"}});
            if (text.status !== 201 || "trailers" in text || text.headers["X-Part"] !== "a, b" ||
                JSON.parse(data).hello !== "世界") throw Error("json");
            const response = await fetch(new URL(base+"/json"));
            if (!response.ok || response.headers.get("X-YES") !== "1" ||
                !(await response.json()).ok || !response.bodyUsed) throw Error("fetch");
            await Promise.all(["get","delete","head","options","patch"].map(m => req(m, base+"/methods")));
            let rejected = false;
            try { await fetch("file:///invalid"); } catch (e) { rejected = e instanceof TypeError; }
            if (!rejected) throw Error("fetch error");
            $httpClient.get({url:base, timeout:0}, (err, resp, body) => {
                if (!err || resp !== null || body !== null) throw Error("error callback");
                $done();
            });
        })();
    "#.replace("ORIGIN", &service.addr.to_string());
    let engine = start(dir.path(), &source, "").await;
    run(dir.path(), &engine).await;
    engine.stop_scripts().await;
    let requests = service.seen.lock().unwrap();
    assert_eq!(requests.len(), 8);
    assert_eq!(requests[1].header("content-type"), Some("application/json"));
    for method in ["GET", "POST", "PUT", "DELETE", "HEAD", "OPTIONS", "PATCH"] {
        assert!(requests.iter().any(|r| r.method == method), "{method}");
    }
}

#[tokio::test]
async fn fetch_and_client_share_slots_and_zero_delay_timers_do_not_starve_callbacks() {
    let dir = tempfile::tempdir().unwrap();
    let engine = start(
        dir.path(),
        r#"
        const invalid = "file:///invalid";
        let completed = 0, rejected = false, tested = false;
        function spin() {
            if (completed === 64 && rejected && tested) $done();
            else setTimeout(spin, 0);
        }
        setTimeout(spin, 0);
        $surge.retestGroup("missing", () => { tested = true; });
        for (let i = 0; i < 63; i++) {
            $httpClient.get(invalid, err => {
                if (!err || err.includes("too many")) throw Error("unexpected request result");
                completed++;
            });
        }
        fetch(invalid).catch(err => {
            if (!err.message.includes("too many")) completed++;
        });
        $httpClient.get(invalid, (err, resp, data) => {
            rejected = err.includes("too many") && resp === null && data === null;
        });
    "#,
        "",
    )
    .await;
    run(dir.path(), &engine).await;
    engine.stop_scripts().await;
}

#[tokio::test]
async fn closing_aborts_pending_fetch_and_finishes_the_request_record() {
    let dir = tempfile::tempdir().unwrap();
    let slow = raw_origin(Duration::from_secs(30), b"late", true).await;
    let source = format!(
        "fetch('http://{}/', {{timeout: 30}}).then(() => $done());",
        slow.addr
    );
    let engine = start(dir.path(), &source, "").await;
    let job = engine
        .fire_script_event(EventName::EngineStarted)
        .pop()
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(5), || !slow
            .seen
            .lock()
            .unwrap()
            .is_empty())
        .await,
        "{:?}",
        logs(dir.path())
    );
    engine.stop_scripts().await;
    assert_eq!(
        timeout(Duration::from_secs(5), job)
            .await
            .expect("worker did not stop"),
        Outcome::Cancelled
    );
    assert!(
        wait_until(Duration::from_secs(3), || {
            engine
                .request_log()
                .recent(1)
                .first()
                .is_some_and(|r| r.error.as_deref() == Some("cancelled"))
        })
        .await
    );
}
