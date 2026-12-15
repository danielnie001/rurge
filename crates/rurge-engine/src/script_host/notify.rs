//! `$notification` (`phase 5 M4 design 6`): the guard that a script started by
//! a notification event may not post one (FR-SCR-10), the monotonic
//! `identifier`, the two graded lines rurge's own log gets, and the
//! `NotificationSink` a notification is handed to.
//!
//! Nothing a notification carries is printed by rurge above DEBUG: the
//! `title`, the `subtitle`, the `body` and the `script-options` of one may be
//! anything the script was given (phase 5 design P5-D24).

use rurge_script::host::{Notification, NotifyError, ScriptCaller};
use rurge_script::logs::Logs;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// One notification that was posted (design 6.3): what a `NotificationSink`
/// receives, the text fields as they came and the options the caller passed.
#[derive(Clone, PartialEq, Eq)]
pub struct NotificationEvent {
    pub identifier: String,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub body: Option<String>,
    pub script_options: Option<serde_json::Map<String, serde_json::Value>>,
    /// The script that posted it; `None` when the poster was not named.
    pub source_script: Option<String>,
}

impl fmt::Debug for NotificationEvent {
    /// What each text is like and how many options there are; never a text and
    /// never an option's value (design 6.3, P5-D24). The posting script is
    /// named as the log lines name it: a text that is no name — a URL with a
    /// token in it — prints as `<script>`, while the field itself keeps the
    /// name the daemon runs the notification event scripts with.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn len(text: &Option<String>) -> Option<usize> {
            text.as_ref().map(String::len)
        }
        f.debug_struct("NotificationEvent")
            .field("identifier", &self.identifier)
            .field("title_len", &len(&self.title))
            .field("subtitle_len", &len(&self.subtitle))
            .field("body_len", &len(&self.body))
            .field(
                "script_options_keys",
                &self.script_options.as_ref().map(serde_json::Map::len),
            )
            .field(
                "source_script",
                &self.source_script.as_deref().map(super::safe_name),
            )
            .finish()
    }
}

/// Where a posted notification goes (design 6.3). The daemon registers the
/// one that runs the notification event scripts (M4b); the tests register one
/// that records.
pub trait NotificationSink: Send + Sync {
    fn on_notification(&self, event: NotificationEvent);
}

/// Every notification of one engine goes through this (design 6.2, 6.3): the
/// `identifier` counter, the sink in use, and the post itself.
pub struct NotificationHub {
    next_id: AtomicU64,
    sink: arc_swap::ArcSwapOption<Arc<dyn NotificationSink>>,
}

impl NotificationHub {
    pub fn new() -> Self {
        NotificationHub {
            next_id: AtomicU64::new(1),
            sink: arc_swap::ArcSwapOption::empty(),
        }
    }

    /// Registers the sink notifications go to; it replaces one that was set.
    pub fn set_sink(&self, sink: Arc<dyn NotificationSink>) {
        self.sink.store(Some(Arc::new(sink)));
    }

    /// Posts nothing anywhere any more (a reload that turned notifications
    /// off, or the end of a run).
    pub fn clear_sink(&self) {
        self.sink.store(None);
    }

    /// Posts `note` for `caller` (design 6.1, 6.3): the guard first, then the
    /// size limit, then the script's own log line, rurge's two lines and the
    /// sink. A refused post writes nothing anywhere and counts nothing.
    pub fn post(
        &self,
        caller: &ScriptCaller,
        note: Notification,
        logs: Option<&Logs>,
    ) -> Result<String, NotifyError> {
        if caller.is_notification_event {
            return Err(NotifyError::ForbiddenInNotificationEvent);
        }
        if note.approx_bytes() > rurge_script::host::NOTIFICATION_MAX_BYTES {
            return Err(NotifyError::TooLarge);
        }
        let number = self.next_id.fetch_add(1, Ordering::Relaxed);
        let identifier = format!("rurge-script-{number}");

        if let Some(logs) = logs {
            let texts: Vec<&str> = [&note.title, &note.subtitle, &note.body]
                .into_iter()
                .filter_map(|text| text.as_deref())
                .filter(|text| !text.is_empty())
                .collect();
            let line = if texts.is_empty() {
                format!("notification [{identifier}]")
            } else {
                format!("notification [{identifier}]: {}", texts.join(" | "))
            };
            logs.write(&caller.name, &caller.session_id, &line);
        }

        tracing::info!(
            script = %super::safe_name(&caller.name),
            identifier = %identifier,
            "script posted a notification"
        );
        tracing::debug!(
            script = %super::safe_name(&caller.name),
            identifier = %identifier,
            title = ?note.title,
            subtitle = ?note.subtitle,
            body = ?note.body,
            "script notification details"
        );

        if let Some(sink) = current(self) {
            sink.on_notification(NotificationEvent {
                identifier: identifier.clone(),
                title: note.title,
                subtitle: note.subtitle,
                body: note.body,
                script_options: note.script_options,
                source_script: Some(caller.name.to_string()),
            });
        }
        Ok(identifier)
    }
}

impl Default for NotificationHub {
    fn default() -> Self {
        NotificationHub::new()
    }
}

/// What the sink in use is, if one is.
fn current(hub: &NotificationHub) -> Option<Arc<Arc<dyn NotificationSink>>> {
    hub.sink.load_full()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rurge_config::Reach;
    use std::io;
    use std::path::Path;
    use std::sync::Mutex;

    fn caller(name: &str, notification_event: bool) -> ScriptCaller {
        ScriptCaller {
            name: name.into(),
            session_id: "s1".into(),
            reach: Reach::Anywhere,
            is_notification_event: notification_event,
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

    /// Everything a script log directory holds, one string a file.
    fn script_logs(dir: &Path) -> Vec<String> {
        let mut texts = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return texts;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_file() {
                texts.push(std::fs::read_to_string(&path).unwrap_or_default());
            }
        }
        texts
    }

    /// A sink that keeps every notification it was handed.
    #[derive(Default)]
    struct Recorded(Mutex<Vec<NotificationEvent>>);

    impl NotificationSink for Recorded {
        fn on_notification(&self, event: NotificationEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    fn options(pairs: &[(&str, &str)]) -> Option<serde_json::Map<String, serde_json::Value>> {
        let mut map = serde_json::Map::new();
        for (key, value) in pairs {
            map.insert((*key).to_string(), serde_json::json!(value));
        }
        Some(map)
    }

    /// A post writes the script's own log line, says `INFO` without any of the
    /// notification's text, says `DEBUG` with the texts (and still without the
    /// options), and the identifiers are the next ones from one.
    #[test]
    fn notification_post_writes_script_log_tiered_engine_logs_and_monotonic_ids() {
        let dir = tempfile::tempdir().unwrap();
        let logs = Logs::open(dir.path().to_path_buf());
        let hub = NotificationHub::new();
        let note = |body: &str| Notification {
            title: Some("Hello".to_string()),
            subtitle: None,
            body: Some(body.to_string()),
            script_options: options(&[("action", "S3CR3T")]),
        };
        let log = LogCapture::start();
        let first = hub
            .post(&caller("mine", false), note("the body text"), Some(&logs))
            .unwrap();
        let second = hub
            .post(&caller("mine", false), note("the body text"), Some(&logs))
            .unwrap();
        assert_eq!(first, "rurge-script-1");
        assert_eq!(second, "rurge-script-2");

        let written = script_logs(dir.path());
        assert_eq!(written.len(), 1, "{written:?}");
        assert!(
            written[0].contains("[s1] notification [rurge-script-1]: Hello | the body text"),
            "{}",
            written[0]
        );
        assert!(
            written[0].contains("[s1] notification [rurge-script-2]: Hello | the body text"),
            "{}",
            written[0]
        );

        let said = log.lines();
        let info: Vec<_> = said
            .iter()
            .filter(|line| line.starts_with("INFO"))
            .collect();
        assert_eq!(info.len(), 2, "{said:?}");
        assert!(
            info[0].contains("script posted a notification"),
            "{}",
            info[0]
        );
        assert!(info[0].contains("identifier=rurge-script-1"), "{}", info[0]);
        assert!(info[1].contains("identifier=rurge-script-2"), "{}", info[1]);
        for line in &info {
            assert!(!line.contains("Hello"), "{line}");
            assert!(!line.contains("the body text"), "{line}");
            assert!(!line.contains("S3CR3T"), "{line}");
        }
        let debug: Vec<_> = said
            .iter()
            .filter(|line| line.starts_with("DEBUG"))
            .collect();
        assert_eq!(debug.len(), 2, "{said:?}");
        assert!(debug[0].contains("the body text"), "{}", debug[0]);
        assert!(debug[0].contains("Hello"), "{}", debug[0]);
        for line in &debug {
            assert!(!line.contains("S3CR3T"), "{line}");
            assert!(!line.contains("script_options"), "{line}");
        }
    }

    /// A post hands the whole event to the sink (design 6.3), and the event
    /// says nothing of what a notification carries when it is printed.
    #[test]
    fn notification_post_dispatches_full_event_to_sink_and_debug_redacts() {
        let hub = NotificationHub::new();
        let sink = Arc::new(Recorded::default());
        hub.set_sink(sink.clone());
        let note = Notification {
            title: Some("Title".to_string()),
            subtitle: None,
            body: Some("S3CR3T body".to_string()),
            script_options: options(&[("text", "S3CR3T")]),
        };
        assert_eq!(
            hub.post(&caller("mine", false), note, None).unwrap(),
            "rurge-script-1"
        );
        let events = sink.0.lock().unwrap();
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.identifier, "rurge-script-1");
        assert_eq!(event.title.as_deref(), Some("Title"));
        assert_eq!(event.subtitle, None);
        assert_eq!(event.body.as_deref(), Some("S3CR3T body"));
        assert_eq!(event.script_options, options(&[("text", "S3CR3T")]));
        assert_eq!(event.source_script.as_deref(), Some("mine"));
        let shown = format!("{event:?}");
        assert!(!shown.contains("S3CR3T"), "{shown}");
        assert!(shown.contains("identifier: \"rurge-script-1\""), "{shown}");
        assert!(shown.contains("body_len: Some(11)"), "{shown}");
        assert!(shown.contains("script_options_keys: Some(1)"), "{shown}");
        assert!(shown.contains("source_script: Some(\"mine\")"), "{shown}");
        drop(events);

        // a script the profile may name by a URL with a token in it: the event
        // keeps the name for the daemon, the printed form says `<script>`
        let url = "https://example.com/s.js?token=S3CR3T";
        assert_eq!(
            hub.post(&caller(url, false), Notification::default(), None)
                .unwrap(),
            "rurge-script-2"
        );
        let events = sink.0.lock().unwrap();
        assert_eq!(events.len(), 2);
        let named = &events[1];
        assert_eq!(named.source_script.as_deref(), Some(url));
        let shown = format!("{named:?}");
        assert!(!shown.contains("S3CR3T"), "{shown}");
        assert!(
            shown.contains("source_script: Some(\"<script>\")"),
            "{shown}"
        );
        drop(events);

        hub.clear_sink();
        hub.post(&caller("mine", false), Notification::default(), None)
            .unwrap();
        assert_eq!(
            sink.0.lock().unwrap().len(),
            2,
            "nothing goes to a cleared sink"
        );
    }

    /// A script started by a notification event may not post one (FR-SCR-10):
    /// the refusal is the fixed text, and nothing at all happened — no log
    /// file, no log line, no sink call, and the next identifier is still the
    /// first one.
    #[test]
    fn notification_post_forbidden_in_notification_event_with_zero_side_effects() {
        let dir = tempfile::tempdir().unwrap();
        let logs = Logs::open(dir.path().to_path_buf());
        let hub = NotificationHub::new();
        let sink = Arc::new(Recorded::default());
        hub.set_sink(sink.clone());
        let log = LogCapture::start();
        let refused = hub.post(
            &caller("mine", true),
            Notification {
                title: Some("S3CR3T".to_string()),
                ..Notification::default()
            },
            Some(&logs),
        );
        assert_eq!(refused, Err(NotifyError::ForbiddenInNotificationEvent));
        assert_eq!(
            NotifyError::ForbiddenInNotificationEvent.to_string(),
            "calling $notification.post inside a notification event script is not allowed"
        );
        assert!(script_logs(dir.path()).is_empty(), "no script log file");
        assert!(log.lines().is_empty(), "{:?}", log.lines());
        assert!(sink.0.lock().unwrap().is_empty(), "nothing was dispatched");
        assert_eq!(
            hub.post(&caller("mine", false), Notification::default(), None)
                .unwrap(),
            "rurge-script-1"
        );
    }

    /// A notification over the size limit is refused whole (design 6.2), with
    /// nothing written anywhere either.
    #[test]
    fn notification_post_rejects_payload_over_4_mib() {
        let dir = tempfile::tempdir().unwrap();
        let logs = Logs::open(dir.path().to_path_buf());
        let hub = NotificationHub::new();
        let sink = Arc::new(Recorded::default());
        hub.set_sink(sink.clone());
        let big = Notification {
            title: Some("a".repeat(4 * 1024 * 1024 + 1)),
            ..Notification::default()
        };
        let log = LogCapture::start();
        assert_eq!(
            hub.post(&caller("mine", false), big, Some(&logs)),
            Err(NotifyError::TooLarge)
        );
        assert!(script_logs(dir.path()).is_empty(), "no script log file");
        assert!(log.lines().is_empty(), "{:?}", log.lines());
        assert!(sink.0.lock().unwrap().is_empty(), "nothing was dispatched");
        assert_eq!(
            hub.post(&caller("mine", false), Notification::default(), None)
                .unwrap(),
            "rurge-script-1"
        );
    }

    /// A script whose name is no name (a URL with a token in it) is named
    /// `<script>` in the log, and nothing of the name is written.
    #[test]
    fn notification_post_redacts_non_plain_script_name_in_logs() {
        let hub = NotificationHub::new();
        let log = LogCapture::start();
        assert_eq!(
            hub.post(
                &caller("https://example.com/s.js?token=S3CR3T", false),
                Notification::default(),
                None,
            )
            .unwrap(),
            "rurge-script-1"
        );
        let said = log.lines();
        let info: Vec<_> = said
            .iter()
            .filter(|line| line.starts_with("INFO"))
            .collect();
        assert_eq!(info.len(), 1, "{said:?}");
        assert!(info[0].contains("script=<script>"), "{}", info[0]);
        assert!(!info[0].contains("S3CR3T"), "{}", info[0]);
        assert!(said.iter().all(|line| !line.contains("S3CR3T")), "{said:?}");
    }
}
