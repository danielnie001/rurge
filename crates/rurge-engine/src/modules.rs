//! The modules of a data directory (`phase 5 M1 design 10`): the state file
//! that says which are turned on and with which argument values, and the
//! installed files it names.
//!
//! This side only reads (`phase 5 M1 design 10.2`). The writes — turning a
//! module on, setting an argument, installing, updating and removing one —
//! come with `phase 5 M1b`, which also keeps the lock that orders them. What
//! is here never writes, renames or creates anything: `rurge check` runs this
//! on a machine whose data directory may not even be there, and a daemon that
//! cannot read the state must not quietly start from an empty one.

use rurge_config::module::{InstalledModule, ModuleInput, ModuleSetting, ModuleSource};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use url::Url;

/// The file of the module state in the data directory, and the directory of
/// the installed modules (phase 5 M1 design 10.1).
pub const STATE_FILE: &str = "modules.json";
pub const MODULES_DIR: &str = "modules";
pub const STATE_VERSION: u64 = 1;

/// The modules of a data directory (phase 5 M1 design 10.2). This side only
/// reads; phase 5 M1b adds the writes.
#[derive(Debug)]
pub struct ModuleStore {
    data_dir: PathBuf,
}

impl ModuleStore {
    pub fn new(data_dir: PathBuf) -> Arc<ModuleStore> {
        Arc::new(ModuleStore { data_dir })
    }
}

impl ModuleSource for ModuleStore {
    /// Reads the disk each time; never writes, renames or creates anything.
    fn read(&self) -> Result<ModuleInput, String> {
        let bytes = match std::fs::read(self.data_dir.join(STATE_FILE)) {
            Ok(bytes) => bytes,
            // A directory that was never used has no module on: `rurge check`
            // reads directories it is only looking at, and creates none.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ModuleInput::default());
            }
            Err(e) => return Err(format!("`{STATE_FILE}` cannot be read: {e}")),
        };
        let state = parse(&bytes)?;
        self.input_of(state)
    }
}

/// The state file as `phase 5 M1 design 10.1` writes it. Fields a later
/// version adds are not refused: `version` says what the rest means.
#[derive(serde::Deserialize)]
struct StateFile {
    /// Read on its own first, by `parse`, which is why nothing here reads it
    /// again; the field is part of the shape rather than a second reading.
    #[allow(dead_code)]
    version: u64,
    #[serde(default)]
    modules: BTreeMap<String, SettingFile>,
    #[serde(default)]
    installed: BTreeMap<String, InstalledFile>,
}

/// One module's stored settings.
#[derive(serde::Deserialize)]
struct SettingFile {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    arguments: BTreeMap<String, String>,
}

/// What the state says of one installed module. Only the URL is read here, to
/// name the file; the two times are what `phase 5 M1b` updates from, so they
/// are allowed to go unread until then.
#[derive(serde::Deserialize)]
#[allow(dead_code)]
struct InstalledFile {
    url: String,
    #[serde(rename = "installedAt")]
    installed_at: u64,
    #[serde(rename = "updatedAt")]
    updated_at: u64,
}

/// What `phase 5 M1 design 10.2` says when the state cannot be read. The
/// message of a serde error quotes the value it could not read — which may be
/// a token — so only the place in the file is used.
fn unreadable(e: &serde_json::Error) -> String {
    format!(
        "`{STATE_FILE}` is not a module state this rurge can read (line {}, column {})",
        e.line(),
        e.column()
    )
}

/// The version, then the whole file. A later version may write the rest
/// differently, so it has to be told apart from a state rurge cannot read at
/// all: the version comes first, and answers that question on its own.
fn parse(bytes: &[u8]) -> Result<StateFile, String> {
    #[derive(serde::Deserialize)]
    struct Version {
        version: u64,
    }
    let version = serde_json::from_slice::<Version>(bytes)
        .map_err(|e| unreadable(&e))?
        .version;
    if version != STATE_VERSION {
        return Err(format!(
            "`{STATE_FILE}` has version {version}; this rurge reads version {STATE_VERSION}"
        ));
    }
    serde_json::from_slice(bytes).map_err(|e| unreadable(&e))
}

impl ModuleStore {
    /// The state as a load wants it. An installed key becomes a path, so a
    /// key that is not 64 lowercase hexadecimal digits — which could lead out
    /// of `modules/` — makes the whole state unreadable.
    fn input_of(&self, state: StateFile) -> Result<ModuleInput, String> {
        if !state.installed.keys().all(|key| is_key(key)) {
            return Err(format!(
                "`{STATE_FILE}` names an installed module by a key that is not 64 lowercase hexadecimal digits"
            ));
        }
        let mut installed = Vec::new();
        for (key, entry) in &state.installed {
            let file = self
                .data_dir
                .join(MODULES_DIR)
                .join(format!("{key}.sgmodule"));
            // A file that is not there any more is not listed: the state and
            // the directory disagree, and this side only reports what it can
            // read. Removing the entry is `phase 5 M1b`'s.
            if std::fs::metadata(&file).is_ok_and(|m| m.is_file()) {
                installed.push(InstalledModule {
                    fallback_name: fallback_name(&entry.url, key),
                    file,
                });
            }
        }
        Ok(ModuleInput {
            settings: state
                .modules
                .into_iter()
                .map(|(name, s)| {
                    (
                        name,
                        ModuleSetting {
                            enabled: s.enabled,
                            arguments: s.arguments,
                        },
                    )
                })
                .collect(),
            installed,
        })
    }
}

fn is_key(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The modules of a data directory, for whoever only reads them (`check`,
/// the offline commands, the control commands, and the daemon until phase 5
/// M1b), as `disk_remote` is for the downloaded texts.
pub fn disk_modules(data_dir: &Path) -> Arc<dyn ModuleSource> {
    ModuleStore::new(data_dir.to_path_buf())
}

/// What an installed module is called when its text has no `#!name`
/// (`phase 5 M1 design 10.3`). The last segment of the URL's path may be a
/// token, so it is only used when it names a module file, and the key is the
/// answer otherwise.
fn fallback_name(url: &str, key: &str) -> String {
    if let Some(name) = name_of_url(url) {
        return name;
    }
    format!("module-{}", key.chars().take(8).collect::<String>())
}

/// The name the last segment of `url`'s path gives, when it gives one.
fn name_of_url(url: &str) -> Option<String> {
    let last = Url::parse(url)
        .ok()?
        .path_segments()?
        .next_back()?
        .to_string();
    let decoded = percent_decode(&last)?;
    // `.sgmodule` is ASCII, so its own length is where the name ends whatever
    // comes before it.
    let lower = decoded.to_ascii_lowercase();
    let stem = &decoded[..lower.strip_suffix(".sgmodule").map(str::len)?];
    if stem.is_empty() || stem.chars().any(char::is_control) {
        return None;
    }
    Some(stem.to_string())
}

/// `%` and two hexadecimal digits as the byte they stand for, every other
/// byte as itself. `None` when the bytes are not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(high * 16 + low);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Every file below `root`, by the path it has there and its bytes: what a
    /// read has to leave exactly as it found it.
    fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.map_while(Result::ok) {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    let below = path.strip_prefix(root).unwrap().to_path_buf();
                    out.push((below, fs::read(&path).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    /// A key as `modules.json` stores one: 64 lowercase hexadecimal digits.
    fn key(n: u8) -> String {
        format!("{n:02x}").repeat(32)
    }

    fn store_in(dir: &tempfile::TempDir) -> Arc<ModuleStore> {
        ModuleStore::new(dir.path().to_path_buf())
    }

    #[test]
    fn a_data_directory_without_modules_json_has_no_module() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(store_in(&dir).read(), Ok(ModuleInput::default()));
        assert!(tree(dir.path()).is_empty(), "{:?}", tree(dir.path()));
    }

    #[test]
    fn the_state_file_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let there = key(1);
        let gone = key(2);
        let modules = dir.path().join(MODULES_DIR);
        fs::create_dir_all(&modules).unwrap();
        fs::write(modules.join(format!("{there}.sgmodule")), "#!name=router\n").unwrap();
        fs::write(
            dir.path().join(STATE_FILE),
            format!(
                r#"{{"version": 1,
                    "modules": {{
                        "router.com": {{"enabled": true, "arguments": {{"hostname": "a.test", "token": "S3CR3T"}}}},
                        "off.com": {{"enabled": false}}
                    }},
                    "installed": {{
                        "{there}": {{"url": "https://h.test/a/router.com.sgmodule?token=S3CR3T", "installedAt": 1, "updatedAt": 2}},
                        "{gone}": {{"url": "https://h.test/a/gone.sgmodule", "installedAt": 1, "updatedAt": 1}}
                    }}}}"#
            ),
        )
        .unwrap();
        let input = store_in(&dir).read().unwrap();
        assert_eq!(
            input.settings.keys().collect::<Vec<_>>(),
            ["off.com", "router.com"]
        );
        let router = &input.settings["router.com"];
        assert!(router.enabled);
        assert_eq!(router.arguments["hostname"], "a.test");
        assert_eq!(router.arguments["token"], "S3CR3T");
        assert!(!input.settings["off.com"].enabled);
        // only the key whose file is there is listed
        assert_eq!(input.installed.len(), 1, "{:?}", input.installed);
        assert_eq!(
            input.installed[0].file,
            modules.join(format!("{there}.sgmodule"))
        );
        assert_eq!(input.installed[0].fallback_name, "router.com");
    }

    #[test]
    fn a_broken_state_file_is_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(STATE_FILE),
            r#"{"version": 1, "modules": {"S3CR3T": tru}}"#,
        )
        .unwrap();
        let before = tree(dir.path());
        let why = store_in(&dir).read().unwrap_err();
        assert!(
            why.starts_with(
                "`modules.json` is not a module state this rurge can read (line 1, column "
            ),
            "{why}"
        );
        // serde's own message would quote the value it could not read
        assert!(!why.contains("S3CR3T"), "{why}");
        assert_eq!(tree(dir.path()), before);
    }

    #[test]
    fn a_value_of_the_wrong_type_is_not_quoted() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(STATE_FILE),
            r#"{"version": 1, "modules": {"m": {"enabled": "S3CR3T"}}}"#,
        )
        .unwrap();
        let why = store_in(&dir).read().unwrap_err();
        assert!(why.contains("is not a module state"), "{why}");
        assert!(!why.contains("S3CR3T"), "{why}");
    }

    #[test]
    fn a_state_of_another_version_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(STATE_FILE),
            r#"{"version": 2, "modules": {}}"#,
        )
        .unwrap();
        assert_eq!(
            store_in(&dir).read().unwrap_err(),
            "`modules.json` has version 2; this rurge reads version 1"
        );
    }

    #[test]
    fn an_installed_key_that_is_not_hex_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let short = "a".repeat(63);
        let upper = "A".repeat(64);
        for bad in ["../x", short.as_str(), upper.as_str()] {
            fs::write(
                dir.path().join(STATE_FILE),
                format!(
                    r#"{{"version": 1, "modules": {{}}, "installed": {{"{bad}": {{"url": "https://h.test/a/x.sgmodule", "installedAt": 1, "updatedAt": 1}}}}}}"#
                ),
            )
            .unwrap();
            assert_eq!(
                store_in(&dir).read().unwrap_err(),
                "`modules.json` names an installed module by a key that is not 64 lowercase hexadecimal digits",
                "{bad}"
            );
        }
    }

    #[test]
    fn the_fallback_name_of_an_installed_module() {
        let key = "0123456789abcdef".repeat(4);
        for (url, want) in [
            ("https://h.test/a/router.com.sgmodule", "router.com"),
            ("https://h.test/a/Router%20One.SGMODULE", "Router One"),
            ("https://h.test/a/sub?token=S3CR3T", "module-01234567"),
            ("https://h.test/a/%0Ax.sgmodule", "module-01234567"),
            ("https://h.test/a/%FF.sgmodule", "module-01234567"),
            ("https://h.test/a/.sgmodule", "module-01234567"),
            ("not a url", "module-01234567"),
        ] {
            assert_eq!(fallback_name(url, &key), want, "{url}");
        }
    }
}
