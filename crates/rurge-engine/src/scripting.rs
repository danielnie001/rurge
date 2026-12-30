//! The `[Script]` lines of the generation in use and the process-level script
//! runner and cron driver (phase 5 M2 design 10.2, 11.5).

mod manual;
pub(crate) mod panels;
pub use manual::{EvaluationError, ScriptEvaluation};
pub use panels::{PanelError, PanelView};

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::engine::Engine;
use crate::external_resources::laid_modules;
use crate::runtime::{RemoteScript, Runtime};
use crate::script_host::{NotificationEvent, NotificationSink};
use rurge_config::cron::CronSpec;
use rurge_config::script::{Missing, ScriptText};
use rurge_config::{EventName, Script, ScriptKind, ScriptSource};
use rurge_net::resource::ResourceState;
use rurge_script::engine::{Environment, Input, QuickJs, Report, ScriptJob};
use rurge_script::host::ScriptHost;
use rurge_script::logs::{Logs, RecentLogs, SessionLog};
use rurge_script::runner::{Counts, Executor, RunHandle, Runner, Submission};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Configuration for starting the process-level JavaScript script runner
/// (`Engine::start_scripts`).
#[derive(Clone, Debug)]
pub struct ScriptOptions {
    pub data_dir: PathBuf,
    pub environment: Environment,
    pub concurrency: NonZeroUsize,
    pub memory_limit: usize,
}

/// Opaque process-level script runner and cron driver state held on `EngineShared`.
pub struct ScriptRuntime {
    recent: Arc<RecentLogs>,
    manual_slots: Arc<Semaphore>,
    runner: Arc<Runner<ScriptJob>>,
    cron_tx: tokio::sync::watch::Sender<Vec<(Arc<str>, CronSpec)>>,
    cron_stop: Mutex<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::task::JoinHandle<()>,
        )>,
    >,
}

impl ScriptRuntime {
    pub(crate) fn runner(&self) -> &Arc<Runner<ScriptJob>> {
        &self.runner
    }

    #[cfg(test)]
    pub(crate) fn for_tests(runner: Arc<Runner<ScriptJob>>) -> Arc<ScriptRuntime> {
        let (cron_tx, _cron_rx) = tokio::sync::watch::channel(Vec::new());
        Arc::new(ScriptRuntime {
            recent: Arc::default(),
            manual_slots: Arc::new(Semaphore::new(manual::MAX_PENDING)),
            runner,
            cron_tx,
            cron_stop: Mutex::new(None),
        })
    }
}

/// A `[Script]` line that was kept, as `GET /v1/scripting` gives it.
#[derive(Clone, Debug)]
pub struct ScriptStatus {
    pub script: rurge_config::Script,
    /// A local script: the path it is read from; a URL script: its
    /// resource's label (`script {key8} ({origin})`), never the URL.
    pub path: String,
    pub local: bool,
    /// A local script: its text was read at load time; a URL script: its
    /// resource has a usable copy.
    pub available: bool,
    /// The module the line comes from (`null` for the profile's own).
    pub from_module: Option<String>,
    /// Execution counts and cumulative timings for this script's name.
    pub runs: Counts,
}

// A single worker can be both the producer and the only consumer. Reserve
// room for an entire dispatch without blocking it or splitting the handlers.
const NOTIFICATION_HANDLERS: usize = 1024;
const NOTIFICATION_BYTES: usize = 32 * 1024 * 1024;

struct ScriptNotifications {
    engine: std::sync::Weak<Engine>,
    handlers: Arc<Semaphore>,
    bytes: Arc<Semaphore>,
}

struct NotificationBatch {
    json: String,
    _handlers: OwnedSemaphorePermit,
    _bytes: OwnedSemaphorePermit,
}

impl AsRef<[u8]> for NotificationBatch {
    fn as_ref(&self) -> &[u8] {
        self.json.as_bytes()
    }
}

impl ScriptNotifications {
    fn reserve(&self, count: usize, json: String) -> Option<Input> {
        let batch = NotificationBatch {
            _handlers: self
                .handlers
                .clone()
                .try_acquire_many_owned(count.try_into().ok()?)
                .ok()?,
            _bytes: self
                .bytes
                .clone()
                .try_acquire_many_owned(json.len().try_into().ok()?)
                .ok()?,
            json,
        };
        // All handlers share the payload. Cancellation, queue drain and
        // ordinary completion all release the permits with the last copy.
        Some(Input::Notification {
            data: bytes::Bytes::from_owner(batch),
        })
    }
}

impl NotificationSink for ScriptNotifications {
    fn on_notification(&self, event: NotificationEvent) {
        let Some(engine) = self.engine.upgrade() else {
            return;
        };
        let mut data = serde_json::Map::new();
        data.insert("identifier".into(), event.identifier.into());
        for (key, text) in [
            ("title", event.title),
            ("subtitle", event.subtitle),
            ("body", event.body),
        ] {
            if let Some(value) = text {
                data.insert(key.into(), value.into());
            }
        }
        if let Some(options) = event.script_options {
            data.insert("script-options".into(), options.into());
        }
        engine.queue_event(EventName::Notification, |count| {
            let input = self.reserve(count, serde_json::Value::Object(data).to_string());
            if input.is_none() {
                tracing::warn!("script notification queue full, skipped delivery");
            }
            input
        });
    }
}

impl Engine {
    /// The scripts of the generation in use, in the order of `[Script]`
    /// (`design 10.2`): the lines of the modules laid over the profile come
    /// first, as they do in the section.
    ///
    /// A URL script is called by the label of its resource, which shows no
    /// more of the URL than its origin: a script's URL often carries a token
    /// in its query (`design 13`). The `argument` is not part of what this
    /// gives, and neither is whether one was written.
    pub fn scripts(&self) -> Vec<ScriptStatus> {
        let runtime = self.runtime();
        let config = &runtime.config;
        let modules = laid_modules(config);
        let counts = self
            .shared
            .scripts
            .get()
            .map(|sr| sr.runner.counts())
            .unwrap_or_default();
        config
            .scripts
            .iter()
            .map(|script| {
                let from_module = modules
                    .get(script.span.file.as_ref())
                    .map(|name| (*name).to_string());
                let (path, local, available) = match &script.source {
                    ScriptSource::Local { path, .. } => (
                        path.display().to_string(),
                        true,
                        matches!(config.script_texts.get(path), Some(Ok(_))),
                    ),
                    ScriptSource::Remote { .. } => match runtime.remote_scripts.get(&script.name) {
                        Some(remote) => (
                            remote.label.clone(),
                            false,
                            matches!(
                                remote.handle.current(),
                                ResourceState::Available { .. }
                                    | ResourceState::Failed {
                                        cached: Some(_),
                                        ..
                                    }
                            ),
                        ),
                        // a URL script is registered when the generation is
                        // built (`register_scripts`), so this arm is not
                        // reached: an empty path rather than a panic
                        None => (String::new(), false, false),
                    },
                };
                let runs = counts
                    .get(script.name.as_str())
                    .cloned()
                    .unwrap_or_default();
                ScriptStatus {
                    script: script.clone(),
                    path,
                    local,
                    available,
                    from_module,
                    runs,
                }
            })
            .collect()
    }

    pub fn script_log(&self, name: &str, session: Option<&str>) -> Option<SessionLog> {
        let runtime = self.runtime();
        if !runtime
            .config
            .scripts
            .iter()
            .any(|script| script.name == name)
        {
            return None;
        }
        self.shared.scripts.get()?.recent.get(name, session)
    }

    /// Starts the process-level script worker pool and cron driver (idempotent).
    pub fn start_scripts(self: &Arc<Self>, opts: ScriptOptions) -> std::io::Result<()> {
        if self.shared.scripts.get().is_some() {
            return Ok(());
        }
        let store = Arc::new(rurge_script::store::Store::open(
            opts.data_dir.join("scripts").join("store"),
        ));
        let logs = Arc::new(Logs::open(opts.data_dir.join("scripts").join("logs")));
        let recent = Arc::clone(&logs.recent);
        let weak = Arc::downgrade(self);
        let executor: Arc<dyn Executor<ScriptJob>> =
            Arc::new(
                QuickJs::new(store, logs.clone(), opts.environment, opts.memory_limit).with_host(
                    move || {
                        Some(weak.upgrade()?.script_host(Some(logs.clone())) as Arc<dyn ScriptHost>)
                    },
                ),
            );
        let runner = Arc::new(Runner::new(
            opts.concurrency,
            executor,
            Arc::clone(&self.shared.scripting_on),
        )?);
        let (cron_tx, cron_rx) = tokio::sync::watch::channel(cron_entries(&self.runtime().config));
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let weak = Arc::downgrade(self);
        let handle = tokio::spawn(rurge_script::schedule::run_cron_driver(
            cron_rx,
            stop_rx,
            move |name| {
                if let Some(engine) = weak.upgrade() {
                    let _ = engine.submit_cron(name);
                }
            },
        ));
        let sr = Arc::new(ScriptRuntime {
            recent,
            manual_slots: Arc::new(Semaphore::new(manual::MAX_PENDING)),
            runner,
            cron_tx,
            cron_stop: Mutex::new(Some((stop_tx, handle))),
        });
        if let Err(extra) = self.shared.scripts.set(sr) {
            let taken = extra
                .cron_stop
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some((tx, task)) = taken {
                let _ = tx.send(());
                tokio::spawn(async move {
                    let _ = task.await;
                    let runner = Arc::clone(&extra.runner);
                    let _ = tokio::task::spawn_blocking(move || {
                        runner.close(Duration::from_secs(2));
                    })
                    .await;
                });
            } else {
                extra.runner.close(Duration::ZERO);
            }
        } else {
            self.shared
                .notifications
                .set_sink(Arc::new(ScriptNotifications {
                    engine: Arc::downgrade(self),
                    handlers: Arc::new(Semaphore::new(NOTIFICATION_HANDLERS)),
                    bytes: Arc::new(Semaphore::new(NOTIFICATION_BYTES)),
                }));
        }
        Ok(())
    }

    /// Stops the cron driver and waits up to 2 s for running scripts to exit.
    pub async fn stop_scripts(&self) {
        let Some(sr) = self.shared.scripts.get() else {
            return;
        };
        self.shared.notifications.clear_sink();
        let cron = sr
            .cron_stop
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some((stop_tx, handle)) = cron {
            let _ = stop_tx.send(());
            let _ = handle.await;
        }
        let runner = Arc::clone(&sr.runner);
        let _ = tokio::task::spawn_blocking(move || {
            runner.close(Duration::from_secs(2));
        })
        .await;
    }

    /// Queues every `event` script matching `event` in `Config::scripts` order.
    pub fn fire_script_event(&self, event: EventName) -> Vec<RunHandle> {
        self.queue_event(event, |_| {
            Some(Input::Event {
                name: event.name().to_string(),
            })
        })
    }

    fn queue_event(
        &self,
        event: EventName,
        make_input: impl FnOnce(usize) -> Option<Input>,
    ) -> Vec<RunHandle> {
        let Some(sr) = self.shared.scripts.get() else {
            return Vec::new();
        };
        let runtime = self.runtime();
        let scripts =
            runtime.config.scripts.iter().filter(
                |script| matches!(script.kind, ScriptKind::Event(Some(name)) if name == event),
            );
        let count = scripts.clone().count();
        if count == 0 {
            return Vec::new();
        }
        let Some(input) = make_input(count) else {
            return Vec::new();
        };
        let mut handles = Vec::with_capacity(count);
        for script in scripts {
            let text = resolve_job_text(&runtime, script);
            let handle = sr.runner.submit(Submission {
                name: Arc::from(script.name.as_str()),
                kind: script.kind.name(),
                timeout: script.timeout,
                job: ScriptJob {
                    script: Arc::new(script.clone()),
                    text,
                    input: input.clone(),
                    report: Arc::new(Report::default()),
                },
            });
            handles.push(handle);
        }
        handles
    }

    /// Queues a single `cron` script exclusively (`Skipped` if already in flight).
    pub fn submit_cron(&self, name: &str) -> Option<RunHandle> {
        let sr = self.shared.scripts.get()?;
        let runtime = self.runtime();
        let script = runtime
            .config
            .scripts
            .iter()
            .find(|script| script.name == name && matches!(script.kind, ScriptKind::Cron(_)))?;
        let ScriptKind::Cron(spec) = &script.kind else {
            return None;
        };
        Some(sr.submit_declaration(
            &runtime,
            script,
            Input::Cron {
                cronexp: spec.source.clone(),
            },
        ))
    }

    /// Pushes the new generation's cron entries to the running cron driver.
    pub(crate) fn update_cron_schedule(&self, config: &rurge_config::Config) {
        if let Some(sr) = self.shared.scripts.get() {
            let _ = sr.cron_tx.send(cron_entries(config));
        }
    }
}

fn cron_entries(config: &rurge_config::Config) -> Vec<(Arc<str>, CronSpec)> {
    config
        .scripts
        .iter()
        .filter_map(|script| match &script.kind {
            ScriptKind::Cron(spec) => Some((Arc::from(script.name.as_str()), spec.clone())),
            _ => None,
        })
        .collect()
}

pub(crate) fn resolve_script_text_from(
    script_texts: &BTreeMap<PathBuf, Result<ScriptText, Missing>>,
    remote_scripts: Option<&HashMap<String, RemoteScript>>,
    script: &Script,
) -> Option<Arc<str>> {
    match &script.source {
        ScriptSource::Local { path, .. } => script_texts
            .get(path)
            .and_then(|res| res.as_ref().ok())
            .map(|text| Arc::clone(text.as_arc())),
        ScriptSource::Remote { .. } => {
            let remote = remote_scripts?.get(&script.name)?;
            let state = remote.handle.current();
            let bytes = match &state {
                ResourceState::Available { data, .. } => data,
                ResourceState::Failed {
                    cached: Some((data, _)),
                    ..
                } => data,
                ResourceState::Missing | ResourceState::Failed { cached: None, .. } => return None,
            };
            rurge_config::script::script_text(bytes.as_ref())
                .ok()
                .map(|text| Arc::clone(text.as_arc()))
        }
    }
}

fn resolve_job_text(runtime: &Runtime, script: &Script) -> Option<Arc<str>> {
    resolve_script_text_from(
        &runtime.config.script_texts,
        Some(&runtime.remote_scripts),
        script,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    mod m4b;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use rurge_config::NetworkFacts;
    use rurge_config::config::{LoadOptions, from_text};
    use rurge_dns::system::StaticSystemDns;
    use rurge_net::socket::NoopSocketHook;
    use rurge_net::testing::{TestServer, closed_tcp_port};
    use rurge_rules::{GeoUrls, OutboundMode};
    use rurge_script::runner::Outcome;
    use rurge_script::store::{Identity, Store};

    use crate::stack::StackOptions;
    use crate::{EngineShared, Runtime, RuntimeOptions};

    fn test_script_env() -> Environment {
        Environment {
            system: "Windows".to_string(),
            surge_version: "5.7.0".to_string(),
            surge_build: "5007000".to_string(),
            language: "en-US".to_string(),
            device_model: "x86_64".to_string(),
        }
    }

    fn test_script_options(dir: &Path, concurrency: usize) -> ScriptOptions {
        ScriptOptions {
            data_dir: dir.to_path_buf(),
            environment: test_script_env(),
            concurrency: NonZeroUsize::new(concurrency).unwrap(),
            memory_limit: 16 * 1024 * 1024,
        }
    }

    async fn build_runtime(
        dir: &Path,
        profile: &str,
        shared: EngineShared,
        geo: Option<&TestServer>,
    ) -> Runtime {
        let conf = dir.join("t.conf");
        std::fs::write(&conf, profile).unwrap();
        let loaded = from_text(profile, &conf, &LoadOptions::for_tests());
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
            no_network: geo.is_none(),
            geo_urls: geo.map_or_else(GeoUrls::default, |server| GeoUrls {
                country: server.url("/geo/country.mmdb"),
                asn: server.url("/geo/asn.mmdb"),
            }),
            dns_cache_size: 16,
            system: Arc::new(StaticSystemDns::default()),
            wait: Duration::ZERO,
            dns_connector: None,
            socket_hook: Arc::new(NoopSocketHook),
            resource_resolve: None,
            dns_override: Default::default(),
        };
        Runtime::build(
            loaded.config,
            RuntimeOptions {
                stack,
                outbound_mode: OutboundMode::Rule,
                idle_timeout: Duration::from_secs(60),
                shared,
                request_log_size: 32,
            },
        )
        .await
        .unwrap()
    }

    async fn wait_until(limit: Duration, mut pred: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            if pred() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn panel_expiry_is_checked_only_on_open_and_retries_after_failure() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("render.js");
        std::fs::write(&file, "throw Error('unpublished');").unwrap();
        let profile = "[General]\nipv6 = false\n[Proxy]\n[Rule]\nFINAL,DIRECT\n\
            [Script]\ng = type=generic,script-path=render.js,debug=true\n\
            [Panel]\nClock = title=First,script-name=g,update-interval=60\n";
        let engine =
            Engine::new(build_runtime(dir.path(), profile, EngineShared::default(), None).await);
        engine
            .start_scripts(test_script_options(dir.path(), 1))
            .unwrap();
        let first = engine.panels().await.unwrap();
        assert_eq!(first[0].display.title, "First");
        assert_eq!(first[0].error, Some("exception"));
        std::fs::write(&file, "$done({title:$trigger});").unwrap();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(30)).await;
        assert_eq!(engine.panels().await.unwrap()[0].error, Some("exception"));
        tokio::time::advance(Duration::from_secs(31)).await;
        tokio::time::resume();
        assert_eq!(engine.scripts()[0].runs.outcomes.len(), 1);
        let refreshed = engine.panels().await.unwrap();
        assert_eq!(refreshed[0].display.title, "auto-interval");
        assert_eq!(refreshed[0].error, None);
        engine.stop_scripts().await;
    }

    #[tokio::test]
    async fn panel_disconnect_keeps_the_admission_slot_and_updates_only_the_old_generation() {
        let dir = tempfile::tempdir().unwrap();
        let profile = "[General]\nipv6 = false\n[Proxy]\n[Rule]\nFINAL,DIRECT\n\
            [Script]\ng = type=generic,script-path=render.js,timeout=30\n\
            [Panel]\nHome = title=Initial,script-name=g\n";
        std::fs::write(
            dir.path().join("render.js"),
            r#"
            $persistentStore.write("ready", "ready");
            function check() {
                if ($persistentStore.read("release")) $done({title:"Late"});
                else setTimeout(check, 20);
            }
            check();
        "#,
        )
        .unwrap();
        let engine =
            Engine::new(build_runtime(dir.path(), profile, EngineShared::default(), None).await);
        engine
            .start_scripts(test_script_options(dir.path(), 1))
            .unwrap();
        let slots = &engine.shared.scripts.get().unwrap().manual_slots;
        let _others = slots
            .clone()
            .try_acquire_many_owned((manual::MAX_PENDING - 1) as u32)
            .unwrap();
        let store = Store::open(dir.path().join("scripts").join("store"));
        let ready = Identity::key("ready").unwrap();
        let caller = tokio::spawn({
            let engine = engine.clone();
            async move { engine.refresh_panel("Home").await }
        });
        assert!(wait_until(Duration::from_secs(5), || store.read(&ready).is_some()).await);
        caller.abort();
        assert!(matches!(caller.await, Err(e) if e.is_cancelled()));
        assert!(matches!(
            engine.refresh_panel("Home").await,
            Err(PanelError::Busy)
        ));
        assert_eq!(slots.available_permits(), 0);
        let next = build_runtime(dir.path(), profile, engine.shared(), None).await;
        engine.store_runtime(next);
        assert!(store.write(&Identity::key("release").unwrap(), Some("go")));
        assert!(wait_until(Duration::from_secs(5), || slots.available_permits() == 1).await);
        assert_eq!(engine.scripts()[0].runs.outcomes["done"], 1);
        assert_eq!(engine.panels().await.unwrap()[0].display.title, "Initial");
        engine.stop_scripts().await;
    }

    #[tokio::test]
    async fn manual_evaluation_keeps_its_slot_when_the_caller_leaves() {
        let dir = tempfile::tempdir().unwrap();
        let profile = "[General]\nipv6 = false\n[Proxy]\n[Rule]\nFINAL,DIRECT\n";
        let engine =
            Engine::new(build_runtime(dir.path(), profile, EngineShared::default(), None).await);
        engine
            .start_scripts(test_script_options(dir.path(), 1))
            .unwrap();
        let slots = &engine.shared.scripts.get().unwrap().manual_slots;
        let _other_requests = slots
            .clone()
            .try_acquire_many_owned((manual::MAX_PENDING - 1) as u32)
            .unwrap();
        let store = Store::open(dir.path().join("scripts").join("store"));
        let ready = Identity::key("ready").unwrap();
        let release = Identity::key("release").unwrap();
        let caller = tokio::spawn({
            let engine = engine.clone();
            async move {
                engine
                    .evaluate_script(ScriptEvaluation::Mock {
                        kind: "generic",
                        argument: None,
                        timeout: 30,
                        text: r#"
                        $persistentStore.write("ready", "ready");
                        function check() {
                            if ($persistentStore.read("release")) $done();
                            else setTimeout(check, 20);
                        }
                        check();
                    "#,
                    })
                    .await
            }
        });
        assert!(wait_until(Duration::from_secs(5), || store.read(&ready).is_some()).await);
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        let next = || ScriptEvaluation::Mock {
            kind: "cron",
            argument: None,
            timeout: 1,
            text: "$done();",
        };
        assert_eq!(
            engine.evaluate_script(next()).await,
            Err(EvaluationError::Busy)
        );
        assert!(store.write(&release, Some("go")));
        assert!(
            wait_until(Duration::from_secs(5), || slots
                .clone()
                .try_acquire_owned()
                .is_ok())
            .await
        );
        assert_eq!(engine.evaluate_script(next()).await, Ok(Outcome::Done));
        engine.stop_scripts().await;
    }

    #[tokio::test]
    async fn engine_new_spawns_no_script_threads_until_start_scripts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ev.js"), "$done();").unwrap();
        let profile = "[General]\nipv6 = false\n[Proxy]\n[Rule]\nFINAL,DIRECT\n\
            [Script]\nev = type=event, event-name=engine-started, script-path=ev.js\n";
        let engine =
            Engine::new(build_runtime(dir.path(), profile, EngineShared::default(), None).await);

        let scripts = engine.scripts();
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0].runs, Counts::default());
        assert!(
            engine
                .fire_script_event(EventName::EngineStarted)
                .is_empty()
        );
        engine.stop_scripts().await;
    }

    #[tokio::test]
    async fn engine_fires_events_in_config_order_and_respects_scripting_switch() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("first.js"),
            "$persistentStore.write(($persistentStore.read(\"order\") || \"\") + \"first,\", \"order\"); $done();",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("second.js"),
            "$persistentStore.write(($persistentStore.read(\"order\") || \"\") + \"second,\", \"order\"); $persistentStore.write($event.name, \"ev_second\"); $done();",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("reloaded.js"),
            "$persistentStore.write($event.name, \"ev_reloaded\"); $done();",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("net.js"),
            "$persistentStore.write($event.name, \"ev_net\"); $done();",
        )
        .unwrap();
        let profile = "[General]\nipv6 = false\n[Proxy]\n[Rule]\nFINAL,DIRECT\n\
            [Script]\n\
            first = type=event, event-name=engine-started, script-path=first.js\n\
            second = type=event, event-name=engine-started, script-path=second.js\n\
            reloaded = type=event, event-name=profile-reloaded, script-path=reloaded.js\n\
            net = type=event, event-name=network-changed, script-path=net.js\n";
        let engine =
            Engine::new(build_runtime(dir.path(), profile, EngineShared::default(), None).await);
        // Concurrency 1 ensures FIFO execution strictly observes Config::scripts order.
        engine
            .start_scripts(test_script_options(dir.path(), 1))
            .unwrap();

        let started_handles = engine.fire_script_event(EventName::EngineStarted);
        assert_eq!(started_handles.len(), 2);
        for handle in started_handles {
            assert_eq!(handle.await, Outcome::Done);
        }

        let reloaded_handles = engine.fire_script_event(EventName::ProfileReloaded);
        assert_eq!(reloaded_handles.len(), 1);
        for handle in reloaded_handles {
            assert_eq!(handle.await, Outcome::Done);
        }

        let store = Store::open(dir.path().join("scripts").join("store"));
        assert_eq!(
            store.read(&Identity::key("order").unwrap()),
            Some("first,second,".to_string())
        );
        assert_eq!(
            store.read(&Identity::key("ev_second").unwrap()),
            Some("engine-started".to_string())
        );
        assert_eq!(
            store.read(&Identity::key("ev_reloaded").unwrap()),
            Some("profile-reloaded".to_string())
        );

        // Silent IPv6 privacy address rotation must NOT trigger network-changed scripts.
        engine.refresh_network_facts(NetworkFacts::default());
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(store.read(&Identity::key("ev_net").unwrap()), None);
        let net_status = engine
            .scripts()
            .into_iter()
            .find(|s| s.script.name == "net")
            .unwrap();
        assert_eq!(net_status.runs, Counts::default());

        // Real network change triggers network-changed scripts.
        engine.network_changed(NetworkFacts::default());
        assert!(
            wait_until(Duration::from_secs(3), || {
                engine
                    .scripts()
                    .into_iter()
                    .find(|s| s.script.name == "net")
                    .and_then(|s| s.runs.outcomes.get("done").copied())
                    == Some(1)
            })
            .await,
            "network-changed script must finish with done=1"
        );
        assert_eq!(
            store.read(&Identity::key("ev_net").unwrap()),
            Some("network-changed".to_string())
        );

        // Disabling scripting causes subsequent submissions to end as Disabled.
        engine.set_scripting(false).await;
        let disabled_handles = engine.fire_script_event(EventName::EngineStarted);
        assert_eq!(disabled_handles.len(), 2);
        for handle in disabled_handles {
            assert_eq!(handle.await, Outcome::Disabled);
        }
        for name in ["first", "second"] {
            let status = engine
                .scripts()
                .into_iter()
                .find(|s| s.script.name == name)
                .unwrap();
            assert_eq!(status.runs.outcomes.get("done"), Some(&1));
            assert_eq!(status.runs.outcomes.get("disabled"), Some(&1));
        }

        engine.stop_scripts().await;
    }

    #[tokio::test]
    async fn reload_swaps_cron_schedule_and_keeps_run_counts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("kept.js"), "$done();").unwrap();
        std::fs::write(
            dir.path().join("old.js"),
            "const prev = Number($persistentStore.read(\"old\") || \"0\"); $persistentStore.write(String(prev + 1), \"old\"); $done();",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("new.js"),
            "const prev = Number($persistentStore.read(\"new\") || \"0\"); $persistentStore.write(String(prev + 1), \"new\"); $done();",
        )
        .unwrap();
        let profile_v1 = "[General]\nipv6 = false\n[Proxy]\n[Rule]\nFINAL,DIRECT\n\
            [Script]\n\
            kept = type=event, event-name=engine-started, script-path=kept.js\n\
            cron-old = type=cron, cronexp=\"* * * * * *\", script-path=old.js\n";
        let engine =
            Engine::new(build_runtime(dir.path(), profile_v1, EngineShared::default(), None).await);
        engine
            .start_scripts(test_script_options(dir.path(), 2))
            .unwrap();

        let mut kept_handles = engine.fire_script_event(EventName::EngineStarted);
        assert_eq!(kept_handles.len(), 1);
        assert_eq!(kept_handles.pop().unwrap().await, Outcome::Done);

        let store = Store::open(dir.path().join("scripts").join("store"));
        assert!(
            wait_until(Duration::from_secs(4), || {
                engine
                    .scripts()
                    .into_iter()
                    .find(|s| s.script.name == "cron-old")
                    .and_then(|s| s.runs.outcomes.get("done").copied())
                    .unwrap_or(0)
                    >= 1
                    && store.read(&Identity::key("old").unwrap()).is_some()
            })
            .await,
            "cron-old must run before reload"
        );

        let profile_v2 = "[General]\nipv6 = false\n[Proxy]\n[Rule]\nFINAL,DIRECT\n\
            [Script]\n\
            kept = type=event, event-name=engine-started, script-path=kept.js\n\
            cron-new = type=cron, cronexp=\"* * * * * *\", script-path=new.js\n";
        let next = build_runtime(dir.path(), profile_v2, engine.shared(), None).await;
        engine.swap_runtime(next);

        assert!(
            wait_until(Duration::from_secs(4), || {
                engine
                    .scripts()
                    .into_iter()
                    .find(|s| s.script.name == "cron-new")
                    .and_then(|s| s.runs.outcomes.get("done").copied())
                    .unwrap_or(0)
                    >= 1
            })
            .await,
            "cron-new must run after swap_runtime"
        );
        let old_after_new1 = store.read(&Identity::key("old").unwrap());

        assert!(
            wait_until(Duration::from_secs(4), || {
                engine
                    .scripts()
                    .into_iter()
                    .find(|s| s.script.name == "cron-new")
                    .and_then(|s| s.runs.outcomes.get("done").copied())
                    .unwrap_or(0)
                    >= 2
            })
            .await,
            "cron-new must keep advancing"
        );
        let old_after_new2 = store.read(&Identity::key("old").unwrap());
        assert_eq!(
            old_after_new2, old_after_new1,
            "cron-old must stop firing after reload"
        );

        let kept_status = engine
            .scripts()
            .into_iter()
            .find(|s| s.script.name == "kept")
            .unwrap();
        assert_eq!(kept_status.runs.outcomes.get("done"), Some(&1));

        engine.stop_scripts().await;
    }

    #[tokio::test]
    async fn remote_script_text_comes_from_resource_manager_with_bom_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let server = TestServer::spawn().await;
        let bom_script = [
            b"\xEF\xBB\xBF".as_slice(),
            b"$persistentStore.write(\"bom-ok\", \"bom\"); $done();",
        ]
        .concat();
        server.set("/bom.js", bom_script);
        let closed = closed_tcp_port();
        let profile = format!(
            "[General]\nipv6 = false\n[Proxy]\n[Rule]\nFINAL,DIRECT\n\
            [Script]\n\
            bad = type=event, event-name=engine-started, script-path=http://127.0.0.1:{closed}/missing.js\n\
            good = type=event, event-name=engine-started, script-path={}\n",
            server.url("/bom.js")
        );
        let engine = Engine::new(
            build_runtime(dir.path(), &profile, EngineShared::default(), Some(&server)).await,
        );
        assert!(
            wait_until(Duration::from_secs(5), || {
                engine
                    .scripts()
                    .into_iter()
                    .find(|s| s.script.name == "good")
                    .is_some_and(|s| s.available)
            })
            .await,
            "remote script resource must become available"
        );

        engine
            .start_scripts(test_script_options(dir.path(), 2))
            .unwrap();
        let mut handles = engine.fire_script_event(EventName::EngineStarted);
        assert_eq!(handles.len(), 2);
        let good_handle = handles.pop().unwrap();
        let bad_handle = handles.pop().unwrap();
        assert_eq!(bad_handle.await, Outcome::Missing);
        assert_eq!(good_handle.await, Outcome::Done);

        let store = Store::open(dir.path().join("scripts").join("store"));
        assert_eq!(
            store.read(&Identity::key("bom").unwrap()),
            Some("bom-ok".to_string())
        );

        engine.stop_scripts().await;
    }

    #[tokio::test]
    async fn stop_scripts_interrupts_running_script_within_two_seconds() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("spin.js"),
            "$persistentStore.write(\"started\", \"spin\"); while (true) {}",
        )
        .unwrap();
        let profile = "[General]\nipv6 = false\n[Proxy]\n[Rule]\nFINAL,DIRECT\n\
            [Script]\n\
            spin = type=event, event-name=engine-started, script-path=spin.js, timeout=30\n";
        let engine =
            Engine::new(build_runtime(dir.path(), profile, EngineShared::default(), None).await);
        engine
            .start_scripts(test_script_options(dir.path(), 1))
            .unwrap();

        let mut handles = engine.fire_script_event(EventName::EngineStarted);
        assert_eq!(handles.len(), 1);
        let handle = handles.pop().unwrap();

        let store = Store::open(dir.path().join("scripts").join("store"));
        assert!(
            wait_until(Duration::from_secs(3), || {
                store.read(&Identity::key("spin").unwrap()).as_deref() == Some("started")
            })
            .await,
            "spin script must enter JS loop before stop_scripts"
        );

        let started_stop = Instant::now();
        engine.stop_scripts().await;
        let stop_elapsed = started_stop.elapsed();
        assert!(
            stop_elapsed < Duration::from_secs(2),
            "stop_scripts took {stop_elapsed:?}"
        );
        assert_eq!(handle.await, Outcome::Cancelled);
    }
}
