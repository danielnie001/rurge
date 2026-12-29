//! JavaScript executor (`QuickJs`), timer table, and event loop (phase 5 M2
//! design 11.2).

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ring::rand::{SecureRandom, SystemRandom};
use rquickjs::atom::PredefinedAtom;
use rquickjs::context::EvalOptions;
use rquickjs::function::Args;
use rquickjs::{
    Coerced, Context, Ctx, Function, Persistent, Runtime, String as JsString, Value as JsValue,
};
use rurge_config::script::{Script, ScriptSource};

use crate::bindings::{Bridge, HostFactory};
use crate::convert::PersistentHelpers;
use crate::logs::{Logs, truncate_record};
use crate::runner::{Executor, Outcome, RunControl};
use crate::store::Store;
use crate::value::Value;

/// QuickJS stack size limit per run (1 MiB, design 11.2).
pub const JS_STACK_LIMIT: usize = 1024 * 1024;

/// Maximum number of concurrent pending timers per script run (design 11.3).
pub const MAX_TIMERS: usize = 64;

/// Maximum `setTimeout` delay in milliseconds (24 hours, design 11.3).
pub const MAX_TIMER_DELAY_MS: f64 = 86_400_000.0;

/// Maximum number of `console.log` lines retained per run in [`Report::log`]
/// for `debug = true` HTTP scripts (`phase 5 M3 design 9.5, 10.2`).
pub const REPORT_LOG_LINES: usize = 16;

/// Host environment exposed to scripts as `$environment` (design 11.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environment {
    pub system: String,
    pub surge_version: String,
    pub surge_build: String,
    pub language: String,
    pub device_model: String,
}

/// Trigger input for a script run (`phase 5 M2 design 11.4`, `phase 5 M3 design 10.2`).
///
/// Hand-written [`fmt::Debug`] relies on [`Value`]'s redaction for structured
/// inputs and prints only the byte length of `Dns::domain` (`phase 5 M3 design 12`).
#[derive(Clone, PartialEq)]
pub enum Input {
    /// Manual evaluation keeps the normal type-specific input.
    HttpApi(Box<Input>),
    Generic,
    Panel {
        name: String,
        automatic: bool,
    },
    Cron {
        cronexp: String,
    },
    Event {
        name: String,
    },
    Notification {
        data: bytes::Bytes,
    },
    Rule {
        request: Value,
    },
    Dns {
        domain: String,
    },
    HttpRequest {
        request: Value,
    },
    HttpResponse {
        request: Value,
        response: Value,
    },
}

impl fmt::Debug for Input {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct ByteLen(usize);

        impl fmt::Debug for ByteLen {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{} bytes", self.0)
            }
        }

        match self {
            Input::HttpApi(_) => f.write_str("HttpApi"),
            Input::Generic => f.write_str("Generic"),
            Input::Panel { .. } => f.write_str("Panel"),
            Input::Cron { cronexp } => f.debug_struct("Cron").field("cronexp", cronexp).finish(),
            Input::Event { name } => f.debug_struct("Event").field("name", name).finish(),
            Input::Notification { data } => f
                .debug_tuple("Notification")
                .field(&ByteLen(data.len()))
                .finish(),
            Input::Rule { request } => f.debug_struct("Rule").field("request", request).finish(),
            Input::Dns { domain } => f
                .debug_struct("Dns")
                .field("domain", &ByteLen(domain.len()))
                .finish(),
            Input::HttpRequest { request } => f
                .debug_struct("HttpRequest")
                .field("request", request)
                .finish(),
            Input::HttpResponse { request, response } => f
                .debug_struct("HttpResponse")
                .field("request", request)
                .field("response", response)
                .finish(),
        }
    }
}

/// Bounded `console.log` buffer captured for `debug = true` HTTP scripts
/// (`phase 5 M3 design 9.5, 10.2`).
///
/// Hand-written [`fmt::Debug`] prints only line and dropped counts, never log
/// contents (`phase 5 M3 design 12`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Lines {
    pub lines: Vec<String>,
    pub dropped: usize,
}

impl Lines {
    /// Records `line`, truncating at [`crate::logs::RECORD_MAX`] on a UTF-8
    /// character boundary, or counts it as dropped once [`REPORT_LOG_LINES`]
    /// lines have been stored.
    pub fn push(&mut self, line: &str) {
        if self.lines.len() < REPORT_LOG_LINES {
            self.lines.push(truncate_record(line).into_owned());
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    /// Drains the stored lines and dropped count, leaving this buffer empty.
    pub fn take(&mut self) -> (Vec<String>, usize) {
        let lines = std::mem::take(&mut self.lines);
        let dropped = std::mem::take(&mut self.dropped);
        (lines, dropped)
    }
}

impl fmt::Debug for Lines {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lines")
            .field("lines", &self.lines.len())
            .field("dropped", &self.dropped)
            .finish()
    }
}

/// Result and bounded `debug` log returned from one script execution
/// (`phase 5 M3 design 10.2`).
///
/// Hand-written [`fmt::Debug`] never prints sensitive `result` contents or log
/// lines (`phase 5 M3 design 12`).
#[derive(Default)]
pub struct Report {
    pub result: Mutex<Option<Result<Value, String>>>,
    pub log: Mutex<Lines>,
}

impl fmt::Debug for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct OkValue<'a>(&'a Value);

        impl fmt::Debug for OkValue<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple("Ok").field(self.0).finish()
            }
        }

        struct ResultSummary<'a>(&'a Mutex<Option<Result<Value, String>>>);

        impl fmt::Debug for ResultSummary<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                let guard = match self.0.try_lock() {
                    Ok(guard) => guard,
                    Err(TryLockError::Poisoned(err)) => err.into_inner(),
                    Err(TryLockError::WouldBlock) => return f.write_str("<locked>"),
                };
                match &*guard {
                    None => f.write_str("None"),
                    Some(Ok(val)) => f.debug_tuple("Some").field(&OkValue(val)).finish(),
                    Some(Err(err)) => write!(f, "Some(Err({} bytes))", err.len()),
                }
            }
        }

        struct LogSummary<'a>(&'a Mutex<Lines>);

        impl fmt::Debug for LogSummary<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                let guard = match self.0.try_lock() {
                    Ok(guard) => guard,
                    Err(TryLockError::Poisoned(err)) => err.into_inner(),
                    Err(TryLockError::WouldBlock) => return f.write_str("<locked>"),
                };
                fmt::Debug::fmt(&*guard, f)
            }
        }

        f.debug_struct("Report")
            .field("result", &ResultSummary(&self.result))
            .field("log", &LogSummary(&self.log))
            .finish()
    }
}

/// One script execution job handed to [`QuickJs`] (`phase 5 M2 design 11.2`,
/// `phase 5 M3 design 10.2`).
///
/// Hand-written [`fmt::Debug`] logs only the byte length of `text` (or `None`),
/// never script source contents, and relies on [`Script`], [`Input`], and
/// [`Report`]'s own redaction.
#[derive(Clone)]
pub struct ScriptJob {
    pub script: Arc<Script>,
    pub text: Option<Arc<str>>,
    pub input: Input,
    pub report: Arc<Report>,
}

impl fmt::Debug for ScriptJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct TextSummary<'a>(Option<&'a Arc<str>>);

        impl fmt::Debug for TextSummary<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self.0 {
                    Some(text) => write!(f, "Some({} bytes)", text.len()),
                    None => f.write_str("None"),
                }
            }
        }

        f.debug_struct("ScriptJob")
            .field("script", &self.script)
            .field("text", &TextSummary(self.text.as_ref()))
            .field("input", &self.input)
            .field("report", &self.report)
            .finish()
    }
}

/// One scheduled `setTimeout` entry held across ticks.
pub(crate) struct TimerEntry {
    pub(crate) id: u64,
    pub(crate) fire_at: Instant,
    pub(crate) func: Persistent<Function<'static>>,
    pub(crate) args: Vec<Persistent<JsValue<'static>>>,
}

/// Per-run table of active `setTimeout` timers (at most [`MAX_TIMERS`]).
#[derive(Default)]
pub(crate) struct TimerTable {
    next_id: u64,
    entries: Vec<TimerEntry>,
}

impl TimerTable {
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn insert(
        &mut self,
        fire_at: Instant,
        func: Persistent<Function<'static>>,
        args: Vec<Persistent<JsValue<'static>>>,
    ) -> Option<u64> {
        if self.entries.len() >= MAX_TIMERS {
            return None;
        }
        self.next_id += 1;
        let id = self.next_id;
        self.entries.push(TimerEntry {
            id,
            fire_at,
            func,
            args,
        });
        Some(id)
    }

    pub(crate) fn remove(&mut self, id: u64) {
        if let Some(idx) = self.entries.iter().position(|entry| entry.id == id) {
            self.entries.swap_remove(idx);
        }
    }

    fn pop_due(&mut self, now: Instant) -> Option<TimerEntry> {
        let idx = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.fire_at <= now)
            .min_by_key(|(_, entry)| (entry.fire_at, entry.id))
            .map(|(i, _)| i)?;
        Some(self.entries.swap_remove(idx))
    }

    fn next_fire_at(&self) -> Option<Instant> {
        self.entries.iter().map(|entry| entry.fire_at).min()
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Per-run state shared with JS bindings (`globals`).
#[derive(Clone)]
pub(crate) struct RunState {
    pub(crate) bridge: Option<Rc<Bridge>>,
    pub(crate) done: Arc<AtomicBool>,
    pub(crate) done_entered: Rc<Cell<bool>>,
    pub(crate) report: Arc<Report>,
    pub(crate) timers: Rc<RefCell<TimerTable>>,
    pub(crate) helpers: Rc<RefCell<Option<PersistentHelpers>>>,
    pub(crate) session_id: String,
    pub(crate) start_time_secs: f64,
    pub(crate) script: Arc<Script>,
    pub(crate) store: Arc<Store>,
    pub(crate) logs: Arc<Logs>,
    pub(crate) env: Environment,
    pub(crate) input: Input,
    deadline: Instant,
    closing: Arc<AtomicBool>,
}

impl RunState {
    pub(crate) fn interrupted(&self) -> bool {
        self.done.load(Ordering::Relaxed)
            || self.closing.load(Ordering::Relaxed)
            || Instant::now() >= self.deadline
    }
}

/// Ensures every `Persistent` handle inside `TimerTable` and
/// `PersistentHelpers` is dropped before `Context` and `Runtime` are torn
/// down, even on panic unwind.
struct RunCleanup<'a> {
    bridge: Option<&'a Bridge>,
    timers: &'a Rc<RefCell<TimerTable>>,
    helpers: &'a Rc<RefCell<Option<PersistentHelpers>>>,
}

impl Drop for RunCleanup<'_> {
    fn drop(&mut self) {
        if let Some(bridge) = self.bridge {
            bridge.clear();
        }
        if let Ok(mut timers) = self.timers.try_borrow_mut() {
            timers.clear();
        }
        if let Ok(mut helpers) = self.helpers.try_borrow_mut() {
            *helpers = None;
        }
    }
}

/// Returns `true` when `val` is QuickJS's out-of-memory error without
/// allocating new JS strings inside an OOM context.
pub(crate) fn is_oom_value(val: &JsValue<'_>) -> bool {
    val.as_exception().and_then(|ex| ex.message()).as_deref() == Some("out of memory")
}

/// Formats a thrown JS value (Error with stack, or coerced non-Error value) for
/// the script's own log file.
pub(crate) fn format_js_exception(ctx: &Ctx<'_>, val: JsValue<'_>) -> String {
    if let Some(ex) = val.as_exception() {
        let name = ex
            .as_object()
            .get::<_, Option<Coerced<JsString<'_>>>>(PredefinedAtom::Name)
            .ok()
            .flatten()
            .and_then(|s| s.0.to_string().ok())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Error".to_string());
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        let message = ex.message().unwrap_or_default();
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        let stack = ex.stack().unwrap_or_default();
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        let header = if message.is_empty() {
            name
        } else {
            format!("{name}: {message}")
        };
        let stack = stack.trim_end();
        if stack.is_empty() {
            header
        } else {
            format!("{header}\n{stack}")
        }
    } else if val.is_null() {
        "null".to_string()
    } else if val.is_undefined() {
        "undefined".to_string()
    } else if let Some(s) = val.as_string() {
        s.to_string()
            .unwrap_or_else(|_| "[unprintable]".to_string())
    } else {
        let coerced = val
            .get::<Coerced<JsString<'_>>>()
            .and_then(|s| s.0.to_string());
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        coerced.unwrap_or_else(|_| "[unprintable]".to_string())
    }
}

/// Embedded QuickJS-NG [`Executor`] for [`ScriptJob`].
pub struct QuickJs {
    host: Option<HostFactory>,
    store: Arc<Store>,
    logs: Arc<Logs>,
    env: Environment,
    memory_limit: usize,
    rng: SystemRandom,
}

impl QuickJs {
    pub fn new(
        store: Arc<Store>,
        logs: Arc<Logs>,
        env: Environment,
        memory_limit: usize,
    ) -> QuickJs {
        QuickJs {
            host: None,
            store,
            logs,
            env,
            memory_limit,
            rng: SystemRandom::new(),
        }
    }

    /// Resolve the host for each run. The executor may itself be owned by
    /// the engine, so the factory should only keep a weak engine reference.
    pub fn with_host(
        mut self,
        factory: impl Fn() -> Option<Arc<dyn crate::host::ScriptHost>> + Send + Sync + 'static,
    ) -> Self {
        self.host = Some(HostFactory::new(factory));
        self
    }
}

impl Executor<ScriptJob> for QuickJs {
    fn run(&self, job: &ScriptJob, ctl: &RunControl) -> Outcome {
        let Some(text) = resolve_script_text(job) else {
            return Outcome::Missing;
        };
        if ctl.cancelled() {
            return Outcome::Cancelled;
        }
        if Instant::now() >= ctl.deadline() {
            return Outcome::Timeout;
        }

        let session_id = next_session_id(&self.rng);
        let start_time_secs = current_unix_secs();

        let rt = match Runtime::new() {
            Ok(rt) => rt,
            Err(rquickjs::Error::Allocation) => return Outcome::OutOfMemory,
            Err(err) => {
                self.logs
                    .write(&job.script.name, &session_id, &err.to_string());
                return Outcome::Exception;
            }
        };
        rt.set_memory_limit(self.memory_limit);
        rt.set_max_stack_size(JS_STACK_LIMIT);

        let done = Arc::new(AtomicBool::new(false));
        {
            let done = Arc::clone(&done);
            let closing = ctl.closing_flag();
            let deadline = ctl.deadline();
            rt.set_interrupt_handler(Some(Box::new(move || {
                done.load(Ordering::Relaxed)
                    || closing.load(Ordering::Relaxed)
                    || Instant::now() >= deadline
            })));
        }
        {
            let logs = Arc::clone(&self.logs);
            let script_name = job.script.name.clone();
            let session = session_id.clone();
            rt.set_host_promise_rejection_tracker(Some(Box::new(
                move |ctx, _promise, reason, is_handled| {
                    if !is_handled {
                        let formatted = format_js_exception(&ctx, reason);
                        logs.write(&script_name, &session, &formatted);
                    }
                },
            )));
        }

        let ctx = match Context::full(&rt) {
            Ok(ctx) => ctx,
            Err(err) => {
                if ctl.cancelled() {
                    return Outcome::Cancelled;
                }
                if Instant::now() >= ctl.deadline() {
                    return Outcome::Timeout;
                }
                if matches!(err, rquickjs::Error::Allocation) {
                    return Outcome::OutOfMemory;
                }
                self.logs
                    .write(&job.script.name, &session_id, &err.to_string());
                return Outcome::Exception;
            }
        };

        let state = RunState {
            bridge: self
                .host
                .as_ref()
                .and_then(|factory| factory.start(ctl, &job.script, &session_id, &done)),
            done,
            done_entered: Rc::new(Cell::new(false)),
            report: Arc::clone(&job.report),
            timers: Rc::new(RefCell::new(TimerTable::default())),
            helpers: Rc::new(RefCell::new(None)),
            session_id,
            start_time_secs,
            script: Arc::clone(&job.script),
            store: Arc::clone(&self.store),
            logs: Arc::clone(&self.logs),
            env: self.env.clone(),
            input: job.input.clone(),
            deadline: ctl.deadline(),
            closing: ctl.closing_flag(),
        };
        let _cleanup = RunCleanup {
            bridge: state.bridge.as_deref(),
            timers: &state.timers,
            helpers: &state.helpers,
        };

        let outcome = run_event_loop(&rt, &ctx, &state, ctl, text.as_ref());
        // Drop all `Persistent` handles inside `ctx.with` before `Context` and `Runtime` drop.
        ctx.with(|_| {
            if let Some(bridge) = &state.bridge {
                bridge.clear();
            }
            state.timers.borrow_mut().clear();
            *state.helpers.borrow_mut() = None;
        });
        outcome
    }
}

fn resolve_script_text(job: &ScriptJob) -> Option<Arc<str>> {
    if job.script.debug
        && let ScriptSource::Local { path, .. } = &job.script.source
    {
        return rurge_config::script::read_local(path)
            .ok()
            .map(|text| Arc::clone(text.as_arc()));
    }
    job.text.as_ref().map(Arc::clone)
}

fn next_session_id(rng: &SystemRandom) -> String {
    let mut bytes = [0u8; 4];
    if rng.fill(&mut bytes).is_err() {
        return "00000000".to_string();
    }
    format!(
        "{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3]
    )
}

fn current_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn run_event_loop(
    rt: &Runtime,
    ctx: &Context,
    state: &RunState,
    ctl: &RunControl,
    source: &str,
) -> Outcome {
    let eval_outcome = ctx.with(|ctx| {
        if let Err(err) = crate::globals::install(&ctx, state) {
            return Some(classify_error(&ctx, err, state, ctl));
        }
        let mut opts = EvalOptions::default();
        opts.global = true;
        opts.strict = false;
        opts.promise = false;
        opts.filename = Some(state.script.name.replace('\0', ""));
        if let Err(err) = ctx.eval_with_options::<(), _>(source.as_bytes(), opts) {
            return Some(classify_error(&ctx, err, state, ctl));
        }
        None
    });
    if let Some(outcome) = eval_outcome {
        return outcome;
    }

    let mut prefer_timer = false;
    loop {
        if state.done.load(Ordering::Relaxed) {
            return Outcome::Done;
        }
        while rt.is_job_pending() && !ctl.interrupted() {
            match rt.execute_pending_job() {
                Ok(true) => {}
                Ok(false) => break,
                Err(job_err) => {
                    return job_err.0.with(|job_ctx| {
                        classify_error(&job_ctx, rquickjs::Error::Exception, state, ctl)
                    });
                }
            }
            if state.done.load(Ordering::Relaxed) {
                return Outcome::Done;
            }
        }
        if state.done.load(Ordering::Relaxed) {
            return Outcome::Done;
        }
        if ctl.cancelled() {
            return Outcome::Cancelled;
        }
        if Instant::now() >= ctl.deadline() {
            return Outcome::Timeout;
        }

        // Alternate when both are ready. A zero-delay timer can reschedule
        // itself forever, and a host callback can start another request.
        let next_fire = state.timers.borrow().next_fire_at();
        if let Some(bridge) = &state.bridge
            && bridge.pending()
            && !(prefer_timer && next_fire.is_some_and(|at| at <= Instant::now()))
        {
            if let Some(reply) = bridge.receive(next_fire.unwrap_or(ctl.deadline())) {
                let outcome = ctx.with(|ctx| {
                    bridge
                        .deliver(&ctx, reply)
                        .err()
                        .map(|err| classify_error(&ctx, err, state, ctl))
                });
                if let Some(outcome) = outcome {
                    return outcome;
                }
                prefer_timer = true;
                continue;
            }
            if ctl.interrupted() {
                continue;
            }
        }
        prefer_timer = false;
        // Pop at most one due timer at a time so its slot is freed before its
        // callback runs and any timer cleared by an earlier callback is skipped.
        let due = state.timers.borrow_mut().pop_due(Instant::now());
        if let Some(timer) = due {
            let timer_outcome = ctx.with(|ctx| {
                let res = invoke_timer(&ctx, timer);
                match res {
                    Ok(()) => None,
                    Err(err) => Some(classify_error(&ctx, err, state, ctl)),
                }
            });
            if let Some(outcome) = timer_outcome {
                return outcome;
            }
            continue;
        }

        let Some(next_fire) = next_fire else {
            return Outcome::NoDone;
        };
        ctl.wait(next_fire);
        if ctl.cancelled() {
            return Outcome::Cancelled;
        }
        if Instant::now() >= ctl.deadline() {
            return Outcome::Timeout;
        }
    }
}

fn invoke_timer(ctx: &Ctx<'_>, timer: TimerEntry) -> rquickjs::Result<()> {
    let mut call_args = Args::new(ctx.clone(), timer.args.len());
    for arg in timer.args {
        let val = arg.restore(ctx)?;
        call_args.push_arg(val)?;
    }
    let func = timer.func.restore(ctx)?;
    func.call_arg::<()>(call_args)
}

fn classify_error(
    ctx: &Ctx<'_>,
    err: rquickjs::Error,
    state: &RunState,
    ctl: &RunControl,
) -> Outcome {
    if state.done.load(Ordering::Relaxed) {
        return Outcome::Done;
    }
    if ctl.cancelled() {
        return Outcome::Cancelled;
    }
    if Instant::now() >= ctl.deadline() {
        return Outcome::Timeout;
    }
    if matches!(err, rquickjs::Error::Allocation) {
        return Outcome::OutOfMemory;
    }
    if matches!(err, rquickjs::Error::Exception) {
        let caught = ctx.catch();
        if is_oom_value(&caught) {
            return Outcome::OutOfMemory;
        }
        let formatted = format_js_exception(ctx, caught);
        state
            .logs
            .write(&state.script.name, &state.session_id, &formatted);
        return Outcome::Exception;
    }
    state
        .logs
        .write(&state.script.name, &state.session_id, &err.to_string());
    Outcome::Exception
}

#[cfg(test)]
mod tests {
    mod m5;

    use std::num::NonZeroUsize;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use rquickjs::{Context, Runtime, context::EvalOptions};
    use rurge_config::reach::Reach;
    use rurge_config::script::{EventName, SCRIPT_MAX, ScriptKind, ScriptSource};
    use rurge_config::span::Span;
    use rurge_config::spec::Secret;
    use url::Url;

    use super::*;
    use crate::log_capture::LogCapture;
    use crate::runner::{Runner, Submission};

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

    fn make_local_script(name: &str, path: &Path, debug: bool) -> Arc<Script> {
        Arc::new(Script {
            name: name.to_string(),
            kind: ScriptKind::Event(Some(EventName::EngineStarted)),
            source: ScriptSource::Local {
                written: path.file_name().unwrap().to_string_lossy().into_owned(),
                path: path.to_path_buf(),
            },
            timeout: Duration::from_secs(5),
            argument: None,
            debug,
            reach: Reach::Anywhere,
            span: Span::new(Arc::from(Path::new("test.conf")), 1),
        })
    }

    fn make_job(name: &str, source_text: Option<&str>) -> ScriptJob {
        ScriptJob {
            script: Arc::new(Script {
                name: name.to_string(),
                kind: ScriptKind::Event(Some(EventName::EngineStarted)),
                source: ScriptSource::Local {
                    written: format!("{name}.js"),
                    path: PathBuf::from(format!("{name}.js")),
                },
                timeout: Duration::from_secs(5),
                argument: None,
                debug: false,
                reach: Reach::Anywhere,
                span: Span::new(Arc::from(Path::new("test.conf")), 1),
            }),
            text: source_text.map(Arc::from),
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

    /// Uses `crate::files::file_name` so tests inspect the exact script log
    /// file path produced by `Logs`.
    fn script_log_file(dir: &Path, script_name: &str) -> PathBuf {
        let file = crate::files::file_name(script_name, &format!("name:{script_name}"));
        dir.join("scripts/logs").join(format!("{file}.log"))
    }

    fn until(limit: Duration, mut pred: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            if pred() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn assert_session_prefixed(line: &str) {
        let rest = line
            .strip_prefix('[')
            .expect("log line must start with '['");
        let (session, _) = rest
            .split_once("] ")
            .expect("log line must contain '] ' after sessionID");
        assert_eq!(session.len(), 8, "sessionID must be 8 hex chars: {line:?}");
        assert!(
            session
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "sessionID must be lowercase hex: {line:?}"
        );
    }

    #[test]
    fn missing_text_returns_missing_without_creating_runtime() {
        let dir = tempfile::tempdir().unwrap();
        // A 1-byte memory limit would fail Context::full if any runtime were created.
        let executor = Arc::new(make_executor(dir.path(), 1));

        let local_missing = make_job("missing_local", None);
        let (outcome, _) =
            run_with_runner(Arc::clone(&executor), local_missing, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Missing);

        let remote_missing = ScriptJob {
            script: Arc::new(Script {
                name: "missing_remote".to_string(),
                kind: ScriptKind::Cron(rurge_config::cron::parse("* * * * *").unwrap()),
                source: ScriptSource::Remote {
                    url: Url::parse("https://example.com/script.js?token=S3CR3T").unwrap(),
                    update_interval: 86400,
                },
                timeout: Duration::from_secs(5),
                argument: None,
                debug: true,
                reach: Reach::Anywhere,
                span: Span::new(Arc::from(Path::new("test.conf")), 1),
            }),
            text: None,
            input: Input::Cron {
                cronexp: "* * * * *".to_string(),
            },
            report: Arc::new(Report::default()),
        };
        let (outcome, _) = run_with_runner(executor, remote_missing, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Missing);
    }

    #[test]
    fn debug_local_script_rereads_file_and_handles_missing_variants() {
        let dir = tempfile::tempdir().unwrap();
        let script_path = dir.path().join("hot.js");
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));
        let script = make_local_script("hot", &script_path, true);
        let job = ScriptJob {
            script,
            // Deliberately stale cached text: debug=true must never fall back to it.
            text: Some(Arc::from("throw new Error('stale-cache');")),
            input: Input::Event {
                name: "engine-started".to_string(),
            },
            report: Arc::new(Report::default()),
        };
        let log_path = script_log_file(dir.path(), "hot");

        // 1. Initial file contents (including UTF-8 BOM stripped cleanly).
        std::fs::write(
            &script_path,
            b"\xEF\xBB\xBFPromise.reject(new Error('debug-v1')); $done();",
        )
        .unwrap();
        assert_eq!(
            run_with_runner(Arc::clone(&executor), job.clone(), Duration::from_secs(5)).0,
            Outcome::Done
        );
        let log_v1 = std::fs::read_to_string(&log_path).unwrap();
        assert!(log_v1.contains("debug-v1"), "{log_v1}");
        assert!(!log_v1.contains("stale-cache"), "{log_v1}");

        // 2. Modified file contents immediately take effect.
        std::fs::write(
            &script_path,
            "Promise.reject(new Error('debug-v2')); $done();",
        )
        .unwrap();
        assert_eq!(
            run_with_runner(Arc::clone(&executor), job.clone(), Duration::from_secs(5)).0,
            Outcome::Done
        );
        let log_v2 = std::fs::read_to_string(&log_path).unwrap();
        assert!(log_v2.contains("debug-v2"), "{log_v2}");

        // 3. Deleted -> Missing (no fallback to stale text).
        std::fs::remove_file(&script_path).unwrap();
        assert_eq!(
            run_with_runner(Arc::clone(&executor), job.clone(), Duration::from_secs(5)).0,
            Outcome::Missing
        );

        // 4. Replaced with a directory -> Missing.
        std::fs::create_dir(&script_path).unwrap();
        assert_eq!(
            run_with_runner(Arc::clone(&executor), job.clone(), Duration::from_secs(5)).0,
            Outcome::Missing
        );
        std::fs::remove_dir(&script_path).unwrap();

        // 5. Larger than 16 MiB -> Missing.
        {
            let oversized = vec![b'a'; (SCRIPT_MAX as usize) + 1];
            std::fs::write(&script_path, oversized).unwrap();
        }
        assert_eq!(
            run_with_runner(Arc::clone(&executor), job.clone(), Duration::from_secs(5)).0,
            Outcome::Missing
        );

        // 6. Invalid UTF-8 -> Missing.
        std::fs::write(&script_path, [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(
            run_with_runner(Arc::clone(&executor), job.clone(), Duration::from_secs(5)).0,
            Outcome::Missing
        );

        // 7. Restored valid file -> Done with latest contents.
        std::fs::write(
            &script_path,
            "Promise.reject(new Error('debug-v3')); $done();",
        )
        .unwrap();
        assert_eq!(
            run_with_runner(executor, job, Duration::from_secs(5)).0,
            Outcome::Done
        );
        let log_v3 = std::fs::read_to_string(&log_path).unwrap();
        assert!(log_v3.contains("debug-v3"), "{log_v3}");
    }

    #[test]
    fn done_stops_immediately_even_with_trailing_infinite_loop_and_try_catch() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        for (label, code) in [
            ("trailing_loop", "$done(); while (true) {}"),
            (
                "try_catch_loop",
                "try { $done(); while (true) {} } catch (e) {}",
            ),
            ("double_done", "$done(); $done(123);"),
            (
                "timer_done_loop",
                "setTimeout(() => { $done(); while (true) {} }, 5);",
            ),
        ] {
            let job = make_job(label, Some(code));
            let (outcome, elapsed) =
                run_with_runner(Arc::clone(&executor), job, Duration::from_secs(10));
            assert_eq!(outcome, Outcome::Done, "{label}");
            assert!(
                elapsed < Duration::from_secs(2),
                "{label} took too long: {elapsed:?}"
            );
        }
    }

    #[test]
    fn no_pending_work_without_done_returns_no_done_immediately() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        for (label, code) in [
            ("empty", ""),
            (
                "sync_only",
                "const a = 1 + 2; const b = [1, 2].map(x => x * 2);",
            ),
            (
                "promise_no_done",
                "Promise.resolve(1).then(v => v + 1).then(() => {});",
            ),
        ] {
            let job = make_job(label, Some(code));
            let (outcome, elapsed) =
                run_with_runner(Arc::clone(&executor), job, Duration::from_secs(10));
            assert_eq!(outcome, Outcome::NoDone, "{label}");
            assert!(
                elapsed < Duration::from_secs(2),
                "{label} waited unexpectedly: {elapsed:?}"
            );
        }
    }

    #[test]
    fn uncaught_exception_returns_exception_and_writes_message_and_stack_to_log() {
        let dir = tempfile::tempdir().unwrap();
        let executor = make_executor(dir.path(), 64 * 1024 * 1024);

        let capture = LogCapture::start();

        let top = make_job(
            "top_boom.js",
            Some("function innerBoom() { throw new Error('S3CR3T-top-boom'); }\ninnerBoom();"),
        );
        let ctl = RunControl::for_test(Duration::from_secs(5));
        assert_eq!(executor.run(&top, &ctl), Outcome::Exception);

        let timer = make_job(
            "timer_boom.js",
            Some("setTimeout(function tickBoom() { throw new Error('S3CR3T-timer-boom'); }, 5);"),
        );
        let ctl = RunControl::for_test(Duration::from_secs(5));
        assert_eq!(executor.run(&timer, &ctl), Outcome::Exception);

        let plain = make_job("plain_boom.js", Some("throw 'S3CR3T-plain-boom';"));
        let ctl = RunControl::for_test(Duration::from_secs(5));
        assert_eq!(executor.run(&plain, &ctl), Outcome::Exception);

        let syntax = make_job(
            "syntax_boom.js",
            Some("setTimeout(() => {}, 5000); function broken( {"),
        );
        let ctl = RunControl::for_test(Duration::from_secs(5));
        assert_eq!(executor.run(&syntax, &ctl), Outcome::Exception);

        let rurge_logs = capture.lines();
        assert!(
            !rurge_logs.iter().any(|l| l.contains("S3CR3T")),
            "rurge logs must never contain script exception text: {rurge_logs:?}"
        );

        let top_log = std::fs::read_to_string(script_log_file(dir.path(), "top_boom.js")).unwrap();
        let top_lines: Vec<&str> = top_log.lines().collect();
        assert_session_prefixed(top_lines[0]);
        assert!(top_log.contains("S3CR3T-top-boom"), "{top_log}");
        assert!(top_log.contains("innerBoom"), "{top_log}");
        assert!(top_log.contains("top_boom.js"), "{top_log}");

        let timer_log =
            std::fs::read_to_string(script_log_file(dir.path(), "timer_boom.js")).unwrap();
        let timer_lines: Vec<&str> = timer_log.lines().collect();
        assert_session_prefixed(timer_lines[0]);
        assert!(timer_log.contains("S3CR3T-timer-boom"), "{timer_log}");
        assert!(timer_log.contains("tickBoom"), "{timer_log}");
        assert!(timer_log.contains("timer_boom.js"), "{timer_log}");

        let plain_log =
            std::fs::read_to_string(script_log_file(dir.path(), "plain_boom.js")).unwrap();
        let plain_lines: Vec<&str> = plain_log.lines().collect();
        assert_session_prefixed(plain_lines[0]);
        assert!(plain_log.contains("S3CR3T-plain-boom"), "{plain_log}");

        let syntax_log =
            std::fs::read_to_string(script_log_file(dir.path(), "syntax_boom.js")).unwrap();
        assert_session_prefixed(syntax_log.lines().next().unwrap());
        assert!(
            syntax_log.contains("SyntaxError") && syntax_log.contains("syntax_boom.js"),
            "{syntax_log}"
        );
    }

    #[test]
    fn oom_and_stack_overflow_are_classified_correctly() {
        let dir = tempfile::tempdir().unwrap();
        let small_mem = Arc::new(make_executor(dir.path(), 4 * 1024 * 1024));

        for (label, code) in [
            ("oom_uint8", "new Uint8Array(16 * 1024 * 1024); $done();"),
            (
                "oom_strings",
                "const a = []; for (let i = 0; i < 16; i++) { a.push('x'.repeat(1024 * 1024)); } $done();",
            ),
        ] {
            let (outcome, _) = run_with_runner(
                Arc::clone(&small_mem),
                make_job(label, Some(code)),
                Duration::from_secs(5),
            );
            assert_eq!(outcome, Outcome::OutOfMemory, "{label}");
        }

        let normal_mem = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));
        let uncaught_rec = make_job(
            "uncaught_rec.js",
            Some("(function recurse() { return recurse(); })();"),
        );
        let (outcome, _) = run_with_runner(
            Arc::clone(&normal_mem),
            uncaught_rec,
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Exception);
        let rec_log =
            std::fs::read_to_string(script_log_file(dir.path(), "uncaught_rec.js")).unwrap();
        assert!(
            rec_log.contains("RangeError") && rec_log.contains("Maximum call stack size exceeded"),
            "{rec_log}"
        );

        let caught_rec = make_job(
            "caught_rec.js",
            Some(
                "try { (function recurse() { return recurse(); })(); } catch (e) { if (e.name !== 'RangeError') throw e; $done(); }",
            ),
        );
        let (outcome, _) = run_with_runner(normal_mem, caught_rec, Duration::from_secs(5));
        assert_eq!(outcome, Outcome::Done);
    }

    #[test]
    fn timeout_and_cancel_interrupt_running_and_waiting_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        // 1. Running infinite loop -> Timeout.
        let (outcome, _) = run_with_runner(
            Arc::clone(&executor),
            make_job("loop_timeout", Some("while (true) {}")),
            Duration::from_millis(80),
        );
        assert_eq!(outcome, Outcome::Timeout);

        // 2. Waiting on long timer -> Timeout.
        let (outcome, _) = run_with_runner(
            Arc::clone(&executor),
            make_job("wait_timeout", Some("setTimeout(() => $done(), 60000);")),
            Duration::from_millis(80),
        );
        assert_eq!(outcome, Outcome::Timeout);

        // 3. Runner::close cancels a currently executing infinite loop -> Cancelled.
        {
            let runner = Runner::new(
                NonZeroUsize::new(1).unwrap(),
                executor.clone() as Arc<dyn Executor<ScriptJob>>,
                Arc::new(AtomicBool::new(true)),
            )
            .unwrap();
            let log_path = script_log_file(dir.path(), "cancel_running");
            let _ = std::fs::remove_file(&log_path);
            let handle = runner.submit(Submission {
                name: Arc::from("cancel_running"),
                kind: "event",
                timeout: Duration::from_secs(60),
                job: make_job(
                    "cancel_running",
                    Some("Promise.reject(new Error('started')); while (true) {}"),
                ),
            });
            assert!(
                until(Duration::from_secs(5), || log_path.exists()),
                "running script must write startup probe before close()"
            );
            let started = Instant::now();
            runner.close(Duration::from_secs(2));
            assert!(started.elapsed() < Duration::from_secs(2));
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();
            let outcome = rt.block_on(async {
                tokio::time::timeout(Duration::from_secs(2), handle)
                    .await
                    .unwrap()
            });
            assert_eq!(outcome, Outcome::Cancelled);
        }

        // 4. Runner::close cancels a script blocked waiting on a long timer -> Cancelled.
        {
            let runner = Runner::new(
                NonZeroUsize::new(1).unwrap(),
                executor as Arc<dyn Executor<ScriptJob>>,
                Arc::new(AtomicBool::new(true)),
            )
            .unwrap();
            let log_path = script_log_file(dir.path(), "cancel_waiting");
            let _ = std::fs::remove_file(&log_path);
            let handle = runner.submit(Submission {
                name: Arc::from("cancel_waiting"),
                kind: "event",
                timeout: Duration::from_secs(60),
                job: make_job(
                    "cancel_waiting",
                    Some("Promise.reject(new Error('waiting')); setTimeout(() => $done(), 60000);"),
                ),
            });
            assert!(
                until(Duration::from_secs(5), || log_path.exists()),
                "waiting script must write startup probe before close()"
            );
            let started = Instant::now();
            runner.close(Duration::from_secs(2));
            assert!(started.elapsed() < Duration::from_secs(2));
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();
            let outcome = rt.block_on(async {
                tokio::time::timeout(Duration::from_secs(2), handle)
                    .await
                    .unwrap()
            });
            assert_eq!(outcome, Outcome::Cancelled);
        }
    }

    #[test]
    fn timers_fire_in_order_and_clear_in_same_tick_skips_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        // 1. Creation order on equal delay, same-tick clearTimeout skips id2,
        // ...args forwarding, and Promise microtasks drain after every timer.
        let order_script = r#"
            const trace = [];
            let id2;
            setTimeout((a, b, c, d, e) => {
                trace.push("t1:" + a + ":" + b + ":" + c + ":" + d + ":" + e);
                clearTimeout(id2);
                Promise.resolve().then(() => trace.push("t1-micro"));
            }, 0, "alpha", 42, true, null, "fifth");
            id2 = setTimeout(() => {
                trace.push("t2-should-not-run");
            }, 0);
            setTimeout((x) => {
                trace.push("t3:" + x);
                Promise.resolve().then(() => trace.push("t3-micro"));
            }, 0, "beta");
            setTimeout(() => {
                trace.push("t4");
                const expected = "t1:alpha:42:true:null:fifth,t1-micro,t3:beta,t3-micro,t4";
                if (trace.join(",") !== expected) {
                    throw new Error("unexpected trace: " + trace.join(","));
                }
                $done();
            }, 15);
        "#;
        let (outcome, _) = run_with_runner(
            Arc::clone(&executor),
            make_job("timer_order", Some(order_script)),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Done);

        // 2. Popping a due timer frees its slot BEFORE running its callback
        // (64th slot reusable in callback), while 65th concurrent timer throws Error.
        let limit_script = r#"
            let fired = 0;
            let threw65 = false;
            setTimeout(() => {
                fired++;
                setTimeout(() => {
                    fired++;
                    if (!threw65 || fired !== 65) {
                        throw new Error("bad limit state: threw65=" + threw65 + ", fired=" + fired);
                    }
                    $done();
                }, 20);
            }, 0);
            for (let i = 1; i < 64; i++) {
                setTimeout(() => { fired++; }, 0);
            }
            try {
                setTimeout(() => {}, 0);
            } catch (e) {
                if (e instanceof Error && !(e instanceof TypeError) && !(e instanceof RangeError)) {
                    threw65 = true;
                }
            }
        "#;
        let (outcome, _) = run_with_runner(
            executor,
            make_job("timer_limit", Some(limit_script)),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Done);
    }

    #[test]
    fn unhandled_promise_rejection_does_not_end_run_before_done() {
        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));

        // 1. Unhandled rejection followed by timer calling $done() -> Done, logged.
        let (outcome, _) = run_with_runner(
            Arc::clone(&executor),
            make_job(
                "rej_done.js",
                Some("Promise.reject(new Error('late-rejection')); setTimeout(() => $done(), 10);"),
            ),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::Done);
        let log_done = std::fs::read_to_string(script_log_file(dir.path(), "rej_done.js")).unwrap();
        assert_session_prefixed(log_done.lines().next().unwrap());
        assert!(log_done.contains("late-rejection"), "{log_done}");

        // 2. Unhandled rejection alone with no timers or $done() -> NoDone, logged.
        let (outcome, _) = run_with_runner(
            executor,
            make_job("rej_nodone.js", Some("Promise.reject('alone-rejection');")),
            Duration::from_secs(5),
        );
        assert_eq!(outcome, Outcome::NoDone);
        let log_nodone =
            std::fs::read_to_string(script_log_file(dir.path(), "rej_nodone.js")).unwrap();
        assert_session_prefixed(log_nodone.lines().next().unwrap());
        assert!(log_nodone.contains("alone-rejection"), "{log_nodone}");
    }

    #[test]
    fn script_job_debug_redacts_secrets_and_one_mib_compile_measurement() {
        let job = ScriptJob {
            script: Arc::new(Script {
                name: "secret_job".to_string(),
                kind: ScriptKind::Event(Some(EventName::EngineStarted)),
                source: ScriptSource::Remote {
                    url: Url::parse("https://example.com/s.js?token=S3CR3T-url").unwrap(),
                    update_interval: 86400,
                },
                timeout: Duration::from_secs(5),
                argument: Some(Secret::new("S3CR3T-arg".to_string())),
                debug: false,
                reach: Reach::Anywhere,
                span: Span::new(Arc::from(Path::new("test.conf")), 1),
            }),
            text: Some(Arc::from("const token = 'S3CR3T-source'; $done();")),
            input: Input::Event {
                name: "engine-started".to_string(),
            },
            report: Arc::new(Report::default()),
        };
        let debug_text = format!("{job:?}");
        assert!(
            !debug_text.contains("S3CR3T"),
            "ScriptJob Debug leaked secret: {debug_text}"
        );
        assert!(debug_text.contains("bytes"), "{debug_text}");

        // Build a ~1 MiB realistic classic JS script (functions + statements) and
        // measure both raw QuickJS compile/eval time and full QuickJs executor run time.
        let chunk = "function helper(a, b) { const sum = a + b; if (sum > 10) { return sum * 2; } return sum + 1; }\n";
        let repeat = (1024 * 1024) / chunk.len() + 1;
        let mut big = String::with_capacity(repeat * chunk.len() + 16);
        for _ in 0..repeat {
            big.push_str(chunk);
        }
        big.push_str("$done();\n");
        assert!(big.len() >= 1024 * 1024);

        let rt = Runtime::new().unwrap();
        let ctx = Context::full(&rt).unwrap();
        let raw_compile_elapsed = ctx.with(|ctx| {
            let start = Instant::now();
            let mut opts = EvalOptions::default();
            opts.global = true;
            opts.strict = false;
            opts.promise = false;
            opts.filename = Some("one_mib_bench.js".to_string());
            // Install a no-op $done for raw eval measurement.
            ctx.globals()
                .set("$done", rquickjs::function::Func::from(|| {}))
                .unwrap();
            ctx.eval_with_options::<(), _>(big.as_bytes(), opts)
                .unwrap();
            start.elapsed()
        });

        let dir = tempfile::tempdir().unwrap();
        let executor = Arc::new(make_executor(dir.path(), 64 * 1024 * 1024));
        let (outcome, full_elapsed) = run_with_runner(
            executor,
            make_job("one_mib_bench", Some(&big)),
            Duration::from_secs(10),
        );
        assert_eq!(outcome, Outcome::Done);
        eprintln!(
            "[engine::bench] 1 MiB classic script ({} bytes): raw_eval={raw_compile_elapsed:?}, full_run={full_elapsed:?}",
            big.len()
        );
    }

    #[test]
    fn report_debug_redacts_result_and_log_lines() {
        use bytes::Bytes;

        let report = Arc::new(Report::default());
        *report.result.lock().unwrap() = Some(Ok(Value::Object(vec![
            (
                "body".to_string(),
                Value::String("S3CR3T-result-str".to_string()),
            ),
            (
                "raw".to_string(),
                Value::Bytes(Bytes::from_static(b"S3CR3T-result-bytes")),
            ),
        ])));
        {
            let mut log = report.log.lock().unwrap();
            log.push("console line with S3CR3T-log-1");
            log.push("console line with S3CR3T-log-2");
        }

        let report_dbg = format!("{report:?}");
        assert!(
            !report_dbg.contains("S3CR3T"),
            "Report Debug leaked secret: {report_dbg}"
        );
        assert!(report_dbg.contains("lines: 2"), "{report_dbg}");
        assert!(report_dbg.contains("dropped: 0"), "{report_dbg}");

        let err_report = Report::default();
        *err_report.result.lock().unwrap() =
            Some(Err("conversion failed near S3CR3T-err".to_string()));
        let err_dbg = format!("{err_report:?}");
        assert!(
            !err_dbg.contains("S3CR3T"),
            "Report Err Debug leaked secret: {err_dbg}"
        );

        let inputs = [
            Input::HttpRequest {
                request: Value::Object(vec![
                    (
                        "url".to_string(),
                        Value::String("https://example.test/?token=S3CR3T-req".to_string()),
                    ),
                    (
                        "body".to_string(),
                        Value::Bytes(Bytes::from_static(b"S3CR3T-req-body")),
                    ),
                ]),
            },
            Input::HttpResponse {
                request: Value::Object(vec![(
                    "url".to_string(),
                    Value::String("https://example.test/?k=S3CR3T-req2".to_string()),
                )]),
                response: Value::Object(vec![(
                    "body".to_string(),
                    Value::String("S3CR3T-resp-body".to_string()),
                )]),
            },
            Input::Rule {
                request: Value::Object(vec![
                    (
                        "hostname".to_string(),
                        Value::String("S3CR3T.example.test".to_string()),
                    ),
                    (
                        "processPath".to_string(),
                        Value::String("/home/S3CR3T/app".to_string()),
                    ),
                ]),
            },
            Input::Dns {
                domain: "S3CR3T.internal.example".to_string(),
            },
        ];

        for input in inputs {
            let is_dns = matches!(input, Input::Dns { .. });
            let job = ScriptJob {
                script: make_local_script("redacted_job", Path::new("redacted.js"), false),
                text: Some(Arc::from("const secret = 'S3CR3T-src'; $done();")),
                input,
                report: Arc::clone(&report),
            };
            let job_dbg = format!("{job:?}");
            assert!(
                !job_dbg.contains("S3CR3T"),
                "ScriptJob Debug leaked secret: {job_dbg}"
            );
            if is_dns {
                assert!(
                    job_dbg.contains("23 bytes"),
                    "Dns Input Debug must report byte length: {job_dbg}"
                );
            }
        }
    }

    #[test]
    fn report_lines_caps_at_sixteen_truncates_at_record_max_and_counts_dropped() {
        let mut lines = Lines::default();
        let multibyte = "\u{4E2D}".repeat(200_000);
        assert!(multibyte.len() > crate::logs::RECORD_MAX);

        for i in 0..20usize {
            if i == 3 {
                lines.push(&multibyte);
            } else {
                lines.push(&format!("line-{i}"));
            }
        }

        assert_eq!(lines.lines.len(), REPORT_LOG_LINES);
        assert_eq!(lines.lines.len(), 16);
        assert_eq!(lines.dropped, 4);

        let lines_dbg = format!("{lines:?}");
        assert!(lines_dbg.contains("lines: 16"), "{lines_dbg}");
        assert!(lines_dbg.contains("dropped: 4"), "{lines_dbg}");
        assert!(!lines_dbg.contains("line-0"), "{lines_dbg}");

        let (taken, dropped) = lines.take();
        assert_eq!(taken.len(), 16);
        assert_eq!(dropped, 4);
        assert!(lines.lines.is_empty());
        assert_eq!(lines.dropped, 0);

        let long = &taken[3];
        assert!(std::str::from_utf8(long.as_bytes()).is_ok());
        assert!(
            long.ends_with(crate::logs::CUT),
            "truncated line must end with {:?}: tail={:?}",
            crate::logs::CUT,
            &long[long.len().saturating_sub(32)..]
        );
        let prefix = long.strip_suffix(crate::logs::CUT).unwrap();
        assert!(
            prefix.len() <= crate::logs::RECORD_MAX,
            "prefix byte length {} exceeds RECORD_MAX {}",
            prefix.len(),
            crate::logs::RECORD_MAX
        );
        // 524_288 / 3 = 174_762 remainder 2 -> char boundary at 524_286 bytes.
        assert_eq!(prefix.len(), 524_286);
        assert!(prefix.chars().all(|ch| ch == '\u{4E2D}'));
    }
}
