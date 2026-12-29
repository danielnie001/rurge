//! Phase 5 M5. Original scripts and explicit expected results. These run
//! directly in QuickJS. Hook selection and live host I/O have separate tests
//! in rurge-engine and rurge's daemon tests.
use super::*;
use bytes::Bytes;
use rurge_config::config::{LoadOptions, from_text};

fn field(key: &str, value: Value) -> Value {
    Value::Object(vec![(key.to_owned(), value)])
}

fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}

fn request() -> Value {
    Value::Object(vec![
        ("url".into(), text("https://sample.test/products")),
        ("method".into(), text("GET")),
        ("headers".into(), field("x-region", text("tw"))),
    ])
}

fn response(body: Value) -> Input {
    Input::HttpResponse {
        request: request(),
        response: Value::Object(vec![
            ("status".into(), Value::Number(200.0)),
            ("headers".into(), Value::Object(vec![])),
            ("body".into(), body),
        ]),
    }
}

struct Sample<'a> {
    declaration: &'static str,
    source: &'a str,
    input: Input,
    expected: Value,
}

impl Sample<'_> {
    fn job(&self, dir: &Path) -> ScriptJob {
        let file = dir.join("sample.js");
        std::fs::write(&file, self.source).unwrap();
        let profile = format!(
            "[General]\n[Proxy]\n[Rule]\nFINAL,DIRECT\n[Script]\n\
             sample = {}, script-path=sample.js, argument=staging\n",
            self.declaration
        );
        let loaded = from_text(&profile, &dir.join("test.conf"), &LoadOptions::for_tests());
        assert!(!loaded.diagnostics.has_errors(), "{}", self.declaration);
        let mut scripts = loaded.config.scripts;
        assert_eq!(scripts.len(), 1, "{}", self.declaration);
        let script = scripts.pop().unwrap();
        let ScriptSource::Local { path, .. } = &script.source else {
            panic!("expected local script");
        };
        let source = rurge_config::script::read_local(path).unwrap();
        ScriptJob {
            script: Arc::new(script),
            text: Some(source.as_arc().clone()),
            input: self.input.clone(),
            report: Arc::new(Report::default()),
        }
    }
}

const RULE: &str = r#"
    $done({matched: $request.hostname.endsWith(".test") && $request.destPort === 443});
"#;
const JSON_EDIT: &str = r#"
    const data = JSON.parse($response.body);
    data.items = data.items.filter(item => item.stock > 0);
    $done({body: JSON.stringify(data)});
"#;
const BINARY: &str = r#"
    if (!$script.binaryBodyMode || !($response.body instanceof Uint8Array)) throw Error("binary");
    $done({body: $response.body});
"#;
const RESPONSE: &str = "type=http-response, pattern=^https://sample, requires-body=true";
const BINARY_RESPONSE: &str = "type=http-response, pattern=^https://sample, requires-body=true, binary-body-mode=true, max-size=-1";

fn rule() -> Sample<'static> {
    Sample {
        declaration: "type=rule",
        source: RULE,
        input: Input::Rule {
            request: Value::Object(vec![
                ("hostname".into(), text("shop.sample.test")),
                ("destPort".into(), Value::Number(443.0)),
            ]),
        },
        expected: field("matched", Value::Bool(true)),
    }
}

fn json_sample(count: usize) -> Sample<'static> {
    let items = (0..count)
        .map(|id| format!(r#"{{"id":{id},"stock":{}}}"#, id % 2))
        .collect::<Vec<_>>();
    let retained = items.iter().skip(1).step_by(2).cloned().collect::<Vec<_>>();
    let body = |rows: &[String]| Value::String(format!(r#"{{"items":[{}]}}"#, rows.join(",")));
    Sample {
        declaration: RESPONSE,
        source: JSON_EDIT,
        input: response(body(&items)),
        expected: field("body", body(&retained)),
    }
}

fn binary_sample(size: usize) -> Sample<'static> {
    let bytes = Bytes::from((0..=255u8).cycle().take(size).collect::<Vec<_>>());
    Sample {
        declaration: BINARY_RESPONSE,
        source: BINARY,
        input: response(Value::Bytes(bytes.clone())),
        expected: field("body", Value::Bytes(bytes)),
    }
}

fn check_result(job: &ScriptJob, expected: &Value) {
    let result = job
        .report
        .result
        .lock()
        .unwrap()
        .take()
        .expect("missing $done");
    assert_eq!(
        &result.expect("unusable $done"),
        expected,
        "{}",
        job.script.kind.name()
    );
}

#[test]
fn seven_declared_types_return_the_expected_results() {
    let dir = tempfile::tempdir().unwrap();
    let executor = make_executor(dir.path(), 32 * 1024 * 1024);
    let samples = [
        Sample {
            declaration: "type=http-request, pattern=^https://sample",
            source: r#"$done({url: $request.url + "?region=" + $request.headers["X-Region"]});"#,
            input: Input::HttpRequest { request: request() },
            expected: field("url", text("https://sample.test/products?region=tw")),
        },
        json_sample(4),
        rule(),
        Sample {
            declaration: "type=dns",
            source: r#"if ($domain === "sample.test") $done({address:"192.0.2.4"});"#,
            input: Input::Dns {
                domain: "sample.test".into(),
            },
            expected: field("address", text("192.0.2.4")),
        },
        Sample {
            declaration: "type=event, event-name=network-changed",
            source: r#"if ($event.name === "network-changed" && Object.keys($event.data).length === 0) $done();"#,
            input: Input::Event {
                name: "network-changed".into(),
            },
            expected: Value::Object(vec![]),
        },
        Sample {
            declaration: r#"type=cron, cronexp="0 9 * * MON-FRI""#,
            source: r#"if ($cronexp === "0 9 * * MON-FRI") setTimeout(() => $done(), 0);"#,
            input: Input::Cron {
                cronexp: "0 9 * * MON-FRI".into(),
            },
            expected: Value::Object(vec![]),
        },
        Sample {
            declaration: "type=generic",
            source: r#"
                if (["$event","$request","$response","$domain","$cronexp","$input"].some(k => k in globalThis))
                    throw Error("unexpected input");
                (async () => $done({label: await Promise.resolve($argument.toUpperCase())}))();
            "#,
            input: Input::Generic,
            expected: field("label", text("STAGING")),
        },
    ];
    let kinds = [
        "http-request",
        "http-response",
        "rule",
        "dns",
        "event",
        "cron",
        "generic",
    ];
    assert_eq!(samples.len(), kinds.len());
    for (sample, kind) in samples.into_iter().zip(kinds) {
        let source = format!(
            r#"if ("__sampleRan" in globalThis) throw Error("reused context");
            globalThis.__sampleRan = true;
            if ($script.type !== "{kind}" || typeof $trigger !== "undefined") throw Error("trigger");
            {}"#,
            sample.source
        );
        let sample = Sample {
            source: &source,
            ..sample
        };
        let job = sample.job(dir.path());
        assert_eq!(job.script.kind.name(), kind);
        assert_eq!(
            executor.run(&job, &RunControl::for_test(Duration::from_secs(5))),
            Outcome::Done,
            "{kind}"
        );
        check_result(&job, &sample.expected);
    }
    let binary = binary_sample(1024);
    let job = binary.job(dir.path());
    assert_eq!(
        executor.run(&job, &RunControl::for_test(Duration::from_secs(5))),
        Outcome::Done
    );
    check_result(&job, &binary.expected);
}

// Wall time for a fresh JS run only. Input setup, the reference answer and
// byte-for-byte checks are outside the interval. No timing assertions in CI.
fn measure(label: &str, sample: Sample<'_>, runs: usize) {
    let dir = tempfile::tempdir().unwrap();
    let executor = make_executor(dir.path(), 256 * 1024 * 1024);
    let job = sample.job(dir.path());
    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs {
        let ctl = RunControl::for_test(Duration::from_secs(30));
        let start = Instant::now();
        let outcome = executor.run(&job, &ctl);
        times.push(start.elapsed());
        assert_eq!(outcome, Outcome::Done, "{label}");
        check_result(&job, &sample.expected);
    }
    times.sort_unstable();
    println!(
        "{label} n={runs} source_bytes={} p50_us={} p95_us={}",
        job.text.as_ref().unwrap().len(),
        times[runs.div_ceil(2) - 1].as_micros(),
        times[(runs * 95).div_ceil(100) - 1].as_micros()
    );
}

#[test]
#[ignore = "release measurement, run serially"]
fn bench_m5_cold_50k() {
    let mut source = String::from("const table = [\n");
    let mut count = 0;
    while source.len() < 50 * 1024 {
        source.push_str(&format!("'host-{count}.example.test',\n"));
        count += 1;
    }
    source.push_str("]; $done({count:table.length});");
    measure(
        "cold",
        Sample {
            declaration: "type=generic",
            source: &source,
            input: Input::Generic,
            expected: field("count", Value::Number(f64::from(count))),
        },
        50,
    );
}

#[test]
#[ignore = "release measurement, run serially"]
fn bench_m5_rule() {
    measure("rule", rule(), 500);
}

#[test]
#[ignore = "release measurement, run serially"]
fn bench_m5_binary_10m() {
    measure("binary", binary_sample(10 * 1024 * 1024), 20);
}

#[test]
#[ignore = "release measurement, run serially"]
fn bench_m5_json() {
    measure("json", json_sample(512), 100);
}
