//! The name of the file an item of the persistent store or a script's log
//! lives in, and the writes that leave a file nobody else reads (phase 5 M2
//! design 7.2, 8).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// At most this many characters of the readable part of a name: enough to
/// tell two items apart by eye, short enough for the file systems that count
/// bytes (design 7.2).
const READABLE_MAX: usize = 48;

/// What tells the temporary files of one process apart. One of these for the
/// whole process, not one for each `Store`: two of them in one process (the
/// next generation's, or two tests') would each count from zero and each take
/// its own lock, and both would write one item's temporary file at once (the
/// phase 5 / M2a plan's execution record row 21).
static NEXT: AtomicU64 = AtomicU64::new(0);

/// The name of the file of `identity` (phase 5 M2 design 7.2): what of
/// `readable` is ASCII letters, digits, `-` and `_` (anything else becomes
/// `_`, at most 48 characters, `_` when nothing is left), then `-` and the
/// first 8 bytes of SHA-256 of `identity` as 16 lowercase hex digits.
pub(crate) fn file_name(readable: &str, identity: &str) -> String {
    let mut safe: String = readable
        .chars()
        .take(READABLE_MAX)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() {
        safe.push('_');
    }
    format!("{safe}-{}", digest(identity))
}

/// The 16 hex digits alone: what rurge's log says of an item.
pub(crate) fn digest(identity: &str) -> String {
    use sha2::{Digest as _, Sha256};

    let sum = Sha256::digest(identity.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &sum[..8] {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// Makes `dir` and its parents (`0o700` on Unix) if they are not there.
#[cfg(unix)]
pub(crate) fn create_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// `create_dir` on a platform without mode bits: the permissions of the data
/// directory are the directories' (Windows).
#[cfg(not(unix))]
pub(crate) fn create_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// Writes `bytes` to a temporary file beside `path` named
/// `{file}.{pid}.{n}.tmp` (`0o600` on Unix), then renames it over `path`.
/// A write that fails leaves no temporary file behind: a reader of `path`
/// finds the old bytes or the new, and never a half-written file.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    temporary.push(format!(".{}.{n}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let written =
        write_temporary(&temporary, bytes).and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        // nothing is left to be read again: the file this one was to replace
        // still holds the value that was there
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// Writes `bytes` to `temporary`, which the rename then puts in place: on
/// Unix as its owner's alone, since a store item is often a token and a log
/// is often a cookie.
#[cfg(unix)]
fn write_temporary(temporary: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    // `mode` reaches only a file this call makes: one that a run which ended
    // between the write and the rename left there keeps its own permissions,
    // and the rename would carry them over.
    if temporary.exists() {
        std::fs::set_permissions(temporary, std::fs::Permissions::from_mode(0o600))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(temporary)?;
    file.write_all(bytes)
}

/// `write_temporary` on a platform without mode bits: the permissions of the
/// store's directory are the file's (Windows).
#[cfg(not(unix))]
fn write_temporary(temporary: &Path, bytes: &[u8]) -> io::Result<()> {
    std::fs::write(temporary, bytes)
}

/// Opens `path` to append to it, making it if it is not there: on Unix as
/// its owner's alone, since a script's log is often a cookie (phase 5 M2
/// design 8).
#[cfg(unix)]
pub(crate) fn open_append(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

/// `open_append` on a platform without mode bits: the permissions of the
/// log's directory are the file's (Windows).
#[cfg(not(unix))]
pub(crate) fn open_append(path: &Path) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name is one every platform takes and one that tells two items apart
    /// (design 7.2): what is not an ASCII letter, a digit, `-` or `_` becomes
    /// one `_` a character, at most 48 characters, `_` when nothing is left,
    /// and then the digest, which two identities never share.
    #[test]
    fn file_names_are_safe_and_distinct() {
        let long = "x".repeat(300);
        let cases = [
            ("a/b".to_string(), "a_b-".to_string()),
            ("..".to_string(), "__-".to_string()),
            ("CON".to_string(), "CON-".to_string()),
            ("中文".to_string(), "__-".to_string()),
            (long.clone(), format!("{}-", "x".repeat(48))),
            (String::new(), "_-".to_string()),
        ];
        let mut names = Vec::new();
        for (readable, prefix) in &cases {
            let identity = format!("key:{readable}");
            let name = file_name(readable, &identity);
            let Some(digits) = name.strip_prefix(prefix.as_str()) else {
                panic!("{name} does not start with {prefix} ({readable:?})");
            };
            assert_eq!(digits.len(), 16, "{name} ({readable:?})");
            assert!(
                digits
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "{name} ({readable:?}) ends in lowercase hex digits"
            );
            names.push(name);
        }

        // the ones the plan spells out, and two items whose readable parts
        // are alike keep names of their own
        assert_eq!(file_name("CON", "key:CON"), "CON-e815928e6d233a1d");
        assert_eq!(file_name("x", "key:x"), "x-76b945435ce809f9");
        assert_eq!(digest("key:x"), "76b945435ce809f9");
        assert_eq!(digest("key:x").len(), 16);
        let distinct: std::collections::HashSet<&String> = names.iter().collect();
        assert_eq!(distinct.len(), names.len(), "{names:?}");

        // every one of them is a file each of the three platforms makes
        let dir = tempfile::tempdir().unwrap();
        for name in &names {
            std::fs::write(dir.path().join(name), b"v").unwrap();
        }
    }
}
