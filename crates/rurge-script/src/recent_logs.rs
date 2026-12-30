use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use crate::logs::{LOG_MAX, RECORD_MAX};

const MAX_SESSIONS: usize = 128;

/// A snapshot of one execution, which may still be running.
#[derive(Clone)]
pub struct SessionLog {
    pub session_id: Arc<str>,
    pub text: String,
    pub truncated: bool,
}

/// Named executions in start order. Appending never moves a run.
#[derive(Default)]
pub struct RecentLogs {
    history: Mutex<History>,
}

#[derive(Default)]
struct History {
    runs: VecDeque<Run>,
    live_or_retained_ids: HashMap<u32, Weak<str>>,
    bytes: usize,
}

struct Run {
    name: String,
    log: SessionLog,
}

impl Run {
    fn matches(&self, name: &str, session: Option<&str>) -> bool {
        self.name == name && session.is_none_or(|id| self.log.session_id.as_ref() == id)
    }

    fn bytes(&self) -> usize {
        self.name.len() + self.log.session_id.len() + self.log.text.len()
    }
}

impl History {
    fn trim(&mut self) {
        while self.runs.len() > MAX_SESSIONS || self.bytes > LOG_MAX as usize {
            let oldest = self.runs.pop_front().expect("over budget with no runs");
            self.bytes -= oldest.bytes();
        }
    }
}

impl RecentLogs {
    fn lock(&self) -> MutexGuard<'_, History> {
        self.history.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn start(&self, name: &str, mut seed: u32) -> Arc<str> {
        if name.is_empty() || name.len() + 8 > LOG_MAX as usize {
            return format!("{seed:08x}").into();
        }
        let name = name.to_owned();
        let mut history = self.lock();
        history
            .live_or_retained_ids
            .retain(|_, id| id.strong_count() > 0);
        while history.live_or_retained_ids.contains_key(&seed) {
            seed = seed.wrapping_add(1);
        }
        let session: Arc<str> = format!("{seed:08x}").into();
        history
            .live_or_retained_ids
            .insert(seed, Arc::downgrade(&session));
        let run = Run {
            name,
            log: SessionLog {
                session_id: session.clone(),
                text: String::new(),
                truncated: false,
            },
        };
        history.bytes += run.bytes();
        history.runs.push_back(run);
        history.trim();
        session
    }

    pub(crate) fn append(&self, name: &str, session: &str, text: &str) {
        let mut history = self.lock();
        let Some(run) = history
            .runs
            .iter_mut()
            .rfind(|r| r.matches(name, Some(session)))
        else {
            return;
        };
        let log = &mut run.log;
        if log.truncated {
            return;
        }
        let before = log.text.len();
        let room = RECORD_MAX - before;
        let record_bytes = text.len() + 1;
        if record_bytes <= room {
            log.text.push_str(text);
            log.text.push('\n');
        } else {
            let mut end = room;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            log.text.push_str(&text[..end]);
            log.truncated = true;
        }
        let added = log.text.len() - before;
        history.bytes += added;
        history.trim();
    }

    /// With no session ID, return the last run started under this name.
    pub fn get(&self, name: &str, session: Option<&str>) -> Option<SessionLog> {
        self.lock()
            .runs
            .iter()
            .rfind(|run| run.matches(name, session))
            .map(|run| run.log.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_follows_start_order_even_when_a_silent_run_overlaps_an_earlier_one() {
        let logs = RecentLogs::default();
        let first = logs.start("a", u32::MAX);
        let second = logs.start("a", u32::MAX);
        assert_ne!(first, second);
        let other = logs.start("b", u32::MAX);
        logs.append("a", &first, "old\n[00000000] forged");
        logs.append("b", &other, "other");
        let latest = logs.get("a", None).unwrap();
        assert_eq!(latest.session_id, second);
        assert_eq!(latest.text, "");
        assert_eq!(
            logs.get("a", Some(&first)).unwrap().text,
            "old\n[00000000] forged\n"
        );
        assert_eq!(logs.get("b", None).unwrap().text, "other\n");
        let mock = logs.start("", 7);
        logs.append("", &mock, "unlisted");
        assert!(logs.get("", None).is_none());
    }

    #[test]
    fn output_is_a_utf8_prefix_including_message_separators() {
        let logs = RecentLogs::default();
        let id = logs.start("a", 0);
        logs.append("a", &id, &"x".repeat(RECORD_MAX - 1));
        let exact = logs.get("a", None).unwrap();
        assert_eq!(exact.text.len(), RECORD_MAX);
        assert!(exact.text.ends_with('\n') && !exact.truncated);
        logs.append("a", &id, "");
        assert!(logs.get("a", None).unwrap().truncated);
        let next = logs.start("a", 1);
        logs.append("a", &next, &"x".repeat(RECORD_MAX - 3));
        logs.append("a", &next, "a界");
        logs.append("a", &next, "b");
        let log = logs.get("a", None).unwrap();
        assert!(log.truncated);
        assert_eq!(log.text.len(), RECORD_MAX - 1);
        assert!(log.text.ends_with("\na"));
    }

    #[test]
    fn an_evicted_run_still_writing_cannot_log_to_a_new_run() {
        let logs = RecentLogs::default();
        let old = logs.start("a", 7);
        for i in 0..MAX_SESSIONS {
            logs.start("b", 100 + i as u32);
        }
        assert!(logs.get("a", None).is_none());
        let new = logs.start("a", 7);
        logs.append("a", &old, "late");
        logs.append("a", &new, "fresh");
        assert_eq!(logs.get("a", None).unwrap().text, "fresh\n");
        drop(old);
        assert_eq!(logs.start("a", 7).as_ref(), "00000007");
    }

    #[test]
    fn old_runs_stay_evicted_under_both_limits() {
        let logs = RecentLogs::default();
        let first = logs.start("first", 0);
        for i in 0..MAX_SESSIONS {
            logs.start("b", i as u32);
        }
        logs.append("first", &first, "late");
        assert!(logs.get("first", None).is_none());

        let logs = RecentLogs::default();
        let first = logs.start("a", 1);
        let chunk = "a".repeat(RECORD_MAX - 1);
        logs.append("a", &first, &chunk);
        for i in 2..=4 {
            let next = logs.start("a", i);
            logs.append("a", &next, &chunk);
        }
        assert!(logs.get("a", Some(&first)).is_none());
        assert_eq!(
            logs.get("a", Some("00000002")).unwrap().text.len(),
            RECORD_MAX
        );
        logs.append("a", &first, "late");
        assert_eq!(logs.get("a", None).unwrap().session_id.as_ref(), "00000004");
    }
}
