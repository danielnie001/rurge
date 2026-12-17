//! `[Script]` lines (phase 5 M2 design 3.1): which of the two ways of writing
//! one a line uses, where its name stands, and where its parameters start.
//!
//! Nothing of a parameter is read here: the line is only cut, so that the
//! reader of the section (`script::parse`, task 2 of the phase 5 / M2a plan)
//! and the redaction (`redact.rs`) cut it the same way. The legacy form
//! (`<type> <value> key=value, …`) is decided in one place,
//! [`legacy_params_at`], and both readers ask it: a line the reader takes for
//! the legacy form and the redaction takes for something else is a line whose
//! `argument` may stay where it is (`CLAUDE.md`, one line how it is cut into
//! its items).

use crate::Reach;
use crate::cron::{self, CronSpec};
use crate::diagnostic::{Diagnostic, Diagnostics, codes};
use crate::rule::Pattern;
use crate::span::Span;
use crate::spec::Secret;
use crate::spec::reader::is_plain_name;
use crate::text::Entry;
use crate::value::{ParamMap, parse_bool, split_definition, split_fields, starts_with_ci};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use url::Url;

/// How a `[Script]` line is written (phase 5 M2 design 3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// `name = key=value, …`
    Modern,
    /// `<type> <value> key=value, …`
    Legacy,
}

/// A `[Script]` line cut into its parts; nothing of it is read yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitLine {
    pub form: Form,
    /// `Modern`: the name, the left half of the first `=`, trimmed.
    /// `Legacy`: the first word, the type as written.
    pub head: String,
    /// `Legacy`: the value, its quotes taken off; `None` for `Modern`.
    pub value: Option<String>,
    /// Where the parameters start in the line, in bytes: the right half of
    /// the first `=` for `Modern`, what follows the value for `Legacy`.
    pub params_at: usize,
}

/// The seven types the manual names, lower-case (phase 5 M2 design 3.2).
pub const SCRIPT_TYPES: [&str; 7] = [
    "http-request",
    "http-response",
    "rule",
    "dns",
    "event",
    "cron",
    "generic",
];

/// Cuts a line the way design 3.1 says, in its four steps. `None` when the
/// line has no `=`, or nothing before its first `=` (`W0050`, task 2).
pub fn split_line(raw: &str) -> Option<SplitLine> {
    // step 1: the line is a definition at all; the left half is trimmed and
    // not empty
    let (name, _) = split_definition(raw)?;
    let at = raw.find('=')?;
    let params_at = skip_blanks(raw, at + 1);
    // step 2: nothing but the name in front of the `=`
    if !name.bytes().any(is_blank) {
        return Some(SplitLine {
            form: Form::Modern,
            head: name.to_string(),
            value: None,
            params_at,
        });
    }
    // step 3: a name with a blank in it whose first word is a type is the
    // legacy form, if the rest of it reads as one
    if let Some(parts) = legacy_params_at(raw) {
        return Some(SplitLine {
            form: Form::Legacy,
            head: raw[..parts.kind_end].to_string(),
            value: Some(parts.value),
            params_at: parts.params_at,
        });
    }
    // step 4: a name with a blank in it, as written
    Some(SplitLine {
        form: Form::Modern,
        head: name.to_string(),
        value: None,
        params_at,
    })
}

/// Where the parameters of a line in the legacy form start, the one place
/// that decides whether a line is in it: `split_line` and the redaction
/// (`redact.rs`) both ask it. `None` when the line is not in the legacy form.
pub(crate) fn legacy_params_at(raw: &str) -> Option<LegacyParts> {
    let kind_end = first_word_end(raw);
    if !is_script_type(&raw[..kind_end]) {
        return None;
    }
    let after = skip_blanks(raw, kind_end);
    let bytes = raw.as_bytes();
    // the value: to the closing quote (nothing is escaped inside it), or to
    // the blank that follows it
    let (value, after_value) = if bytes.get(after) == Some(&b'"') {
        let start = after + 1;
        let len = raw[start..].find('"')?;
        (raw[start..start + len].to_string(), start + len + 1)
    } else {
        let mut end = after;
        while end < bytes.len() && !is_blank(bytes[end]) {
            end += 1;
        }
        (raw[after..end].to_string(), end)
    };
    // an empty value is no legacy line: nothing of the line would be a value
    if value.is_empty() {
        return None;
    }
    let params_at = skip_blanks(raw, after_value);
    // the first thing after the value must be a parameter: a key that is not
    // empty and holds no blank (design 3.1, step 3)
    if params_at < raw.len() {
        let (key, _) = split_fields(&raw[params_at..]).into_iter().next()?.param?;
        let key = key.trim();
        if key.is_empty() || key.bytes().any(is_blank) {
            return None;
        }
    }
    Some(LegacyParts {
        kind_end,
        value,
        params_at,
    })
}

/// The legacy form's parts: the type word ends at `kind_end`, the value
/// (quotes off) is `value`, the parameters start at `params_at`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LegacyParts {
    pub kind_end: usize,
    pub value: String,
    pub params_at: usize,
}

/// The name a legacy `http-*`, `cron` or `event` line takes from its
/// `script-path` (phase 5 M2 design 3.3, the plan's P3 ③). `None` when it
/// gives an empty one.
pub fn name_of_path(script_path: &str) -> Option<String> {
    let written = script_path.trim();
    // a URL's query and fragment are not part of its path (design 3.3)
    let subject = if is_url(written) {
        let end = written.find(['?', '#']).unwrap_or(written.len());
        &written[..end]
    } else {
        written
    };
    // both separators name a directory on each of the three platforms
    let name = match subject.rfind(['/', '\\']) {
        Some(at) => &subject[at + 1..],
        None => subject,
    };
    (!name.is_empty()).then(|| name.to_string())
}

/// A blank in a `[Script]` line: a space or a tab, which is what design 3.1's
/// steps count; no other white space of Unicode does.
fn is_blank(byte: u8) -> bool {
    byte == b' ' || byte == b'\t'
}

/// Where the blanks from `at` on end: `at` when the byte there is none.
fn skip_blanks(raw: &str, mut at: usize) -> usize {
    let bytes = raw.as_bytes();
    while at < bytes.len() && is_blank(bytes[at]) {
        at += 1;
    }
    at
}

/// Where the first word of `raw` ends: one past its last byte, the blanks
/// after it left out.
fn first_word_end(raw: &str) -> usize {
    raw.bytes().position(is_blank).unwrap_or(raw.len())
}

/// Whether `word` is one of the seven types, without regard to its case.
fn is_script_type(word: &str) -> bool {
    ScriptType::of(word).is_some()
}

/// One `[Script]` line that was kept (phase 5 M2 design 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    pub name: String,
    pub kind: ScriptKind,
    pub source: ScriptSource,
    /// `timeout`, 5 seconds when it is not written.
    pub timeout: Duration,
    /// `argument`; `Debug` does not show it.
    pub argument: Option<Secret<String>>,
    pub debug: bool,
    /// What the text that holds the line may make rurge do on this machine
    /// (`phase 5 M4 design 5.1`), decided by where the text came from.
    pub reach: Reach,
    /// The line; a module's line names its module through the span's origin.
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptKind {
    HttpRequest(HttpScript),
    HttpResponse(HttpScript),
    Rule,
    Dns,
    /// `None`: no `event-name`, so it never runs (the manual).
    Event(Option<EventName>),
    Cron(CronSpec),
    Generic,
}

impl ScriptKind {
    /// The type as the manual writes it (`http-request` …): the one place
    /// that names a type for messages, `GET /v1/scripting` and the logs.
    pub fn name(&self) -> &'static str {
        match self {
            ScriptKind::HttpRequest(_) => SCRIPT_TYPES[0],
            ScriptKind::HttpResponse(_) => SCRIPT_TYPES[1],
            ScriptKind::Rule => SCRIPT_TYPES[2],
            ScriptKind::Dns => SCRIPT_TYPES[3],
            ScriptKind::Event(_) => SCRIPT_TYPES[4],
            ScriptKind::Cron(_) => SCRIPT_TYPES[5],
            ScriptKind::Generic => SCRIPT_TYPES[6],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpScript {
    pub pattern: Pattern,
    pub requires_body: bool,
    pub max_size: MaxSize,
    pub binary_body_mode: bool,
    pub full_header_mode: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaxSize {
    Bytes(u64),
    /// `-1`: only the hard limit of phase 5 M3.
    Unlimited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventName {
    EngineStarted,
    ProfileReloaded,
    NetworkChanged,
    Notification,
}

impl EventName {
    /// As the manual writes it (`engine-started` …).
    pub fn name(self) -> &'static str {
        EVENT_NAMES[self as usize]
    }

    /// The name as the manual writes it, whatever the case; `None` for a
    /// name that is none of the four.
    fn of(name: &str) -> Option<EventName> {
        let name = name.trim();
        let index = EVENT_NAMES
            .iter()
            .position(|known| known.eq_ignore_ascii_case(name))?;
        Some(match index {
            0 => EventName::EngineStarted,
            1 => EventName::ProfileReloaded,
            2 => EventName::NetworkChanged,
            _ => EventName::Notification,
        })
    }
}

/// The four names of `EventName`, in the order of the arms of the type, so the
/// number of one is its place here (the plan's V7).
const EVENT_NAMES: [&str; 4] = [
    "engine-started",
    "profile-reloaded",
    "network-changed",
    "notification",
];

#[derive(Clone, PartialEq, Eq)]
pub enum ScriptSource {
    /// A file on this machine: `script-path` as written (trimmed), and that
    /// path joined to the folder of the profile when it is relative.
    Local { written: String, path: PathBuf },
    /// A URL rurge downloads; `update_interval` in seconds, 86400 when it is
    /// not written.
    Remote { url: Url, update_interval: i64 },
}

/// `Local` in full; `Remote` shows only `rurge_config::remote::origin(url)`
/// and the interval: a script's URL often carries a token in its query
/// (phase 5 M2 design 13).
impl fmt::Debug for ScriptSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScriptSource::Local { written, path } => f
                .debug_struct("Local")
                .field("written", written)
                .field("path", path)
                .finish(),
            ScriptSource::Remote {
                url,
                update_interval,
            } => f
                .debug_struct("Remote")
                .field("origin", &crate::remote::origin(url))
                .field("update_interval", update_interval)
                .finish(),
        }
    }
}

/// The most a script may be, as it is stored (phase 5 M2 design 6.1).
pub const SCRIPT_MAX: u64 = 16 * 1024 * 1024;

/// The text of a script as rurge hands it on: `Debug` shows only its length
/// (`ScriptText(<n> bytes)`), since a script may hold a token (phase 5 M2
/// design 13).
#[derive(Clone, PartialEq, Eq)]
pub struct ScriptText(Arc<str>);

impl ScriptText {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_arc(&self) -> &Arc<str> {
        &self.0
    }
}

impl fmt::Debug for ScriptText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ScriptText({} bytes)", self.0.len())
    }
}

/// Why a script cannot be used (phase 5 M2 design 6.1, the plan's P6 ③).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missing {
    NotFound,
    NotAFile,
    TooLarge,
    NotUtf8,
    /// The system's description of the error; never anything of the file.
    Unreadable(String),
}

impl Missing {
    /// `{why}` of `W0052`, and what a download that fails the check says.
    pub fn why(&self) -> String {
        match self {
            Missing::NotFound => "it does not exist".to_string(),
            Missing::NotAFile => "it is not a file".to_string(),
            Missing::TooLarge => "it is larger than 16 MiB".to_string(),
            Missing::NotUtf8 => "it is not UTF-8".to_string(),
            Missing::Unreadable(reason) => reason.clone(),
        }
    }

    /// The hint of `W0052` for it.
    pub fn hint(&self) -> &'static str {
        match self {
            Missing::NotFound => "a relative path starts at the folder of the profile",
            Missing::NotAFile => "point `script-path` at a file",
            Missing::TooLarge => "a script may be at most 16 MiB",
            Missing::NotUtf8 => "save the script as UTF-8",
            Missing::Unreadable(_) => "check that rurge may read the file",
        }
    }
}

/// What `bytes` are as a script: at most `SCRIPT_MAX` as stored, one BOM at
/// the start taken off, strict UTF-8. The one reading of a script's bytes:
/// the local file at load time and the check of a download both ask it.
pub fn script_text(bytes: &[u8]) -> Result<ScriptText, Missing> {
    // the limit counts the bytes as they are stored: a BOM is one of them
    if bytes.len() as u64 > SCRIPT_MAX {
        return Err(Missing::TooLarge);
    }
    // one BOM at the start is what an editor leaves there: it is not text
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| Missing::NotUtf8)?;
    Ok(ScriptText(Arc::from(text)))
}

/// The check the resource manager runs on a downloaded script (phase 5 M2
/// design 6.2); `Err` is `Missing::why()`.
pub fn check_text(bytes: &[u8]) -> Result<(), String> {
    script_text(bytes)
        .map(|_| ())
        .map_err(|missing| missing.why())
}

/// Reads each local script of `scripts` once (the plan's P6 ① and ②): by the
/// path it is read from; every line whose script cannot be used gets a
/// `W0052`.
pub(crate) fn read_texts(
    scripts: &[Script],
    diags: &mut Diagnostics,
) -> BTreeMap<PathBuf, Result<ScriptText, Missing>> {
    let mut texts: BTreeMap<PathBuf, Result<ScriptText, Missing>> = BTreeMap::new();
    for script in scripts {
        // a URL script's text is the resource manager's
        let ScriptSource::Local { written, path } = &script.source else {
            continue;
        };
        // one reading a file, whatever number of lines name it
        texts
            .entry(path.clone())
            .or_insert_with(|| read_local(path));
        let Some(Err(missing)) = texts.get(path) else {
            continue;
        };
        // the path as this line writes it, not the one it resolves to: the same
        // message on every machine, and the hint says where a relative path
        // starts (design 6.1)
        diags.push(
            Diagnostic::warning(
                codes::W_SCRIPT_UNAVAILABLE,
                UNAVAILABLE
                    .replace("{name}", &script.name)
                    .replace("{path}", written)
                    .replace("{why}", &missing.why()),
            )
            .at(script.span.clone())
            .with_hint(missing.hint()),
        );
    }
    texts
}

/// Reads one local script (the plan's P6 ②): a file that is not one is
/// `NotAFile` — reading a directory gives a different error on each platform
/// — and a file too large is not read at all.
pub fn read_local(path: &Path) -> Result<ScriptText, Missing> {
    let read_error = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::NotFound => Missing::NotFound,
        _ => Missing::Unreadable(error.to_string()),
    };
    let metadata = std::fs::metadata(path).map_err(read_error)?;
    if !metadata.is_file() {
        return Err(Missing::NotAFile);
    }
    if metadata.len() > SCRIPT_MAX {
        return Err(Missing::TooLarge);
    }
    let bytes = std::fs::read(path).map_err(read_error)?;
    // a file that grew between the two steps is too large as well
    script_text(&bytes)
}

/// What the reader of `[Script]` gives: the scripts it kept, and the lines it
/// dropped only because `Reach` refuses their local path (`phase 5 M3 design
/// 3.3`). `refused` serves the check of the names `SCRIPT` rules and `[Host]`
/// entries reference and nothing else: it takes no name and is in no list of
/// scripts.
#[derive(Debug)]
pub struct Parsed {
    pub scripts: Vec<Script>,
    pub refused: Vec<Refused>,
}

/// A `[Script]` line dropped for its local path alone (`W0033`): its name and
/// its type as `SCRIPT_TYPES` writes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub name: String,
    pub kind: &'static str,
}

/// Reads the section's active lines in order, the way `parse_map_local` does;
/// `base_dir` is the folder of the main profile. Reads no file.
pub fn parse<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
    base_dir: &Path,
    diags: &mut Diagnostics,
) -> Parsed {
    let mut scripts: Vec<Script> = Vec::new();
    // The lines dropped for their local path alone, in the order they were
    // written: they are no script of this load, and the names they carry
    // count as defined all the same (`phase 5 M3 design 3.3`).
    let mut refused: Vec<Refused> = Vec::new();
    // The names that were kept. A set finds the second line of a name without
    // a walk over every kept line: a module may bring many `[Script]` lines,
    // and the walk would make a load quadratic in them.
    let mut names: HashSet<String> = HashSet::new();
    for entry in entries {
        let Some(script) = read_script(entry, base_dir, diags, &mut refused) else {
            continue;
        };
        // step 9: a name is kept once, compared as written (design 3.3); a
        // line that was not kept took no name
        if !names.insert(script.name.clone()) {
            diags.push(
                Diagnostic::warning(
                    codes::W_SCRIPT_DUPLICATE_NAME,
                    DUPLICATE_NAME.replace("{name}", &script.name),
                )
                .at(entry.span.clone()),
            );
            continue;
        }
        // step 10: a `cron` that fires more than 10 times an hour runs as
        // written, and iOS warns that it costs battery (design 5.2)
        if let ScriptKind::Cron(spec) = &script.kind
            && spec.fires_per_hour() > 10
        {
            diags.push(
                Diagnostic::info(
                    codes::I_SCRIPT_CRON_FREQUENT,
                    FREQUENT.replace("{name}", &script.name),
                )
                .at(entry.span.clone()),
            );
        }
        scripts.push(script);
    }
    Parsed { scripts, refused }
}

/// The seven types, as the reader tells them apart. The arms stand in the
/// order of `SCRIPT_TYPES`, so the number of one is its place there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScriptType {
    HttpRequest,
    HttpResponse,
    Rule,
    Dns,
    Event,
    Cron,
    Generic,
}

impl ScriptType {
    /// The type a word names, without regard to its case; `None` for a word
    /// that names none of the seven. The word is compared as given: a caller
    /// that wants it trimmed trims it first.
    fn of(word: &str) -> Option<ScriptType> {
        let index = SCRIPT_TYPES
            .iter()
            .position(|name| name.eq_ignore_ascii_case(word))?;
        Some(match index {
            0 => ScriptType::HttpRequest,
            1 => ScriptType::HttpResponse,
            2 => ScriptType::Rule,
            3 => ScriptType::Dns,
            4 => ScriptType::Event,
            5 => ScriptType::Cron,
            _ => ScriptType::Generic,
        })
    }

    fn name(self) -> &'static str {
        SCRIPT_TYPES[self as usize]
    }

    fn http(self) -> bool {
        matches!(self, ScriptType::HttpRequest | ScriptType::HttpResponse)
    }
}

/// One `[Script]` line, or nothing when it cannot be kept: the steps 1 to 8
/// of the phase 5 / M2a plan's P5 ①. Nothing of a file is read here. A line
/// dropped for its local path alone (`W0033`) is put on `refused` with its
/// name and type: the names `SCRIPT` rules and `[Host]` entries reference
/// count it as defined (`phase 5 M3 design 3.3`).
fn read_script(
    entry: &Entry,
    base_dir: &Path,
    diags: &mut Diagnostics,
    refused: &mut Vec<Refused>,
) -> Option<Script> {
    // step 1: a line that is no definition has no name
    let Some(line) = split_line(&entry.raw) else {
        diags.push(
            Diagnostic::warning(codes::W_SCRIPT_LINE_REJECTED, NO_NAME)
                .at(entry.span.clone())
                .with_hint(NO_NAME_HINT),
        );
        return None;
    };
    // step 2: the parameters; the value of the legacy form stands in front of
    // them, under the key its type gives it (design 3.1)
    let fields = split_fields(&entry.raw[line.params_at..]);
    let mut params = ParamMap::default();
    if let (Form::Legacy, Some(value)) = (line.form, line.value.as_deref())
        && let Some(key) = legacy_key(&line.head)
    {
        params.insert(key, value);
    }
    for field in &fields {
        if let Some((key, value)) = &field.param {
            params.insert(key, value);
        }
    }
    // step 3: the name
    let name = match (line.form, ScriptType::of(&line.head)) {
        (Form::Legacy, Some(ScriptType::Rule | ScriptType::Dns | ScriptType::Generic)) => {
            line.value.as_deref().map(|value| value.trim().to_string())
        }
        (Form::Legacy, _) => params.get("script-path").and_then(name_of_path),
        (Form::Modern, _) => Some(line.head.clone()),
    };
    let Some(name) = name.filter(|name| !name.is_empty()) else {
        diags.push(
            Diagnostic::warning(codes::W_SCRIPT_LINE_REJECTED, NO_NAME)
                .at(entry.span.clone())
                .with_hint(NO_NAME_HINT),
        );
        return None;
    };
    // step 4: the type, the first word of the legacy form or `type`
    let written_type = match line.form {
        Form::Legacy => line.head.clone(),
        Form::Modern => params
            .get("type")
            .map(str::trim)
            .unwrap_or("generic")
            .to_string(),
    };
    let Some(script_type) = ScriptType::of(&written_type) else {
        diags.push(
            Diagnostic::warning(
                codes::W_SCRIPT_LINE_REJECTED,
                UNKNOWN_TYPE
                    .replace("{name}", &name)
                    .replace("{value}", written_type.trim()),
            )
            .at(entry.span.clone())
            .with_hint(UNKNOWN_TYPE_HINT),
        );
        return None;
    };
    // step 5: `script-path` is required of every type
    let script_path = params
        .get("script-path")
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(script_path) = script_path else {
        diags.push(
            Diagnostic::warning(
                codes::W_SCRIPT_LINE_REJECTED,
                NO_PATH.replace("{name}", &name),
            )
            .at(entry.span.clone())
            .with_hint(NO_PATH_HINT),
        );
        return None;
    };
    // step 6: what else the type needs
    let required = match script_type {
        ScriptType::HttpRequest | ScriptType::HttpResponse => Some("pattern"),
        ScriptType::Cron => Some("cronexp"),
        _ => None,
    };
    if let Some(param) = required
        && params.get(param).is_none()
    {
        diags.push(
            Diagnostic::warning(
                codes::W_SCRIPT_LINE_REJECTED,
                MISSING_PARAMETER
                    .replace("{name}", &name)
                    .replace("{param}", param)
                    .replace("{type}", script_type.name()),
            )
            .at(entry.span.clone())
            .with_hint(MISSING_PARAMETER_HINT),
        );
        return None;
    }
    // step 7: every item as written. A key of another type is said once and
    // its value is not read; a key nothing knows is said and stays in the
    // line; a second item of a key that applies is not said at all
    let url = is_url(script_path);
    for field in &fields {
        let Some((key, _)) = &field.param else {
            // an item without an `=`: it may be part of the argument of the
            // line, so the message does not name it
            diags.push(
                Diagnostic::warning(
                    codes::W_UNKNOWN_KEY,
                    UNKNOWN_KEY_UNNAMED.replace("{name}", &name),
                )
                .at(entry.span.clone()),
            );
            continue;
        };
        let key = key.trim();
        let lower = key.to_ascii_lowercase();
        match applies(&lower, script_type, url) {
            Some(true) => {}
            Some(false) => {
                let message = if lower == "script-update-interval" {
                    NOT_APPLICABLE_LOCAL.replace("{name}", &name)
                } else {
                    NOT_APPLICABLE
                        .replace("{name}", &name)
                        .replace("{param}", &lower)
                        .replace("{type}", script_type.name())
                };
                diags.push(
                    Diagnostic::warning(codes::W_PARAM_NOT_APPLICABLE, message)
                        .at(entry.span.clone()),
                );
            }
            None => {
                let message = if is_plain_name(key) {
                    UNKNOWN_KEY.replace("{name}", &name).replace("{key}", key)
                } else {
                    UNKNOWN_KEY_UNNAMED.replace("{name}", &name)
                };
                diags.push(
                    Diagnostic::warning(codes::W_UNKNOWN_KEY, message).at(entry.span.clone()),
                );
            }
        }
    }
    // step 8: the parameters that apply, in the order of the table of the
    // plan's P5 ⑤. Each one that cannot be read is one `W0012`, the reading
    // goes on, and the line is not kept
    let mut invalid = false;
    let remote = if url {
        read_param(
            &params,
            "script-path",
            &name,
            entry,
            diags,
            &mut invalid,
            |value| Url::parse(value).map_err(|_| NOT_A_URL.to_string()),
        )
    } else {
        None
    };
    let update_interval = if url {
        read_param(
            &params,
            "script-update-interval",
            &name,
            entry,
            diags,
            &mut invalid,
            |value| {
                value
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| NOT_WHOLE_SECONDS.to_string())
            },
        )
        .unwrap_or(DEFAULT_UPDATE_INTERVAL)
    } else {
        DEFAULT_UPDATE_INTERVAL
    };
    let timeout = read_param(
        &params,
        "timeout",
        &name,
        entry,
        diags,
        &mut invalid,
        |value| match value.trim().parse::<u32>() {
            Ok(seconds) if seconds > 0 => Ok(Duration::from_secs(u64::from(seconds))),
            _ => Err(NOT_POSITIVE_SECONDS.to_string()),
        },
    )
    .unwrap_or(DEFAULT_TIMEOUT);
    // `argument` is taken as it stands, and never read out of the type
    let argument = params
        .get("argument")
        .map(|value| Secret::new(value.to_string()));
    // `engine`: all three are accepted, and none of them is kept
    let _ = read_param(
        &params,
        "engine",
        &name,
        entry,
        diags,
        &mut invalid,
        |value| match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "jsc" | "webview" => Ok(()),
            _ => Err(NOT_AN_ENGINE.to_string()),
        },
    );
    let debug = read_bool(&params, "debug", &name, entry, diags, &mut invalid);
    let pattern = if script_type.http() {
        read_param(
            &params,
            "pattern",
            &name,
            entry,
            diags,
            &mut invalid,
            Pattern::new,
        )
    } else {
        None
    };
    let requires_body = script_type.http()
        && read_bool(&params, "requires-body", &name, entry, diags, &mut invalid);
    let max_size = if script_type.http() {
        read_param(
            &params,
            "max-size",
            &name,
            entry,
            diags,
            &mut invalid,
            |value| match value.trim().parse::<i64>() {
                Ok(-1) => Ok(MaxSize::Unlimited),
                Ok(bytes) if bytes >= 0 => Ok(MaxSize::Bytes(bytes as u64)),
                _ => Err(NOT_A_SIZE.to_string()),
            },
        )
        .unwrap_or(DEFAULT_MAX_SIZE)
    } else {
        DEFAULT_MAX_SIZE
    };
    let binary_body_mode = script_type.http()
        && read_bool(
            &params,
            "binary-body-mode",
            &name,
            entry,
            diags,
            &mut invalid,
        );
    let full_header_mode = script_type.http()
        && read_bool(
            &params,
            "full-header-mode",
            &name,
            entry,
            diags,
            &mut invalid,
        );
    let cronexp = if script_type == ScriptType::Cron {
        read_param(
            &params,
            "cronexp",
            &name,
            entry,
            diags,
            &mut invalid,
            cron::parse,
        )
    } else {
        None
    };
    let event_name = if script_type == ScriptType::Event {
        read_param(
            &params,
            "event-name",
            &name,
            entry,
            diags,
            &mut invalid,
            |value| EventName::of(value).ok_or_else(|| NOT_AN_EVENT.to_string()),
        )
    } else {
        None
    };
    // `wake-system` is accepted and has no effect, as on Surge Mac
    if script_type == ScriptType::Cron {
        let _ = read_bool(&params, "wake-system", &name, entry, diags, &mut invalid);
    }
    if invalid {
        return None;
    }
    let source = match remote {
        Some(url) => ScriptSource::Remote {
            url,
            update_interval,
        },
        // a `script-path` that starts like a URL and is none has been said
        // and returned already
        None if url => return None,
        None => ScriptSource::Local {
            written: script_path.to_string(),
            path: resolve_path(script_path, base_dir),
        },
    };
    // A local path is only the user's own text's to name (design 6.1): the
    // line is dropped here, after the parameters are read (the step 8 of the
    // plan's P5 ①) and before it takes a name (the step 9 below, in `parse`).
    // A URL is downloaded text like any other, whatever this text is.
    if matches!(source, ScriptSource::Local { .. })
        && let Some(refusal) = entry.origin.reach().script_refusal()
    {
        diags.push(
            Diagnostic::warning(
                codes::W_REMOTE_LOCAL_ACCESS,
                format!("[Script] `{name}`: {}", refusal.message),
            )
            .at(entry.span.clone())
            .with_hint(refusal.hint),
        );
        // the name and the type go on for the check of what references them;
        // the line itself took no name (`phase 5 M3 design 3.3`)
        refused.push(Refused {
            name,
            kind: script_type.name(),
        });
        return None;
    }
    let kind = match script_type {
        ScriptType::HttpRequest => ScriptKind::HttpRequest(HttpScript {
            pattern: pattern?,
            requires_body,
            max_size,
            binary_body_mode,
            full_header_mode,
        }),
        ScriptType::HttpResponse => ScriptKind::HttpResponse(HttpScript {
            pattern: pattern?,
            requires_body,
            max_size,
            binary_body_mode,
            full_header_mode,
        }),
        ScriptType::Rule => ScriptKind::Rule,
        ScriptType::Dns => ScriptKind::Dns,
        ScriptType::Event => ScriptKind::Event(event_name),
        ScriptType::Cron => ScriptKind::Cron(cronexp?),
        ScriptType::Generic => ScriptKind::Generic,
    };
    Some(Script {
        name,
        kind,
        source,
        timeout,
        argument,
        debug,
        reach: entry.origin.reach(),
        span: entry.span.clone(),
    })
}

/// Reads the parameter `key`, the first item of that name; `None` when the
/// line does not write it. A value that cannot be read is one `W0012` (S5)
/// and marks the line as one not to keep; the caller goes on, so that each
/// parameter that cannot be read is said.
fn read_param<T>(
    params: &ParamMap,
    key: &str,
    name: &str,
    entry: &Entry,
    diags: &mut Diagnostics,
    invalid: &mut bool,
    read: impl FnOnce(&str) -> Result<T, String>,
) -> Option<T> {
    let value = params.get(key)?;
    match read(value) {
        Ok(value) => Some(value),
        Err(reason) => {
            *invalid = true;
            diags.push(
                Diagnostic::warning(
                    codes::W_INVALID_VALUE,
                    INVALID_VALUE
                        .replace("{name}", name)
                        .replace("{param}", key)
                        .replace("{reason}", &reason),
                )
                .at(entry.span.clone()),
            );
            None
        }
    }
}

/// Reads a parameter that is a boolean, `false` when it is not written.
fn read_bool(
    params: &ParamMap,
    key: &str,
    name: &str,
    entry: &Entry,
    diags: &mut Diagnostics,
    invalid: &mut bool,
) -> bool {
    read_param(params, key, name, entry, diags, invalid, |value| {
        parse_bool(value).ok_or_else(|| NOT_A_BOOLEAN.to_string())
    })
    .unwrap_or(false)
}

/// The parameter a legacy line's value stands under (design 3.1): the pattern
/// of an `http-*`, the expression of a `cron` and the name of an `event`. The
/// other three types take the value as the name, so it is no parameter.
fn legacy_key(type_word: &str) -> Option<&'static str> {
    Some(match ScriptType::of(type_word)? {
        ScriptType::HttpRequest | ScriptType::HttpResponse => "pattern",
        ScriptType::Cron => "cronexp",
        ScriptType::Event => "event-name",
        _ => return None,
    })
}

/// Whether `key`, its case set aside, is one of the 15 parameters, and whether
/// it applies to a script of `type` — `Some(None)` for a key nothing knows
/// (the plan's P5 ②). `script-update-interval` applies to a URL's script only.
fn applies(key: &str, kind: ScriptType, url: bool) -> Option<bool> {
    Some(match key {
        "type" | "script-path" | "timeout" | "argument" | "engine" | "debug" => true,
        "script-update-interval" => url,
        "pattern" | "requires-body" | "max-size" | "binary-body-mode" | "full-header-mode" => {
            kind.http()
        }
        "cronexp" | "wake-system" => kind == ScriptType::Cron,
        "event-name" => kind == ScriptType::Event,
        _ => return None,
    })
}

/// Whether a `script-path` is a URL: it starts with `http://` or `https://`,
/// whatever the case of the two (the plan's P5 ③). Whether the URL can be
/// read is a later question.
fn is_url(script_path: &str) -> bool {
    starts_with_ci(script_path, "http://") || starts_with_ci(script_path, "https://")
}

/// The path a local `script-path` names: as written when it is absolute, and
/// joined to the folder of the main profile otherwise (design 6.1).
fn resolve_path(written: &str, base_dir: &Path) -> PathBuf {
    let path = Path::new(written);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(written)
    }
}

/// The messages of `[Script]` (the phase 5 / M2a plan's S1 to S12, word for
/// word). `{…}` is filled in, and nothing of a value ever is.
const NO_NAME: &str = "[Script]: the line has no script name; the line is ignored";
const NO_PATH: &str = "[Script] `{name}`: `script-path` is required; the line is ignored";
const UNKNOWN_TYPE: &str = "[Script] `{name}`: unknown script type `{value}`; the line is ignored";
const MISSING_PARAMETER: &str =
    "[Script] `{name}`: `{param}` is required for a `{type}` script; the line is ignored";
const INVALID_VALUE: &str = "[Script] `{name}`: invalid `{param}`: {reason}; the line is ignored";
const DUPLICATE_NAME: &str =
    "[Script] `{name}`: a script of this name is already defined; the line is ignored";
const UNKNOWN_KEY: &str = "[Script] `{name}`: unknown parameter `{key}` ignored";
const UNKNOWN_KEY_UNNAMED: &str = "[Script] `{name}`: unknown parameter ignored";
const NOT_APPLICABLE: &str =
    "[Script] `{name}`: `{param}` does not apply to `{type}` scripts; ignored";
const NOT_APPLICABLE_LOCAL: &str =
    "[Script] `{name}`: `script-update-interval` does not apply to a local script; ignored";
const FREQUENT: &str = "[Script] `{name}`: `cronexp` fires more than 10 times an hour";
const UNAVAILABLE: &str =
    "[Script] `{name}`: the script `{path}` cannot be used: {why}; it has no effect until it can";

/// What `{reason}` says when a value cannot be read (the plan's V1 to V7).
const NOT_A_URL: &str = "not a URL rurge can download";
const NOT_WHOLE_SECONDS: &str = "expected a whole number of seconds";
const NOT_POSITIVE_SECONDS: &str = "expected a whole number of seconds greater than 0";
const NOT_AN_ENGINE: &str = "expected auto, jsc or webview";
const NOT_A_BOOLEAN: &str = "expected true or false";
const NOT_A_SIZE: &str = "expected -1 or a number of bytes";
const NOT_AN_EVENT: &str =
    "expected engine-started, profile-reloaded, network-changed or notification";

/// The hints the four places of `W0050` carry (the plan's H1 to H4).
const NO_NAME_HINT: &str = "start the line with a name and an equals sign";
const NO_PATH_HINT: &str = "give the script a script-path";
const UNKNOWN_TYPE_HINT: &str =
    "use http-request, http-response, rule, dns, event, cron or generic";
const MISSING_PARAMETER_HINT: &str = "add the parameter this type of script needs";

/// What a line leaves out when it writes nothing (design 3.2).
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_UPDATE_INTERVAL: i64 = 86_400;
const DEFAULT_MAX_SIZE: MaxSize = MaxSize::Bytes(10_485_760);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LoadOptions, Loaded, from_text};

    /// Loads `text` as the profile `/profiles/t.conf`, the way the loader does
    /// it, so that a relative `script-path` joins `/profiles`.
    fn load(text: &str) -> Loaded {
        from_text(
            text,
            Path::new("/profiles/t.conf"),
            &LoadOptions::for_tests(),
        )
    }

    /// Every diagnostic of a load as one line: its severity, its code, its
    /// hint, the line of the profile it is at, and the whole message. A test
    /// compares the lines of a load with the ones it expects, in order.
    ///
    /// What says that a script's file cannot be used is left out: a load here
    /// runs against `/profiles`, where none of the scripts a test names is, and
    /// what these tests are about is what the section itself says about a line.
    /// `unavailable` reads those.
    fn said(loaded: &Loaded) -> Vec<String> {
        lines(loaded, |code| code != codes::W_SCRIPT_UNAVAILABLE)
    }

    /// The lines `said` writes for the scripts whose file cannot be used.
    fn unavailable(loaded: &Loaded) -> Vec<String> {
        lines(loaded, |code| code == codes::W_SCRIPT_UNAVAILABLE)
    }

    fn lines(loaded: &Loaded, keep: impl Fn(&str) -> bool) -> Vec<String> {
        loaded
            .diagnostics
            .iter()
            .filter(|d| keep(d.code))
            .map(|d| {
                format!(
                    "{} {} hint={:?} line={:?}: {}",
                    d.severity,
                    d.code,
                    d.hint,
                    d.span.as_ref().map(|span| span.line),
                    d.message
                )
            })
            .collect()
    }

    /// The line `said` writes for a diagnostic at `line`.
    fn told(severity: &str, code: &str, hint: Option<&str>, line: u32, message: &str) -> String {
        format!("{severity} {code} hint={hint:?} line=Some({line}): {message}")
    }

    /// The four steps of design 3.1, one line each: the form, the name (or the
    /// type as written), the value, and where the parameters start.
    #[test]
    fn a_line_is_split_in_the_four_steps() {
        for (raw, form, head, value, params) in [
            (
                r"Cookie = type=http-response, pattern=^https?://x\.test/, script-path=s.js",
                Form::Modern,
                "Cookie",
                None,
                r"type=http-response, pattern=^https?://x\.test/, script-path=s.js",
            ),
            // the first word is no type: the name holds the blank
            (
                r#"My Script = type=cron, cronexp="0 9 * * *", script-path=s.js"#,
                Form::Modern,
                "My Script",
                None,
                r#"type=cron, cronexp="0 9 * * *", script-path=s.js"#,
            ),
            // the legacy form is tried, and what follows the value is no
            // parameter: the key before its `=` is empty
            (
                r#"cron job = type=cron, cronexp="0 9 * * *", script-path=s.js"#,
                Form::Modern,
                "cron job",
                None,
                r#"type=cron, cronexp="0 9 * * *", script-path=s.js"#,
            ),
            (
                r#"cron "0 9 * * 1-5" script-path=s.js, timeout=10"#,
                Form::Legacy,
                "cron",
                Some("0 9 * * 1-5"),
                "script-path=s.js, timeout=10",
            ),
            // the manual's example
            (
                "http-response ^http://example.com script-path=x.js,requires-body=true",
                Form::Legacy,
                "http-response",
                Some("^http://example.com"),
                "script-path=x.js,requires-body=true",
            ),
            // the type is compared without its case; the head is as written
            (
                r"HTTP-Request ^http://x\.test/ script-path=x.js",
                Form::Legacy,
                "HTTP-Request",
                Some(r"^http://x\.test/"),
                "script-path=x.js",
            ),
            // a white space other than a space or a tab is no blank (design
            // 3.1): the first word is `generic` and a no-break space, no type
            (
                "generic\u{a0} n script-path=x.js",
                Form::Modern,
                "generic\u{a0} n script-path",
                None,
                "x.js",
            ),
            // the first `=` stands in the value, and the left half holds a
            // blank: the legacy form, not a name with a blank
            (
                r"http-request ^http://x\.test/\?a=b script-path=s.js",
                Form::Legacy,
                "http-request",
                Some(r"^http://x\.test/\?a=b"),
                "script-path=s.js",
            ),
            // what follows the value is no parameter: its key holds a blank
            (
                "generic my panel script-path=p.js",
                Form::Modern,
                "generic my panel script-path",
                None,
                "p.js",
            ),
            // the quote is not closed: no value, so no legacy form
            (
                r#"cron "0 9 * * * script-path=s.js"#,
                Form::Modern,
                r#"cron "0 9 * * * script-path"#,
                None,
                "s.js",
            ),
            // a value of more than one byte, and the cut stays on its bounds
            (
                r#"cron "每天 9 点" script-path=s.js"#,
                Form::Legacy,
                "cron",
                Some("每天 9 点"),
                "script-path=s.js",
            ),
            // the legacy form with nothing after the value
            (
                r"http-request ^http://x\.test/\?a=b",
                Form::Legacy,
                "http-request",
                Some(r"^http://x\.test/\?a=b"),
                "",
            ),
        ] {
            let line = split_line(raw).unwrap_or_else(|| panic!("no split for {raw:?}"));
            assert_eq!(line.form, form, "{raw:?}");
            assert_eq!(line.head, head, "{raw:?}");
            assert_eq!(line.value.as_deref(), value, "{raw:?}");
            assert_eq!(&raw[line.params_at..], params, "{raw:?}");
        }
        // no `=` at all, or nothing in front of the first one
        for raw in [
            "generic panel",
            r#"generic "my panel""#,
            "= type=cron, script-path=s.js",
        ] {
            assert!(split_line(raw).is_none(), "{raw:?}");
        }
    }

    /// The name of a legacy line is the last part of its `script-path`
    /// (design 3.3, the plan's P3 ③): both separators on every platform, no
    /// percent-decoding, no extension taken off.
    #[test]
    fn a_legacy_line_takes_its_name_from_the_script_path() {
        for (path, name) in [
            ("https://example.com/a/b/s.js?token=S3CR3T#x", Some("s.js")),
            ("HTTPS://example.com/s.js", Some("s.js")),
            ("scripts/x.js", Some("x.js")),
            (r"scripts\x.js", Some("x.js")),
            ("x.js", Some("x.js")),
            ("https://example.com/a%20b.js", Some("a%20b.js")),
            ("https://example.com/dir/", None),
            ("dir/", None),
            ("", None),
        ] {
            assert_eq!(name_of_path(path).as_deref(), name, "{path:?}");
        }
    }

    /// The seven types, each read with the defaults of its parameters, and the
    /// name each type gives itself (design 3.2 and 4).
    #[test]
    fn each_type_and_its_defaults() {
        let loaded = load(
            "[Script]\n\
Req = type=http-request, pattern=^http://x\\.test/, script-path=s.js\n\
Res = type=http-response, pattern=^http://x\\.test/, script-path=s.js\n\
R = type=rule, script-path=r.js\n\
D = type=dns, script-path=d.js\n\
E = type=event, script-path=e.js\n\
C = type=cron, cronexp=\"0 9 * * *\", script-path=c.js\n\
G = type=generic, script-path=g.js\n\
Plain = script-path=p.js\n\
FromUrl = type=generic, script-path=https://h.test/u.js\n\
[Rule]\nFINAL,DIRECT\n",
        );
        assert!(said(&loaded).is_empty(), "{:#?}", loaded.diagnostics);
        let scripts = &loaded.config.scripts;
        let names: Vec<&str> = scripts.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            ["Req", "Res", "R", "D", "E", "C", "G", "Plain", "FromUrl"]
        );
        let types: Vec<&str> = scripts.iter().map(|s| s.kind.name()).collect();
        assert_eq!(
            types,
            [
                "http-request",
                "http-response",
                "rule",
                "dns",
                "event",
                "cron",
                "generic",
                "generic",
                "generic"
            ]
        );
        // the defaults every script has
        for script in scripts {
            assert_eq!(script.timeout, Duration::from_secs(5), "{}", script.name);
            assert!(!script.debug, "{}", script.name);
            assert_eq!(script.argument, None, "{}", script.name);
        }
        // the parameters of the two `http-*` types
        for script in &scripts[..2] {
            let http = match &script.kind {
                ScriptKind::HttpRequest(http) | ScriptKind::HttpResponse(http) => http,
                other => panic!("{}: {}", script.name, other.name()),
            };
            assert_eq!(http.pattern.source, r"^http://x\.test/", "{}", script.name);
            assert!(!http.requires_body, "{}", script.name);
            assert!(!http.binary_body_mode, "{}", script.name);
            assert!(!http.full_header_mode, "{}", script.name);
            assert_eq!(http.max_size, MaxSize::Bytes(10_485_760), "{}", script.name);
        }
        // an `event` without `event-name` never runs, and no `type` is generic
        assert_eq!(scripts[4].kind, ScriptKind::Event(None));
        // a relative path starts at the folder of the profile, and a URL is
        // downloaded every 86400 seconds unless the line says otherwise
        assert_eq!(
            scripts[0].source,
            ScriptSource::Local {
                written: "s.js".to_string(),
                path: Path::new("/profiles").join("s.js"),
            }
        );
        assert_eq!(
            scripts[8].source,
            ScriptSource::Remote {
                url: Url::parse("https://h.test/u.js").expect("a URL"),
                update_interval: 86_400,
            }
        );
    }

    /// Every one of the 15 parameters is read, and a key written in another
    /// case is the same key (the plan's P5 ② and ⑤, review point 2).
    #[test]
    fn every_parameter_is_read() {
        let loaded = load(
            "[Script]\n\
H = type=http-request, pattern=^http://x\\.test/, script-path=https://h.test/s.js, timeout=30, debug=true, argument=\"a,b\", engine=JSC, requires-body=1, max-size=-1, binary-body-mode=yes, full-header-mode=true, script-update-interval=600\n\
Z = Type=HTTP-Request, Pattern=^http://y\\.test/, Script-Path=z.js, Max-Size=0, Requires-Body=0\n\
C = Type=CRON, CronExp=\"0 9 * * *\", Script-Path=c.js, wake-system=true, Timeout=1\n\
E = type=event, event-name=network-changed, script-path=e.js, Debug=NO\n\
[Rule]\nFINAL,DIRECT\n",
        );
        assert!(said(&loaded).is_empty(), "{:#?}", loaded.diagnostics);
        let scripts = &loaded.config.scripts;
        let first = &scripts[0];
        assert_eq!(first.timeout, Duration::from_secs(30));
        assert!(first.debug);
        assert_eq!(first.argument, Some(Secret::new("a,b".to_string())));
        assert_eq!(
            first.source,
            ScriptSource::Remote {
                url: Url::parse("https://h.test/s.js").expect("a URL"),
                update_interval: 600,
            }
        );
        match &first.kind {
            ScriptKind::HttpRequest(http) => {
                assert!(http.requires_body);
                assert!(http.binary_body_mode);
                assert!(http.full_header_mode);
                assert_eq!(http.max_size, MaxSize::Unlimited);
            }
            other => panic!("H: {}", other.name()),
        }
        // `0` bytes is a size, not the unlimited one
        match &scripts[1].kind {
            ScriptKind::HttpRequest(http) => {
                assert_eq!(http.max_size, MaxSize::Bytes(0));
                assert!(!http.requires_body);
            }
            other => panic!("Z: {}", other.name()),
        }
        // a `cron` script: `wake-system` is accepted and has no effect
        match &scripts[2].kind {
            ScriptKind::Cron(spec) => assert_eq!(spec.source, "0 9 * * *"),
            other => panic!("C: {}", other.name()),
        }
        assert_eq!(scripts[2].timeout, Duration::from_secs(1));
        // an `event` with its name, and a value of `debug` that is false
        assert_eq!(
            scripts[3].kind,
            ScriptKind::Event(Some(EventName::NetworkChanged))
        );
        assert_eq!(EventName::NetworkChanged.name(), "network-changed");
        assert!(!scripts[3].debug);
    }

    /// A value the reader cannot read is one `W0012` (S5) and the line is not
    /// kept; several of them come in the order of the table, not the order
    /// they are written in (the plan's P5 ⑤).
    #[test]
    fn values_that_cannot_be_read() {
        let pattern = Pattern::new("(").expect_err("`(` is no regular expression");
        let loaded = load(
            "[Script]\n\
Sp = type=generic, script-path=https://exa mple.com/s.js\n\
Int = type=generic, script-path=https://h.test/s.js, script-update-interval=1.5\n\
To = type=generic, script-path=t.js, timeout=0\n\
Eng = type=generic, script-path=e.js, engine=v8\n\
Dbg = type=generic, script-path=d.js, debug=maybe\n\
Pat = type=http-request, pattern=(, script-path=p.js\n\
Rb = type=http-request, pattern=^http://x\\.test/, script-path=r.js, requires-body=2\n\
Max = type=http-request, pattern=^http://x\\.test/, script-path=m.js, max-size=-2\n\
Bin = type=http-request, pattern=^http://x\\.test/, script-path=b.js, binary-body-mode=2\n\
Full = type=http-request, pattern=^http://x\\.test/, script-path=f.js, full-header-mode=2\n\
Cron = type=cron, cronexp=\"0 9 * *\", script-path=c.js\n\
Ev = type=event, script-path=ev.js, event-name=notification-x\n\
Wake = type=cron, cronexp=\"0 9 * * *\", script-path=w.js, wake-system=x\n\
Two = type=http-request, pattern=^http://x\\.test/, script-path=two.js, max-size=x, timeout=0\n\
[Rule]\nFINAL,DIRECT\n",
        );
        let mut expected: Vec<String> = [
            ("Sp", "script-path", "not a URL rurge can download", 2),
            (
                "Int",
                "script-update-interval",
                "expected a whole number of seconds",
                3,
            ),
            (
                "To",
                "timeout",
                "expected a whole number of seconds greater than 0",
                4,
            ),
            ("Eng", "engine", "expected auto, jsc or webview", 5),
            ("Dbg", "debug", "expected true or false", 6),
            ("Pat", "pattern", pattern.as_str(), 7),
            ("Rb", "requires-body", "expected true or false", 8),
            ("Max", "max-size", "expected -1 or a number of bytes", 9),
            ("Bin", "binary-body-mode", "expected true or false", 10),
            ("Full", "full-header-mode", "expected true or false", 11),
            ("Cron", "cronexp", "expected 5 or 6 fields, found 4", 12),
            (
                "Ev",
                "event-name",
                "expected engine-started, profile-reloaded, network-changed or notification",
                13,
            ),
            ("Wake", "wake-system", "expected true or false", 14),
        ]
        .iter()
        .map(|(name, param, reason, line)| {
            told(
                "warning",
                codes::W_INVALID_VALUE,
                None,
                *line,
                &format!("[Script] `{name}`: invalid `{param}`: {reason}; the line is ignored"),
            )
        })
        .collect();
        // written `max-size` first and `timeout` second: the table's order
        expected.push(told(
            "warning",
            codes::W_INVALID_VALUE,
            None,
            15,
            "[Script] `Two`: invalid `timeout`: expected a whole number of seconds greater than 0; the line is ignored",
        ));
        expected.push(told(
            "warning",
            codes::W_INVALID_VALUE,
            None,
            15,
            "[Script] `Two`: invalid `max-size`: expected -1 or a number of bytes; the line is ignored",
        ));
        assert_eq!(said(&loaded), expected);
        assert!(loaded.config.scripts.is_empty());
    }

    /// A key of another application is said once and the line stays; a key
    /// written the way no parameter name is, and an item without an `=`, are
    /// said without naming them (design 3.2, review point 2).
    #[test]
    fn an_unknown_key_is_ignored_and_the_line_stays() {
        let loaded = load(
            "[Script]\n\
A = type=generic, script-path=a.js, img-url=x\n\
B = type=generic, script-path=b.js, Img-Url=x\n\
C = type=generic, script-path=c.js, foo\n\
D = type=generic, script-path=d.js, argument=a,b\n\
[Rule]\nFINAL,DIRECT\n",
        );
        let hint = codes::hint(codes::W_UNKNOWN_KEY);
        assert_eq!(
            said(&loaded),
            [
                told(
                    "warning",
                    codes::W_UNKNOWN_KEY,
                    hint,
                    2,
                    "[Script] `A`: unknown parameter `img-url` ignored"
                ),
                told(
                    "warning",
                    codes::W_UNKNOWN_KEY,
                    hint,
                    3,
                    "[Script] `B`: unknown parameter ignored"
                ),
                told(
                    "warning",
                    codes::W_UNKNOWN_KEY,
                    hint,
                    4,
                    "[Script] `C`: unknown parameter ignored"
                ),
                told(
                    "warning",
                    codes::W_UNKNOWN_KEY,
                    hint,
                    5,
                    "[Script] `D`: unknown parameter ignored"
                ),
            ]
        );
        // `argument=a,b`: the value stops at the comma, so `b` is the item
        // without an `=`, and the argument is `a`
        let scripts = &loaded.config.scripts;
        assert_eq!(scripts.len(), 4);
        assert_eq!(scripts[3].argument, Some(Secret::new("a".to_string())));
    }

    /// A parameter of another type is said once and its value is not read, so
    /// one parameter is at most one diagnostic; the line stays (design 3.2).
    #[test]
    fn a_parameter_for_another_type_is_ignored() {
        let loaded = load(
            "[Script]\n\
C = type=cron, cronexp=\"0 9 * * *\", script-path=c.js, pattern=(\n\
R = type=rule, script-path=r.js, cronexp=\"0 9 * * *\"\n\
G = type=generic, script-path=g.js, event-name=network-changed\n\
H = type=http-request, pattern=^http://x\\.test/, script-path=h.js, wake-system=true\n\
L = type=generic, script-path=l.js, script-update-interval=600\n\
[Rule]\nFINAL,DIRECT\n",
        );
        assert_eq!(
            said(&loaded),
            [
                told(
                    "warning",
                    codes::W_PARAM_NOT_APPLICABLE,
                    None,
                    2,
                    "[Script] `C`: `pattern` does not apply to `cron` scripts; ignored"
                ),
                told(
                    "warning",
                    codes::W_PARAM_NOT_APPLICABLE,
                    None,
                    3,
                    "[Script] `R`: `cronexp` does not apply to `rule` scripts; ignored"
                ),
                told(
                    "warning",
                    codes::W_PARAM_NOT_APPLICABLE,
                    None,
                    4,
                    "[Script] `G`: `event-name` does not apply to `generic` scripts; ignored"
                ),
                told(
                    "warning",
                    codes::W_PARAM_NOT_APPLICABLE,
                    None,
                    5,
                    "[Script] `H`: `wake-system` does not apply to `http-request` scripts; ignored"
                ),
                told(
                    "warning",
                    codes::W_PARAM_NOT_APPLICABLE,
                    None,
                    6,
                    "[Script] `L`: `script-update-interval` does not apply to a local script; ignored"
                ),
            ]
        );
        assert_eq!(loaded.config.scripts.len(), 5);
    }

    /// A key written twice is read once, the first; the value of the legacy
    /// form is a parameter written in front of every other (design 3.1, 3.2).
    #[test]
    fn the_first_of_a_key_counts() {
        let loaded = load(
            "[Script]\n\
A = type=generic, script-path=a.js, timeout=10, timeout=x\n\
cron \"0 9 * * *\" cronexp=\"0 10 * * *\", script-path=s.js\n\
[Rule]\nFINAL,DIRECT\n",
        );
        assert!(said(&loaded).is_empty(), "{:#?}", loaded.diagnostics);
        assert_eq!(loaded.config.scripts[0].timeout, Duration::from_secs(10));
        match &loaded.config.scripts[1].kind {
            ScriptKind::Cron(spec) => assert_eq!(spec.source, "0 9 * * *"),
            other => panic!("{}", other.name()),
        }
    }

    /// The four ways a line is not a script (design 3.4): one `W0050` with the
    /// hint of its place, and nothing else of that line.
    #[test]
    fn lines_that_are_not_scripts() {
        let loaded = load(
            "[Script]\n\
generic panel\n\
A = type=generic, img-url=x\n\
B = type=bogus, script-path=b.js\n\
C = type=HTTP-Request, script-path=c.js\n\
D = type=cron, script-path=d.js\n\
[Rule]\nFINAL,DIRECT\n",
        );
        assert_eq!(
            said(&loaded),
            [
                told(
                    "warning",
                    codes::W_SCRIPT_LINE_REJECTED,
                    Some("start the line with a name and an equals sign"),
                    2,
                    "[Script]: the line has no script name; the line is ignored"
                ),
                told(
                    "warning",
                    codes::W_SCRIPT_LINE_REJECTED,
                    Some("give the script a script-path"),
                    3,
                    "[Script] `A`: `script-path` is required; the line is ignored"
                ),
                told(
                    "warning",
                    codes::W_SCRIPT_LINE_REJECTED,
                    Some("use http-request, http-response, rule, dns, event, cron or generic"),
                    4,
                    "[Script] `B`: unknown script type `bogus`; the line is ignored"
                ),
                told(
                    "warning",
                    codes::W_SCRIPT_LINE_REJECTED,
                    Some("add the parameter this type of script needs"),
                    5,
                    "[Script] `C`: `pattern` is required for a `http-request` script; the line is ignored"
                ),
                told(
                    "warning",
                    codes::W_SCRIPT_LINE_REJECTED,
                    Some("add the parameter this type of script needs"),
                    6,
                    "[Script] `D`: `cronexp` is required for a `cron` script; the line is ignored"
                ),
            ]
        );
        assert!(loaded.config.scripts.is_empty());
    }

    /// A legacy line takes its name from its value for `rule`, `dns` and
    /// `generic`, and from the last part of its `script-path` for the rest
    /// (design 3.3).
    #[test]
    fn names_of_legacy_lines() {
        let loaded = load(
            "[Script]\n\
generic my-panel script-path=p.js\n\
cron \"0 9 * * *\" script-path=https://h.test/a/n.js?t=1\n\
event network-changed script-path=dir/e.js\n\
http-request ^http://x\\.test/ script-path=https://h.test/dir/\n\
[Rule]\nFINAL,DIRECT\n",
        );
        let scripts = &loaded.config.scripts;
        let names: Vec<&str> = scripts.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["my-panel", "n.js", "e.js"]);
        assert_eq!(
            scripts[2].kind,
            ScriptKind::Event(Some(EventName::NetworkChanged))
        );
        // a URL that ends at `/` names nothing, so the line has no name
        assert_eq!(
            said(&loaded),
            [told(
                "warning",
                codes::W_SCRIPT_LINE_REJECTED,
                Some("start the line with a name and an equals sign"),
                5,
                "[Script]: the line has no script name; the line is ignored"
            )]
        );
    }

    /// A name is kept once, compared as written; a line that is not kept does
    /// not take its name (design 3.3).
    #[test]
    fn a_second_script_of_a_name_is_ignored() {
        let loaded = load(
            "[Script]\n\
A = type=generic, script-path=a.js\n\
A = type=generic, script-path=a2.js\n\
a = type=generic, script-path=lower.js\n\
B = type=bogus, script-path=b.js\n\
B = type=generic, script-path=b2.js\n\
[Rule]\nFINAL,DIRECT\n",
        );
        let names: Vec<&str> = loaded
            .config
            .scripts
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, ["A", "a", "B"]);
        assert_eq!(
            said(&loaded),
            [
                told(
                    "warning",
                    codes::W_SCRIPT_DUPLICATE_NAME,
                    codes::hint(codes::W_SCRIPT_DUPLICATE_NAME),
                    3,
                    "[Script] `A`: a script of this name is already defined; the line is ignored"
                ),
                told(
                    "warning",
                    codes::W_SCRIPT_LINE_REJECTED,
                    Some("use http-request, http-response, rule, dns, event, cron or generic"),
                    5,
                    "[Script] `B`: unknown script type `bogus`; the line is ignored"
                ),
            ]
        );
    }

    /// A `cron` script that fires more than 10 times an hour is an info; it
    /// runs as written (design 5.2).
    #[test]
    fn a_frequent_cron_is_a_hint() {
        let loaded = load(
            "[Script]\n\
A = type=cron, cronexp=\"*/6 * * * *\", script-path=a.js\n\
B = type=cron, cronexp=\"*/5 * * * *\", script-path=b.js\n\
C = type=cron, cronexp=\"*/30 * * * * *\", script-path=c.js\n\
D = type=cron, cronexp=\"0 0 31 2 *\", script-path=d.js\n\
[Rule]\nFINAL,DIRECT\n",
        );
        let frequent = |name: &str, line: u32| {
            told(
                "info",
                codes::I_SCRIPT_CRON_FREQUENT,
                codes::hint(codes::I_SCRIPT_CRON_FREQUENT),
                line,
                &format!("[Script] `{name}`: `cronexp` fires more than 10 times an hour"),
            )
        };
        assert_eq!(said(&loaded), [frequent("B", 3), frequent("C", 4)]);
        assert_eq!(loaded.config.scripts.len(), 4);
    }

    /// A macro is not a cron expression: the expression is read as fields, and
    /// `@daily` is one of them (design 5.1).
    #[test]
    fn a_macro_is_not_a_cron_expression() {
        let loaded = load(
            "[Script]\nA = type=cron, cronexp=@daily, script-path=a.js\n[Rule]\nFINAL,DIRECT\n",
        );
        assert_eq!(
            said(&loaded),
            [told(
                "warning",
                codes::W_INVALID_VALUE,
                None,
                2,
                "[Script] `A`: invalid `cronexp`: expected 5 or 6 fields, found 1; the line is ignored"
            )]
        );
        assert!(loaded.config.scripts.is_empty());
    }

    /// The scripts keep the order of the section and the line each one stands
    /// on, and `[Script]` is no longer a section that does nothing (design
    /// 3.6).
    #[test]
    fn scripts_keep_the_order_of_the_section() {
        let loaded = load(
            "[Script]\n\
One = type=generic, script-path=1.js\n\
Two = type=rule, script-path=2.js\n\
Three = type=dns, script-path=3.js\n\
[Rule]\nFINAL,DIRECT\n",
        );
        let kept: Vec<(&str, u32)> = loaded
            .config
            .scripts
            .iter()
            .map(|s| (s.name.as_str(), s.span.line))
            .collect();
        assert_eq!(kept, [("One", 2), ("Two", 3), ("Three", 4)]);
        assert!(loaded.config.deferred.get("Script").is_none());
        assert!(
            !said(&loaded)
                .iter()
                .any(|line| line.contains(codes::W_DEFERRED_SECTION)),
            "{:#?}",
            loaded.diagnostics
        );
    }

    /// The bytes of a script are read one way, whether they come from a file at
    /// load time or from a download (the plan's P6 ②): the limit counts the
    /// bytes as they are stored, one BOM at the start comes off, the rest is
    /// strict UTF-8. Each reason a script cannot be used says what to do about
    /// it, and a script's `Debug` shows its length only.
    #[test]
    fn script_bytes_are_read_one_way() {
        let read = script_text(b"\xEF\xBB\xBF// a test script\n").expect("a script");
        assert_eq!(read.as_str(), "// a test script\n");
        // one BOM comes off, and the second one stays: it is part of the text
        let twice = script_text(b"\xEF\xBB\xBF\xEF\xBB\xBF// a test script\n").expect("a script");
        assert_eq!(twice.as_str(), "\u{FEFF}// a test script\n");
        // UTF-16 is not UTF-8
        assert_eq!(
            script_text(&[0xFF, 0xFE, b'a', 0x00]),
            Err(Missing::NotUtf8)
        );
        // the limit is that of the bytes as they are stored
        let mut at_limit = vec![b'a'; SCRIPT_MAX as usize];
        assert!(script_text(&at_limit).is_ok());
        at_limit.push(b'a');
        assert_eq!(script_text(&at_limit), Err(Missing::TooLarge));
        // a BOM counts against the limit too
        let mut with_bom = vec![b'a'; SCRIPT_MAX as usize - 3];
        with_bom.splice(0..0, [0xEF, 0xBB, 0xBF]);
        assert!(script_text(&with_bom).is_ok(), "a BOM at the limit");
        with_bom.push(b'a');
        assert_eq!(script_text(&with_bom), Err(Missing::TooLarge));
        // the check of a download says the same, as its reason
        assert_eq!(
            check_text(&[0xFF, 0xFE, b'a', 0x00]),
            Err("it is not UTF-8".to_string())
        );
        assert_eq!(
            check_text(&at_limit),
            Err("it is larger than 16 MiB".to_string())
        );
        assert_eq!(check_text(b"// a test script\n"), Ok(()));
        // the five reasons and the five hints (`W0052`, the plan's W1 to W5
        // and H7 to H11)
        assert_eq!(Missing::NotFound.why(), "it does not exist");
        assert_eq!(Missing::NotAFile.why(), "it is not a file");
        assert_eq!(Missing::TooLarge.why(), "it is larger than 16 MiB");
        assert_eq!(Missing::NotUtf8.why(), "it is not UTF-8");
        assert_eq!(Missing::Unreadable("x".to_string()).why(), "x");
        assert_eq!(
            Missing::NotFound.hint(),
            "a relative path starts at the folder of the profile"
        );
        assert_eq!(Missing::NotAFile.hint(), "point `script-path` at a file");
        assert_eq!(Missing::TooLarge.hint(), "a script may be at most 16 MiB");
        assert_eq!(Missing::NotUtf8.hint(), "save the script as UTF-8");
        assert_eq!(
            Missing::Unreadable("x".to_string()).hint(),
            "check that rurge may read the file"
        );
        // a script may hold a token: its `Debug` is its length alone
        assert_eq!(format!("{read:?}"), "ScriptText(17 bytes)");
    }

    /// A local script is read as the load types the profile, by the path the
    /// line resolves to: a relative path starts at the folder of the profile,
    /// and two lines that name one file share one reading (the plan's P6 ①).
    #[test]
    fn a_local_script_is_read_at_load_time() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("a.js"), b"\xEF\xBB\xBF// a test script\n").unwrap();
        std::fs::write(dir.path().join("sub").join("b.js"), "// b\n").unwrap();
        let absolute = dir.path().join("c.js");
        std::fs::write(&absolute, "// c\n").unwrap();
        let loaded = from_text(
            &format!(
                "[Script]\n\
One = type=generic, script-path=a.js\n\
Two = type=generic, script-path=a.js\n\
Three = type=generic, script-path=sub/b.js\n\
Four = type=generic, script-path={}\n\
[Rule]\nFINAL,DIRECT\n",
                absolute.display()
            ),
            &dir.path().join("t.conf"),
            &LoadOptions::for_tests(),
        );
        // every file can be used, so nothing is said
        assert!(said(&loaded).is_empty(), "{:#?}", loaded.diagnostics);
        assert!(unavailable(&loaded).is_empty(), "{:#?}", loaded.diagnostics);
        assert_eq!(loaded.config.scripts.len(), 4);
        let texts = &loaded.config.script_texts;
        let mut keys: Vec<&Path> = texts.keys().map(PathBuf::as_path).collect();
        keys.sort();
        let mut expected = [
            dir.path().join("a.js"),
            dir.path().join("c.js"),
            dir.path().join("sub").join("b.js"),
        ];
        expected.sort();
        assert_eq!(
            keys,
            expected.iter().map(PathBuf::as_path).collect::<Vec<_>>()
        );
        assert_eq!(texts.len(), 3);
        // a BOM comes off, and the file is read once whatever the lines say
        let a = texts[&dir.path().join("a.js")].as_ref().expect("a.js");
        assert_eq!(a.as_str(), "// a test script\n");
        let b = texts[&dir.path().join("sub").join("b.js")]
            .as_ref()
            .expect("b.js");
        assert_eq!(b.as_str(), "// b\n");
        let c = texts[&dir.path().join("c.js")].as_ref().expect("c.js");
        assert_eq!(c.as_str(), "// c\n");
    }

    /// Every local script that cannot be used is said once, with the name of
    /// its line, the `script-path` as that line writes it (not the path it
    /// resolves to) and what is wrong with the file; the lines are kept all the
    /// same (design 6.1).
    #[test]
    fn a_local_script_that_cannot_be_used_is_said() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("d.js")).unwrap();
        std::fs::write(dir.path().join("u16.js"), [0xFF, 0xFE, b'a', 0x00]).unwrap();
        std::fs::write(
            dir.path().join("big.js"),
            vec![b'a'; SCRIPT_MAX as usize + 1],
        )
        .unwrap();
        let loaded = from_text(
            "[Script]\n\
missing = type=generic, script-path=missing.js\n\
dir = type=generic, script-path=d.js\n\
u16 = type=generic, script-path=u16.js\n\
big = type=generic, script-path=big.js\n\
[Rule]\nFINAL,DIRECT\n",
            &dir.path().join("t.conf"),
            &LoadOptions::for_tests(),
        );
        assert_eq!(
            unavailable(&loaded),
            [
                told(
                    "warning",
                    codes::W_SCRIPT_UNAVAILABLE,
                    Some("a relative path starts at the folder of the profile"),
                    2,
                    "[Script] `missing`: the script `missing.js` cannot be used: it does not exist; it has no effect until it can",
                ),
                told(
                    "warning",
                    codes::W_SCRIPT_UNAVAILABLE,
                    Some("point `script-path` at a file"),
                    3,
                    "[Script] `dir`: the script `d.js` cannot be used: it is not a file; it has no effect until it can",
                ),
                told(
                    "warning",
                    codes::W_SCRIPT_UNAVAILABLE,
                    Some("save the script as UTF-8"),
                    4,
                    "[Script] `u16`: the script `u16.js` cannot be used: it is not UTF-8; it has no effect until it can",
                ),
                told(
                    "warning",
                    codes::W_SCRIPT_UNAVAILABLE,
                    Some("a script may be at most 16 MiB"),
                    5,
                    "[Script] `big`: the script `big.js` cannot be used: it is larger than 16 MiB; it has no effect until it can",
                ),
            ]
        );
        // every line is kept, as design 6.1 has it: a missing script is one
        // `GET /v1/scripting` lists as unavailable
        assert_eq!(loaded.config.scripts.len(), 4);
        let texts = &loaded.config.script_texts;
        assert_eq!(texts.len(), 4);
        for (name, missing) in [
            ("missing.js", Missing::NotFound),
            ("d.js", Missing::NotAFile),
            ("u16.js", Missing::NotUtf8),
            ("big.js", Missing::TooLarge),
        ] {
            assert_eq!(texts[&dir.path().join(name)], Err(missing), "{name}");
        }
    }

    /// A line dropped only because `Reach` refuses its local path is no script
    /// of the load, and its name and type still come back for the check of
    /// the names `SCRIPT` rules and `[Host]` entries reference: a text that
    /// was downloaded defines the name without defining the script (`phase 5
    /// M3 design 3.3`).
    #[test]
    fn a_line_refused_for_its_local_path_comes_back_with_its_name_and_type() {
        let (profile, mut diags) = crate::text::parse_str(
            "[Script]\nr = type=rule, script-path=r.js\n\
D = type=dns, script-path=d.js\n\
u = type=rule, script-path=https://h.test/u.js\n",
            Arc::from(Path::new("1.conf")),
            crate::text::Origin::Remote(Arc::from(Path::new("1.conf"))),
        );
        let parsed = parse(
            profile
                .section("Script")
                .into_iter()
                .flat_map(|section| section.active_entries()),
            Path::new("/profiles"),
            &mut diags,
        );
        // the URL is the user's own text's to name, and is a script of the load
        let names: Vec<&str> = parsed.scripts.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["u"]);
        // the two local paths are refused, in the order they were written, and
        // they took no name: the URL is the only one, so a name written twice
        // is not the duplicate it would be among kept lines
        assert_eq!(
            parsed.refused,
            [
                Refused {
                    name: "r".to_string(),
                    kind: "rule"
                },
                Refused {
                    name: "D".to_string(),
                    kind: "dns"
                },
            ]
        );
        let refused: Vec<Option<u32>> = diags
            .iter()
            .filter(|d| d.code == codes::W_REMOTE_LOCAL_ACCESS)
            .map(|d| d.span.as_ref().map(|span| span.line))
            .collect();
        assert_eq!(refused, [Some(2), Some(3)]);
    }
}
