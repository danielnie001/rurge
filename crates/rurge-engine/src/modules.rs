//! The modules of a data directory (`phase 5 M1 design 10`): the state file
//! that says which are turned on and with which argument values, and the
//! installed files it names.
//!
//! It reads and, since `phase 5 M1b`, writes: turning a module on, setting an
//! argument, installing, updating and removing one. Every write reads,
//! changes and writes the state while holding `ModuleStore::write`, so two of
//! them one after another keep each other's changes; a download happens
//! outside that lock. What it never does is start over from an empty state:
//! a `modules.json` it cannot read is an error, and the file is left as it is
//! (`phase 5 M1 design 10.1`) — the values of the arguments are in there, and
//! a user would not see them quietly go.

use rurge_config::module::{
    InstalledModule, MAX_MODULE_BYTES, ModuleHead, ModuleInput, ModuleSetting, ModuleSource,
    module_head,
};
use rurge_config::remote::origin;
use rurge_net::http::{HttpClient, HttpError, RequestOpts};
use rurge_net::resource::{ResourceSource, resource_key};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;
use url::Url;

/// The file of the module state in the data directory, and the directory of
/// the installed modules (phase 5 M1 design 10.1).
pub const STATE_FILE: &str = "modules.json";
pub const MODULES_DIR: &str = "modules";
pub const STATE_VERSION: u64 = 1;

/// How long one download of a module may take (`phase 5 M1 design 10.4`).
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);

/// The modules of a data directory (phase 5 M1 design 10.2): a load reads
/// them, and a daemon changes them.
pub struct ModuleStore {
    data_dir: PathBuf,
    /// The daemon's download client; `None` for whoever only reads, and for a
    /// daemon run with `--no-network`.
    client: Option<Arc<HttpClient>>,
    /// Each change reads, changes and writes the state while holding it.
    write: Mutex<()>,
}

/// Shows the data directory and whether there is a client, and not the
/// client: it holds what connects.
impl fmt::Debug for ModuleStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModuleStore")
            .field("data_dir", &self.data_dir)
            .field("has_client", &self.client.is_some())
            .finish()
    }
}

impl ModuleStore {
    /// The store of whoever only reads: no download client
    /// (`phase 5 M1 design 10.2`).
    pub fn new(data_dir: PathBuf) -> Arc<ModuleStore> {
        Arc::new(ModuleStore {
            data_dir,
            client: None,
            write: Mutex::new(()),
        })
    }

    /// The daemon's store: it downloads what it installs and updates with
    /// `client` (`phase 5 M1 design 10.4`).
    pub fn with_client(data_dir: PathBuf, client: Arc<HttpClient>) -> Arc<ModuleStore> {
        Arc::new(ModuleStore {
            data_dir,
            client: Some(client),
            write: Mutex::new(()),
        })
    }
}

/// What a change made of the state: the name the module has now, the key its
/// file is kept under, and whether it was installed already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// The name the module has now: `#!name`, or the fallback of its URL.
    pub name: String,
    pub key: String,
    /// The URL was installed already: this was an update.
    pub replaced: bool,
}

/// Why a change was not made. Each says it in a sentence that quotes no
/// value, no URL past its origin and nothing of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModuleError {
    /// What was asked cannot be done: the URL, the download, the text, the
    /// name (the API answers 400).
    Refused(String),
    /// The state in the data directory cannot be read or written (500).
    State(String),
}

impl fmt::Display for ModuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModuleError::Refused(said) | ModuleError::State(said) => f.write_str(said),
        }
    }
}

impl std::error::Error for ModuleError {}

impl ModuleStore {
    /// Sets the stored `enabled` of each name; the arguments stay.
    pub async fn set_enabled(&self, changes: &BTreeMap<String, bool>) -> Result<(), ModuleError> {
        let _guard = self.write.lock().await;
        let data_dir = self.data_dir.clone();
        let changes = changes.clone();
        tokio::task::spawn_blocking(move || {
            let mut state = load_state(&data_dir).map_err(unreadable_state)?;
            for (name, enabled) in changes {
                state.modules.entry(name).or_default().enabled = enabled;
            }
            write_state(&data_dir, &mut state)
        })
        .await
        .map_err(failed_task)?
    }

    /// Stores (`Some`) or forgets (`None`) values of one module's arguments.
    pub async fn set_arguments(
        &self,
        name: &str,
        changes: &BTreeMap<String, Option<String>>,
    ) -> Result<(), ModuleError> {
        let _guard = self.write.lock().await;
        let data_dir = self.data_dir.clone();
        let name = name.to_string();
        let changes = changes.clone();
        tokio::task::spawn_blocking(move || {
            let mut state = load_state(&data_dir).map_err(unreadable_state)?;
            let setting = state.modules.entry(name).or_default();
            for (argument, value) in changes {
                match value {
                    Some(value) => {
                        setting.arguments.insert(argument, value);
                    }
                    None => {
                        setting.arguments.remove(&argument);
                    }
                }
            }
            write_state(&data_dir, &mut state)
        })
        .await
        .map_err(failed_task)?
    }

    /// Downloads a module and keeps it; the same URL again is an update.
    pub async fn install(&self, url: &str) -> Result<Installed, ModuleError> {
        let url = Url::parse(url)
            .map_err(|e| ModuleError::Refused(format!("the url cannot be read: {e}")))?;
        if url.scheme() != "http" && url.scheme() != "https" {
            return Err(ModuleError::Refused(
                "a module is installed only from an http or https url".to_string(),
            ));
        }
        let key = resource_key(&ResourceSource::Url(url.clone()));
        let fallback = fallback_name(url.as_str(), &key);
        let (body, head) = self.download(&url, &fallback).await?;

        // the download is done: the state is read, the file written and the
        // state written again while nobody else changes it
        let _guard = self.write.lock().await;
        let data_dir = self.data_dir.clone();
        let stored = url.as_str().to_string();
        let under = key.clone();
        let replaced = tokio::task::spawn_blocking(move || -> Result<bool, ModuleError> {
            let mut state = load_state(&data_dir).map_err(unreadable_state)?;
            let modules = data_dir.join(MODULES_DIR);
            create_dir(&modules).map_err(module_file_error)?;
            let path = modules.join(format!("{under}.sgmodule"));
            write_atomic(&path, &body).map_err(module_file_error)?;
            let now = now_secs();
            let held = state.installed.get(&under);
            let replaced = held.is_some();
            let installed_at = held.map_or(now, |entry| entry.installed_at);
            let other = held.map(|entry| entry.other.clone()).unwrap_or_default();
            state.installed.insert(
                under,
                InstalledFile {
                    url: stored,
                    installed_at,
                    updated_at: now,
                    other,
                },
            );
            match write_state(&data_dir, &mut state) {
                Ok(()) => Ok(replaced),
                // a module that was not installed before leaves nothing
                // behind when the state cannot be written
                Err(e) => {
                    if !replaced {
                        let _ = std::fs::remove_file(&path);
                    }
                    Err(e)
                }
            }
        })
        .await
        .map_err(failed_task)??;
        Ok(Installed {
            name: head.name,
            key,
            replaced,
        })
    }

    /// Downloads an installed module again from the URL it was installed from.
    pub async fn update(&self, name: &str) -> Result<Installed, ModuleError> {
        // with no client nothing is downloaded, and no state is read for a
        // name that could not be updated anyway
        self.client()?;

        // where it came from, read while nobody else changes the state; the
        // download itself is outside the lock
        let (key, stored) = {
            let _guard = self.write.lock().await;
            let data_dir = self.data_dir.clone();
            let asked = name.to_string();
            tokio::task::spawn_blocking(move || find_installed(&data_dir, &asked))
                .await
                .map_err(failed_task)??
        };
        let url = Url::parse(&stored)
            .map_err(|e| ModuleError::Refused(format!("the url cannot be read: {e}")))?;
        let (body, head) = self.download(&url, &fallback_name(&stored, &key)).await?;

        // the state again after the download: the module may have been
        // removed while its new text was on the way
        let _guard = self.write.lock().await;
        let data_dir = self.data_dir.clone();
        let asked = name.to_string();
        let under = key.clone();
        tokio::task::spawn_blocking(move || -> Result<(), ModuleError> {
            let mut state = load_state(&data_dir).map_err(unreadable_state)?;
            if !state.installed.contains_key(&under) {
                return Err(no_such_module(&asked));
            }
            let modules = data_dir.join(MODULES_DIR);
            create_dir(&modules).map_err(module_file_error)?;
            let path = modules.join(format!("{under}.sgmodule"));
            write_atomic(&path, &body).map_err(module_file_error)?;
            let now = now_secs();
            if let Some(entry) = state.installed.get_mut(&under) {
                entry.updated_at = now;
            }
            write_state(&data_dir, &mut state)
        })
        .await
        .map_err(failed_task)??;
        Ok(Installed {
            name: head.name,
            key,
            replaced: true,
        })
    }

    /// Forgets an installed module: its file, its entry and, unless
    /// `keep_setting`, the setting of its name.
    pub async fn remove(&self, name: &str, keep_setting: bool) -> Result<(), ModuleError> {
        let _guard = self.write.lock().await;
        let data_dir = self.data_dir.clone();
        let asked = name.to_string();
        let setting = name.to_string();
        tokio::task::spawn_blocking(move || -> Result<(), ModuleError> {
            let mut state = load_state(&data_dir).map_err(unreadable_state)?;
            let (key, _) = find_installed_in(&state, &data_dir, &asked)?;
            state.installed.remove(&key);
            if !keep_setting {
                // the setting stays while another installed module has the
                // name: one whose file is there, as `find_installed_in` counts
                // them. A local module of the name is the API's to judge; it
                // passes `keep_setting`
                let another = state
                    .installed
                    .iter()
                    .filter(|(other, _)| is_installed_file(&data_dir, other))
                    .any(|(other, entry)| name_of_installed(&data_dir, other, entry) == setting);
                if !another {
                    state.modules.remove(&setting);
                }
            }
            write_state(&data_dir, &mut state)?;
            // the state no longer names it, so a file that stays is not
            // listed: failing to remove it is not a failure of the request
            let _ =
                std::fs::remove_file(data_dir.join(MODULES_DIR).join(format!("{key}.sgmodule")));
            Ok(())
        })
        .await
        .map_err(failed_task)?
    }
}

impl ModuleSource for ModuleStore {
    /// Reads the disk each time; never writes, renames or creates anything.
    fn read(&self) -> Result<ModuleInput, String> {
        let state = load_state(&self.data_dir)?;
        self.input_of(state)
    }
}

/// Why a change did not come back: the blocking task that made it went away,
/// which nothing here does. It is a state that cannot be written all the
/// same.
fn failed_task(e: tokio::task::JoinError) -> ModuleError {
    ModuleError::State(format!("the module state cannot be written: {e}"))
}

/// Why a module file could not be written (`M10`).
fn module_file_error(e: std::io::Error) -> ModuleError {
    ModuleError::State(format!("the module file cannot be written: {e}"))
}

/// `SystemTime::now()` in whole seconds since the Unix epoch, 0 before it:
/// what `installedAt` and `updatedAt` hold (`phase 5 M1 design 10.1`).
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or(0)
}

impl ModuleStore {
    /// The download client, or `M3` when there is none: a daemon started with
    /// `--no-network` downloads no module (`phase 5 M1 design 10.4`).
    fn client(&self) -> Result<&Arc<HttpClient>, ModuleError> {
        self.client.as_ref().ok_or_else(|| {
            ModuleError::Refused(
                "rurge was started with --no-network and downloads no module".to_string(),
            )
        })
    }

    /// Downloads the text of the module at `url` and reads its head
    /// (`phase 5 M1 design 10.4`). The reason names the URL's origin alone:
    /// its path, its query and its user name can be a token.
    async fn download(
        &self,
        url: &Url,
        fallback_name: &str,
    ) -> Result<(Vec<u8>, ModuleHead), ModuleError> {
        let client = self.client()?.clone();
        let opts = RequestOpts {
            timeout: DOWNLOAD_TIMEOUT,
            max_body: MAX_MODULE_BYTES,
            ..RequestOpts::default()
        };
        let failed = |why: String| {
            ModuleError::Refused(format!("the download from {} failed: {why}", origin(url)))
        };
        let response = match client.get(url, &opts).await {
            Ok(response) => response,
            // the body reached the limit this rurge reads a module up to
            Err(HttpError::TooLarge(_)) => {
                return Err(failed("the module is larger than 4 MiB".to_string()));
            }
            Err(e) => return Err(failed(e.to_string())),
        };
        let status = response.status.as_u16();
        if status != 200 {
            return Err(failed(format!("http status {status}")));
        }
        let body = response.body.to_vec();
        let head = module_head(&body, fallback_name).map_err(ModuleError::Refused)?;
        if !head.has_section {
            return Err(ModuleError::Refused(
                "the text is not a module: it has no section".to_string(),
            ));
        }
        Ok((body, head))
    }
}

/// The key and URL of the installed module that goes by `name`
/// (`phase 5 M1 design 10.3`). The name is the one a load gives the file:
/// its `#!name`, or the fallback of its URL when it has none or cannot be
/// read. Two of one name resolve to the first in key order, which is the one
/// a load lays. Nothing of a former load is asked: a module installed a
/// moment ago, while the last load failed, is found all the same.
fn find_installed(data_dir: &Path, name: &str) -> Result<(String, String), ModuleError> {
    let state = load_state(data_dir).map_err(unreadable_state)?;
    find_installed_in(&state, data_dir, name)
}

fn find_installed_in(
    state: &StateFile,
    data_dir: &Path,
    name: &str,
) -> Result<(String, String), ModuleError> {
    for (key, entry) in &state.installed {
        if !is_installed_file(data_dir, key) {
            continue;
        }
        if name_of_installed(data_dir, key, entry) == name {
            return Ok((key.clone(), entry.url.clone()));
        }
    }
    Err(no_such_module(name))
}

/// Whether the file of the installed module `key` is there: what a load lists
/// and what `find_installed_in` counts. An entry whose file is gone names no
/// module, so it neither answers to a name nor keeps a setting alive.
fn is_installed_file(data_dir: &Path, key: &str) -> bool {
    let path = data_dir.join(MODULES_DIR).join(format!("{key}.sgmodule"));
    std::fs::metadata(&path).is_ok_and(|meta| meta.is_file())
}

/// `M7`: the name names no module that is installed.
fn no_such_module(name: &str) -> ModuleError {
    ModuleError::Refused(format!("no installed module is named `{name}`"))
}

/// The name a load gives one installed module: its `#!name`, and the fallback
/// name of its URL when it has none — the same name `module_head` gives a
/// download, which is what an update and a removal look the module up by.
fn name_of_installed(data_dir: &Path, key: &str, entry: &InstalledFile) -> String {
    let fallback = fallback_name(&entry.url, key);
    let path = data_dir.join(MODULES_DIR).join(format!("{key}.sgmodule"));
    match std::fs::read(&path) {
        Ok(bytes) => module_head(&bytes, &fallback)
            .map(|head| head.name)
            .unwrap_or(fallback),
        Err(_) => fallback,
    }
}

/// The state as it is on disk now, or an empty one when there is none: a
/// directory that was never used has no module on (`phase 5 M1 design
/// 10.1`). `rurge check` reads directories it is only looking at, and
/// creates none. The error is one of `S1` ～ `S4`, and quotes nothing of the
/// file.
fn load_state(data_dir: &Path) -> Result<StateFile, String> {
    let bytes = match std::fs::read(data_dir.join(STATE_FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StateFile::empty());
        }
        Err(e) => return Err(format!("`{STATE_FILE}` cannot be read: {e}")),
    };
    let state = parse(&bytes)?;
    if state.installed.keys().any(|key| !is_key(key)) {
        return Err(format!(
            "`{STATE_FILE}` names an installed module by a key that is not 64 lowercase hexadecimal digits"
        ));
    }
    Ok(state)
}

/// The state file as `phase 5 M1 design 10.1` writes it. Fields a later
/// version adds are not refused: `version` says what the rest means, and
/// what this rurge does not know is written back as it was read
/// (`the phase 5 / M1b plan's P4`).
#[derive(serde::Deserialize, serde::Serialize)]
struct StateFile {
    /// Read on its own first, by `parse`, and written as the version this
    /// rurge writes.
    version: u64,
    #[serde(default)]
    modules: BTreeMap<String, SettingFile>,
    #[serde(default)]
    installed: BTreeMap<String, InstalledFile>,
    #[serde(flatten)]
    other: BTreeMap<String, serde_json::Value>,
}

impl StateFile {
    /// No module on and none installed: what a data directory that has no
    /// state file means.
    fn empty() -> StateFile {
        StateFile {
            version: STATE_VERSION,
            modules: BTreeMap::new(),
            installed: BTreeMap::new(),
            other: BTreeMap::new(),
        }
    }
}

/// One module's stored settings.
#[derive(Default, serde::Deserialize, serde::Serialize)]
struct SettingFile {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    arguments: BTreeMap<String, String>,
    #[serde(flatten)]
    other: BTreeMap<String, serde_json::Value>,
}

/// What the state says of one installed module: where it came from, and when
/// it was installed and last updated.
#[derive(serde::Deserialize, serde::Serialize)]
struct InstalledFile {
    url: String,
    #[serde(rename = "installedAt")]
    installed_at: u64,
    #[serde(rename = "updatedAt")]
    updated_at: u64,
    #[serde(flatten)]
    other: BTreeMap<String, serde_json::Value>,
}

/// What a change says when the state cannot be read: `M8`, with `S1` ～ `S4`
/// as the reason. Nothing is written and nothing is kept beside it
/// (`phase 5 M1 design 10.1`).
fn unreadable_state(why: String) -> ModuleError {
    ModuleError::State(format!(
        "the module state cannot be read: {why}; fix or remove modules.json"
    ))
}

/// Writes `state` as `modules.json`: pretty printed, ending in a newline, to a
/// temporary file beside it first and then renamed over it
/// (`phase 5 M1 design 10.1`).
fn write_state(data_dir: &Path, state: &mut StateFile) -> Result<(), ModuleError> {
    state.version = STATE_VERSION;
    let text = serde_json::to_string_pretty(&*state).expect("a state file serializes");
    let text = format!("{text}\n");
    write_atomic(&data_dir.join(STATE_FILE), text.as_bytes())
        .map_err(|e| ModuleError::State(format!("the module state cannot be written: {e}")))
}

/// Writes `bytes` to `path`: to a temporary file beside it first and then
/// renamed over it, so that a reader finds the old bytes or the new, and no
/// half-written state (`phase 5 M1 design 10.1`).
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    write_temporary(&temporary, bytes)?;
    std::fs::rename(&temporary, path)
}

/// Writes `bytes` to `temporary`, which the rename then puts in place: on
/// Unix as its owner's alone, since the state holds the values of the
/// arguments and the URLs the modules came from.
#[cfg(unix)]
fn write_temporary(temporary: &Path, bytes: &[u8]) -> std::io::Result<()> {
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
/// data directory are the file's (Windows).
#[cfg(not(unix))]
fn write_temporary(temporary: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(temporary, bytes)
}

/// Makes `dir` if it is not there, so that the files under it can be written
/// (`phase 5 M1 design 10.1`). A directory that is there already keeps its own
/// permissions.
#[cfg(unix)]
fn create_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn create_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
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
    /// of `modules/` — makes the whole state unreadable (`load_state`).
    fn input_of(&self, state: StateFile) -> Result<ModuleInput, String> {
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
    use rurge_net::testing::{TestServer, closed_tcp_port};
    use std::fs;

    /// A store that downloads with the client the tests build: the daemon's
    /// own (`rurge_engine::stack::resource_client`).
    fn store_with_client(dir: &tempfile::TempDir) -> Arc<ModuleStore> {
        ModuleStore::with_client(
            dir.path().to_path_buf(),
            crate::stack::resource_client().unwrap(),
        )
    }

    /// The path the state keeps the module of `key` under.
    fn file_of(dir: &Path, key: &str) -> PathBuf {
        dir.join(MODULES_DIR).join(format!("{key}.sgmodule"))
    }

    /// The key an installed URL is kept under: the one the resource manager
    /// would give it too (`phase 5 M1 design 10.1`).
    fn key_of(url: &Url) -> String {
        resource_key(&ResourceSource::Url(url.clone()))
    }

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

    /// The state file as JSON, as it is on disk now.
    fn state_file(dir: &Path) -> serde_json::Value {
        let bytes = fs::read(dir.join(STATE_FILE)).expect("a state file");
        serde_json::from_slice(&bytes).expect("a state file of JSON")
    }

    /// Fails unless `error` is a `State` of the shape `M8` gives, and says
    /// nothing of what the file holds.
    fn assert_unreadable(error: ModuleError) {
        let ModuleError::State(said) = error else {
            panic!("not a state error: {error:?}");
        };
        assert!(
            said.starts_with("the module state cannot be read: "),
            "{said}"
        );
        assert!(said.ends_with("; fix or remove modules.json"), "{said}");
        assert!(!said.contains("S3CR3T"), "{said}");
    }

    #[tokio::test]
    async fn the_first_write_makes_the_state_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        store
            .set_enabled(&BTreeMap::from([("m".to_string(), true)]))
            .await
            .unwrap();

        let state = state_file(dir.path());
        assert_eq!(state["version"], STATE_VERSION, "{state}");
        assert_eq!(state["modules"]["m"]["enabled"], true, "{state}");
        assert_eq!(state["modules"]["m"]["arguments"], serde_json::json!({}));
        // written once, pretty printed, ending in a newline, no temporary
        // file left beside it
        let text = fs::read_to_string(dir.path().join(STATE_FILE)).unwrap();
        assert!(text.ends_with("}\n"), "{text:?}");
        assert!(text.contains("\n  "), "pretty printed: {text:?}");
        assert_eq!(
            tree(dir.path())
                .into_iter()
                .map(|(path, _)| path)
                .collect::<Vec<_>>(),
            [PathBuf::from(STATE_FILE)],
            "only the state file"
        );

        // a load reads it back as the setting it is
        let input = store.read().unwrap();
        assert_eq!(input.settings.keys().collect::<Vec<_>>(), ["m"]);
        assert!(input.settings["m"].enabled);
        assert!(input.settings["m"].arguments.is_empty());
        assert!(input.installed.is_empty());
    }

    #[tokio::test]
    async fn set_enabled_keeps_the_arguments_and_the_installed_modules() {
        let dir = tempfile::tempdir().unwrap();
        let there = key(1);
        let modules = dir.path().join(MODULES_DIR);
        fs::create_dir_all(&modules).unwrap();
        fs::write(
            modules.join(format!("{there}.sgmodule")),
            "#!name=router.com\n",
        )
        .unwrap();
        fs::write(
            dir.path().join(STATE_FILE),
            format!(
                r#"{{"version": 1,
                    "future": "kept",
                    "modules": {{
                        "router.com": {{"enabled": true, "arguments": {{"token": "S3CR3T"}}, "note": 5}},
                        "off.com": {{"enabled": true}}
                    }},
                    "installed": {{
                        "{there}": {{"url": "https://h.test/a/router.com.sgmodule", "installedAt": 1, "updatedAt": 2, "etag": "kept"}}
                    }}}}"#
            ),
        )
        .unwrap();
        let store = store_in(&dir);
        store
            .set_enabled(&BTreeMap::from([
                ("router.com".to_string(), false),
                ("off.com".to_string(), false),
            ]))
            .await
            .unwrap();

        let state = state_file(dir.path());
        assert_eq!(state["modules"]["router.com"]["enabled"], false);
        assert_eq!(
            state["modules"]["router.com"]["arguments"]["token"],
            "S3CR3T"
        );
        assert_eq!(state["modules"]["off.com"]["enabled"], false);
        assert_eq!(
            state["installed"][&there]["url"],
            "https://h.test/a/router.com.sgmodule"
        );
        assert_eq!(state["installed"][&there]["installedAt"], 1);
        assert_eq!(state["installed"][&there]["updatedAt"], 2);
        // what this rurge does not know is written back as it was read
        assert_eq!(state["future"], "kept", "{state}");
        assert_eq!(state["modules"]["router.com"]["note"], 5, "{state}");
        assert_eq!(state["installed"][&there]["etag"], "kept", "{state}");

        let input = store.read().unwrap();
        assert_eq!(input.settings["router.com"].arguments["token"], "S3CR3T");
        assert_eq!(input.installed.len(), 1);
        assert_eq!(input.installed[0].fallback_name, "router.com");
    }

    #[tokio::test]
    async fn set_arguments_sets_and_removes_values() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        // a name with no entry gets one, disabled
        store
            .set_arguments(
                "a",
                &BTreeMap::from([
                    ("hostname".to_string(), Some("a.test".to_string())),
                    ("token".to_string(), Some("S3CR3T".to_string())),
                ]),
            )
            .await
            .unwrap();
        let state = state_file(dir.path());
        assert_eq!(state["modules"]["a"]["enabled"], false, "{state}");
        assert_eq!(state["modules"]["a"]["arguments"]["hostname"], "a.test");
        assert_eq!(state["modules"]["a"]["arguments"]["token"], "S3CR3T");

        // `None` forgets one and leaves the other; `enabled` stays as it was
        store
            .set_enabled(&BTreeMap::from([("a".to_string(), true)]))
            .await
            .unwrap();
        store
            .set_arguments("a", &BTreeMap::from([("token".to_string(), None)]))
            .await
            .unwrap();
        let input = store.read().unwrap();
        assert!(input.settings["a"].enabled);
        assert_eq!(
            input.settings["a"].arguments.keys().collect::<Vec<_>>(),
            ["hostname"]
        );
        // the last value gone, the entry is still there: it is on
        store
            .set_arguments("a", &BTreeMap::from([("hostname".to_string(), None)]))
            .await
            .unwrap();
        let input = store.read().unwrap();
        assert!(input.settings["a"].enabled);
        assert!(input.settings["a"].arguments.is_empty());
    }

    #[tokio::test]
    async fn a_broken_state_is_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(STATE_FILE),
            r#"{"version": 1, "modules": {"S3CR3T": tru}}"#,
        )
        .unwrap();
        let before = tree(dir.path());
        let store = store_in(&dir);

        assert_unreadable(
            store
                .set_enabled(&BTreeMap::from([("m".to_string(), true)]))
                .await
                .unwrap_err(),
        );
        assert_unreadable(
            store
                .set_arguments(
                    "m",
                    &BTreeMap::from([("a".to_string(), Some("b".to_string()))]),
                )
                .await
                .unwrap_err(),
        );
        // removing reads the state too, before it deletes anything
        assert_unreadable(store.remove("m", false).await.unwrap_err());

        // installing downloads first and reads the state after: it keeps
        // nothing; updating reads the state first and asks the server nothing
        let server = TestServer::spawn().await;
        server.set("/m.sgmodule", "#!name=m\n[Rule]\nDOMAIN,x.test,DIRECT\n");
        let downloading = store_with_client(&dir);
        assert_unreadable(
            downloading
                .install(server.url("/m.sgmodule").as_str())
                .await
                .unwrap_err(),
        );
        assert!(
            !dir.path().join(MODULES_DIR).exists(),
            "an install made modules/"
        );
        let asked = server.requests().len();
        assert_unreadable(downloading.update("m").await.unwrap_err());
        assert_eq!(server.requests().len(), asked, "an update asked the server");

        // the bytes are as they were, and nothing new is beside them
        assert_eq!(tree(dir.path()), before);
    }

    #[tokio::test]
    async fn install_keeps_the_text_and_registers_the_url() {
        let server = TestServer::spawn().await;
        let text = "#!name=Router\n[Rule]\nDOMAIN,x.test,DIRECT\n";
        server.set("/router.sgmodule", text);
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_client(&dir);
        let url = server.url("/router.sgmodule");
        let key = key_of(&url);

        let installed = store.install(url.as_str()).await.unwrap();
        assert_eq!(
            installed,
            Installed {
                name: "Router".to_string(),
                key: key.clone(),
                replaced: false,
            }
        );
        // the bytes as they were downloaded, in `modules/<key>.sgmodule`
        assert_eq!(
            fs::read(file_of(dir.path(), &key)).unwrap(),
            text.as_bytes()
        );
        let state = state_file(dir.path());
        assert_eq!(state["installed"][&key]["url"], url.as_str());
        let at = state["installed"][&key]["installedAt"].as_u64().unwrap();
        assert_ne!(at, 0, "{state}");
        assert_eq!(state["installed"][&key]["updatedAt"].as_u64().unwrap(), at);
        // a module is installed disabled: nothing is in `modules`
        assert_eq!(state["modules"], serde_json::json!({}), "{state}");
        // a load lists it, with the name of its text
        let input = store.read().unwrap();
        assert_eq!(input.installed.len(), 1);
        assert_eq!(input.installed[0].file, file_of(dir.path(), &key));
        assert_eq!(input.installed[0].fallback_name, "router");
    }

    #[tokio::test]
    async fn install_names_a_module_without_a_name_from_its_url() {
        let server = TestServer::spawn().await;
        server.set("/Router%20One.sgmodule", "[Rule]\nDOMAIN,x.test,DIRECT\n");
        server.set("/sub", "#!desc=no name\n[Rule]\nDOMAIN,x.test,DIRECT\n");
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_client(&dir);

        let one = server.url("/Router%20One.sgmodule");
        let installed = store.install(one.as_str()).await.unwrap();
        assert_eq!(installed.name, "Router One");

        // the last segment of a URL with a query is the token: the key names
        // it instead
        let with_token = server.url("/sub?token=S3CR3T");
        let key = key_of(&with_token);
        let installed = store.install(with_token.as_str()).await.unwrap();
        assert_eq!(installed.name, format!("module-{}", &key[..8]));
        // and the URL is kept whole, in the state file only
        let state = state_file(dir.path());
        assert_eq!(state["installed"][&key]["url"], with_token.as_str());
    }

    #[tokio::test]
    async fn installing_the_same_url_again_is_an_update() {
        let server = TestServer::spawn().await;
        server.set(
            "/m.sgmodule",
            "#!name=Router\n[Rule]\nDOMAIN,x.test,DIRECT\n",
        );
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_client(&dir);
        let url = server.url("/m.sgmodule");
        let key = key_of(&url);
        let first = store.install(url.as_str()).await.unwrap();
        assert!(!first.replaced);
        let at = state_file(dir.path())["installed"][&key]["installedAt"]
            .as_u64()
            .unwrap();

        server.set(
            "/m.sgmodule",
            "#!name=Router\n[Rule]\nDOMAIN,y.test,DIRECT\n",
        );
        let second = store.install(url.as_str()).await.unwrap();
        assert!(
            second.replaced,
            "the same URL again is an update: {second:?}"
        );
        assert_eq!(second.key, key);
        assert_eq!(
            fs::read_to_string(file_of(dir.path(), &key)).unwrap(),
            "#!name=Router\n[Rule]\nDOMAIN,y.test,DIRECT\n"
        );
        let state = state_file(dir.path());
        assert_eq!(state["installed"][&key]["installedAt"], at, "{state}");
        assert_eq!(
            state["installed"].as_object().unwrap().len(),
            1,
            "one entry, not two: {state}"
        );
    }

    #[tokio::test]
    async fn a_download_that_is_not_a_module_is_not_kept() {
        let server = TestServer::spawn().await;
        server.set(
            "/html.sgmodule",
            "<!doctype html><html><body>log in</body></html>",
        );
        server.set_status("/gone.sgmodule", 404);
        server.set("/big.sgmodule", vec![b'a'; MAX_MODULE_BYTES as usize + 1]);
        server.set("/bad.sgmodule", vec![0xff, 0xfe, 0x00]);

        let refused = |error: ModuleError| match error {
            ModuleError::Refused(said) => said,
            ModuleError::State(said) => panic!("a state error: {said}"),
        };
        let cases = [
            (
                "/html.sgmodule".to_string(),
                "the text is not a module: it has no section".to_string(),
            ),
            ("/gone.sgmodule".to_string(), "http status 404".to_string()),
            (
                "/big.sgmodule".to_string(),
                "the module is larger than 4 MiB".to_string(),
            ),
            (
                "/bad.sgmodule".to_string(),
                "the text is not UTF-8".to_string(),
            ),
        ];
        for (path, reason) in cases {
            let dir = tempfile::tempdir().unwrap();
            let store = store_with_client(&dir);
            let said = refused(store.install(server.url(&path).as_str()).await.unwrap_err());
            assert!(said.contains(&reason), "{path}: {said}");
            // nothing is kept: no state file, no `modules/`
            assert!(
                tree(dir.path()).is_empty(),
                "{path}: {:?}",
                tree(dir.path())
            );
        }

        // a scheme that is not http or https, and what is no URL at all
        let dir = tempfile::tempdir().unwrap();
        let one = store_with_client(&dir);
        assert_eq!(
            refused(one.install("ftp://127.0.0.1/m.sgmodule").await.unwrap_err()),
            "a module is installed only from an http or https url"
        );
        assert!(
            refused(one.install("not a url").await.unwrap_err())
                .starts_with("the url cannot be read: "),
            "{one:?}"
        );
        assert!(tree(dir.path()).is_empty(), "{:?}", tree(dir.path()));
    }

    #[tokio::test]
    async fn a_download_error_names_only_the_origin() {
        let port = closed_tcp_port();
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_client(&dir);
        let url = format!("http://127.0.0.1:{port}/m.sgmodule?token=S3CR3T");
        let error = store.install(&url).await.unwrap_err();
        let ModuleError::Refused(said) = error else {
            panic!("not a refusal: {error:?}");
        };
        assert!(
            said.starts_with(&format!(
                "the download from http://127.0.0.1:{port}/… failed: "
            )),
            "{said}"
        );
        assert!(!said.contains("S3CR3T"), "{said}");
        assert!(!said.contains("m.sgmodule"), "{said}");
        assert!(tree(dir.path()).is_empty(), "{:?}", tree(dir.path()));
    }

    #[tokio::test]
    async fn a_store_without_a_client_downloads_nothing() {
        let server = TestServer::spawn().await;
        server.set(
            "/m.sgmodule",
            "#!name=Router\n[Rule]\nDOMAIN,x.test,DIRECT\n",
        );
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let url = server.url("/m.sgmodule");
        for error in [
            store.install(url.as_str()).await.unwrap_err(),
            store.update("Router").await.unwrap_err(),
        ] {
            assert_eq!(
                error,
                ModuleError::Refused(
                    "rurge was started with --no-network and downloads no module".to_string()
                )
            );
        }
        assert!(server.requests().is_empty(), "{:?}", server.requests());
        assert!(tree(dir.path()).is_empty(), "{:?}", tree(dir.path()));
    }

    #[tokio::test]
    async fn update_downloads_again_from_the_stored_url() {
        let server = TestServer::spawn().await;
        server.set(
            "/m.sgmodule",
            "#!name=Router\n[Rule]\nDOMAIN,x.test,DIRECT\n",
        );
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_client(&dir);
        let url = server.url("/m.sgmodule");
        let key = key_of(&url);
        store.install(url.as_str()).await.unwrap();
        let before = state_file(dir.path())["installed"][&key]["updatedAt"]
            .as_u64()
            .unwrap();

        // the module on the server changed, its name too
        server.set(
            "/m.sgmodule",
            "#!name=Router 2\n[Rule]\nDOMAIN,y.test,DIRECT\n",
        );
        let installed = store.update("Router").await.unwrap();
        assert_eq!(
            installed,
            Installed {
                name: "Router 2".to_string(),
                key: key.clone(),
                replaced: true,
            }
        );
        assert_eq!(
            fs::read_to_string(file_of(dir.path(), &key)).unwrap(),
            "#!name=Router 2\n[Rule]\nDOMAIN,y.test,DIRECT\n"
        );
        let state = state_file(dir.path());
        assert_eq!(state["installed"][&key]["url"], url.as_str());
        assert!(
            state["installed"][&key]["updatedAt"].as_u64().unwrap() >= before,
            "{state}"
        );
        // and the new name is the one it answers to now
        server.set("/m.sgmodule", "#!name=Router 3\n[Rule]\n");
        assert_eq!(store.update("Router 2").await.unwrap().name, "Router 3");
    }

    #[tokio::test]
    async fn a_failed_update_keeps_the_module_it_had() {
        let server = TestServer::spawn().await;
        let text = "#!name=Router\n[Rule]\nDOMAIN,x.test,DIRECT\n";
        server.set("/m.sgmodule", text);
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_client(&dir);
        let url = server.url("/m.sgmodule");
        let key = key_of(&url);
        store.install(url.as_str()).await.unwrap();
        let entry = state_file(dir.path())["installed"][&key].clone();

        server.set_status("/m.sgmodule", 404);
        let ModuleError::Refused(said) = store.update("Router").await.unwrap_err() else {
            panic!("not a refusal");
        };
        assert!(said.ends_with("http status 404"), "{said}");
        // the text it had, and the entry it had
        assert_eq!(fs::read_to_string(file_of(dir.path(), &key)).unwrap(), text);
        assert_eq!(state_file(dir.path())["installed"][&key], entry);
    }

    #[tokio::test]
    async fn update_and_remove_find_the_module_by_the_name_its_file_gives() {
        let server = TestServer::spawn().await;
        server.set("/a.sgmodule", "#!name=A\n[Rule]\nDOMAIN,x.test,DIRECT\n");
        server.set("/b.sgmodule", "[Rule]\nDOMAIN,x.test,DIRECT\n");
        server.set("/one.sgmodule", "#!name=Same\n[Rule]\n");
        server.set("/two.sgmodule", "#!name=Same\n[Rule]\n");
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_client(&dir);
        let a = server.url("/a.sgmodule");
        let b = server.url("/b.sgmodule");
        store.install(a.as_str()).await.unwrap();
        store.install(b.as_str()).await.unwrap();

        // `b` is named after its URL; neither is in a `Config` of a load
        server.set("/b.sgmodule", "[Rule]\nDOMAIN,y.test,DIRECT\n");
        let installed = store.update("b").await.unwrap();
        assert_eq!(installed.name, "b");
        assert_eq!(installed.key, key_of(&b));

        store.remove("A", false).await.unwrap();
        assert_eq!(
            state_file(dir.path())["installed"]
                .as_object()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store.remove("nope", false).await.unwrap_err(),
            ModuleError::Refused("no installed module is named `nope`".to_string())
        );

        // two installed modules of one name: the first in key order, which is
        // the one a load lays
        let one = server.url("/one.sgmodule");
        let two = server.url("/two.sgmodule");
        store.install(one.as_str()).await.unwrap();
        store.install(two.as_str()).await.unwrap();
        let (first, second) = if key_of(&one) < key_of(&two) {
            (key_of(&one), key_of(&two))
        } else {
            (key_of(&two), key_of(&one))
        };
        store
            .set_enabled(&BTreeMap::from([("Same".to_string(), true)]))
            .await
            .unwrap();
        store.remove("Same", false).await.unwrap();
        let state = state_file(dir.path());
        assert!(
            state["installed"].get(&first).is_none(),
            "the first of the name went: {state}"
        );
        assert!(state["installed"].get(&second).is_some(), "{state}");
        // the setting of the name stays: another installed module has it
        assert_eq!(state["modules"]["Same"]["enabled"], true, "{state}");
    }

    /// The state holds the values of the arguments and the URLs the modules
    /// came from, and a module file is what was downloaded: on Unix only
    /// their owner may read them. A temporary file that a run ended between
    /// the write and the rename left there is made `0600` again, since the
    /// rename would carry its own mode over.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_files_are_private_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        fn mode_of(path: &Path) -> u32 {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        }

        let server = TestServer::spawn().await;
        server.set(
            "/m.sgmodule",
            "#!name=Router\n[Rule]\nDOMAIN,x.test,DIRECT\n",
        );
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_client(&dir);
        let url = server.url("/m.sgmodule");
        let key = key_of(&url);
        store.install(url.as_str()).await.unwrap();

        let state = dir.path().join(STATE_FILE);
        let file = file_of(dir.path(), &key);
        assert_eq!(mode_of(&state), 0o600, "the state is its owner's alone");
        assert_eq!(mode_of(&file), 0o600, "a module is its owner's alone");
        assert_eq!(
            mode_of(&dir.path().join(MODULES_DIR)),
            0o700,
            "modules/ is its owner's alone"
        );

        // What a run that ended between the write and the rename left: the
        // write's own mode does not reach a file that is there already, and
        // the rename would carry 0644 over.
        let temporary = dir.path().join(format!("{STATE_FILE}.tmp"));
        std::fs::write(&temporary, "old").unwrap();
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(mode_of(&temporary), 0o644, "the file left there");
        store
            .set_enabled(&BTreeMap::from([("m".to_string(), true)]))
            .await
            .unwrap();
        assert_eq!(mode_of(&state), 0o600, "the rename carried 0644 over");
        assert!(!temporary.exists(), "the temporary file is renamed");

        // and the module file's own temporary file
        let temporary = dir.path().join(format!("{MODULES_DIR}/{key}.sgmodule.tmp"));
        std::fs::write(&temporary, "old").unwrap();
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o644)).unwrap();
        store.install(url.as_str()).await.unwrap();
        assert_eq!(mode_of(&file), 0o600, "the rename carried 0644 over");
        assert!(!temporary.exists(), "the temporary file is renamed");
    }

    #[tokio::test]
    async fn writes_one_after_another_keep_each_others_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);

        // Each write leaves something the other never touches, so any write
        // that finds the state of an earlier one lost leaves a hole here.
        // Writing one key with one value twice would not show it.
        let arguments = store.clone();
        let enabled = store.clone();
        let a = async move {
            for i in 0..50u8 {
                let one = BTreeMap::from([(format!("a{i}"), Some(format!("v{i}")))]);
                arguments.set_arguments("A", &one).await.unwrap();
            }
        };
        let b = async move {
            for i in 0..50u8 {
                let one = BTreeMap::from([(format!("B{i}"), true)]);
                enabled.set_enabled(&one).await.unwrap();
            }
        };
        tokio::join!(a, b);

        let input = store.read().unwrap();
        let held = &input.settings["A"];
        assert_eq!(held.arguments.len(), 50, "{:?}", held.arguments.keys());
        for i in 0..50u8 {
            assert_eq!(
                held.arguments.get(&format!("a{i}")).map(String::as_str),
                Some(format!("v{i}").as_str()),
                "a{i} went missing"
            );
        }
        for i in 0..50u8 {
            let name = format!("B{i}");
            assert!(
                input
                    .settings
                    .get(&name)
                    .is_some_and(|setting| setting.enabled),
                "{name} went missing: {:?}",
                input.settings.keys()
            );
        }
    }

    #[tokio::test]
    async fn remove_deletes_the_file_the_entry_and_the_setting() {
        let server = TestServer::spawn().await;
        server.set(
            "/m.sgmodule",
            "#!name=Router\n[Rule]\nDOMAIN,x.test,DIRECT\n",
        );
        let url = server.url("/m.sgmodule");
        let setup = || {
            let dir = tempfile::tempdir().unwrap();
            let store = store_with_client(&dir);
            (dir, store)
        };

        // `keep_setting` false: the file, the entry and the setting go
        let (dir, store) = setup();
        store.install(url.as_str()).await.unwrap();
        let kept = key_of(&url);
        store
            .set_enabled(&BTreeMap::from([("Router".to_string(), true)]))
            .await
            .unwrap();
        store
            .set_arguments(
                "Router",
                &BTreeMap::from([("token".to_string(), Some("S3CR3T".to_string()))]),
            )
            .await
            .unwrap();
        store.remove("Router", false).await.unwrap();
        assert!(!file_of(dir.path(), &kept).exists(), "the file went");
        let state = state_file(dir.path());
        assert_eq!(state["installed"], serde_json::json!({}), "{state}");
        assert_eq!(state["modules"], serde_json::json!({}), "{state}");
        assert!(store.read().unwrap().installed.is_empty());

        // `keep_setting` true: the setting of the name stays
        let (dir, store) = setup();
        store.install(url.as_str()).await.unwrap();
        store
            .set_enabled(&BTreeMap::from([("Router".to_string(), true)]))
            .await
            .unwrap();
        store
            .set_arguments(
                "Router",
                &BTreeMap::from([("token".to_string(), Some("S3CR3T".to_string()))]),
            )
            .await
            .unwrap();
        store.remove("Router", true).await.unwrap();
        assert!(!file_of(dir.path(), &kept).exists(), "the file went");
        let input = store.read().unwrap();
        assert!(input.installed.is_empty());
        assert!(input.settings["Router"].enabled);
        assert_eq!(input.settings["Router"].arguments["token"], "S3CR3T");

        // which other installed modules keep the setting of the name: one whose
        // file is there and gives the name, and not an entry whose file is gone
        // (a load does not list it, and an update or a removal does not find it)
        let removing = |second_has_file: bool| async move {
            let dir = tempfile::tempdir().unwrap();
            let modules = dir.path().join(MODULES_DIR);
            fs::create_dir_all(&modules).unwrap();
            let module = "#!name=Router\n[Rule]\n";
            fs::write(modules.join(format!("{}.sgmodule", key(1))), module).unwrap();
            if second_has_file {
                fs::write(modules.join(format!("{}.sgmodule", key(2))), module).unwrap();
            }
            fs::write(
                dir.path().join(STATE_FILE),
                format!(
                    r#"{{"version": 1,
                        "modules": {{"Router": {{"enabled": true}}}},
                        "installed": {{
                            "{one}": {{"url": "https://h.test/a/one.sgmodule", "installedAt": 1, "updatedAt": 1}},
                            "{two}": {{"url": "https://h.test/a/Router.sgmodule", "installedAt": 1, "updatedAt": 1}}
                        }}}}"#,
                    one = key(1),
                    two = key(2),
                ),
            )
            .unwrap();
            store_in(&dir).remove("Router", false).await.unwrap();
            state_file(dir.path())
        };
        // another installed module of the name keeps the setting
        let state = removing(true).await;
        assert_eq!(state["modules"]["Router"]["enabled"], true, "{state}");
        // an entry whose file is gone names no module: the setting goes
        let state = removing(false).await;
        assert!(state["modules"].get("Router").is_none(), "{state}");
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
