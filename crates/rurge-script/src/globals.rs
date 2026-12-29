//! M2 global bindings (`$environment`, `$script`, `$argument`, `$done`,
//! `console`, `setTimeout`/`clearTimeout`, `$persistentStore`) and input
//! bindings (`$cronexp` / `$event`) (phase 5 M2 design 11.3 & 11.4).

use std::rc::Rc;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rquickjs::function::{Func, Opt, Rest};
use rquickjs::{
    Coerced, Ctx, Exception, FromJs, Function, Object, Persistent, String as JsString, Value,
};
use rurge_config::script::{Script, ScriptKind, ScriptSource};

use crate::convert::{JsConvertError, JsHelpers};
use crate::engine::{Environment, Input, MAX_TIMER_DELAY_MS, MAX_TIMERS, RunState, is_oom_value};
use crate::store::Identity;

/// Clear the manual trigger before installing this run's actual input.
const FORBIDDEN_GLOBALS: [&str; 6] = ["$trigger", "Egern", "module", "$task", "$loon", "$rocket"];

/// Installs M2/M3 global objects and trigger inputs onto the JS global object.
pub(crate) fn install<'js>(ctx: &Ctx<'js>, state: &RunState) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    clear_forbidden_globals(&globals)?;
    let helpers = crate::convert::init_helpers(ctx)?;
    *state.helpers.borrow_mut() = Some(helpers.save(ctx));
    install_environment(ctx, &globals, &state.env)?;
    install_script(ctx, &globals, state)?;
    install_argument(&globals, &state.script)?;
    install_input(ctx, &globals, &state.input, &helpers)?;
    install_done(&globals, state)?;
    install_timers(&globals, state)?;
    install_console(ctx, &globals, state)?;
    install_persistent_store(ctx, &globals, state)?;
    crate::bindings::install(ctx, &helpers, state.bridge.as_ref())?;
    Ok(())
}

fn remove_if_present(obj: &Object<'_>, key: &str) -> rquickjs::Result<()> {
    if obj.contains_key(key)? {
        obj.remove(key)?;
    }
    Ok(())
}

fn clear_forbidden_globals(globals: &Object<'_>) -> rquickjs::Result<()> {
    for name in FORBIDDEN_GLOBALS {
        remove_if_present(globals, name)?;
    }
    Ok(())
}

fn install_environment<'js>(
    ctx: &Ctx<'js>,
    globals: &Object<'js>,
    env: &Environment,
) -> rquickjs::Result<()> {
    let obj = Object::new(ctx.clone())?;
    obj.set("system", env.system.as_str())?;
    obj.set("surge-version", env.surge_version.as_str())?;
    obj.set("surge-build", env.surge_build.as_str())?;
    obj.set("language", env.language.as_str())?;
    obj.set("device-model", env.device_model.as_str())?;
    globals.set("$environment", obj)
}

fn install_script<'js>(
    ctx: &Ctx<'js>,
    globals: &Object<'js>,
    state: &RunState,
) -> rquickjs::Result<()> {
    let obj = Object::new(ctx.clone())?;
    obj.set("name", state.script.name.as_str())?;
    obj.set("type", state.script.kind.name())?;
    obj.set("startTime", state.start_time_secs)?;
    obj.set("sessionID", state.session_id.as_str())?;
    let binary_body_mode = match &state.script.kind {
        ScriptKind::HttpRequest(http) | ScriptKind::HttpResponse(http) => http.binary_body_mode,
        _ => false,
    };
    obj.set("binaryBodyMode", binary_body_mode)?;
    globals.set("$script", obj)
}

fn install_argument(globals: &Object<'_>, script: &Script) -> rquickjs::Result<()> {
    match &script.argument {
        Some(secret) => globals.set("$argument", secret.expose().as_str()),
        None => remove_if_present(globals, "$argument"),
    }
}

/// Trigger input globals managed per run; all are cleared before installing the
/// active trigger's bindings.
const TRIGGER_GLOBALS: [&str; 6] = [
    "$cronexp",
    "$event",
    "$request",
    "$response",
    "$domain",
    "$input",
];

fn install_input<'js>(
    ctx: &Ctx<'js>,
    globals: &Object<'js>,
    input: &Input,
    helpers: &JsHelpers<'js>,
) -> rquickjs::Result<()> {
    for name in TRIGGER_GLOBALS {
        remove_if_present(globals, name)?;
    }
    match input {
        Input::HttpApi(inner) => {
            globals.set("$trigger", "http-api")?;
            install_input(ctx, globals, inner, helpers)
        }
        Input::Generic => Ok(()),
        Input::Panel { name, automatic } => {
            let panel = Object::new(ctx.clone())?;
            panel.set("purpose", "panel")?;
            panel.set("position", "policy-selection")?;
            panel.set("panelName", name.as_str())?;
            globals.set("$input", panel)?;
            globals.set(
                "$trigger",
                if *automatic {
                    "auto-interval"
                } else {
                    "button"
                },
            )
        }
        Input::Cron { cronexp } => globals.set("$cronexp", cronexp.as_str()),
        Input::Event { name } => {
            let event = Object::new(ctx.clone())?;
            event.set("name", name.as_str())?;
            event.set("data", Object::new(ctx.clone())?)?;
            globals.set("$event", event)
        }
        Input::Notification { data } => {
            let event = Object::new(ctx.clone())?;
            event.set("name", "notification")?;
            event.set("data", ctx.json_parse(data.as_ref())?)?;
            globals.set("$event", event)
        }
        Input::Rule { request } => {
            let req = crate::convert::value_to_js(ctx, request)?;
            globals.set("$request", req)
        }
        Input::Dns { domain } => globals.set("$domain", domain.as_str()),
        Input::HttpRequest { request } => {
            let req = crate::convert::value_to_js(ctx, request)?;
            if let Some(req_obj) = req.as_object() {
                crate::convert::wrap_headers_field(ctx, helpers, req_obj, "headers")?;
            }
            globals.set("$request", req)
        }
        Input::HttpResponse { request, response } => {
            let req = crate::convert::value_to_js(ctx, request)?;
            if let Some(req_obj) = req.as_object() {
                crate::convert::wrap_headers_field(ctx, helpers, req_obj, "headers")?;
            }
            let resp = crate::convert::value_to_js(ctx, response)?;
            if let Some(resp_obj) = resp.as_object() {
                crate::convert::wrap_headers_field(ctx, helpers, resp_obj, "headers")?;
                crate::convert::wrap_headers_field(ctx, helpers, resp_obj, "trailers")?;
            }
            globals.set("$request", req)?;
            globals.set("$response", resp)
        }
    }
}

fn install_done<'js>(globals: &Object<'js>, state: &RunState) -> rquickjs::Result<()> {
    let run = state.clone();
    globals.set(
        "$done",
        Func::from(
            move |ctx: Ctx<'js>,
                  first: Opt<Value<'js>>,
                  _rest: Rest<Value<'js>>|
                  -> rquickjs::Result<()> {
                // A blocking host call may have exhausted the deadline before
                // QuickJS polls its interrupt handler again.
                if run.done_entered.get() || run.interrupted() {
                    return Ok(());
                }
                run.done_entered.set(true);

                let saved_helpers = run.helpers.borrow().clone();
                let Some(saved_helpers) = saved_helpers else {
                    return Err(Exception::throw_internal(
                        &ctx,
                        "script conversion helpers unavailable",
                    ));
                };
                let helpers = saved_helpers.restore(&ctx)?;

                // Keep `run.done` false during conversion so the interrupt handler does not
                // abort our private JS helpers, while timeout and cancellation remain active.
                let result = match crate::convert::js_to_done_value(&ctx, &helpers, first.0, &run) {
                    Ok(value) => Ok(value),
                    Err(JsConvertError::Unusable(reason)) => Err(reason),
                    Err(JsConvertError::Fatal(err)) => return Err(err),
                };
                let mut slot = run
                    .report
                    .result
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                // Conversion itself can call getters and reenter the host.
                if !run.interrupted() {
                    *slot = Some(result);
                    run.done.store(true, Ordering::Relaxed);
                }
                Ok(())
            },
        ),
    )
}

fn install_timers<'js>(globals: &Object<'js>, state: &RunState) -> rquickjs::Result<()> {
    let timers = Rc::clone(&state.timers);
    globals.set(
        "setTimeout",
        Func::from(
            move |ctx: Ctx<'js>,
                  cb: Opt<Value<'js>>,
                  delay: Opt<Value<'js>>,
                  args: Rest<Value<'js>>|
                  -> rquickjs::Result<u64> {
                let Some(cb_val) = cb.0 else {
                    return Err(Exception::throw_type(
                        &ctx,
                        "setTimeout callback must be a function",
                    ));
                };
                let Some(func) = cb_val.into_function() else {
                    return Err(Exception::throw_type(
                        &ctx,
                        "setTimeout callback must be a function",
                    ));
                };
                let delay_ms = match delay.0 {
                    Some(val) => Coerced::<f64>::from_js(&ctx, val)?.0,
                    None => f64::NAN,
                };
                let clamped_ms = if !delay_ms.is_finite() || delay_ms <= 0.0 {
                    0.0
                } else if delay_ms > MAX_TIMER_DELAY_MS {
                    return Err(Exception::throw_range(
                        &ctx,
                        "setTimeout delay exceeds maximum of 86400000 ms",
                    ));
                } else {
                    delay_ms
                };
                if timers.borrow().len() >= MAX_TIMERS {
                    return Err(Exception::throw_message(
                        &ctx,
                        "maximum number of pending timers exceeded",
                    ));
                }
                let now = Instant::now();
                let dur = Duration::from_secs_f64(clamped_ms / 1000.0);
                let fire_at = now.checked_add(dur).unwrap_or(now);
                let saved_func = Persistent::save(&ctx, func);
                let saved_args = args
                    .0
                    .into_iter()
                    .map(|arg| Persistent::save(&ctx, arg))
                    .collect();
                timers
                    .borrow_mut()
                    .insert(fire_at, saved_func, saved_args)
                    .ok_or_else(|| {
                        Exception::throw_message(&ctx, "maximum number of pending timers exceeded")
                    })
            },
        ),
    )?;

    let timers = Rc::clone(&state.timers);
    globals.set(
        "clearTimeout",
        Func::from(move |id: Opt<Value<'_>>| {
            let Some(val) = id.0 else {
                return;
            };
            let Some(num) = val.as_number() else {
                return;
            };
            if num.is_finite() && num >= 1.0 && num.fract() == 0.0 && num <= (u64::MAX as f64) {
                timers.borrow_mut().remove(num as u64);
            }
        }),
    )
}

fn install_console<'js>(
    ctx: &Ctx<'js>,
    globals: &Object<'js>,
    state: &RunState,
) -> rquickjs::Result<()> {
    let console = Object::new(ctx.clone())?;
    let run = state.clone();
    let capture_report_log = run.script.debug
        && matches!(
            run.script.kind,
            ScriptKind::HttpRequest(_) | ScriptKind::HttpResponse(_)
        );
    console.set(
        "log",
        Func::from(
            move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<()> {
                let mut parts = Vec::with_capacity(args.0.len());
                for arg in args.0 {
                    parts.push(format_console_arg(&ctx, arg, &run)?);
                }
                let line = parts.join(" ");
                run.logs.write(&run.script.name, &run.session_id, &line);
                if capture_report_log {
                    let mut log = run
                        .report
                        .log
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    log.push(&line);
                }
                Ok(())
            },
        ),
    )?;
    globals.set("console", console)
}

fn format_console_arg<'js>(
    ctx: &Ctx<'js>,
    val: Value<'js>,
    state: &RunState,
) -> rquickjs::Result<String> {
    if let Some(s) = val.as_string() {
        return js_string_or_unprintable(ctx, s, state);
    }

    match ctx.json_stringify(val.clone()) {
        Ok(Some(json_str)) => return js_string_or_unprintable(ctx, &json_str, state),
        Ok(None) => {}
        Err(err) => {
            if let Some(fatal) = propagate_if_fatal(ctx, err, state) {
                return Err(fatal);
            }
        }
    }

    fallback_string(ctx, val, state)
}

fn fallback_string<'js>(
    ctx: &Ctx<'js>,
    val: Value<'js>,
    state: &RunState,
) -> rquickjs::Result<String> {
    let string_fn: Function<'js> = match ctx.globals().get("String") {
        Ok(func) => func,
        Err(err) => {
            if let Some(fatal) = propagate_if_fatal(ctx, err, state) {
                return Err(fatal);
            }
            return Ok("[unprintable]".to_string());
        }
    };
    match string_fn.call::<_, JsString<'js>>((val,)) {
        Ok(js_str) => js_string_or_unprintable(ctx, &js_str, state),
        Err(err) => {
            if let Some(fatal) = propagate_if_fatal(ctx, err, state) {
                return Err(fatal);
            }
            Ok("[unprintable]".to_string())
        }
    }
}

fn js_string_or_unprintable<'js>(
    ctx: &Ctx<'js>,
    s: &JsString<'js>,
    state: &RunState,
) -> rquickjs::Result<String> {
    Ok(try_js_string(ctx, s, state)?.unwrap_or_else(|| "[unprintable]".to_string()))
}

fn try_js_string<'js>(
    ctx: &Ctx<'js>,
    s: &JsString<'js>,
    state: &RunState,
) -> rquickjs::Result<Option<String>> {
    match s.to_string() {
        Ok(text) => Ok(Some(text)),
        Err(err) => {
            if let Some(fatal) = propagate_if_fatal(ctx, err, state) {
                return Err(fatal);
            }
            Ok(None)
        }
    }
}

/// Maximum depth of nested exceptions inspected while checking for OOM or
/// uncatchable interrupt errors inside `console.log` fallback formatting.
const MAX_EXCEPTION_INSPECT_DEPTH: usize = 16;

fn clear_benign_exceptions<'js>(ctx: &Ctx<'js>, state: &RunState) -> Option<rquickjs::Error> {
    while ctx.has_exception() {
        let pending = ctx.catch();
        if state.interrupted() || pending.is_uncatchable_error() {
            return Some(ctx.throw(pending));
        }
    }
    None
}

/// Re-raises interrupt, `Allocation`, and OOM errors so fallback formatting
/// and `$done` conversion never swallow fatal runtime termination conditions.
pub(crate) fn propagate_if_fatal<'js>(
    ctx: &Ctx<'js>,
    err: rquickjs::Error,
    state: &RunState,
) -> Option<rquickjs::Error> {
    if matches!(err, rquickjs::Error::Allocation) {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Some(err);
    }
    if state.interrupted() {
        if ctx.has_exception() {
            return Some(rquickjs::Error::Exception);
        }
        return Some(Exception::throw_internal(ctx, "interrupted"));
    }
    if matches!(err, rquickjs::Error::Exception) || ctx.has_exception() {
        let mut seen: Vec<Value<'js>> = Vec::new();
        let mut current = ctx.catch();
        for _ in 0..MAX_EXCEPTION_INSPECT_DEPTH {
            if state.interrupted() || current.is_uncatchable_error() {
                return Some(ctx.throw(current));
            }
            if seen.contains(&current) {
                break;
            }
            seen.push(current.clone());
            if is_oom_value(&current) {
                if let Some(fatal) = clear_benign_exceptions(ctx, state) {
                    return Some(fatal);
                }
                return Some(ctx.throw(current));
            }
            if state.interrupted() {
                if let Some(fatal) = clear_benign_exceptions(ctx, state) {
                    return Some(fatal);
                }
                return Some(ctx.throw(current));
            }
            if !ctx.has_exception() {
                return None;
            }
            current = ctx.catch();
        }
        if state.interrupted() || current.is_uncatchable_error() {
            return Some(ctx.throw(current));
        }
        if let Some(fatal) = clear_benign_exceptions(ctx, state) {
            return Some(fatal);
        }
        return None;
    }
    None
}

fn install_persistent_store<'js>(
    ctx: &Ctx<'js>,
    globals: &Object<'js>,
    state: &RunState,
) -> rquickjs::Result<()> {
    let ps = Object::new(ctx.clone())?;
    let default_path = match &state.script.source {
        ScriptSource::Local { written, .. } => written.clone(),
        ScriptSource::Remote { url, .. } => url.as_str().to_string(),
    };

    let run_write = state.clone();
    let write_default_path = default_path.clone();
    ps.set(
        "write",
        Func::from(
            move |ctx: Ctx<'js>,
                  value: Opt<Value<'js>>,
                  key: Opt<Value<'js>>|
                  -> rquickjs::Result<bool> {
                let Some(id) = resolve_identity(&ctx, key, &write_default_path, &run_write)? else {
                    return Ok(false);
                };
                let Some(val) = value.0 else {
                    return Ok(false);
                };
                if val.is_null() {
                    return Ok(run_write.store.write(&id, None));
                }
                let Some(s) = val.as_string() else {
                    return Ok(false);
                };
                let Some(text) = try_js_string(&ctx, s, &run_write)? else {
                    return Ok(false);
                };
                Ok(run_write.store.write(&id, Some(&text)))
            },
        ),
    )?;

    let run_read = state.clone();
    ps.set(
        "read",
        Func::from(
            move |ctx: Ctx<'js>, key: Opt<Value<'js>>| -> rquickjs::Result<Value<'js>> {
                let Some(id) = resolve_identity(&ctx, key, &default_path, &run_read)? else {
                    return Ok(Value::new_null(ctx));
                };
                match run_read.store.read(&id) {
                    Some(text) => Ok(JsString::from_str(ctx, &text)?.into_value()),
                    None => Ok(Value::new_null(ctx)),
                }
            },
        ),
    )?;

    globals.set("$persistentStore", ps)
}

fn resolve_identity<'js>(
    ctx: &Ctx<'js>,
    key: Opt<Value<'js>>,
    default_path: &str,
    state: &RunState,
) -> rquickjs::Result<Option<Identity>> {
    match key.0 {
        None => Ok(Some(Identity::path(default_path))),
        Some(val) if val.is_undefined() || val.is_null() => Ok(Some(Identity::path(default_path))),
        Some(val) => {
            let Some(s) = val.as_string() else {
                return Ok(None);
            };
            Ok(try_js_string(ctx, s, state)?.and_then(|k| Identity::key(&k)))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use rurge_config::reach::Reach;
    use rurge_config::script::{EventName, Script, ScriptKind, ScriptSource};
    use rurge_config::span::Span;
    use rurge_config::spec::Secret;
    use url::Url;

    use crate::engine::{Environment, Input, QuickJs, Report, ScriptJob};
    use crate::log_capture::LogCapture;
    use crate::logs::Logs;
    use crate::runner::{Outcome, Runner, Submission};
    use crate::store::Store;

    fn test_env() -> Environment {
        Environment {
            system: "macOS".to_string(),
            surge_version: "5.7.0".to_string(),
            surge_build: "5007000".to_string(),
            language: "en-US".to_string(),
            device_model: "x86_64".to_string(),
        }
    }

    fn make_executor(dir: &Path, memory_limit: usize) -> QuickJs {
        QuickJs::new(
            Arc::new(Store::open(dir.join("scripts/store"))),
            Arc::new(Logs::open(dir.join("scripts/logs"))),
            test_env(),
            memory_limit,
        )
    }

    fn make_script(
        name: &str,
        kind: ScriptKind,
        source: ScriptSource,
        argument: Option<Secret<String>>,
    ) -> Arc<Script> {
        Arc::new(Script {
            name: name.to_string(),
            kind,
            source,
            timeout: Duration::from_secs(5),
            argument,
            debug: false,
            reach: Reach::Anywhere,
            span: Span::new(Arc::from(Path::new("test.conf")), 1),
        })
    }

    fn make_event_job(name: &str, code: &str, argument: Option<Secret<String>>) -> ScriptJob {
        ScriptJob {
            script: make_script(
                name,
                ScriptKind::Event(Some(EventName::EngineStarted)),
                ScriptSource::Local {
                    written: format!("{name}.js"),
                    path: PathBuf::from(format!("{name}.js")),
                },
                argument,
            ),
            text: Some(Arc::from(code)),
            input: Input::Event {
                name: "engine-started".to_string(),
            },
            report: Arc::new(Report::default()),
        }
    }

    fn run_with_runner(
        executor: Arc<QuickJs>,
        job: ScriptJob,
        timeout: Duration,
    ) -> (Outcome, Duration) {
        let runner = Runner::new(
            NonZeroUsize::new(1).unwrap(),
            executor,
            Arc::new(AtomicBool::new(true)),
        )
        .expect("spawn worker");
        let name: Arc<str> = Arc::from(job.script.name.as_str());
        let kind = job.script.kind.name();
        let started = Instant::now();
        let handle = runner.submit(Submission {
            name,
            kind,
            timeout,
            job,
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let outcome = rt.block_on(async {
            tokio::time::timeout(timeout + Duration::from_secs(5), handle)
                .await
                .expect("runner did not return outcome in time")
        });
        let elapsed = started.elapsed();
        runner.close(Duration::from_secs(2));
        (outcome, elapsed)
    }

    fn script_log_file(dir: &Path, script_name: &str) -> PathBuf {
        let file = crate::files::file_name(script_name, &format!("name:{script_name}"));
        dir.join("scripts/logs").join(format!("{file}.log"))
    }

    #[test]
    fn environment_and_script_globals_match_design() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();

        let cron_spec = rurge_config::cron::parse("* * * * *").unwrap();
        let cron_code = r#"
            if (typeof $environment !== "object" || $environment === null) {
                throw new Error("$environment must be an object");
            }
            if ($environment.system !== "macOS") {
                throw new Error("unexpected system: " + $environment.system);
            }
            if ($environment["surge-version"] !== "5.7.0") {
                throw new Error("unexpected surge-version: " + $environment["surge-version"]);
            }
            if (typeof $environment["surge-build"] !== "string" || $environment["surge-build"] !== "5007000") {
                throw new Error("unexpected surge-build: " + String($environment["surge-build"]));
            }
            if ($environment.language !== "en-US") {
                throw new Error("unexpected language: " + $environment.language);
            }
            if ($environment["device-model"] !== "x86_64") {
                throw new Error("unexpected device-model: " + $environment["device-model"]);
            }
            if (typeof $script !== "object" || $script === null) {
                throw new Error("$script must be an object");
            }
            if ($script.name !== "env-cron") {
                throw new Error("unexpected $script.name: " + $script.name);
            }
            if ($script.type !== "cron") {
                throw new Error("unexpected $script.type: " + $script.type);
            }
            if (typeof $script.startTime !== "number" || !Number.isFinite($script.startTime)) {
                throw new Error("invalid $script.startTime: " + String($script.startTime));
            }
            if (typeof $script.sessionID !== "string" || !/^[0-9a-f]{8}$/.test($script.sessionID)) {
                throw new Error("invalid $script.sessionID: " + String($script.sessionID));
            }
            if ($script.binaryBodyMode !== false) {
                throw new Error("expected binaryBodyMode === false");
            }
            console.log(JSON.stringify({ startTime: $script.startTime, sessionID: $script.sessionID }));
            $done();
        "#;
        let cron_job = ScriptJob {
            script: make_script(
                "env-cron",
                ScriptKind::Cron(cron_spec),
                ScriptSource::Local {
                    written: "env-cron.js".to_string(),
                    path: PathBuf::from("env-cron.js"),
                },
                None,
            ),
            text: Some(Arc::from(cron_code)),
            input: Input::Cron {
                cronexp: "* * * * *".to_string(),
            },
            report: Arc::new(Report::default()),
        };
        let (outcome, _) = run_with_runner(Arc::clone(&executor), cron_job, Duration::from_secs(5));
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        assert_eq!(outcome, Outcome::Done);

        let log_text = std::fs::read_to_string(script_log_file(dir.path(), "env-cron")).unwrap();
        let line = log_text.lines().next().expect("missing log line");
        let (prefix_session, payload) = line
            .strip_prefix('[')
            .and_then(|s| s.split_once("] "))
            .expect("log line must carry [sessionID] prefix");
        let parsed: serde_json::Value = serde_json::from_str(payload).unwrap();
        let start_time = parsed["startTime"].as_f64().unwrap();
        let session_id = parsed["sessionID"].as_str().unwrap();
        assert_eq!(session_id, prefix_session);
        assert!(
            start_time >= before - 1.0 && start_time <= after + 1.0,
            "startTime {start_time} outside [{before}, {after}]"
        );

        let event_code = r#"
            if ($script.name !== "env-event" || $script.type !== "event" || $script.binaryBodyMode !== false) {
                throw new Error("unexpected event $script: " + JSON.stringify($script));
            }
            $done();
        "#;
        let event_job = make_event_job("env-event", event_code, None);
        let (outcome, _) = run_with_runner(executor, event_job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
    }

    #[test]
    fn argument_present_and_absent_and_redaction() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));
        let capture = LogCapture::start();

        let with_arg = make_event_job(
            "arg_present",
            r#"
                if (typeof $argument !== "string" || $argument !== "k=v&token=S3CR3T-arg") {
                    throw new Error("unexpected $argument");
                }
                $done();
            "#,
            Some(Secret::new("k=v&token=S3CR3T-arg".to_string())),
        );
        let debug_repr = format!("{with_arg:?}");
        assert!(
            !debug_repr.contains("S3CR3T"),
            "ScriptJob Debug leaked argument: {debug_repr}"
        );
        let (outcome, _) = run_with_runner(Arc::clone(&executor), with_arg, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);

        let without_arg = make_event_job(
            "arg_absent",
            r#"
                if (typeof $argument !== "undefined") {
                    throw new Error("expected $argument to be undefined, got " + typeof $argument);
                }
                $done();
            "#,
            None,
        );
        let (outcome, _) = run_with_runner(executor, without_arg, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);

        let lines = capture.lines();
        assert!(
            !lines.iter().any(|l| l.contains("S3CR3T")),
            "rurge tracing logs leaked argument: {lines:?}"
        );
    }

    #[test]
    fn hostless_executor_omits_host_and_platform_globals() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        let code = r#"
            const types = {
                trigger: typeof $trigger,
                egern: typeof Egern,
                module: typeof module,
                task: typeof $task,
                loon: typeof $loon,
                rocket: typeof $rocket,
                stash: typeof $environment["stash-version"],
                httpClient: typeof $httpClient,
                network: typeof $network,
                utils: typeof $utils,
                surge: typeof $surge,
                notification: typeof $notification,
            };
            for (const [k, v] of Object.entries(types)) {
                if (v !== "undefined") {
                    throw new Error(k + " should be undefined, got " + v);
                }
            }
            if (Object.prototype.hasOwnProperty.call($environment, "stash-version")) {
                throw new Error("$environment must not define stash-version");
            }
            $done();
        "#;
        let job = make_event_job("forbidden_globals", code, None);
        let (outcome, _) = run_with_runner(executor, job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
    }

    #[test]
    fn webapi_globals_in_real_quickjs() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 16 * 1024 * 1024));
        let code = r##"
            function check(ok, label) { if (!ok) throw new Error(label); }
            (async () => {
                const enc = new TextEncoder();
                const dec = new TextDecoder("utf8");
                check(dec.decode(enc.encode("台北🌊")) === "台北🌊", "utf8");
                check(dec.decode(new Uint8Array([0xef,0xbb,0xbf,65])) === "A", "BOM");
                let fatal = false;
                try { new TextDecoder("utf-8",{fatal:true}).decode(new Uint8Array([255])); }
                catch (err) { fatal = err instanceof TypeError; }
                check(fatal && atob(btoa("\x00\xff")) === "\x00\xff", "encoding");
                const url = new URL("../p?z=0&a=1&a=2", "https://example.org/a/b");
                const params = url.searchParams;
                params.append("b", "x y");
                params.sort();
                check(url.href === "https://example.org/p?a=1&a=2&b=x+y&z=0", "query");
                url.search = "?key=a+b&key=c";
                check(params.getAll("key").join("/") === "a b/c", "live");
                params.set("key", "ä");
                url.hash = "#test";
                check(url.search === "?key=%C3%A4" && params.size === 1 && url.hash === "#test", "set");
                url.host = "[::1]:8080";
                url.protocol = "http:";
                check(url.origin === "http://[::1]:8080" && url.hostname === "[::1]" &&
                    url.href === "http://[::1]:8080/p?key=%C3%A4#test", "host and scheme");
                url.host = "example.org:80";
                check(url.port === "" && url.host === "example.org", "default port");
                url.search = "?a=1&b=2&c=3";
                const it = params.entries();
                check(it.next().value[0] === "a", "iterate");
                params.delete("b");
                check(it.next().value[0] === "c", "live delete");
                url.search = "?a=1&c=2&d=3";
                check(it.next().value[0] === "d", "live search");
                const random = new Uint16Array(8);
                check(crypto.getRandomValues(random) === random, "random");
                const subtle = crypto.subtle, msg = enc.encode("abc");
                const digest = new Uint8Array(await subtle.digest("SHA-256", msg));
                check(digest.length === 32 && digest[0] === 186 && digest[31] === 173, "digest");
                const h = await subtle.importKey("raw", msg, {name:"HMAC",hash:"SHA-256"}, false, ["sign","verify"]);
                const sig = await subtle.sign("HMAC", h, msg);
                check(await subtle.verify("HMAC",h,sig,msg), "verify");
                check(!await subtle.verify("HMAC",h,sig,msg.subarray(1)), "signature mismatch");
                const key = await subtle.importKey("raw", random, "AES-GCM", false, ["encrypt","decrypt"]);
                const opts = {name:"AES-GCM",iv:crypto.getRandomValues(new Uint8Array(12)),additionalData:msg};
                const cipher = await subtle.encrypt(opts,key,msg);
                check(dec.decode(await subtle.decrypt(opts,key,cipher)) === "abc", "AES-GCM");
                new Uint8Array(cipher)[0] ^= 1;
                let rejected = false;
                try { await subtle.decrypt(opts,key,cipher); } catch (e) { rejected = e.name === "OperationError"; }
                check(rejected, "authentication");
                $done();
            })();
        "##;
        let job = make_event_job("web", code, None);
        let (outcome, _) = run_with_runner(executor, job, Duration::from_secs(5));
        assert_eq!(
            outcome,
            Outcome::Done,
            "{:?}",
            std::fs::read_to_string(script_log_file(dir.path(), "web"))
        );
    }

    #[test]
    fn console_only_exposes_log_and_formats_all_value_kinds() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        let code = r#"
            const keys = Object.keys(console);
            if (keys.length !== 1 || keys[0] !== "log" || typeof console.error !== "undefined") {
                throw new Error("unexpected console keys: " + JSON.stringify(keys));
            }
            const circular = {};
            circular.self = circular;
            const unprintable = Object.create(null);
            unprintable.self = unprintable;
            const throwing = {
                toJSON() { throw new Error("toJSON failed"); },
                toString() { throw new Error("toString failed"); },
            };
            function sampleFn() {}
            console.log("hello world");
            console.log(
                "verbatim",
                42,
                true,
                null,
                { a: 1 },
                [1, "x"],
                Object.create(null),
                undefined,
                sampleFn,
                Symbol("s"),
                BigInt(42),
                circular,
                unprintable,
                throwing
            );
            console.log("z".repeat(512 * 1024 + 128));
            $done();
        "#;
        let job = make_event_job("console_log", code, None);
        let (outcome, _) = run_with_runner(Arc::clone(&executor), job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);

        let log_text = std::fs::read_to_string(script_log_file(dir.path(), "console_log")).unwrap();
        let lines: Vec<&str> = log_text.lines().collect();
        assert_eq!(lines.len(), 3, "{lines:?}");

        fn parse_line(raw: &str) -> (&str, &str) {
            let rest = raw.strip_prefix('[').expect("must start with '['");
            let (session, body) = rest.split_once("] ").expect("must have '] '");
            assert_eq!(session.len(), 8);
            assert!(
                session
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            );
            (session, body)
        }

        let (s0, body0) = parse_line(lines[0]);
        assert_eq!(body0, "hello world", "strings must be logged verbatim");

        let (s1, body1) = parse_line(lines[1]);
        assert_eq!(s1, s0);
        let expected_prefix = r#"verbatim 42 true null {"a":1} [1,"x"] {} undefined "#;
        let expected_suffix = " Symbol(s) 42 [object Object] [unprintable] [unprintable]";
        assert!(
            body1.starts_with(expected_prefix),
            "unexpected prefix in {body1:?}"
        );
        assert!(
            body1.ends_with(expected_suffix),
            "unexpected suffix in {body1:?}"
        );
        let fn_part = &body1[expected_prefix.len()..body1.len() - expected_suffix.len()];
        assert!(
            fn_part.contains("sampleFn"),
            "function fallback unexpected: {fn_part:?}"
        );

        let (s2, body2) = parse_line(lines[2]);
        assert_eq!(s2, s0);
        assert!(body2.ends_with(" [truncated]"), "long log must truncate");
        assert_eq!(
            body2.len(),
            crate::logs::RECORD_MAX + " [truncated]".len(),
            "truncated log length mismatch"
        );

        // Interrupt during toJSON() must propagate as Timeout (never swallowed).
        let timeout_tojson = make_event_job(
            "console_timeout_tojson",
            r#"console.log({ toJSON() { while (true) {} } }); $done();"#,
            None,
        );
        let (outcome, _) = run_with_runner(
            Arc::clone(&executor),
            timeout_tojson,
            Duration::from_millis(80),
        );
        assert_eq!(outcome, Outcome::Timeout);

        // Interrupt during String() fallback toString() must propagate as Timeout.
        let timeout_tostring = make_event_job(
            "console_timeout_tostring",
            r#"console.log({ toJSON() { return undefined; }, toString() { while (true) {} } }); $done();"#,
            None,
        );
        let (outcome, _) = run_with_runner(executor, timeout_tostring, Duration::from_millis(80));
        assert_eq!(outcome, Outcome::Timeout);

        // OOM during toJSON() must propagate as OutOfMemory (never swallowed).
        let small_mem = Arc::new(make_executor(dir.path(), 4 * 1024 * 1024));
        let oom_tojson = make_event_job(
            "console_oom_tojson",
            r#"console.log({ toJSON() { new Uint8Array(16 * 1024 * 1024); } }); $done();"#,
            None,
        );
        let (outcome, _) = run_with_runner(small_mem, oom_tojson, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::OutOfMemory);
    }

    #[test]
    fn console_error_with_throwing_or_looping_message_getter() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        // 1. Thrown Error whose `message` getter throws must not leak a pending JS exception.
        let throwing_getter_job = make_event_job(
            "console_throwing_msg_getter",
            r#"
                const evil = new Error("initial");
                Object.defineProperty(evil, "message", {
                    get() { throw new Error("nested-getter-boom"); }
                });
                console.log({ toJSON() { throw evil; } });
                const stillRunning = 1 + 1;
                console.log("after-getter", stillRunning);
                $done();
            "#,
            None,
        );
        let (outcome, _) = run_with_runner(
            Arc::clone(&executor),
            throwing_getter_job,
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Done);
        let log_text =
            std::fs::read_to_string(script_log_file(dir.path(), "console_throwing_msg_getter"))
                .unwrap();
        let lines: Vec<&str> = log_text.lines().collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].ends_with("] [object Object]"), "{lines:?}");
        assert!(lines[1].ends_with("] after-getter 2"), "{lines:?}");

        // 2. Thrown Error whose `message` getter loops must propagate Timeout (never swallowed).
        let looping_getter_job = make_event_job(
            "console_looping_msg_getter",
            r#"
                const evil = new Error("initial");
                Object.defineProperty(evil, "message", {
                    get() { while (true) {} }
                });
                console.log({ toJSON() { throw evil; } });
                $done();
            "#,
            None,
        );
        let (outcome, _) = run_with_runner(
            Arc::clone(&executor),
            looping_getter_job,
            Duration::from_millis(80),
        );
        assert_eq!(outcome, Outcome::Timeout);

        // 3. Thrown Error whose `message` getter hits OOM must propagate OutOfMemory.
        let small_mem = Arc::new(make_executor(dir.path(), 4 * 1024 * 1024));
        let oom_getter_job = make_event_job(
            "console_oom_msg_getter",
            r#"
                const evil = new Error("initial");
                Object.defineProperty(evil, "message", {
                    get() { new Uint8Array(16 * 1024 * 1024); return "never"; }
                });
                console.log({ toJSON() { throw evil; } });
                $done();
            "#,
            None,
        );
        let (outcome, _) = run_with_runner(
            Arc::clone(&small_mem),
            oom_getter_job,
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::OutOfMemory);

        // 4. Depth-2 nested `evil1 -> evil2 -> OOM` must propagate OutOfMemory.
        let depth2_oom_job = make_event_job(
            "console_depth2_oom_msg_getter",
            r#"
                const evil2 = new Error("inner");
                Object.defineProperty(evil2, "message", {
                    get() { new Uint8Array(16 * 1024 * 1024); return "never"; }
                });
                const evil1 = new Error("outer");
                Object.defineProperty(evil1, "message", {
                    get() { throw evil2; }
                });
                console.log({ toJSON() { throw evil1; } });
                $done();
            "#,
            None,
        );
        let (outcome, _) = run_with_runner(small_mem, depth2_oom_job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::OutOfMemory);

        // 5. Depth-2 nested `evil1 -> evil2 -> loop` must propagate Timeout.
        let depth2_timeout_job = make_event_job(
            "console_depth2_loop_msg_getter",
            r#"
                const evil2 = new Error("inner");
                Object.defineProperty(evil2, "message", {
                    get() { while (true) {} }
                });
                const evil1 = new Error("outer");
                Object.defineProperty(evil1, "message", {
                    get() { throw evil2; }
                });
                console.log({ toJSON() { throw evil1; } });
                $done();
            "#,
            None,
        );
        let (outcome, _) = run_with_runner(
            Arc::clone(&executor),
            depth2_timeout_job,
            Duration::from_millis(80),
        );
        assert_eq!(outcome, Outcome::Timeout);

        // 6. Self-throwing `Error` whose `message` getter re-throws itself must not
        // spin or leak a pending exception.
        let self_throw_job = make_event_job(
            "console_self_throw_msg_getter",
            r#"
                const selfThrow = new Error("cycle");
                Object.defineProperty(selfThrow, "message", {
                    get() { throw selfThrow; }
                });
                console.log({ toJSON() { throw selfThrow; } });
                console.log("after-self-throw");
                $done();
            "#,
            None,
        );
        let (outcome, elapsed) = run_with_runner(executor, self_throw_job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
        assert!(
            elapsed < Duration::from_secs(2),
            "self-throwing message getter spun too long: {elapsed:?}"
        );
        let self_log =
            std::fs::read_to_string(script_log_file(dir.path(), "console_self_throw_msg_getter"))
                .unwrap();
        let self_lines: Vec<&str> = self_log.lines().collect();
        assert_eq!(self_lines.len(), 2, "{self_lines:?}");
        assert!(
            self_lines[0].ends_with("] [object Object]"),
            "{self_lines:?}"
        );
        assert!(
            self_lines[1].ends_with("] after-self-throw"),
            "{self_lines:?}"
        );
    }

    #[test]
    fn set_timeout_and_clear_timeout_boundary_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        let code = r#"
            function assertThrowsType(fn, label) {
                let caught = null;
                try { fn(); } catch (e) { caught = e; }
                if (!(caught instanceof TypeError)) {
                    throw new Error(label + " expected TypeError, got " + caught);
                }
            }
            assertThrowsType(() => setTimeout("1+1", 0), "string cb");
            assertThrowsType(() => setTimeout(null, 0), "null cb");
            assertThrowsType(() => setTimeout(), "missing cb");

            let rangeErr = null;
            try { setTimeout(() => {}, 86400001); } catch (e) { rangeErr = e; }
            if (!(rangeErr instanceof RangeError)) {
                throw new Error("86400001 expected RangeError, got " + rangeErr);
            }

            const maxId = setTimeout(() => {
                throw new Error("cleared 86400000ms timer should not fire");
            }, 86400000);
            if (typeof maxId !== "number" || !Number.isInteger(maxId) || maxId <= 0) {
                throw new Error("invalid max timer id: " + String(maxId));
            }
            clearTimeout(maxId);

            clearTimeout(undefined);
            clearTimeout(-1);
            clearTimeout(999999);
            clearTimeout("1");
            clearTimeout(1.5);
            clearTimeout(NaN);

            let zeroFired = 0;
            const zeroDelays = [NaN, -5, Infinity, -Infinity, undefined];
            for (const d of zeroDelays) {
                setTimeout(() => {
                    zeroFired++;
                    if (zeroFired === zeroDelays.length) {
                        const ids = [];
                        for (let i = 0; i < 64; i++) {
                            ids.push(setTimeout(() => {}, 60000));
                        }
                        let err65 = null;
                        try {
                            setTimeout(() => {}, 0);
                        } catch (e) {
                            err65 = e;
                        }
                        for (const id of ids) {
                            clearTimeout(id);
                        }
                        if (!(err65 instanceof Error) || (err65 instanceof TypeError) || (err65 instanceof RangeError)) {
                            throw new Error("65th timer expected plain Error, got " + err65);
                        }
                        $done();
                    }
                }, d);
            }
        "#;
        let job = make_event_job("timer_boundaries", code, None);
        let (outcome, elapsed) = run_with_runner(executor, job, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
        assert!(
            elapsed < Duration::from_secs(2),
            "boundary timers took too long: {elapsed:?}"
        );
    }

    #[test]
    fn persistent_store_bindings_enforce_key_and_value_rules() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        // 1. Keyed read/write/delete, invalid values, and invalid keys.
        let keyed_code = r#"
            if ($persistentStore.read("missing") !== null) {
                throw new Error("missing read must be null");
            }
            if ($persistentStore.write("first", "k1") !== true) {
                throw new Error("write string must succeed");
            }
            if ($persistentStore.read("k1") !== "first") {
                throw new Error("read back mismatch");
            }

            const badValues = [123, { a: 1 }, true, false, undefined, Symbol("s"), BigInt(7)];
            for (const v of badValues) {
                if ($persistentStore.write(v, "k1") !== false) {
                    throw new Error("non-string write must return false");
                }
            }
            if ($persistentStore.write() !== false) {
                throw new Error("missing value write must return false");
            }
            if ($persistentStore.read("k1") !== "first") {
                throw new Error("bad writes must not overwrite existing value");
            }

            if ($persistentStore.write(null, "k1") !== true) {
                throw new Error("delete via null must succeed");
            }
            if ($persistentStore.read("k1") !== null) {
                throw new Error("deleted item must read as null");
            }

            const badKeys = ["", "a/b", "a\\b", "a\0b", ".", "..", 123, true, {}, Symbol("k")];
            for (const k of badKeys) {
                if ($persistentStore.write("x", k) !== false) {
                    throw new Error("invalid key write must return false: " + String(k));
                }
                if ($persistentStore.write(null, k) !== false) {
                    throw new Error("invalid key delete must return false: " + String(k));
                }
                if ($persistentStore.read(k) !== null) {
                    throw new Error("invalid key read must return null: " + String(k));
                }
            }
            $done();
        "#;
        let (outcome, _) = run_with_runner(
            Arc::clone(&executor),
            make_event_job("store_keyed", keyed_code, None),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Done);

        // 2. Omitted / undefined / null key shares identity by local script-path (trimmed).
        let local_writer = ScriptJob {
            script: make_script(
                "local_a",
                ScriptKind::Event(Some(EventName::EngineStarted)),
                ScriptSource::Local {
                    written: "shared/helper.js".to_string(),
                    path: dir.path().join("a/shared/helper.js"),
                },
                None,
            ),
            text: Some(Arc::from(
                r#"
                if (!$persistentStore.write("local-val")) throw new Error("local write");
                if ($persistentStore.read() !== "local-val") throw new Error("local read omitted");
                if ($persistentStore.read(undefined) !== "local-val") throw new Error("local read undefined");
                if ($persistentStore.read(null) !== "local-val") throw new Error("local read null");
                $done();
                "#,
            )),
            input: Input::Event {
                name: "engine-started".to_string(),
            },
            report: Arc::new(Report::default()),
        };
        assert_eq!(
            run_with_runner(Arc::clone(&executor), local_writer, Duration::from_secs(5)).0,
            Outcome::Done
        );

        let local_reader = ScriptJob {
            script: make_script(
                "local_b",
                ScriptKind::Event(Some(EventName::EngineStarted)),
                ScriptSource::Local {
                    written: " shared/helper.js ".to_string(),
                    path: dir.path().join("b/other.js"),
                },
                None,
            ),
            text: Some(Arc::from(
                r#"
                if ($persistentStore.read() !== "local-val") throw new Error("shared local read");
                if (!$persistentStore.write("local-val-2", undefined)) throw new Error("shared local overwrite");
                if ($persistentStore.read(null) !== "local-val-2") throw new Error("shared local read null");
                $done();
                "#,
            )),
            input: Input::Event {
                name: "engine-started".to_string(),
            },
            report: Arc::new(Report::default()),
        };
        assert_eq!(
            run_with_runner(Arc::clone(&executor), local_reader, Duration::from_secs(5)).0,
            Outcome::Done
        );

        // 3. Omitted key shares identity by remote script-path URL.
        let remote_url = Url::parse("https://example.com/shared.js?token=S3CR3T").unwrap();
        let remote_writer = ScriptJob {
            script: make_script(
                "remote_a",
                ScriptKind::Event(Some(EventName::EngineStarted)),
                ScriptSource::Remote {
                    url: remote_url.clone(),
                    update_interval: 86400,
                },
                None,
            ),
            text: Some(Arc::from(
                r#"
                if (!$persistentStore.write("remote-val", null)) throw new Error("remote write null key");
                $done();
                "#,
            )),
            input: Input::Event {
                name: "engine-started".to_string(),
            },
            report: Arc::new(Report::default()),
        };
        assert_eq!(
            run_with_runner(Arc::clone(&executor), remote_writer, Duration::from_secs(5)).0,
            Outcome::Done
        );

        let remote_reader = ScriptJob {
            script: make_script(
                "remote_b",
                ScriptKind::Event(Some(EventName::EngineStarted)),
                ScriptSource::Remote {
                    url: remote_url,
                    update_interval: 86400,
                },
                None,
            ),
            text: Some(Arc::from(
                r#"
                if ($persistentStore.read() !== "remote-val") throw new Error("shared remote read");
                if ($persistentStore.read(undefined) !== "remote-val") throw new Error("shared remote read undefined");
                $done();
                "#,
            )),
            input: Input::Event {
                name: "engine-started".to_string(),
            },
            report: Arc::new(Report::default()),
        };
        assert_eq!(
            run_with_runner(executor, remote_reader, Duration::from_secs(5)).0,
            Outcome::Done
        );
    }

    #[test]
    fn cron_and_event_inputs_are_bound_by_input_kind() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        let cron_spec = rurge_config::cron::parse("*/5 * * * *").unwrap();
        let cron_job = ScriptJob {
            script: make_script(
                "input_cron",
                ScriptKind::Cron(cron_spec),
                ScriptSource::Local {
                    written: "input_cron.js".to_string(),
                    path: PathBuf::from("input_cron.js"),
                },
                None,
            ),
            text: Some(Arc::from(
                r#"
                if ($cronexp !== "*/5 * * * *") {
                    throw new Error("unexpected $cronexp: " + String($cronexp));
                }
                if (typeof $event !== "undefined") {
                    throw new Error("expected $event to be undefined on cron");
                }
                $done();
                "#,
            )),
            input: Input::Cron {
                cronexp: "*/5 * * * *".to_string(),
            },
            report: Arc::new(Report::default()),
        };
        assert_eq!(
            run_with_runner(Arc::clone(&executor), cron_job, Duration::from_secs(5)).0,
            Outcome::Done
        );

        let event_job = ScriptJob {
            script: make_script(
                "input_event",
                ScriptKind::Event(Some(EventName::NetworkChanged)),
                ScriptSource::Local {
                    written: "input_event.js".to_string(),
                    path: PathBuf::from("input_event.js"),
                },
                None,
            ),
            text: Some(Arc::from(
                r#"
                if (typeof $event !== "object" || $event === null) {
                    throw new Error("$event must be an object");
                }
                if ($event.name !== "network-changed") {
                    throw new Error("unexpected $event.name: " + String($event.name));
                }
                if (typeof $event.data !== "object" || $event.data === null || Array.isArray($event.data) || Object.keys($event.data).length !== 0) {
                    throw new Error("unexpected $event.data: " + JSON.stringify($event.data));
                }
                if (typeof $cronexp !== "undefined") {
                    throw new Error("expected $cronexp to be undefined on event");
                }
                $done();
                "#,
            )),
            input: Input::Event {
                name: "network-changed".to_string(),
            },
            report: Arc::new(Report::default()),
        };
        assert_eq!(
            run_with_runner(executor, event_job, Duration::from_secs(5)).0,
            Outcome::Done
        );
    }
}
