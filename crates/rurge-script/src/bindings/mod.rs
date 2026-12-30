//! One host connection per script run. Only owned Rust data crosses threads.
//! JS callbacks stay on the QuickJS worker, including during cancellation.

mod http;
mod web;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Instant;

use rquickjs::{Ctx, Exception, Function, Object, Persistent, Result, function::Func};
use rurge_config::{EventName, Reach, Script, ScriptKind, ScriptSource};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use crate::convert::JsHelpers;
use crate::host::{HTTP_MAX_CONCURRENT, HttpRunBudget, Notification, ScriptCaller, ScriptHost};
use crate::runner::RunControl;

pub(crate) struct HostFactory {
    runtime: Handle,
    resolve: Box<dyn Fn() -> Option<Arc<dyn ScriptHost>> + Send + Sync>,
}

impl HostFactory {
    pub(crate) fn new(
        resolve: impl Fn() -> Option<Arc<dyn ScriptHost>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            runtime: Handle::current(),
            resolve: Box::new(resolve),
        }
    }

    pub(crate) fn start(
        &self,
        ctl: &RunControl,
        script: &Script,
        session: &Arc<str>,
        done: &Arc<AtomicBool>,
    ) -> Option<Rc<Bridge>> {
        let host = (self.resolve)()?;
        let (tx, rx) = mpsc::channel();
        Some(Rc::new(Bridge {
            runtime: self.runtime.clone(),
            ctl: ctl.clone(),
            done: done.clone(),
            host,
            local_script: script.reach == Reach::Anywhere
                && matches!(script.source, ScriptSource::Local { .. }),
            caller: ScriptCaller {
                name: Arc::from(script.name.as_str()),
                session_id: Arc::clone(session),
                reach: script.reach,
                is_notification_event: matches!(
                    script.kind,
                    ScriptKind::Event(Some(EventName::Notification))
                ),
            },
            budget: HttpRunBudget::new(),
            tx,
            rx,
            next: Cell::new(0),
            callbacks: RefCell::new(HashMap::new()),
        }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Api,
    Request,
    Retest,
}

struct Pending {
    operation: Operation,
    task: JoinHandle<()>,
    callback: Persistent<Function<'static>>,
}

pub(crate) enum Reply {
    Api(std::result::Result<String, &'static str>),
    Http(http::Response),
    Retest(Option<Vec<String>>),
}

pub(crate) struct Bridge {
    runtime: Handle,
    ctl: RunControl,
    done: Arc<AtomicBool>,
    host: Arc<dyn ScriptHost>,
    local_script: bool,
    caller: ScriptCaller,
    budget: HttpRunBudget,
    tx: mpsc::Sender<(u64, Reply)>,
    rx: mpsc::Receiver<(u64, Reply)>,
    next: Cell<u64>,
    callbacks: RefCell<HashMap<u64, Pending>>,
}

impl Bridge {
    fn stopped(&self) -> bool {
        self.ctl.interrupted() || self.done.load(Ordering::Relaxed)
    }

    pub(crate) fn clear(&self) {
        for (_, pending) in self.callbacks.borrow_mut().drain() {
            pending.task.abort();
        }
    }

    pub(crate) fn pending(&self) -> bool {
        !self.callbacks.borrow().is_empty()
    }

    fn spawn<'js>(
        &self,
        operation: Operation,
        ctx: &Ctx<'js>,
        callback: Function<'js>,
        work: impl Future<Output = Reply> + Send + 'static,
    ) -> bool {
        // Bound completed-but-undelivered results too. The host independently
        // enforces its own HTTP limit while requests are actually in flight.
        // Retests have their own slots so they cannot consume HTTP capacity.
        // API responses can be large. Keep at most four, including those
        // awaiting callback delivery on the worker.
        let limit = if operation == Operation::Api {
            4
        } else {
            HTTP_MAX_CONCURRENT
        };
        if self.stopped()
            || self
                .callbacks
                .borrow()
                .values()
                .filter(|pending| pending.operation == operation)
                .count()
                >= limit
        {
            return false;
        }
        let id = self.next.get();
        self.next.set(id + 1);
        let tx = self.tx.clone();
        let ctl = self.ctl.clone();
        let task = self.runtime.spawn(async move {
            let reply = work.await;
            if tx.send((id, reply)).is_ok() {
                ctl.wake();
            }
        });
        self.callbacks.borrow_mut().insert(
            id,
            Pending {
                operation,
                task,
                callback: Persistent::save(ctx, callback),
            },
        );
        true
    }

    pub(crate) fn receive(&self, until: Instant) -> Option<(u64, Reply)> {
        let mut result = None;
        self.ctl.wait_for(until, || {
            result = self.rx.try_recv().ok();
            result.is_some()
        });
        if self.stopped() { None } else { result }
    }

    pub(crate) fn deliver<'js>(&self, ctx: &Ctx<'js>, (id, reply): (u64, Reply)) -> Result<()> {
        // Release the slot and borrow before invoking reentrant JS.
        let Some(pending) = self.callbacks.borrow_mut().remove(&id) else {
            return Ok(());
        };
        let callback = pending.callback.restore(ctx)?;
        match reply {
            Reply::Api(result) => match result {
                Ok(json) => callback.call((ctx.json_parse(json)?,)),
                Err(message) => {
                    let error = Object::new(ctx.clone())?;
                    error.set("error", message)?;
                    callback.call((error,))
                }
            },
            Reply::Http(response) => response.deliver(ctx, callback),
            Reply::Retest(names) => {
                let obj = Object::new(ctx.clone())?;
                if let Some(names) = names {
                    obj.set("availablePolicyNames", names)?;
                }
                callback.call((obj,))
            }
        }
    }

    // Synchronous setters block only this dedicated worker. The shared
    // condition variable wakes it on shutdown even during a long control call.
    fn set(&self, work: impl Future<Output = bool> + Send + 'static) -> bool {
        if self.stopped() {
            return false;
        }
        let (tx, rx) = mpsc::channel();
        let ctl = self.ctl.clone();
        let task = self.runtime.spawn(async move {
            let _ = tx.send(work.await);
            ctl.wake();
        });
        let mut answer = false;
        self.ctl
            .wait_for(self.ctl.deadline(), || match rx.try_recv() {
                Ok(value) => {
                    answer = value;
                    true
                }
                Err(mpsc::TryRecvError::Empty) => false,
                Err(mpsc::TryRecvError::Disconnected) => true,
            });
        task.abort();
        answer
    }
}

pub(crate) fn install<'js>(
    ctx: &Ctx<'js>,
    helpers: &JsHelpers<'js>,
    bridge: Option<&Rc<Bridge>>,
) -> Result<()> {
    let native = Object::new(ctx.clone())?;
    web::install(&native)?;
    let init: Function = ctx.eval(include_str!("web.js"))?;
    init.call::<_, ()>((native, helpers.bytes_to_latin1.clone()))?;
    if let Some(bridge) = bridge {
        let native = Object::new(ctx.clone())?;
        install_host(&native, bridge)?;
        http::install(&native, bridge)?;
        let init: Function = ctx.eval(include_str!("host.js"))?;
        init.call::<_, ()>((
            native,
            helpers.bytes_to_latin1.clone(),
            helpers.wrap_headers.clone(),
        ))?;
    }
    Ok(())
}

fn install_host<'js>(native: &Object<'js>, bridge: &Rc<Bridge>) -> Result<()> {
    let b = bridge.clone();
    native.set(
        "api",
        Func::from(
            move |ctx: Ctx<'js>,
                  method: String,
                  path: String,
                  body: String,
                  callback: Function<'js>| {
                let host = b.host.clone();
                let request = crate::host::ApiRequest {
                    method,
                    path,
                    body,
                    local: b.local_script,
                };
                b.spawn(Operation::Api, &ctx, callback, async move {
                    Reply::Api(host.http_api(request).await)
                })
            },
        ),
    )?;
    let n = bridge.host.network();
    native.set("network", serde_json::json!({
        "wifi": {"ssid": n.wifi.ssid, "bssid": n.wifi.bssid},
        "v4": {"primaryAddress": n.v4.primary_address, "primaryInterface": n.v4.primary_interface, "primaryRouter": n.v4.primary_router},
        "v6": {"primaryAddress": n.v6.primary_address, "primaryInterface": n.v6.primary_interface},
        "dns": n.dns
    }).to_string())?;
    let host = bridge.host.clone();
    native.set(
        "geo",
        Func::from(move |ip: String| {
            let g = host.geoip(&ip);
            serde_json::json!([g.country, g.asn, g.organization]).to_string()
        }),
    )?;
    native.set(
        "ungzip",
        Func::from(|ctx: Ctx<'js>, data: String| {
            let bytes = web::bytes(&ctx, &data)?;
            crate::utils::ungzip(&bytes)
                .map(|out| rquickjs::TypedArray::<u8>::new_copy(ctx, out))
                .transpose()
        }),
    )?;
    let host = bridge.host.clone();
    native.set(
        "details",
        Func::from(move || {
            let d = host.select_group_details();
            serde_json::json!({"groups": d.groups, "decisions": d.decisions}).to_string()
        }),
    )?;
    let b = bridge.clone();
    native.set(
        "select",
        Func::from(move |group: String, policy: String| {
            let host = b.host.clone();
            b.set(async move { host.set_select_group_policy(&group, &policy).await })
        }),
    )?;
    let b = bridge.clone();
    native.set(
        "mode",
        Func::from(move |mode: String| {
            let host = b.host.clone();
            b.set(async move { host.set_outbound_mode(&mode).await })
        }),
    )?;
    let b = bridge.clone();
    native.set(
        "toggle",
        Func::from(move |key: String, enabled: bool| {
            let host = b.host.clone();
            let caller = b.caller.clone();
            b.set(async move {
                match key.as_str() {
                    "capture" => host.set_http_capture_enabled(enabled).await,
                    "rewrite" => host.set_rewrite_enabled(enabled).await,
                    "enhanced" => host.set_enhanced_mode_enabled(&caller, enabled).await,
                    _ => host.set_cellular_mode_enabled(enabled),
                }
            })
        }),
    )?;
    let b = bridge.clone();
    native.set(
        "retest",
        Func::from(
            move |ctx: Ctx<'js>, group: String, callback: Function<'js>| {
                let host = b.host.clone();
                b.spawn(Operation::Retest, &ctx, callback, async move {
                    Reply::Retest(host.retest_group(&group).await.ok())
                })
            },
        ),
    )?;
    let b = bridge.clone();
    native.set(
        "log",
        Func::from(move |line: String| {
            if !b.stopped() {
                b.host.logbook(&b.caller, &line);
            }
        }),
    )?;
    let b = bridge.clone();
    native.set(
        "post",
        Func::from(
            move |ctx: Ctx<'js>,
                  title: Option<String>,
                  subtitle: Option<String>,
                  body: Option<String>,
                  options: Option<String>| {
                if b.stopped() {
                    return Ok(());
                }
                let script_options = options
                    .map(|s| serde_json::from_str(&s))
                    .transpose()
                    .map_err(|_| Exception::throw_type(&ctx, "invalid notification options"))?;
                b.host
                    .post_notification(
                        &b.caller,
                        Notification {
                            title,
                            subtitle,
                            body,
                            script_options,
                        },
                    )
                    .map(|_| ())
                    .map_err(|err| Exception::throw_message(&ctx, &err.to_string()))
            },
        ),
    )?;
    Ok(())
}
