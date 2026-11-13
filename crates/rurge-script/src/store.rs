//! `$persistentStore`: one file an item, written whole or not at all (phase 5
//! M2 design 7).

use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::files;

/// The most a value may be (phase 5 M2 design 7.2: the manual's 32 MB, in
/// MiB).
pub const VALUE_MAX: usize = 32 * 1024 * 1024;

/// Which item of the store a script reads and writes (design 7.1).
/// `Debug` shows only the digest (`Identity(0fa88726d9e51ede)`): a key may
/// name a token.
#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    id: String,
    readable: String,
}

impl Identity {
    /// The item of a key a script gave; `None` for a key that is not a name
    /// without a path separator: empty, with `/`, `\` or NUL, `.` or `..`.
    pub fn key(key: &str) -> Option<Identity> {
        let plain =
            !key.is_empty() && key != "." && key != ".." && !key.contains(['/', '\\', '\0']);
        plain.then(|| Identity {
            id: format!("key:{key}"),
            readable: key.to_string(),
        })
    }

    /// The item the scripts of one `script-path` (as written, trimmed) share
    /// when they give no key; its file is named after the path's last segment
    /// (`rurge_config::script::name_of_path`).
    pub fn path(script_path: &str) -> Identity {
        let written = script_path.trim();
        Identity {
            id: format!("path:{written}"),
            readable: rurge_config::script::name_of_path(written).unwrap_or_default(),
        }
    }
}

impl std::fmt::Debug for Identity {
    /// A key names a token as often as not: what rurge's log says of an item
    /// is its digest and nothing else (design 7.2).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Identity({})", files::digest(&self.id))
    }
}

/// `$persistentStore`'s items, one file each under `dir` (design 7.2).
pub struct Store {
    dir: PathBuf,
    /// Held for every write, so that two renames never replace one file at
    /// once on a platform that says something about it (design 7.2).
    writing: Mutex<()>,
}

impl Store {
    /// Makes nothing: the directory is made by the first write.
    pub fn open(dir: PathBuf) -> Store {
        Store {
            dir,
            writing: Mutex::new(()),
        }
    }

    /// The value, or `None`: no file, larger than `VALUE_MAX`, not UTF-8 or
    /// unreadable.
    pub fn read(&self, id: &Identity) -> Option<String> {
        let path = self.path_of(id);
        let size = std::fs::metadata(&path).ok()?.len();
        if size > VALUE_MAX as u64 {
            tracing::debug!(
                "cannot read the persistent store item {}: it is larger than 32 MiB",
                files::digest(&id.id)
            );
            return None;
        }
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::debug!(
                    "cannot read the persistent store item {}: {error}",
                    files::digest(&id.id)
                );
                return None;
            }
        };
        match String::from_utf8(bytes) {
            Ok(value) => Some(value),
            Err(_) => {
                tracing::debug!(
                    "cannot read the persistent store item {}: it is not UTF-8",
                    files::digest(&id.id)
                );
                None
            }
        }
    }

    /// `Some` writes the value, `None` removes the item (an item that is not
    /// there is removed too); `false` when the value is larger than
    /// `VALUE_MAX` or the file cannot be written.
    pub fn write(&self, id: &Identity, value: Option<&str>) -> bool {
        // a write replaces the whole value and the last one wins, so one at a
        // time: two renames over one file would each say something different
        // about what happens to a reader on some platform (design 7.2)
        let _writing = self.lock();
        let path = self.path_of(id);
        let result = match value {
            Some(value) => {
                if value.len() > VALUE_MAX {
                    return false;
                }
                files::create_dir(&self.dir)
                    .and_then(|()| files::write_atomic(&path, value.as_bytes()))
            }
            None => match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            },
        };
        match result {
            Ok(()) => true,
            Err(error) => {
                tracing::debug!(
                    "cannot write the persistent store item {}: {error}",
                    files::digest(&id.id)
                );
                false
            }
        }
    }

    /// Where the item of `id` lives; its name is not the value's.
    fn path_of(&self, id: &Identity) -> PathBuf {
        self.dir.join(files::file_name(&id.readable, &id.id))
    }

    /// The write lock, also after a write that panicked: nothing it leaves
    /// half-done is the next write's to fix.
    fn lock(&self) -> MutexGuard<'_, ()> {
        self.writing.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files;
    use crate::log_capture::LogCapture;
    use std::path::Path;

    /// The names of the files under `dir`, sorted.
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn store_in(dir: &Path) -> Store {
        Store::open(dir.join("scripts/store"))
    }

    /// A key is a file name and nothing else: what would leave the directory
    /// or name a directory is refused (design 7.1).
    #[test]
    fn a_key_must_be_a_plain_name() {
        for refused in ["", "a/b", "a\\b", "a\0b", ".", ".."] {
            assert!(Identity::key(refused).is_none(), "{refused:?} is refused");
        }
        for accepted in ["a.b", "...", " x ", "中文"] {
            assert!(Identity::key(accepted).is_some(), "{accepted:?} is taken");
        }
    }

    /// A file system that does not tell `Token` from `token` must not make
    /// the two one item: the digest in the name is what tells them apart
    /// (design 7.2).
    #[test]
    fn two_keys_that_differ_only_in_case_are_two_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        let upper = Identity::key("Token").unwrap();
        let lower = Identity::key("token").unwrap();
        assert!(store.write(&upper, Some("one")));
        assert!(store.write(&lower, Some("two")));
        assert_eq!(
            names_in(&dir.path().join("scripts/store")),
            ["Token-ab694a53b21365fd", "token-253878b450f8c084"]
        );
        assert_eq!(store.read(&upper).as_deref(), Some("one"));
        assert_eq!(store.read(&lower).as_deref(), Some("two"));
    }

    /// A key named `path:a.js` and the item of the scripts whose
    /// `script-path` is `a.js` never meet: the two identities differ by their
    /// prefix, so their files differ (design 7.1).
    #[test]
    fn a_key_and_a_path_never_meet() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        let key = Identity::key("path:a.js").unwrap();
        let path = Identity::path("a.js");
        assert!(store.write(&key, Some("by key")));
        assert!(store.write(&path, Some("by path")));
        assert_eq!(names_in(&dir.path().join("scripts/store")).len(), 2);
        assert_eq!(store.read(&key).as_deref(), Some("by key"));
        assert_eq!(store.read(&path).as_deref(), Some("by path"));

        // the `script-path` as written: the same one with blanks around it
        assert_eq!(Identity::path(" a.js "), Identity::path("a.js"));
        // a URL's file is named after its last segment, without the query
        let url = Identity::path("https://h.test/x/a.js?t=1");
        let readable = url.readable.clone();
        assert!(
            files::file_name(&readable, &url.id).starts_with("a_js-"),
            "{readable:?}"
        );
    }

    /// A write puts the value in one file, a write of `None` takes it away,
    /// and nothing else is left behind.
    #[test]
    fn write_read_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        let item = dir.path().join("scripts/store");
        assert!(!item.exists(), "nothing is made before the first write");
        let id = Identity::key("k").unwrap();

        assert!(store.write(&id, Some("v")));
        assert!(item.is_dir(), "the write made the directory");
        assert_eq!(store.read(&id).as_deref(), Some("v"));
        let file = item.join(files::file_name("k", "key:k"));
        assert_eq!(std::fs::read(&file).unwrap(), b"v", "the value alone");

        assert!(store.write(&id, None));
        assert!(!file.exists(), "the item's file is gone");
        assert_eq!(store.read(&id), None);
        assert!(store.write(&id, None), "an item that is not there");
        assert!(
            names_in(&item).iter().all(|name| !name.ends_with(".tmp")),
            "{:?}",
            names_in(&item)
        );
    }

    /// A value is at most 32 MiB, and a file that grew larger than that or is
    /// not UTF-8 reads as nothing (design 7.2).
    #[test]
    fn the_32_mib_limit() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        let id = Identity::key("big").unwrap();
        let file = dir
            .path()
            .join("scripts/store")
            .join(files::file_name("big", "key:big"));

        let capture = LogCapture::start();
        let value = "a".repeat(VALUE_MAX);
        assert!(store.write(&id, Some(&value)), "{VALUE_MAX} bytes are kept");
        assert_eq!(store.read(&id).map(|v| v.len()), Some(VALUE_MAX));

        let larger = format!("{value}a");
        assert!(!store.write(&id, Some(&larger)), "one byte more is refused");
        assert_eq!(store.read(&id).map(|v| v.len()), Some(VALUE_MAX));

        std::fs::write(&file, larger.as_bytes()).unwrap();
        assert_eq!(store.read(&id), None, "a file larger than 32 MiB");
        std::fs::write(&file, [0xff, 0xfe]).unwrap();
        assert_eq!(store.read(&id), None, "a file that is not UTF-8");

        // what the two reads say, and nothing for the value that was refused
        // (P7 ③: a value over the limit is `false` without a line)
        assert_eq!(
            capture.lines(),
            [
                "DEBUG cannot read the persistent store item 7ad22831c5a00e1a: it is larger than 32 MiB",
                "DEBUG cannot read the persistent store item 7ad22831c5a00e1a: it is not UTF-8",
            ]
        );
    }

    /// Two writes of one item never mix: a reader finds one value or the next,
    /// and every temporary file is renamed away (design 7.2).
    #[test]
    fn writers_of_one_item_never_mix() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(store_in(dir.path()));
        let id = Arc::new(Identity::key("mixed").unwrap());
        let values: Vec<String> = (0..8u8)
            .map(|i| char::from(b'a' + i).to_string().repeat(64 * 1024))
            .collect();

        let stop = Arc::new(AtomicBool::new(false));
        let reader = {
            let store = Arc::clone(&store);
            let id = Arc::clone(&id);
            let values = values.clone();
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if let Some(value) = store.read(&id) {
                        assert!(values.contains(&value), "a value written whole");
                    }
                }
            })
        };
        let writers: Vec<_> = (0..8)
            .map(|i| {
                let store = Arc::clone(&store);
                let id = Arc::clone(&id);
                let value = values[i].clone();
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        assert!(store.write(&id, Some(&value)), "every write is done");
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        stop.store(true, Ordering::Relaxed);
        reader.join().unwrap();

        let last = store.read(&id).expect("a value after the last write");
        assert!(values.contains(&last), "the last write is one of them");
        let names = names_in(&dir.path().join("scripts/store"));
        assert!(
            names.iter().all(|name| !name.ends_with(".tmp")),
            "every temporary file is renamed: {names:?}"
        );
    }

    /// A key names a token as often as not: what a failure says is the digest,
    /// never the key or the value (design 7.2).
    #[test]
    fn a_failed_write_says_only_the_hash() {
        let dir = tempfile::tempdir().unwrap();
        // a file where the directory would be: no write can make it
        let blocked = dir.path().join("scripts");
        std::fs::write(&blocked, "not a directory").unwrap();
        let store = Store::open(blocked.join("store"));

        let capture = LogCapture::start();
        let id = Identity::key("S3CR3T-key").unwrap();
        assert!(!store.write(&id, Some("S3CR3T-value")), "the write fails");
        let lines = capture.lines();

        assert_eq!(lines.len(), 1, "one line: {lines:?}");
        assert!(
            lines[0].starts_with("DEBUG cannot write the persistent store item 0fa88726d9e51ede: "),
            "{lines:?}"
        );
        assert!(!lines[0].contains("S3CR3T"), "{lines:?}");
        assert_eq!(format!("{id:?}"), "Identity(0fa88726d9e51ede)");

        // the item's file is a directory with something in it: the read
        // fails (L4); the write's rename fails and the temporary file it
        // wrote is taken away again (L1, the execution record row 22); the
        // removal fails (L1); none of the three says the key
        drop(capture);
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        let items = dir.path().join("scripts/store");
        std::fs::create_dir_all(
            items
                .join(files::file_name("S3CR3T-key", "key:S3CR3T-key"))
                .join("inside"),
        )
        .unwrap();
        let capture = LogCapture::start();
        assert_eq!(store.read(&id), None, "a directory is no value");
        assert!(
            !store.write(&id, Some("S3CR3T-value")),
            "nor is it replaced"
        );
        assert!(!store.write(&id, None), "nor removed as a file");
        let lines = capture.lines();

        assert_eq!(lines.len(), 3, "{lines:?}");
        for (line, start) in lines.iter().zip([
            "DEBUG cannot read the persistent store item 0fa88726d9e51ede: ",
            "DEBUG cannot write the persistent store item 0fa88726d9e51ede: ",
            "DEBUG cannot write the persistent store item 0fa88726d9e51ede: ",
        ]) {
            assert!(line.starts_with(start), "{lines:?}");
        }
        assert!(
            !lines.iter().any(|line| line.contains("S3CR3T")),
            "{lines:?}"
        );
        assert_eq!(
            names_in(&items).len(),
            1,
            "no temporary file is left: {:?}",
            names_in(&items)
        );
    }

    /// What a script keeps there is often a token or a cookie: on Unix only
    /// its owner may read the file and look in the directories (design 7.2).
    #[cfg(unix)]
    #[test]
    fn the_store_is_its_owners_alone() {
        use std::os::unix::fs::PermissionsExt;

        fn mode_of(path: &Path) -> u32 {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        }

        let dir = tempfile::tempdir().unwrap();
        let scripts = dir.path().join("scripts");
        let store = store_in(dir.path());
        let id = Identity::key("token").unwrap();
        assert!(store.write(&id, Some("S3CR3T-value")));

        let file = scripts
            .join("store")
            .join(files::file_name("token", "key:token"));
        assert_eq!(mode_of(&file), 0o600, "the item is its owner's alone");
        assert_eq!(mode_of(&scripts), 0o700, "scripts/ is its owner's alone");
        assert_eq!(
            mode_of(&scripts.join("store")),
            0o700,
            "store/ is its owner's alone"
        );
    }
}
