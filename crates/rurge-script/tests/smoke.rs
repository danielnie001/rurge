//! Hard-requirement smoke tests for `rquickjs` 0.14.0 (phase 5 M2b task 0).

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rquickjs::{Coerced, Context, Ctx, Error, Exception, Runtime, Value};

const WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;
const MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;
const JS_STACK_LIMIT_BYTES: usize = 1024 * 1024;

fn run_on_script_thread<F>(name: &str, f: F)
where
    F: FnOnce() + Send + 'static,
{
    let handle = thread::Builder::new()
        .name(format!("smoke-{name}"))
        .stack_size(WORKER_STACK_BYTES)
        .spawn(f)
        .expect("spawn 8 MiB worker thread");
    if let Err(payload) = handle.join() {
        std::panic::resume_unwind(payload);
    }
}

fn drain_jobs(rt: &Runtime) {
    while rt.is_job_pending() {
        match rt.execute_pending_job() {
            Ok(true) => {}
            Ok(false) => break,
            Err(job_err) => {
                let msg = job_err.0.with(|ctx| describe_caught(&ctx));
                panic!("pending job failed unexpectedly: {msg}");
            }
        }
    }
}

fn describe_value(value: &Value<'_>) -> String {
    if value.is_null() {
        return "null".to_string();
    }
    if value.is_undefined() {
        return "undefined".to_string();
    }
    if let Some(obj) = value.as_object()
        && let Some(ex) = Exception::from_object(obj.clone())
    {
        let name = ex
            .as_object()
            .get::<_, Option<String>>("name")
            .ok()
            .flatten()
            .unwrap_or_else(|| "<no name>".to_string());
        let message = ex.message().unwrap_or_else(|| "<no message>".to_string());
        let has_stack = ex.stack().is_some_and(|s| !s.is_empty());
        return format!(
            "Exception {{ name: {name:?}, message: {message:?}, has_stack: {has_stack} }}"
        );
    }
    value
        .get::<Coerced<String>>()
        .map(|s| format!("Value({:?}, {:?})", value.type_of(), s.0))
        .unwrap_or_else(|e| format!("Value({:?}, <coerce err: {e}>)", value.type_of()))
}

fn describe_caught(ctx: &Ctx<'_>) -> String {
    let val = ctx.catch();
    describe_value(&val)
}

#[test]
fn language_features_work() {
    run_on_script_thread("language_features_work", || {
        let rt = Runtime::new().expect("create runtime");
        let ctx = Context::full(&rt).expect("create full context");

        ctx.with(|ctx| {
            let sync_res: String = ctx
                .eval(
                    r#"
                    const obj = { nested: { value: 41 }, zero: 0, empty: "" };
                    const opt = obj?.missing?.deep ?? obj?.nested?.value ?? 99;
                    const zeroCoalesce = obj.zero ?? 7;
                    const emptyCoalesce = obj.empty ?? "fallback";
                    const big = (BigInt(2) ** 64n).toString();
                    const matches = Array.from("a1b22c333".matchAll(/[a-z](\d+)/g), m => m[1]).join(",");
                    globalThis.__smokeMarker = "ok";
                    const globalOk = globalThis.__smokeMarker === "ok";
                    [opt, zeroCoalesce, emptyCoalesce, big, matches, globalOk].join("|");
                    "#,
                )
                .expect("evaluate synchronous ES2020+ features");
            assert_eq!(sync_res, "41|0||18446744073709551616|1,22,333|true");

            ctx.eval::<(), _>(
                r#"
                globalThis.__asyncOut = null;
                async function compute() {
                    const settled = await Promise.allSettled([
                        Promise.resolve(21),
                        Promise.reject(new Error("expected")),
                    ]);
                    const parts = settled.map(s =>
                        s.status === "fulfilled" ? String(s.value * 2) : s.reason.message
                    );
                    return parts.join(":");
                }
                compute().then(v => { globalThis.__asyncOut = v; });
                "#,
            )
            .expect("evaluate async/await and Promise.allSettled");
        });

        drain_jobs(&rt);

        ctx.with(|ctx| {
            let async_res: String = ctx
                .eval("globalThis.__asyncOut")
                .expect("read async result after job queue drain");
            assert_eq!(async_res, "42:expected");
        });
    });
}

#[test]
fn interrupt_stops_plain_and_try_catch_infinite_loops() {
    run_on_script_thread("interrupt", || {
        for (label, code) in [
            ("plain_loop", "while (true) {}"),
            ("try_catch_loop", "try { while (true) {} } catch (e) {}"),
        ] {
            let rt = Runtime::new().expect("create runtime");
            let start = Instant::now();
            rt.set_interrupt_handler(Some(Box::new(move || {
                start.elapsed() >= Duration::from_millis(20)
            })));
            let ctx = Context::full(&rt).expect("create full context");

            let run_started = Instant::now();
            let (err, caught_desc, caught_text) = ctx.with(|ctx| {
                let err = ctx
                    .eval::<(), _>(code)
                    .expect_err("infinite loop must terminate via interrupt");
                let caught = ctx.catch();
                let desc = describe_value(&caught);
                let text = caught
                    .as_object()
                    .and_then(|o| Exception::from_object(o.clone()))
                    .and_then(|ex| ex.message())
                    .unwrap_or_default();
                (err, desc, text)
            });
            let elapsed = run_started.elapsed();
            eprintln!(
                "[smoke::interrupt::{label}] elapsed={elapsed:?}, err={err:?} ({err}), caught={caught_desc}"
            );

            assert!(
                elapsed < Duration::from_secs(2),
                "{label} took too long to interrupt: {elapsed:?}"
            );
            assert!(
                matches!(err, Error::Exception),
                "{label} expected Error::Exception, got {err:?}"
            );
            assert!(
                caught_text.contains("interrupted"),
                "{label} expected 'interrupted' message, got {caught_desc}"
            );
        }
    });
}

#[test]
fn memory_limit_stops_allocation_without_crashing() {
    run_on_script_thread("memory_limit", || {
        for (label, code) in [
            ("uint8array_64mib", "new Uint8Array(64 * 1024 * 1024)"),
            (
                "string_growth_loop",
                "const arr = []; for (let i = 0; i < 64; i++) { arr.push('x'.repeat(1024 * 1024)); } arr.length",
            ),
        ] {
            let rt = Runtime::new().expect("create runtime");
            rt.set_memory_limit(MEMORY_LIMIT_BYTES);
            let ctx = Context::full(&rt).expect("create full context");

            let (err, caught_desc) = ctx.with(|ctx| {
                let err = ctx
                    .eval::<Value<'_>, _>(code)
                    .expect_err("oversized allocation must fail under 16 MiB limit");
                // Do not call JS ToString on caught value when already at memory limit:
                // inspect object properties / null / exception safely.
                let desc = describe_caught(&ctx);
                (err, desc)
            });
            eprintln!("[smoke::oom::{label}] err={err:?} ({err}), caught={caught_desc}");

            let lower_err = format!("{err:?} {err} {caught_desc}").to_ascii_lowercase();
            assert!(
                matches!(err, Error::Exception | Error::Allocation)
                    && lower_err.contains("out of memory"),
                "{label} expected out of memory failure, got err={err:?}, caught={caught_desc}"
            );
        }
    });
}

#[test]
fn stack_limit_turns_infinite_recursion_into_catchable_error() {
    run_on_script_thread("stack_limit", || {
        let rt = Runtime::new().expect("create runtime");
        rt.set_max_stack_size(JS_STACK_LIMIT_BYTES);
        let ctx = Context::full(&rt).expect("create full context");

        ctx.with(|ctx| {
            let caught_name: String = ctx
                .eval("try { (function f() { return f(); })(); } catch (e) { e.name }")
                .expect("infinite recursion must be caught inside JS try/catch");
            assert_eq!(caught_name, "RangeError");

            let uncaught_err = ctx
                .eval::<(), _>("(function f() { return f(); })();")
                .expect_err("uncaught infinite recursion must return Error::Exception");
            let caught_desc = describe_caught(&ctx);
            eprintln!("[smoke::stack_limit::uncaught] err={uncaught_err:?}, caught={caught_desc}");
            assert!(matches!(uncaught_err, Error::Exception));
            assert!(
                caught_desc.contains("RangeError"),
                "expected RangeError on uncaught stack overflow, got {caught_desc}"
            );
        });
    });
}

#[test]
fn promise_rejection_tracker_probe() {
    run_on_script_thread("promise_rejection_tracker", || {
        let events: Arc<Mutex<Vec<(bool, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let rt = Runtime::new().expect("create runtime");
        {
            let events = Arc::clone(&events);
            rt.set_host_promise_rejection_tracker(Some(Box::new(
                move |_ctx, _promise, reason, is_handled| {
                    let desc = describe_value(&reason);
                    events.lock().unwrap().push((is_handled, desc));
                },
            )));
        }
        let ctx = Context::full(&rt).expect("create full context");

        ctx.with(|ctx| {
            ctx.eval::<(), _>(
                r#"
                Promise.reject(new Error("unhandled-probe"));
                async function failAsync() {
                    throw new Error("async-fail-probe");
                }
                failAsync();
                globalThis.__stillAlive = false;
                Promise.resolve().then(() => { globalThis.__stillAlive = true; });
                "#,
            )
            .expect("eval script with unhandled rejections must not fail");
        });

        drain_jobs(&rt);

        ctx.with(|ctx| {
            let alive: bool = ctx
                .eval("globalThis.__stillAlive")
                .expect("runtime must continue executing after unhandled rejections");
            assert!(alive);
        });

        let recorded = events.lock().unwrap().clone();
        eprintln!("[smoke::rejection_tracker] events={recorded:?}");
        assert_eq!(recorded.len(), 2);
        assert!(recorded.iter().all(|(handled, _)| !handled));
        assert!(recorded[0].1.contains("unhandled-probe"));
        assert!(recorded[1].1.contains("async-fail-probe"));
    });
}
