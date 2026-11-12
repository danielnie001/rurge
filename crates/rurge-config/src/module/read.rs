//! Reading one module file (`phase 5 M1 design 4`): its header, the arguments
//! it declares and the values substituted for them, and the profile text its
//! lines make once the substitution and the cleaning are done.

use crate::diagnostic::{Diagnostic, Diagnostics, codes};
use crate::module::{MAX_MODULE_BYTES, ModuleKind, ModuleOrigin, ModuleSetting};
use crate::requirement::{self, Environment};
use crate::span::Span;
use crate::text::{
    Origin, Profile, directive_name, parse_str, section_header, strip_inline_comment,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// The prefix of the UTF-8 byte order mark, which a module written on Windows
/// often starts with.
const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// The hint of a module `#!system` rules out (`phase 5 M1 design 8`).
const HINT_SYSTEM: &str = "this module is written for another system; disable it";

/// The hint of a `#!requirement` that cannot be read.
const HINT_REQUIREMENT: &str =
    "write the #!requirement line of the module as the Surge manual does";

/// One argument a module declares: its name, and the default value written
/// after the first `:` of its item, if any (`phase 5 M1 design 4.3`).
pub(crate) struct Argument {
    pub(crate) name: String,
    pub(crate) default: Option<String>,
}

/// One module file as one load read it (phase 5 M1 design 4). No `Debug`:
/// `ModuleText::values` holds the values of the arguments.
pub(crate) struct ModuleRead {
    pub(crate) path: PathBuf,
    pub(crate) kind: ModuleKind,
    pub(crate) name: String,
    pub(crate) header: BTreeMap<String, String>,
    pub(crate) arguments: Vec<Argument>,
    pub(crate) modified: Option<SystemTime>,
    /// `Err`: the load-error of a file that could not be read (design 4.1).
    pub(crate) text: Result<ModuleText, String>,
}

pub(crate) struct ModuleText {
    /// After the substitution and the cleaning of design 4.5, the
    /// requirements of its lines applied.
    pub(crate) profile: Profile,
    /// Per line number, the (name, value) pairs substituted into it.
    pub(crate) values: BTreeMap<u32, Vec<(String, String)>>,
    /// What reading said (design 4.2 to 4.5, `parse_str` and
    /// `requirement::apply` on the module's text).
    pub(crate) diagnostics: Diagnostics,
    /// Design 4.6: the load-error, and the `W0043` or `I0006` to give when
    /// the module is enabled.
    pub(crate) refusal: Option<(String, Diagnostic)>,
}

/// The header of a module: the `#!` lines before its first section header.
struct Header {
    /// Every field of the header, by its key in ASCII lowercase.
    fields: BTreeMap<String, String>,
    /// The line (from 1) each field was first written on.
    at: BTreeMap<String, u32>,
    diagnostics: Diagnostics,
}

/// Read the header of a module (design 4.2): its `#!` lines, which do not
/// substitute anything, up to the first section header.
fn header_of(lines: &[&str], file: &Arc<Path>) -> Header {
    let first_section = lines
        .iter()
        .position(|line| section_header(line.trim()).is_some())
        .unwrap_or(lines.len());
    let mut fields = BTreeMap::new();
    let mut at = BTreeMap::new();
    let mut diagnostics = Diagnostics::default();
    for (idx, line) in lines[..first_section].iter().enumerate() {
        let trimmed = line.trim();
        if !trimmed.starts_with("#!") {
            continue;
        }
        let span = Span::new(file.clone(), idx as u32 + 1);
        let name = directive_name(trimmed);
        if name == "#!include" || name == "#!MANAGED-CONFIG" {
            diagnostics.push(
                Diagnostic::warning(
                    codes::W_MODULE_DIRECTIVE_IGNORED,
                    format!("`{name}` does nothing in a module; the line is ignored"),
                )
                .at(span),
            );
            continue;
        }
        let Some((key, value)) = trimmed[2..].split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        if key.is_empty() || fields.contains_key(&key) {
            continue;
        }
        fields.insert(key.clone(), value.trim().to_string());
        at.insert(key, idx as u32 + 1);
    }
    Header {
        fields,
        at,
        diagnostics,
    }
}

/// The arguments `#!arguments` declares (design 4.3): an item whose name is
/// not letters, digits and underscores, an item named before, and an item
/// without a name are not declared and get `W0046`.
fn arguments_of(header: &Header, file: &Arc<Path>) -> (Vec<Argument>, Diagnostics) {
    let mut arguments: Vec<Argument> = Vec::new();
    let mut declared: BTreeSet<&str> = BTreeSet::new();
    let mut diagnostics = Diagnostics::default();
    let Some(value) = header.fields.get("arguments") else {
        return (arguments, diagnostics);
    };
    let line = header.at.get("arguments").copied();
    for item in value.split(',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let (name, default) = match item.split_once(':') {
            Some((name, default)) => (name.trim(), Some(default.trim().to_string())),
            None => (item, None),
        };
        let problem = if name.is_empty() {
            Some("an argument without a name in `#!arguments` is ignored".to_string())
        } else if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            Some(format!(
                "argument `{name}` in `#!arguments` is ignored: a name has letters, digits and underscores only"
            ))
        } else if !declared.insert(name) {
            Some(format!(
                "argument `{name}` in `#!arguments` is ignored: the name is declared before"
            ))
        } else {
            None
        };
        if let Some(message) = problem {
            let mut said = Diagnostic::warning(codes::W_MODULE_ARGUMENT_DECLARATION, message);
            if let Some(line) = line {
                said = said.at(Span::new(file.clone(), line));
            }
            diagnostics.push(said);
            continue;
        }
        arguments.push(Argument {
            name: name.to_string(),
            default,
        });
    }
    (arguments, diagnostics)
}

/// Whether `text` is a name an argument may have: letters, digits and
/// underscores only (`phase 5 M1 design 4.3`).
fn is_argument_name(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Substitute the placeholders of one line (`phase 5 M1 design 4.4`): the
/// stored value first, then the declared default, then nothing. A placeholder
/// that names no declared argument stays as it is written. Returns the line,
/// the pairs substituted into it, and the undeclared names in the order they
/// first appear on it.
fn substitute(
    line: &str,
    declarations: &BTreeMap<&str, &Argument>,
    stored: Option<&BTreeMap<String, String>>,
) -> (String, Vec<(String, String)>, Vec<String>) {
    let mut out = String::with_capacity(line.len());
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut recorded: BTreeSet<String> = BTreeSet::new();
    let mut undeclared: Vec<String> = Vec::new();
    let mut named: BTreeSet<String> = BTreeSet::new();
    let mut from = 0;
    while let Some(open_at) = line[from..].find("{{{") {
        let open = from + open_at;
        let inner_from = open + 3;
        let Some(close_at) = line[inner_from..].find("}}}") else {
            break;
        };
        let close = inner_from + close_at;
        let inner = &line[inner_from..close];
        let Some(argument) = declarations.get(inner).copied() else {
            out.push_str(&line[from..close + 3]);
            if is_argument_name(inner) && named.insert(inner.to_string()) {
                undeclared.push(inner.to_string());
            }
            from = close + 3;
            continue;
        };
        let value = stored
            .and_then(|values| values.get(&argument.name))
            .filter(|value| !value.contains(['\r', '\n']))
            .cloned()
            .or_else(|| argument.default.clone())
            .unwrap_or_default();
        out.push_str(&line[from..open]);
        out.push_str(&value);
        if recorded.insert(argument.name.clone()) {
            pairs.push((argument.name.clone(), value));
        }
        from = close + 3;
    }
    out.push_str(&line[from..]);
    (out, pairs, undeclared)
}

/// The line as `parse_str` reads it: trimmed, without its inline comment and
/// without its requirement directive.
fn body_of(line: &str) -> Option<String> {
    let content = strip_inline_comment(line.trim());
    match requirement::split_line(content) {
        Ok((_, body)) if !body.is_empty() => Some(body),
        _ => None,
    }
}

/// Whether the module applies on this system and meets its requirement
/// (`phase 5 M1 design 4.6`). `#!system` is read before `#!requirement`. A
/// refusal does not keep the module from being read: its lines and values are
/// there, so that the list of modules can report what it holds.
fn refusal_of(
    header: &Header,
    file: &Arc<Path>,
    name: &str,
    env: &Environment,
) -> Option<(String, Diagnostic)> {
    let at = |key: &str| {
        header
            .at
            .get(key)
            .map(|line| Span::new(file.clone(), *line))
    };
    // `#!system` and `#!requirement` must both hold, so a system rurge runs
    // on goes on to its requirement; when both are unmet, this one is what the
    // module is refused for (`phase 5 M1 design 4.6`).
    if let Some(system) = header
        .fields
        .get("system")
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("mac"))
    {
        let reason = if system.chars().count() > 32 {
            "for another system only".to_string()
        } else {
            format!("for {system} only")
        };
        let mut said = Diagnostic::warning(
            codes::W_MODULE_NOT_APPLIED,
            format!("module `{name}` is not applied: {reason}"),
        )
        .with_hint(HINT_SYSTEM);
        if let Some(span) = at("system") {
            said = said.at(span);
        }
        return Some((reason, said));
    }
    let requirement = header
        .fields
        .get("requirement")
        .filter(|value| !value.is_empty())?;
    let reason = match requirement::parse(requirement) {
        Err(problem) => format!("the requirement cannot be read: {problem}"),
        Ok(expr) if !requirement::eval(&expr, env) => {
            let reason = format!("requirement `{requirement}` not met");
            let mut said = Diagnostic::info(
                codes::I_MODULE_REQUIREMENT_UNMET,
                format!("module `{name}` is not applied: {reason}"),
            );
            if let Some(span) = at("requirement") {
                said = said.at(span);
            }
            return Some((reason, said));
        }
        Ok(_) => return None,
    };
    let mut said = Diagnostic::warning(
        codes::W_MODULE_NOT_APPLIED,
        format!("module `{name}` is not applied: {reason}"),
    )
    .with_hint(HINT_REQUIREMENT);
    if let Some(span) = at("requirement") {
        said = said.at(span);
    }
    Some((reason, said))
}

/// What a load would call a module's text, and whether the text has a
/// section at all (`phase 5 M1 design 10.3`, 10.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleHead {
    /// Its `#!name`, or the fallback name when it has none: the name a
    /// load gives it.
    pub name: String,
    /// It has at least one section header. A text without one is not
    /// installed (design 10.4).
    pub has_section: bool,
}

/// Reads `bytes` the way a load reads a module file, substituting nothing
/// (phase 5 M1 design 10.3, 10.4). `Err`, which quotes nothing of the text,
/// when a load could not read it either: larger than 4 MiB, or not UTF-8.
/// Like a load, it drops one BOM as bytes and then one as a character: a
/// file written with two of them is called by its `#!name` either way.
pub fn module_head(bytes: &[u8], fallback_name: &str) -> Result<ModuleHead, String> {
    if bytes.len() as u64 > MAX_MODULE_BYTES {
        return Err("the text is larger than 4 MiB".to_string());
    }
    let text = bytes.strip_prefix(&BOM).unwrap_or(bytes);
    let text = String::from_utf8(text.to_vec()).map_err(|_| "the text is not UTF-8".to_string())?;
    // `read_text` does this too, after `read_file` dropped the bytes: the two
    // names have to be the same, or an update and a removal look for a module
    // a load never calls by that name (`the phase 5 / M1b plan's P4`).
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    // The header is read the way a file's is; there is no path to point a
    // diagnostic at, and none of them is kept.
    let file: Arc<Path> = Arc::from(Path::new(""));
    let lines: Vec<&str> = text
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let header = header_of(&lines, &file);
    Ok(ModuleHead {
        name: name_of(&header.fields, fallback_name),
        has_section: lines
            .iter()
            .any(|line| section_header(line.trim()).is_some()),
    })
}

/// The name a load gives a module: its `#!name`, or the fallback when the
/// header has none or an empty one. Both sides call this one function, so
/// that a download names a module the way the load that installed it would
/// (`phase 5 M1 design 10.3`).
fn name_of(fields: &BTreeMap<String, String>, fallback_name: &str) -> String {
    match fields.get("name") {
        Some(name) if !name.is_empty() => name.clone(),
        _ => fallback_name.to_string(),
    }
}

pub(crate) fn read_file(path: &Path) -> Result<String, String> {
    // A directory or a file that is not there makes `fs::read` fail too, so
    // the size is taken as advice and the read says what happened
    // (`phase 5 M1 design 4.1`).
    if let Ok(metadata) = fs::metadata(path)
        && metadata.len() > MAX_MODULE_BYTES
    {
        return Err("the file is larger than 4 MiB".to_string());
    }
    let bytes = fs::read(path).map_err(|problem| format!("the file cannot be read: {problem}"))?;
    if bytes.len() as u64 > MAX_MODULE_BYTES {
        return Err("the file is larger than 4 MiB".to_string());
    }
    let text = bytes.strip_prefix(&BOM).unwrap_or(&bytes);
    String::from_utf8(text.to_vec()).map_err(|_| "the file is not UTF-8".to_string())
}

pub(crate) fn read_text(
    text: &str,
    path: &Path,
    kind: ModuleKind,
    fallback_name: &str,
    settings: &BTreeMap<String, ModuleSetting>,
    env: &Environment,
) -> ModuleRead {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let file: Arc<Path> = Arc::from(path);
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut header = header_of(&lines, &file);
    let (arguments, argument_diagnostics) = arguments_of(&header, &file);
    let mut diagnostics = std::mem::take(&mut header.diagnostics);
    diagnostics.extend(argument_diagnostics);
    let name = name_of(&header.fields, fallback_name);
    let stored = settings.get(&name).map(|setting| &setting.arguments);
    let first_section = lines
        .iter()
        .position(|line| section_header(line.trim()).is_some())
        .unwrap_or(lines.len());

    let mut substituted = String::with_capacity(text.len());
    let mut values: BTreeMap<u32, Vec<(String, String)>> = BTreeMap::new();
    let mut reported: BTreeSet<String> = BTreeSet::new();
    let declarations: BTreeMap<&str, &Argument> = arguments
        .iter()
        .map(|argument| (argument.name.as_str(), argument))
        .collect();
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            substituted.push('\n');
        }
        if idx < first_section && line.trim().starts_with("#!") {
            // A header line does not substitute anything and becomes an empty
            // line, so that the lines after it keep their numbers; the other
            // lines before the first section substitute like any other line
            // (`phase 5 M1 design 4.4`, 4.5).
            continue;
        }
        let (out, pairs, undeclared) = substitute(line, &declarations, stored);
        for missing in undeclared {
            if !reported.insert(missing.clone()) {
                continue;
            }
            let shown = ["{{{", missing.as_str(), "}}}"].concat();
            diagnostics.push(
                Diagnostic::warning(
                    codes::W_MODULE_UNDECLARED_ARGUMENT,
                    format!(
                        "placeholder `{shown}` names no argument the module declares; it is left as it is"
                    ),
                )
                .at(Span::new(file.clone(), idx as u32 + 1)),
            );
        }
        if !pairs.is_empty() {
            values.insert(idx as u32 + 1, pairs);
        }
        substituted.push_str(&out);
    }

    let (mut profile, parse_diagnostics) = parse_str(
        &substituted,
        file.clone(),
        Origin::Module(Arc::new(ModuleOrigin {
            name: name.clone(),
            kind,
        })),
    );
    diagnostics.extend(parse_diagnostics);
    requirement::apply(&mut profile, env, &mut diagnostics);
    let refusal = refusal_of(&header, &file, &name, env);

    // The cleaning of design 4.5: the `#!include` lines of a section are
    // dropped, and a section written a second time is dropped whole.
    let mut sections = Vec::with_capacity(profile.sections.len());
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for mut section in profile.sections.drain(..) {
        let key = section.name.to_ascii_lowercase();
        if !seen.insert(key) {
            diagnostics.push(
                Diagnostic::warning(
                    codes::W_MODULE_DUPLICATE_SECTION,
                    format!(
                        "section `[{}]` appears again in the module; this one is ignored",
                        section.name
                    ),
                )
                .at(section.span.clone()),
            );
            continue;
        }
        section.entries.retain(|entry| {
            if !entry.raw.trim().starts_with("#!include") {
                return true;
            }
            diagnostics.push(
                Diagnostic::warning(
                    codes::W_MODULE_DIRECTIVE_IGNORED,
                    "`#!include` does nothing in a module; the line is ignored",
                )
                .at(entry.span.clone()),
            );
            false
        });
        sections.push(section);
    }
    profile.sections = sections;

    for section in &mut profile.sections {
        for entry in &mut section.entries {
            if !values.contains_key(&entry.span.line) {
                continue;
            }
            entry.template = lines
                .get(entry.span.line as usize - 1)
                .and_then(|line| body_of(line));
        }
    }

    ModuleRead {
        path: path.to_path_buf(),
        kind,
        name,
        header: header.fields,
        arguments,
        modified: None,
        text: Ok(ModuleText {
            profile,
            values,
            diagnostics,
            refusal,
        }),
    }
}

pub(crate) fn read_module(
    path: &Path,
    kind: ModuleKind,
    fallback_name: &str,
    settings: &BTreeMap<String, ModuleSetting>,
    env: &Environment,
) -> ModuleRead {
    let modified = fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok());
    match read_file(path) {
        Ok(text) => {
            let mut read = read_text(&text, path, kind, fallback_name, settings, env);
            read.modified = modified;
            read
        }
        Err(reason) => ModuleRead {
            path: path.to_path_buf(),
            kind,
            name: fallback_name.to_string(),
            header: BTreeMap::new(),
            arguments: Vec::new(),
            modified,
            text: Err(reason),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_of(module: &str, arguments: &[(&str, &str)]) -> BTreeMap<String, ModuleSetting> {
        let mut map = BTreeMap::new();
        map.insert(
            module.to_string(),
            ModuleSetting {
                enabled: true,
                arguments: arguments
                    .iter()
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect(),
            },
        );
        map
    }

    fn said(read: &ModuleRead) -> Vec<(&'static str, u32)> {
        match &read.text {
            Ok(text) => text
                .diagnostics
                .iter()
                .map(|d| (d.code, d.span.as_ref().expect("a span").line))
                .collect(),
            Err(reason) => panic!("the module was not read: {reason}"),
        }
    }

    const PATH: &str = "m.sgmodule";

    #[test]
    fn the_header_is_the_hash_bang_lines_before_the_first_section() {
        let read = read_text(
            "#!Name=A\n#!desc = d \n#!version=1.2\n#!name=B\n#!nothing\n// a comment\n[Rule]\n#!desc=x\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        let want = BTreeMap::from([
            ("desc".to_string(), "d".to_string()),
            ("name".to_string(), "A".to_string()),
            ("version".to_string(), "1.2".to_string()),
        ]);
        assert_eq!(read.header, want);
        assert_eq!(read.name, "A");
    }

    #[test]
    fn include_and_managed_config_lines_in_the_header_do_nothing() {
        let read = read_text(
            "#!include a.conf\n#!MANAGED-CONFIG https://x.test/m interval=60\n#!INCLUDE x\n[Rule]\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert!(read.header.is_empty(), "{:?}", read.header);
        assert_eq!(
            said(&read),
            [
                (codes::W_MODULE_DIRECTIVE_IGNORED, 1),
                (codes::W_MODULE_DIRECTIVE_IGNORED, 2),
            ]
        );
        let messages: Vec<String> = read
            .text
            .as_ref()
            .unwrap()
            .diagnostics
            .iter()
            .map(|d| d.message.clone())
            .collect();
        assert_eq!(
            messages,
            [
                "`#!include` does nothing in a module; the line is ignored".to_string(),
                "`#!MANAGED-CONFIG` does nothing in a module; the line is ignored".to_string(),
            ]
        );
    }

    #[test]
    fn arguments_are_declared_once_with_plain_names() {
        let read = read_text(
            "#!arguments=a:1, b , c:x:y, bad-name:1, a:2, , :z, d\n[Rule]\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        let got: Vec<(&str, Option<&str>)> = read
            .arguments
            .iter()
            .map(|a| (a.name.as_str(), a.default.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("a", Some("1")),
                ("b", None),
                ("c", Some("x:y")),
                ("d", None),
            ]
        );
        let warnings: Vec<(&'static str, u32, String)> = read
            .text
            .as_ref()
            .unwrap()
            .diagnostics
            .iter()
            .map(|d| (d.code, d.span.as_ref().unwrap().line, d.message.clone()))
            .collect();
        assert_eq!(
            warnings,
            [
                (
                    codes::W_MODULE_ARGUMENT_DECLARATION,
                    1,
                    "argument `bad-name` in `#!arguments` is ignored: a name has letters, digits and underscores only".to_string(),
                ),
                (
                    codes::W_MODULE_ARGUMENT_DECLARATION,
                    1,
                    "argument `a` in `#!arguments` is ignored: the name is declared before".to_string(),
                ),
                (
                    codes::W_MODULE_ARGUMENT_DECLARATION,
                    1,
                    "an argument without a name in `#!arguments` is ignored".to_string(),
                ),
            ]
        );
    }

    fn text_of(read: &ModuleRead) -> &ModuleText {
        read.text.as_ref().unwrap()
    }

    fn raws(read: &ModuleRead, section: &str) -> Vec<String> {
        text_of(read)
            .profile
            .section(section)
            .map(|s| s.entries.iter().map(|e| e.raw.clone()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn a_placeholder_takes_the_stored_value_then_the_default_then_nothing() {
        let read = read_text(
            "#!arguments=a:1,b:2,c\n[Rule]\nDOMAIN,{{{a}}}{{{b}}}{{{c}}}.test,DIRECT\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &settings_of("m", &[("a", "x")]),
            &Environment::fixed(),
        );
        assert_eq!(raws(&read, "Rule"), ["DOMAIN,x2.test,DIRECT"]);
    }

    #[test]
    fn placeholders_are_case_sensitive_and_undeclared_ones_stay() {
        let read = read_text(
            "#!arguments=host\n[Rule]\nDOMAIN,{{{Host}}}.test,DIRECT\nDOMAIN,{{{nope}}}.test,DIRECT\nDOMAIN,{{{nope}}}.example,DIRECT\nDOMAIN,{{{a-b}}}.test,DIRECT\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(
            raws(&read, "Rule"),
            [
                "DOMAIN,{{{Host}}}.test,DIRECT",
                "DOMAIN,{{{nope}}}.test,DIRECT",
                "DOMAIN,{{{nope}}}.example,DIRECT",
                "DOMAIN,{{{a-b}}}.test,DIRECT",
            ]
        );
        assert_eq!(
            said(&read),
            [
                (codes::W_MODULE_UNDECLARED_ARGUMENT, 3),
                (codes::W_MODULE_UNDECLARED_ARGUMENT, 4),
            ]
        );
        let messages: Vec<String> = text_of(&read)
            .diagnostics
            .iter()
            .map(|d| d.message.clone())
            .collect();
        assert_eq!(
            messages,
            [
                "placeholder `{{{Host}}}` names no argument the module declares; it is left as it is"
                    .to_string(),
                "placeholder `{{{nope}}}` names no argument the module declares; it is left as it is"
                    .to_string(),
            ]
        );

        // A line before the first section substitutes too, like a comment in a
        // section: only the header `#!` lines are left out
        // (`phase 5 M1 design 4.4`, 4.5).
        let read = read_text(
            "#!arguments=a\n// {{{early}}} and {{{a}}}\n[Rule]\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(said(&read), [(codes::W_MODULE_UNDECLARED_ARGUMENT, 2)]);
        assert_eq!(
            text_of(&read).values,
            BTreeMap::from([(2, vec![("a".to_string(), String::new())])])
        );
    }

    #[test]
    fn a_value_is_substituted_once() {
        let read = read_text(
            "#!arguments=a,b:2\n[Rule]\nDOMAIN,{{{a}}}.test,DIRECT\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &settings_of("m", &[("a", "{{{b}}}")]),
            &Environment::fixed(),
        );
        assert_eq!(raws(&read, "Rule"), ["DOMAIN,{{{b}}}.test,DIRECT"]);
    }

    #[test]
    fn a_stored_value_with_a_line_break_counts_as_none() {
        let read = read_text(
            "#!arguments=a:1,b:2\n[Rule]\nDOMAIN,{{{a}}},{{{b}}},DIRECT\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &settings_of("m", &[("a", "x\ny"), ("b", "x\r")]),
            &Environment::fixed(),
        );
        assert_eq!(raws(&read, "Rule"), ["DOMAIN,1,2,DIRECT"]);
    }

    #[test]
    fn substitution_keeps_the_line_numbers() {
        let read = read_text(
            "#!arguments=h\n#!desc=d\n#!name=X\n// keep\n[Rule]\n// a comment\nDOMAIN,{{{h}}}.test,DIRECT\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &settings_of("X", &[("h", "x")]),
            &Environment::fixed(),
        );
        let spans: Vec<u32> = text_of(&read)
            .profile
            .section("Rule")
            .unwrap()
            .entries
            .iter()
            .map(|e| e.span.line)
            .collect();
        assert_eq!(spans, [7]);
        assert_eq!(
            text_of(&read).values,
            BTreeMap::from([(7, vec![("h".to_string(), "x".to_string())])])
        );
    }

    #[test]
    fn a_value_can_make_a_section_header() {
        let read = read_text(
            "#!arguments=s\n[Rule]\n{{{s}}}\na.test = 127.0.0.1\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &settings_of("m", &[("s", "[Host]")]),
            &Environment::fixed(),
        );
        assert_eq!(raws(&read, "Host"), ["a.test = 127.0.0.1"]);
        assert!(raws(&read, "Rule").is_empty());
    }

    #[test]
    fn a_substituted_line_keeps_its_template() {
        let read = read_text(
            "#!arguments=h\n[Rule]\nDOMAIN,{{{h}}}.test,DIRECT // note\nDOMAIN,plain.test,DIRECT\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &settings_of("m", &[("h", "S3CR3T")]),
            &Environment::fixed(),
        );
        let entries = &text_of(&read).profile.section("Rule").unwrap().entries;
        assert_eq!(entries[0].raw, "DOMAIN,S3CR3T.test,DIRECT");
        assert_eq!(
            entries[0].template.as_deref(),
            Some("DOMAIN,{{{h}}}.test,DIRECT")
        );
        assert_eq!(entries[1].template, None);
    }

    #[test]
    fn the_second_section_of_a_name_is_dropped() {
        let read = read_text(
            "[Rule]\nDOMAIN,a.test,DIRECT\n[rule]\nDOMAIN,b.test,DIRECT\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(raws(&read, "Rule"), ["DOMAIN,a.test,DIRECT"]);
        assert_eq!(text_of(&read).profile.sections.len(), 1);
        assert_eq!(said(&read), [(codes::W_MODULE_DUPLICATE_SECTION, 3)]);
        let message = &text_of(&read).diagnostics.iter().next().unwrap().message;
        assert_eq!(
            message,
            "section `[rule]` appears again in the module; this one is ignored"
        );
    }

    #[test]
    fn an_include_line_in_a_section_is_dropped() {
        let read = read_text(
            "[Rule]\n#!include x.conf\nDOMAIN,a.test,DIRECT\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(raws(&read, "Rule"), ["DOMAIN,a.test,DIRECT"]);
        assert_eq!(said(&read), [(codes::W_MODULE_DIRECTIVE_IGNORED, 2)]);
        let message = &text_of(&read).diagnostics.iter().next().unwrap().message;
        assert_eq!(
            message,
            "`#!include` does nothing in a module; the line is ignored"
        );
    }

    #[test]
    fn module_lines_carry_the_module_origin() {
        let read = read_text(
            "#!name=Some\n[Rule]\nDOMAIN,a.test,DIRECT\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        let entries = &text_of(&read).profile.section("Rule").unwrap().entries;
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].origin,
            Origin::Module(Arc::new(ModuleOrigin {
                name: "Some".to_string(),
                kind: ModuleKind::Local,
            }))
        );
        assert_eq!(entries[0].span.file, Arc::from(Path::new(PATH)));
    }

    fn refusal_of(read: &ModuleRead) -> Option<(String, &'static str, u32, Option<&'static str>)> {
        text_of(read).refusal.as_ref().map(|(reason, said)| {
            (
                reason.clone(),
                said.code,
                said.span.as_ref().unwrap().line,
                said.hint,
            )
        })
    }

    #[test]
    fn only_mac_is_a_system_rurge_runs() {
        for value in ["mac", "MAC", ""] {
            let text = format!("#!system={value}\n[Rule]\n");
            let read = read_text(
                &text,
                Path::new(PATH),
                ModuleKind::Local,
                "m",
                &BTreeMap::new(),
                &Environment::fixed(),
            );
            assert_eq!(refusal_of(&read), None, "in {text:?}");
        }
        let read = read_text(
            "#!system=ios\n[Rule]\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(
            refusal_of(&read),
            Some((
                "for ios only".to_string(),
                codes::W_MODULE_NOT_APPLIED,
                1,
                Some("this module is written for another system; disable it"),
            ))
        );
        assert_eq!(
            text_of(&read).refusal.as_ref().unwrap().1.message,
            "module `m` is not applied: for ios only"
        );
        let long = format!("#!system={}\n[Rule]\n", "a".repeat(33));
        let read = read_text(
            &long,
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(
            refusal_of(&read).map(|(reason, ..)| reason),
            Some("for another system only".to_string())
        );
    }

    #[test]
    fn the_requirement_of_a_module() {
        let read = read_text(
            "#!requirement=CORE_VERSION>=1\n[Rule]\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(refusal_of(&read), None);

        let read = read_text(
            "#!requirement=CORE_VERSION>=999\n[Rule]\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(
            refusal_of(&read),
            Some((
                "requirement `CORE_VERSION>=999` not met".to_string(),
                codes::I_MODULE_REQUIREMENT_UNMET,
                1,
                None,
            ))
        );
        assert_eq!(
            text_of(&read).refusal.as_ref().unwrap().1.message,
            "module `m` is not applied: requirement `CORE_VERSION>=999` not met"
        );

        let read = read_text(
            "#!requirement=CORE_VERSION>=\n[Rule]\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        let (reason, code, line, hint) = refusal_of(&read).expect("a refusal");
        assert!(
            reason.starts_with("the requirement cannot be read: "),
            "{reason}"
        );
        assert_eq!(code, codes::W_MODULE_NOT_APPLIED);
        assert_eq!(line, 1);
        assert_eq!(
            hint,
            Some("write the #!requirement line of the module as the Surge manual does")
        );

        // `#!system` and `#!requirement` must both hold: a module written for
        // this system still has its requirement read.
        let read = read_text(
            "#!system=mac\n#!requirement=CORE_VERSION>=999\n[Rule]\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(
            refusal_of(&read),
            Some((
                "requirement `CORE_VERSION>=999` not met".to_string(),
                codes::I_MODULE_REQUIREMENT_UNMET,
                2,
                None,
            ))
        );

        // When both are unmet, `#!system` is the one reported.
        let read = read_text(
            "#!system=ios\n#!requirement=CORE_VERSION>=999\n[Rule]\n",
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(
            refusal_of(&read),
            Some((
                "for ios only".to_string(),
                codes::W_MODULE_NOT_APPLIED,
                1,
                Some("this module is written for another system; disable it"),
            ))
        );
    }

    #[test]
    fn a_crlf_module_reads_as_an_lf_one() {
        let lf = "#!name=A\n#!arguments=h\n[Rule]\n// a comment\nDOMAIN,{{{h}}}.test,DIRECT\n";
        let crlf = lf.replace('\n', "\r\n");
        let settings = settings_of("A", &[("h", "x")]);
        let read_lf = read_text(
            lf,
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &settings,
            &Environment::fixed(),
        );
        let read_crlf = read_text(
            &crlf,
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &settings,
            &Environment::fixed(),
        );
        assert_eq!(read_lf.header, read_crlf.header);
        assert_eq!(read_lf.name, read_crlf.name);
        let shape = |read: &ModuleRead| {
            let sections: Vec<(String, Vec<(String, u32)>)> = text_of(read)
                .profile
                .sections
                .iter()
                .map(|s| {
                    (
                        s.name.clone(),
                        s.entries
                            .iter()
                            .map(|e| (e.raw.clone(), e.span.line))
                            .collect(),
                    )
                })
                .collect();
            (sections, text_of(read).values.clone())
        };
        assert_eq!(shape(&read_lf), shape(&read_crlf));
        assert_eq!(
            shape(&read_crlf).0,
            [(
                "Rule".to_string(),
                vec![("DOMAIN,x.test,DIRECT".to_string(), 5)]
            )]
        );
    }

    fn write_module(dir: &tempfile::TempDir, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join("m.sgmodule");
        std::fs::write(&path, bytes).expect("a module file");
        path
    }

    fn reason_of(read: &ModuleRead) -> String {
        match &read.text {
            Ok(_) => panic!("the module was read"),
            Err(reason) => reason.clone(),
        }
    }

    #[test]
    fn a_file_with_a_bom_is_read_without_it() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let mut bytes = BOM.to_vec();
        bytes.extend_from_slice(b"#!name=X\n[Rule]\n");
        let path = write_module(&dir, &bytes);
        let read = read_module(
            &path,
            ModuleKind::Local,
            "fallback",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(read.name, "X");
        assert_eq!(raws(&read, "Rule").len(), 0);
    }

    #[test]
    fn a_file_that_is_not_utf8_is_not_read() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = write_module(&dir, b"\xC3\x28\n[Rule]\n");
        let read = read_module(
            &path,
            ModuleKind::Local,
            "fallback",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(read.name, "fallback");
        assert!(read.header.is_empty());
        assert_eq!(reason_of(&read), "the file is not UTF-8");
    }

    #[test]
    fn a_file_larger_than_4_mib_is_not_read() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = write_module(&dir, &vec![b'a'; MAX_MODULE_BYTES as usize + 1]);
        let read = read_module(
            &path,
            ModuleKind::Local,
            "fallback",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(read.name, "fallback");
        assert!(read.header.is_empty());
        assert_eq!(reason_of(&read), "the file is larger than 4 MiB");
    }

    #[test]
    fn a_missing_file_is_not_read() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = dir.path().join("absent.sgmodule");
        let read = read_module(
            &path,
            ModuleKind::Installed,
            "fallback",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(read.name, "fallback");
        assert!(read.header.is_empty());
        assert_eq!(read.kind, ModuleKind::Installed);
        assert_eq!(read.path, path);
        assert!(
            reason_of(&read).starts_with("the file cannot be read: "),
            "{}",
            reason_of(&read)
        );
    }

    #[test]
    fn the_name_comes_from_the_header_or_else_the_file() {
        for text in ["#!name=  \n[Rule]\n", "[Rule]\n"] {
            let read = read_text(
                text,
                Path::new(PATH),
                ModuleKind::Local,
                "fallback.sgmodule",
                &BTreeMap::new(),
                &Environment::fixed(),
            );
            assert_eq!(read.name, "fallback.sgmodule", "in {text:?}");
        }
    }

    /// What a download makes of the text it got: the name a load would give
    /// it (`#!name`, or the fallback), and whether it has a section at all.
    /// Nothing of the text comes back in an error (`phase 5 M1 design 10.4`).
    #[test]
    fn the_head_of_a_downloaded_module() {
        let head = |text: &str, fallback: &str| module_head(text.as_bytes(), fallback);
        let name_of = |text: &str, fallback: &str| {
            module_head(text.as_bytes(), fallback).expect("a head").name
        };
        let want = |name: &str, has_section: bool| ModuleHead {
            name: name.to_string(),
            has_section,
        };

        assert_eq!(
            head("#!name=Router\n[Rule]\nDOMAIN,x.test,DIRECT\n", "fallback"),
            Ok(want("Router", true))
        );
        // an empty `#!name`, a `#!name` of spaces, and no `#!name` at all
        for text in ["#!name=\n[Rule]\n", "#!name=  \n[Rule]\n", "[Rule]\n"] {
            assert_eq!(
                head(text, "fallback"),
                Ok(want("fallback", true)),
                "in {text:?}"
            );
        }
        // after the first section it is a line of the module, not its name
        assert_eq!(name_of("[Rule]\n#!name=X\n", "fallback"), "fallback");

        // a BOM and CRLF read as LF does
        let lf = "#!name=Router\n[Rule]\nDOMAIN,x.test,DIRECT\n";
        let crlf = "\u{FEFF}#!name=Router\r\n[Rule]\r\nDOMAIN,x.test,DIRECT\r\n";
        let mut bom = BOM.to_vec();
        bom.extend_from_slice(crlf.trim_start_matches('\u{FEFF}').as_bytes());
        assert_eq!(module_head(&bom, "fallback"), head(lf, "fallback"));
        assert_eq!(head(crlf, "fallback"), head(lf, "fallback"));

        // a text with no section is read, and is not a module to install
        assert_eq!(head("#!name=X\n", "fallback"), Ok(want("X", false)));
        assert_eq!(
            head(
                "<!doctype html>\n<html><body>log in</body></html>\n",
                "fallback"
            ),
            Ok(want("fallback", false))
        );

        assert_eq!(head("x", "fallback").map(|h| h.has_section), Ok(false));
        assert_eq!(
            module_head(&[0xff, 0xfe], "fallback"),
            Err("the text is not UTF-8".to_string())
        );
        assert_eq!(
            module_head(&vec![b'a'; MAX_MODULE_BYTES as usize + 1], "fallback"),
            Err("the text is larger than 4 MiB".to_string())
        );

        // the name is the one `read_text` gives the same text, substituted
        // nothing (and no setting either)
        for text in ["#!name=Router\n[Rule]\n", "[Rule]\n"] {
            let read = read_text(
                text,
                Path::new(PATH),
                ModuleKind::Installed,
                "fallback.sgmodule",
                &BTreeMap::new(),
                &Environment::fixed(),
            );
            assert_eq!(name_of(text, "fallback.sgmodule"), read.name, "in {text:?}");
        }

        // two BOMs: a load drops one as bytes (`read_file`) and one as a
        // character (`read_text`), and calls the module by its `#!name`
        let mut twice = BOM.to_vec();
        twice.extend_from_slice(&BOM);
        twice.extend_from_slice(b"#!name=Router\n[Rule]\n");
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = write_module(&dir, &twice);
        let read = read_module(
            &path,
            ModuleKind::Installed,
            "fallback",
            &BTreeMap::new(),
            &Environment::fixed(),
        );
        assert_eq!(read.name, "Router");
        assert_eq!(module_head(&twice, "fallback"), Ok(want("Router", true)));
    }
}
