//! A script's log: one file a script, one record a line, turned over at 2 MiB
//! (phase 5 M2 design 8).

pub use crate::recent_logs::{RecentLogs, SessionLog};

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::files;

/// The most of a record's text that is kept (design 8: the manual's 512 KB).
pub const RECORD_MAX: usize = 512 * 1024;

/// The size at which a log is turned over (design 8).
pub const LOG_MAX: u64 = 2 * 1024 * 1024;

/// What a record over `RECORD_MAX` ends with, so that what is kept says so.
pub const CUT: &str = " [truncated]";

/// Each script's log under `dir`, one file per script name (design 8).
pub struct Logs {
    pub recent: Arc<RecentLogs>,
    dir: PathBuf,
    /// One lock a file, so that one record of a script is not written inside
    /// another's (design 8).
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// The scripts whose log this `Logs` has failed to write once: the first
    /// failure is said in rurge's log, later ones only at DEBUG.
    warned: Mutex<HashSet<String>>,
}

impl Logs {
    pub fn open(dir: PathBuf) -> Logs {
        Logs {
            recent: Arc::default(),
            dir,
            locks: Mutex::new(HashMap::new()),
            warned: Mutex::new(HashSet::new()),
        }
    }

    /// Appends `[{session}] {text}` and a newline to the log of the script
    /// `name`; a failure is said in rurge's log, never returned.
    pub fn write(&self, name: &str, session: &str, text: &str) {
        let identity = format!("name:{name}");
        let file = files::file_name(name, &identity);
        let lock = self.lock_of(&file);
        // one record of this script at a time: its size is read, the file
        // turned over and the record written without another one between
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        self.recent.append(name, session, text);
        if let Err(error) = self.append(&file, session, text) {
            self.say(name, &error);
        }
    }

    /// The lock of one file, made the first time a record goes to it.
    fn lock_of(&self, file: &str) -> Arc<Mutex<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        match locks.entry(file.to_string()) {
            Entry::Occupied(entry) => entry.get().clone(),
            Entry::Vacant(entry) => entry.insert(Arc::new(Mutex::new(()))).clone(),
        }
    }

    /// The three steps under the lock: look at the size, turn the log over,
    /// append the record.
    fn append(&self, file: &str, session: &str, text: &str) -> io::Result<()> {
        files::create_dir(&self.dir)?;
        let record = record(session, text);
        let current = self.dir.join(format!("{file}.log"));
        // a file that is there and would grow over `LOG_MAX` with this record
        // becomes `.log.1` first, so that no file is larger than `LOG_MAX`
        // (design 8, the phase 5 / M2a plan's execution record row 6)
        let size = match std::fs::metadata(&current) {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error),
        };
        if size > 0 && size + record.len() as u64 > LOG_MAX {
            std::fs::rename(&current, self.dir.join(format!("{file}.log.1")))?;
        }
        let mut log = files::open_append(&current)?;
        log.write_all(&record)
    }

    /// The failure, said the first time for this script at WARN and after
    /// that at DEBUG: a script that logs to a path that cannot be written
    /// says so once a process, not once a record.
    fn say(&self, name: &str, error: &io::Error) {
        let mut warned = self.warned.lock().unwrap_or_else(PoisonError::into_inner);
        if warned.insert(name.to_string()) {
            tracing::warn!("cannot write the log of script `{name}`: {error}");
        } else {
            tracing::debug!("cannot write the log of script `{name}`: {error}");
        }
    }
}

/// Cuts `text` to at most [`RECORD_MAX`] bytes on a UTF-8 character boundary
/// and appends [`CUT`] when truncated (`phase 5 M2 design 8`).
pub(crate) fn truncate_record(text: &str) -> Cow<'_, str> {
    if text.len() <= RECORD_MAX {
        return Cow::Borrowed(text);
    }
    let mut end = RECORD_MAX;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + CUT.len());
    out.push_str(&text[..end]);
    out.push_str(CUT);
    Cow::Owned(out)
}

/// One record: the session in brackets, the text as far as it is kept, and a
/// newline. The limit counts the text alone; a text over it is cut on a
/// character's edge so that the file stays UTF-8 (design 8).
fn record(session: &str, text: &str) -> Vec<u8> {
    let body = truncate_record(text);
    let mut record = Vec::with_capacity(session.len() + body.len() + 4);
    record.push(b'[');
    record.extend_from_slice(session.as_bytes());
    record.extend_from_slice(b"] ");
    record.extend_from_slice(body.as_bytes());
    record.push(b'\n');
    record
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files;
    use crate::log_capture::LogCapture;
    use std::path::Path;

    fn logs_in(dir: &Path) -> Logs {
        Logs::open(dir.join("scripts/logs"))
    }

    /// The file of the script `name` in `dir`.
    fn file_of(dir: &Path, name: &str) -> PathBuf {
        dir.join("scripts/logs").join(format!(
            "{}.log",
            files::file_name(name, &format!("name:{name}"))
        ))
    }

    /// A record is the session in brackets, the text as it was given (its own
    /// newlines and all) and a newline (design 8).
    #[test]
    fn a_record_is_prefixed_and_kept_whole() {
        let dir = tempfile::tempdir().unwrap();
        let logs = logs_in(dir.path());
        logs.write("job", "s1", "line one\nline two");
        logs.write("job", "s2", "x");
        logs.write("a/b", "s1", "y");

        let job = dir.path().join("scripts/logs/job-867420d117bd3a6d.log");
        assert_eq!(
            std::fs::read_to_string(job).unwrap(),
            "[s1] line one\nline two\n[s2] x\n"
        );
        assert!(
            dir.path()
                .join("scripts/logs/a_b-4e5011a57f2c449f.log")
                .is_file(),
            "a name that is not a file name still names one file"
        );
    }

    /// A record is at most `RECORD_MAX` bytes of text, cut on a character's
    /// edge, so that the file is UTF-8 as a whole (design 8).
    #[test]
    fn a_long_record_is_cut_on_a_char_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let logs = logs_in(dir.path());
        let file = file_of(dir.path(), "cut");

        let exact = "a".repeat(RECORD_MAX);
        logs.write("cut", "s", &exact);
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text, format!("[s] {exact}\n"));
        assert!(!text.contains("[truncated]"), "exactly the most is kept");

        // 524289 bytes: the byte at 524288 falls inside the last `é`
        let long = format!("a{}", "é".repeat(262_144));
        logs.write("cut", "s", &long);
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            text,
            format!("[s] {exact}\n[s] a{} [truncated]\n", "é".repeat(262_143))
        );
        assert!(std::str::from_utf8(&std::fs::read(&file).unwrap()).is_ok());
    }

    /// A log turns over before a record would take it over 2 MiB: the file
    /// that was there becomes `.log.1`, one `.1` a script (design 8).
    #[test]
    fn the_log_turns_over_at_2_mib() {
        let dir = tempfile::tempdir().unwrap();
        let logs = logs_in(dir.path());
        let text = "a".repeat(RECORD_MAX);
        for i in 1..=7 {
            logs.write("big", &format!("s{i}"), &text);
        }

        let file = file_of(dir.path(), "big");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("[s7] {text}\n")
        );
        let turned = file.with_extension("log.1");
        assert_eq!(
            std::fs::read_to_string(&turned).unwrap(),
            format!("[s4] {text}\n[s5] {text}\n[s6] {text}\n")
        );
        assert!(!file.with_extension("log.2").exists(), "one `.1` a script");
        for path in [&file, &turned] {
            let size = std::fs::metadata(path).unwrap().len();
            assert!(size <= LOG_MAX, "{path:?} holds {size} bytes");
        }
    }

    /// Two scripts of one name may log at once: one record is not written
    /// inside another's (design 8).
    #[test]
    fn writers_of_one_log_never_interleave() {
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let logs = Arc::new(logs_in(dir.path()));
        let writers: Vec<_> = (0..8u8)
            .map(|i| {
                let logs = Arc::clone(&logs);
                std::thread::spawn(move || {
                    let session = format!("t{i}");
                    let text = char::from(b'a' + i).to_string().repeat(1000);
                    for _ in 0..100 {
                        logs.write("interleaved", &session, &text);
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }

        let text = std::fs::read_to_string(file_of(dir.path(), "interleaved")).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 800, "one record a line");
        for line in &lines {
            let (session, record) = line
                .strip_prefix('[')
                .and_then(|rest| rest.split_once("] "))
                .unwrap_or_else(|| panic!("{line:?} is a whole record"));
            assert_eq!(session.len(), 2, "{line:?}");
            assert_eq!(record.len(), 1000, "{session} writes all 1000");
            let letter = record.as_bytes()[0];
            assert!((b'a'..=b'h').contains(&letter), "{session} writes its own");
            assert!(
                record.bytes().all(|b| b == letter),
                "{session} writes nothing of another thread's"
            );
        }
        for i in 0..8 {
            let prefix = format!("[t{i}] ");
            assert_eq!(
                lines
                    .iter()
                    .filter(|line| line.starts_with(&prefix))
                    .count(),
                100,
                "every record of t{i}"
            );
        }
    }

    /// A script may log a token: what a failure says is the script's name and
    /// the system's words, and the first failure of a script is the one said
    /// at WARN (design 8).
    #[test]
    fn a_failed_log_write_warns_once() {
        let dir = tempfile::tempdir().unwrap();
        // a file where the directory would be: no write can make it
        let blocked = dir.path().join("scripts");
        std::fs::write(&blocked, "not a directory").unwrap();
        let logs = Logs::open(blocked.join("logs"));

        let capture = LogCapture::start();
        logs.write("a", "s", "S3CR3T-text");
        logs.write("a", "s", "S3CR3T-text");
        logs.write("b", "s", "x");
        let lines = capture.lines();

        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(
            lines[0].starts_with("WARN cannot write the log of script `a`: "),
            "{lines:?}"
        );
        assert!(
            lines[1].starts_with("DEBUG cannot write the log of script `a`: "),
            "{lines:?}"
        );
        assert!(
            lines[2].starts_with("WARN cannot write the log of script `b`: "),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("S3CR3T")),
            "{lines:?}"
        );
    }

    /// A script writes tokens into its own log: on Unix only its owner may
    /// read the file and look in the directory (design 8).
    #[cfg(unix)]
    #[test]
    fn the_logs_are_their_owners_alone() {
        use std::os::unix::fs::PermissionsExt;

        fn mode_of(path: &Path) -> u32 {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        }

        let dir = tempfile::tempdir().unwrap();
        let logs = logs_in(dir.path());
        logs.write("token", "s", "S3CR3T-text");

        assert_eq!(
            mode_of(&file_of(dir.path(), "token")),
            0o600,
            "the log is its owner's alone"
        );
        assert_eq!(
            mode_of(&dir.path().join("scripts/logs")),
            0o700,
            "logs/ is its owner's alone"
        );
    }
}
