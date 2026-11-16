//! Finding the modules of a load and laying them on the profile, one after
//! another (`phase 5 M1 design 5 and 7`).

use crate::config::{LoadOptions, Loaded, from_profile};
use crate::diagnostic::{Diagnostic, Diagnostics, Severity, codes};
use crate::module::overlay::{count, overlay};
use crate::module::read::{ModuleRead, read_module};
use crate::module::{ModuleInfo, ModuleKind, ModuleSource};
use crate::remote::RemoteRef;
use crate::span::Span;
use crate::text::Profile;
use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

/// What a module file is called: the file names in the directory of the
/// profile that hold a module end in this, in ASCII of either case
/// (`phase 5 M1 design 5.2`).
const SUFFIX: &[u8] = b".sgmodule";

/// The hint of a state that cannot be read (design 8).
const HINT_STATE: &str =
    "fix modules.json in the data directory, or remove it to start with no module enabled";

/// The hint of a directory that cannot be listed.
const HINT_DIRECTORY: &str = "check that the directory of the profile can be listed";

/// The hint of a module file that cannot be read.
const HINT_READ: &str = "save the module as UTF-8 text of at most 4 MiB in a file rurge can read";

/// The hint of a second module of a name.
const HINT_NAME: &str = "give one of the two modules another #!name";

/// What laying one module came to.
enum Laid {
    /// Its lines are in effect.
    Applied {
        counts: BTreeMap<String, usize>,
        warnings: Diagnostics,
    },
    /// The typing pass with its lines had an error: it is not in effect.
    Failed { errors: Diagnostics },
}

/// The values substituted into the lines of one module file, by line number.
type LineValues = BTreeMap<u32, Vec<(String, String)>>;

/// The values substituted into the lines of each module file that was read,
/// so that a diagnostic can name the placeholder instead of the value
/// (`phase 5 M1 design 7.4`). By file, so that one lookup finds the values of
/// a diagnostic's line.
struct Masking<'a> {
    values: BTreeMap<&'a Path, &'a LineValues>,
}

impl<'a> Masking<'a> {
    fn of(reads: &'a [ModuleRead]) -> Self {
        let values = reads
            .iter()
            .filter_map(|read| match &read.text {
                Ok(text) => Some((read.path.as_path(), &text.values)),
                Err(_) => None,
            })
            .collect();
        Self { values }
    }

    /// The pairs substituted into the line the span names, if a module was
    /// read from that file and had values substituted into that line.
    fn pairs(&self, span: Option<&Span>) -> Option<&'a [(String, String)]> {
        let span = span?;
        let lines: &&'a LineValues = self.values.get(span.file.as_ref())?;
        lines.get(&span.line).map(Vec::as_slice)
    }
}

/// Finds the modules, reads them, and lays the ones that may be laid on
/// `profile` one by one (phase 5 M1 design 5 and 7). `profile` is the text
/// in effect, its includes expanded and its requirements applied.
pub(crate) fn lay(
    profile: Profile,
    source: &dyn ModuleSource,
    base_dir: &Path,
    opts: &LoadOptions,
    remote: Vec<RemoteRef>,
) -> Loaded {
    let mut first = Diagnostics::default();
    let state = source.read();
    let (settings, installed) = match &state {
        Ok(input) => (input.settings.clone(), input.installed.clone()),
        Err(reason) => {
            first.push(
                Diagnostic::warning(
                    codes::W_MODULE_NOT_APPLIED,
                    format!("no module is applied: the module state cannot be read: {reason}"),
                )
                .with_hint(HINT_STATE),
            );
            (BTreeMap::new(), Vec::new())
        }
    };
    let found = local_modules(base_dir, &mut first);
    let files: Vec<PathBuf> = found.iter().map(|(path, _)| path.clone()).collect();
    let mut reads: Vec<ModuleRead> = Vec::new();
    for (path, fallback_name) in &found {
        reads.push(read_module(
            path,
            ModuleKind::Local,
            fallback_name,
            &settings,
            &opts.environment,
        ));
    }
    for module in &installed {
        reads.push(read_module(
            &module.file,
            ModuleKind::Installed,
            &module.fallback_name,
            &settings,
            &opts.environment,
        ));
    }
    // The first module of each name is the one that counts (design 5.2).
    let mut first_of: HashMap<String, usize> = HashMap::new();
    for (index, read) in reads.iter().enumerate() {
        first_of.entry(read.name.clone()).or_insert(index);
    }
    // The modules to lay: enabled, the first of their name, read, and
    // neither refused nor with an error of their own (design 5.3 and 7.1).
    let mut wanted: Vec<usize> = reads
        .iter()
        .enumerate()
        .filter(|(index, read)| {
            settings.get(&read.name).is_some_and(|s| s.enabled)
                && first_of[&read.name] == *index
                && matches!(&read.text, Ok(text) if text.refusal.is_none() && !text.diagnostics.has_errors())
        })
        .map(|(index, _)| index)
        .collect();
    wanted.sort_by(|a, b| reads[*a].name.cmp(&reads[*b].name));

    let masking = Masking::of(&reads);
    let mut kept = from_profile(profile, base_dir, opts, remote.clone());
    let failed = kept.diagnostics.has_errors();
    let mut laid: HashMap<usize, Laid> = HashMap::new();
    if !failed {
        for &index in &wanted {
            let Ok(text) = &reads[index].text else {
                continue;
            };
            let mut next = kept.effective.clone();
            let mut warnings = Diagnostics::default();
            let counts = overlay(&mut next, &text.profile, &reads[index].name, &mut warnings);
            let pass = from_profile(next, base_dir, opts, remote.clone());
            if pass.diagnostics.has_errors() {
                laid.insert(
                    index,
                    Laid::Failed {
                        errors: pass.diagnostics,
                    },
                );
            } else {
                kept = pass;
                laid.insert(index, Laid::Applied { counts, warnings });
            }
        }
    }

    let modules: Vec<ModuleInfo> = reads
        .iter()
        .enumerate()
        .map(|(index, read)| ModuleInfo {
            name: read.name.clone(),
            kind: read.kind,
            path: read.path.clone(),
            enabled: settings.get(&read.name).is_some_and(|s| s.enabled),
            applied: matches!(laid.get(&index), Some(Laid::Applied { .. })),
            description: header_value(&read.header, "desc"),
            category: header_value(&read.header, "category"),
            header: read.header.clone(),
            arguments: read.arguments.iter().map(|a| a.name.clone()).collect(),
            modified: read.modified,
            outcome: outcome_of(index, &reads, &first_of, &laid, &masking, &state),
        })
        .collect();

    // A local script's text is read once a load, here, after the last typing
    // of the profile and before what is said of it is masked, so that a value
    // a module substituted into a `script-path` is masked back (the phase 5 /
    // M2a plan's P6 ①).
    kept.config.script_texts =
        crate::script::read_texts(&kept.config.scripts, &mut kept.diagnostics);

    // A profile with an error of its own applies no module, and says nothing
    // about them: what a load without modules says is what it says
    // (phase 5 M1 design 7.1).
    if !failed {
        let mut said = first;
        for &index in &wanted {
            if let Ok(text) = &reads[index].text {
                for one in text.diagnostics.iter() {
                    said.push(masked(one.clone(), &masking));
                }
            }
        }
        for &index in &wanted {
            if let Some(Laid::Applied { warnings, .. }) = laid.get(&index) {
                for one in warnings.iter() {
                    said.push(masked(one.clone(), &masking));
                }
            }
        }
        for (index, read) in reads.iter().enumerate() {
            if !settings.get(&read.name).is_some_and(|s| s.enabled) {
                continue;
            }
            if matches!(laid.get(&index), Some(Laid::Applied { .. })) {
                continue;
            }
            for one in not_applied(index, &reads, &first_of, &laid, &masking) {
                said.push(one);
            }
        }
        let last: Vec<Diagnostic> = kept
            .diagnostics
            .iter()
            .map(|d| masked(d.clone(), &masking))
            .collect();
        for one in last {
            said.push(one);
        }
        kept.diagnostics = said;
    }
    kept.config.modules = modules;
    kept.config.source.modules = files;
    kept
}

/// The module files in `dir` itself, by the bytes of their names
/// (design 5.2). A directory that cannot be listed is said and taken as one
/// with no module in it.
fn local_modules(dir: &Path, diags: &mut Diagnostics) -> Vec<(PathBuf, String)> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(problem) => {
            diags.push(
                Diagnostic::warning(
                    codes::W_MODULE_NOT_APPLIED,
                    format!(
                        "no local module is read: the directory of the profile cannot be listed: {problem}"
                    ),
                )
                .with_hint(HINT_DIRECTORY),
            );
            return Vec::new();
        }
    };
    let mut found: Vec<(OsString, PathBuf, String)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let bytes = name.as_encoded_bytes();
        if bytes.len() < SUFFIX.len()
            || !bytes[bytes.len() - SUFFIX.len()..].eq_ignore_ascii_case(SUFFIX)
        {
            continue;
        }
        let path = entry.path();
        if !fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        found.push((name.clone(), path, fallback_name(&name)));
    }
    found.sort_by(|a, b| a.0.as_encoded_bytes().cmp(b.0.as_encoded_bytes()));
    found
        .into_iter()
        .map(|(_, path, fallback)| (path, fallback))
        .collect()
}

/// What a module is called when its header names no name: its file name
/// without the suffix, or the whole file name when nothing would be left
/// (design 5.2).
fn fallback_name(name: &OsStr) -> String {
    let whole = name.to_string_lossy();
    let cut = whole.len().saturating_sub(SUFFIX.len());
    let stem = whole
        .get(..cut)
        .filter(|stem| !stem.is_empty())
        .unwrap_or(&whole);
    stem.to_string()
}

/// The value of one field of a module's header, when it is not empty.
fn header_value(header: &BTreeMap<String, String>, key: &str) -> Option<String> {
    header.get(key).filter(|value| !value.is_empty()).cloned()
}

/// What a module came to, in the order of design 7.3.
fn outcome_of(
    index: usize,
    reads: &[ModuleRead],
    first_of: &HashMap<String, usize>,
    laid: &HashMap<usize, Laid>,
    masking: &Masking,
    state: &Result<crate::module::ModuleInput, String>,
) -> Result<BTreeMap<String, usize>, String> {
    if let Err(reason) = state {
        return Err(format!("the module state cannot be read: {reason}"));
    }
    let read = &reads[index];
    let Ok(text) = &read.text else {
        return Err(match &read.text {
            Err(reason) => reason.clone(),
            Ok(_) => unreachable!("the text was read"),
        });
    };
    if first_of[&read.name] != index {
        let first = &reads[first_of[&read.name]];
        return Err(format!(
            "another module has this name: {}",
            first.path.display()
        ));
    }
    if let Some((reason, _)) = &text.refusal {
        return Err(reason.clone());
    }
    if let Some(error) = text
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
    {
        return Err(masked_message(error, masking));
    }
    match laid.get(&index) {
        Some(Laid::Applied { counts, .. }) => Ok(counts.clone()),
        Some(Laid::Failed { errors }) => {
            let error = errors
                .iter()
                .find(|d| d.severity == Severity::Error)
                .or_else(|| errors.iter().next());
            Err(error
                .map(|d| masked_message(d, masking))
                .unwrap_or_default())
        }
        None => Ok(count(&text.profile)),
    }
}

/// Why an enabled module is not in effect (design 7.2, the fourth group):
/// the file, the name, the refusal, or each error it brought, one `W0043`
/// per error.
fn not_applied(
    index: usize,
    reads: &[ModuleRead],
    first_of: &HashMap<String, usize>,
    laid: &HashMap<usize, Laid>,
    masking: &Masking,
) -> Vec<Diagnostic> {
    let read = &reads[index];
    let Ok(text) = &read.text else {
        let reason = match &read.text {
            Err(reason) => reason,
            Ok(_) => unreachable!("the text was not read"),
        };
        return vec![
            Diagnostic::warning(
                codes::W_MODULE_NOT_APPLIED,
                format!(
                    "module `{}` in {} is not applied: {reason}",
                    read.name,
                    read.path.display()
                ),
            )
            .with_hint(HINT_READ),
        ];
    };
    if first_of[&read.name] != index {
        let first = &reads[first_of[&read.name]];
        return vec![
            Diagnostic::warning(
                codes::W_MODULE_NOT_APPLIED,
                format!(
                    "module `{}` in {} is not applied: another module has this name: {}",
                    read.name,
                    read.path.display(),
                    first.path.display()
                ),
            )
            .with_hint(HINT_NAME),
        ];
    }
    if let Some((_, why)) = &text.refusal {
        return vec![why.clone()];
    }
    if text.diagnostics.has_errors() {
        return text
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| differed(&read.name, d.clone(), masking))
            .collect();
    }
    match laid.get(&index) {
        Some(Laid::Failed { errors }) => errors
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| differed(&read.name, d.clone(), masking))
            .collect(),
        _ => Vec::new(),
    }
}

/// What one error of a module becomes when it keeps the module from being
/// laid: `W0043`, with the place and the hint of the error, and the error's
/// own message with the substituted values masked (design 8, D5).
fn differed(name: &str, error: Diagnostic, masking: &Masking) -> Diagnostic {
    let message = format!(
        "module `{name}` is not applied: {} ({})",
        masked_message(&error, masking),
        error.code
    );
    let mut said = Diagnostic::warning(codes::W_MODULE_NOT_APPLIED, message);
    if let Some(span) = error.span {
        said = said.at(span);
    }
    if let Some(hint) = error.hint {
        said = said.with_hint(hint);
    }
    said
}

/// One diagnostic with the substituted values of its line masked.
fn masked(mut d: Diagnostic, masking: &Masking) -> Diagnostic {
    d.message = masked_message(&d, masking);
    d
}

fn masked_message(d: &Diagnostic, masking: &Masking) -> String {
    match masking.pairs(d.span.as_ref()) {
        Some(values) => mask(&d.message, values),
        None => d.message.clone(),
    }
}

/// Puts `{{{name}}}` back in place of each substituted value of a message
/// (design 7.4): the longer value first, and once from left to right, so that
/// what was put in place of one value is not looked at again.
fn mask(message: &str, values: &[(String, String)]) -> String {
    let mut sorted: Vec<&(String, String)> = values
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .collect();
    // The longer value first; equal lengths keep the order of the line, which
    // is the order they were substituted in.
    sorted.sort_by(|a, b| b.1.len().cmp(&a.1.len()));
    let mut out = String::with_capacity(message.len());
    let mut at = 0;
    while at < message.len() {
        let rest = &message[at..];
        match sorted
            .iter()
            .find(|(_, value)| rest.starts_with(value.as_str()))
        {
            Some((name, value)) => {
                out.push_str("{{{");
                out.push_str(name);
                out.push_str("}}}");
                at += value.len();
            }
            None => {
                let ch = rest.chars().next().expect("a remainder is not empty");
                out.push(ch);
                at += ch.len_utf8();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load;
    use crate::module::{InstalledModule, ModuleInput, ModuleSetting};
    use crate::requirement::{self, Environment};
    use crate::text::Origin;
    use std::sync::Arc;
    use tempfile::tempdir;

    /// A profile that loads with no error of its own: the rules name the
    /// built-in policies only, and the domains end in `.test`.
    const PROFILE: &str = "[Rule]\nDOMAIN,profile.test,DIRECT\nFINAL,DIRECT\n";

    /// The hint `read_module` gives a `#!system` it refuses.
    const HINT_SYSTEM: &str = "this module is written for another system; disable it";

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).expect("the file is written");
        path
    }

    fn options(modules: ModuleInput) -> LoadOptions {
        LoadOptions {
            modules: Some(Arc::new(modules)),
            ..LoadOptions::for_tests()
        }
    }

    fn load_with(dir: &Path, modules: ModuleInput) -> (PathBuf, Loaded) {
        let path = dir.join("t.conf");
        let loaded = load(&path, &options(modules)).expect("the profile loads");
        (path, loaded)
    }

    fn enabled(module: &str) -> ModuleInput {
        let mut input = ModuleInput::default();
        input.settings.insert(
            module.to_string(),
            ModuleSetting {
                enabled: true,
                arguments: Default::default(),
            },
        );
        input
    }

    fn rules(loaded: &Loaded) -> Vec<&str> {
        loaded.config.rules.iter().map(|r| r.raw.as_str()).collect()
    }

    fn typed(path: &Path) -> Profile {
        let text = std::fs::read_to_string(path).expect("the profile is there");
        let (mut profile, _) = crate::text::parse_str(&text, Arc::from(path), Origin::Main);
        requirement::apply(
            &mut profile,
            &Environment::fixed(),
            &mut Diagnostics::default(),
        );
        profile
    }

    #[test]
    fn without_a_module_source_a_load_is_as_before() {
        let dir = tempdir().expect("a temporary directory");
        let path = write(dir.path(), "t.conf", PROFILE);
        write(
            dir.path(),
            "m.sgmodule",
            "#!name=M\n[Rule]\nDOMAIN,m.test,DIRECT\n",
        );
        let loaded = load(&path, &LoadOptions::for_tests()).expect("the profile loads");
        assert!(loaded.config.modules.is_empty());
        assert!(loaded.config.source.modules.is_empty());
        assert!(!rules(&loaded).contains(&"DOMAIN,m.test,DIRECT"));
        assert_eq!(loaded.effective, typed(&path));
    }

    #[test]
    fn an_empty_state_and_no_module_file_change_nothing() {
        let dir = tempdir().expect("a temporary directory");
        let path = write(dir.path(), "t.conf", PROFILE);
        let plain = load(&path, &LoadOptions::for_tests()).expect("the profile loads");
        let (_, empty) = load_with(dir.path(), ModuleInput::default());
        assert_eq!(empty.config, plain.config);
        assert_eq!(empty.diagnostics, plain.diagnostics);
    }

    #[test]
    fn a_local_module_is_listed_and_applied_when_enabled() {
        let dir = tempdir().expect("a temporary directory");
        write(
            dir.path(),
            "m.sgmodule",
            "#!name=M\n#!desc=d\n#!category=c\n#!version=1\n#!arguments=a:1\n[Rule]\nDOMAIN,m.test,DIRECT\n",
        );
        write(dir.path(), "t.conf", PROFILE);
        let (_, off) = load_with(dir.path(), ModuleInput::default());
        assert_eq!(off.config.modules.len(), 1);
        let info = &off.config.modules[0];
        assert_eq!(info.name, "M");
        assert_eq!(info.kind, crate::module::ModuleKind::Local);
        assert!(!info.enabled);
        assert!(!info.applied);
        assert_eq!(
            info.outcome.as_ref().expect("counted"),
            &BTreeMap::from([("Rule".to_string(), 1)])
        );
        assert_eq!(info.description.as_deref(), Some("d"));
        assert_eq!(info.category.as_deref(), Some("c"));
        assert_eq!(info.arguments, ["a".to_string()]);
        assert!(info.modified.is_some());
        assert!(!rules(&off).contains(&"DOMAIN,m.test,DIRECT"));

        let (_, on) = load_with(dir.path(), enabled("M"));
        assert_eq!(rules(&on)[0], "DOMAIN,m.test,DIRECT");
        let info = &on.config.modules[0];
        assert!(info.enabled);
        assert!(info.applied);
        assert_eq!(
            info.outcome.as_ref().expect("counted"),
            &BTreeMap::from([("Rule".to_string(), 1)])
        );
    }

    #[test]
    fn only_files_ending_in_sgmodule_in_the_directory_itself_are_local_modules() {
        let dir = tempdir().expect("a temporary directory");
        write(dir.path(), "t.conf", PROFILE);
        std::fs::create_dir(dir.path().join("sub")).expect("a directory");
        write(dir.path().join("sub").as_path(), "x.sgmodule", PROFILE);
        write(dir.path(), "y.sgmodule.bak", PROFILE);
        std::fs::create_dir(dir.path().join("d.sgmodule")).expect("a directory");
        write(dir.path(), "Z.SGMODULE", "[Rule]\nDOMAIN,z.test,DIRECT\n");
        let (_, loaded) = load_with(dir.path(), ModuleInput::default());
        let listed: Vec<&str> = loaded
            .config
            .modules
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(listed, ["Z"]);
        assert_eq!(
            loaded.config.source.modules,
            [dir.path().join("Z.SGMODULE")]
        );
    }

    #[test]
    fn source_info_lists_every_local_module_file() {
        let dir = tempdir().expect("a temporary directory");
        write(dir.path(), "t.conf", PROFILE);
        write(
            dir.path(),
            "a.sgmodule",
            "#!name=A\n[Rule]\nDOMAIN,a.test,DIRECT\n",
        );
        write(
            dir.path(),
            "b.sgmodule",
            "#!name=B\n[Rule]\nDOMAIN,b.test,DIRECT\n",
        );
        std::fs::write(dir.path().join("c.sgmodule"), [0xFF, 0xFE]).expect("the file is written");
        let (_, loaded) = load_with(dir.path(), enabled("A"));
        assert_eq!(
            loaded.config.source.modules,
            [
                dir.path().join("a.sgmodule"),
                dir.path().join("b.sgmodule"),
                dir.path().join("c.sgmodule"),
            ]
        );
    }

    fn installed(dir: &Path, name: &str, text: &str) -> InstalledModule {
        let dir = dir.join("installed");
        std::fs::create_dir_all(&dir).expect("a directory");
        InstalledModule {
            file: write(&dir, name, text),
            fallback_name: name.trim_end_matches(".sgmodule").to_string(),
        }
    }

    #[test]
    fn modules_are_applied_in_the_order_of_their_names() {
        let dir = tempdir().expect("a temporary directory");
        write(dir.path(), "t.conf", PROFILE);
        write(dir.path(), "b.sgmodule", "[Rule]\nDOMAIN,b.test,DIRECT\n");
        write(
            dir.path(),
            "z.sgmodule",
            "#!name=A\n[Rule]\nDOMAIN,a.test,DIRECT\n",
        );
        let mut input = enabled("A");
        input.settings.insert(
            "b".to_string(),
            ModuleSetting {
                enabled: true,
                arguments: Default::default(),
            },
        );
        let (_, loaded) = load_with(dir.path(), input);
        assert_eq!(
            rules(&loaded),
            [
                "DOMAIN,b.test,DIRECT",
                "DOMAIN,a.test,DIRECT",
                "DOMAIN,profile.test,DIRECT",
                "FINAL,DIRECT",
            ]
        );
    }

    #[test]
    fn local_modules_come_before_installed_ones_of_the_same_name() {
        let dir = tempdir().expect("a temporary directory");
        write(dir.path(), "t.conf", PROFILE);
        let local = write(
            dir.path(),
            "x.sgmodule",
            "#!name=X\n[Rule]\nDOMAIN,local.test,DIRECT\n",
        );
        let other = installed(
            dir.path(),
            "x.sgmodule",
            "#!name=X\n[Rule]\nDOMAIN,installed.test,DIRECT\n",
        );
        let mut input = enabled("X");
        input.installed.push(other.clone());
        let (_, loaded) = load_with(dir.path(), input);
        assert_eq!(rules(&loaded)[0], "DOMAIN,local.test,DIRECT");
        assert!(!rules(&loaded).contains(&"DOMAIN,installed.test,DIRECT"));
        assert_eq!(loaded.config.modules.len(), 2);
        assert!(loaded.config.modules[0].applied);
        let second = &loaded.config.modules[1];
        assert_eq!(second.path, other.file);
        assert!(!second.applied);
        assert_eq!(
            second.outcome.as_ref().expect_err("not applied"),
            &format!("another module has this name: {}", local.display())
        );
        let warnings: Vec<_> = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::W_MODULE_NOT_APPLIED)
            .collect();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].span.is_none());
        assert_eq!(warnings[0].hint, Some(HINT_NAME));
    }

    #[test]
    fn the_lines_of_a_module_keep_where_they_came_from() {
        let dir = tempdir().expect("a temporary directory");
        write(dir.path(), "t.conf", PROFILE);
        let file = write(
            dir.path(),
            "m.sgmodule",
            "#!name=M\n[Rule]\nDOMAIN,m.test,DIRECT\n",
        );
        let (_, loaded) = load_with(dir.path(), enabled("M"));
        assert_eq!(&*loaded.config.rules[0].span.file, file.as_path());
        let info = loaded
            .config
            .modules
            .iter()
            .find(|m| m.applied)
            .expect("a module is applied");
        assert_eq!(info.path, file);
    }

    #[test]
    fn a_module_with_an_error_is_not_applied_and_the_next_one_is() {
        let dir = tempdir().expect("a temporary directory");
        let path = write(dir.path(), "t.conf", PROFILE);
        write(
            dir.path(),
            "a.sgmodule",
            "#!name=a\n[Rule]\nDOMAIN,a.test,NOSUCH\n",
        );
        write(
            dir.path(),
            "b.sgmodule",
            "#!name=b\n[Rule]\nDOMAIN,b.test,DIRECT\n",
        );
        // what the same line says when it is the profile's own, for the
        // message, the place and the hint the module's `W0043` repeats
        let probe = write(
            dir.path(),
            "probe.conf",
            "[Rule]\nDOMAIN,a.test,NOSUCH\nFINAL,DIRECT\n",
        );
        let original = load(&probe, &LoadOptions::for_tests()).expect("the probe loads");
        let error = original
            .diagnostics
            .iter()
            .find(|d| d.severity == Severity::Error)
            .expect("the policy is not there")
            .clone();

        let mut input = enabled("a");
        input.settings.insert(
            "b".to_string(),
            ModuleSetting {
                enabled: true,
                arguments: Default::default(),
            },
        );
        let (_, loaded) = load_with(dir.path(), input);
        assert!(!loaded.diagnostics.has_errors());
        let a = loaded
            .config
            .modules
            .iter()
            .find(|m| m.name == "a")
            .expect("a is listed");
        assert!(!a.applied);
        assert_eq!(a.outcome.as_ref().expect_err("not applied"), &error.message);
        let said: Vec<_> = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::W_MODULE_NOT_APPLIED)
            .collect();
        assert_eq!(said.len(), 1);
        assert_eq!(
            said[0].message,
            format!(
                "module `a` is not applied: {} ({})",
                error.message, error.code
            )
        );
        assert_eq!(said[0].span.as_ref().map(|s| s.line), Some(3));
        assert_eq!(said[0].hint, error.hint);
        assert!(rules(&loaded)[0].eq("DOMAIN,b.test,DIRECT"));
        let _ = path;
    }

    #[test]
    fn a_module_with_a_read_error_is_not_applied() {
        let dir = tempdir().expect("a temporary directory");
        write(dir.path(), "t.conf", PROFILE);
        write(
            dir.path(),
            "ios.sgmodule",
            "#!name=ios\n#!system=ios\n[Rule]\nDOMAIN,ios.test,DIRECT\n",
        );
        std::fs::write(dir.path().join("bytes.sgmodule"), [0xFF, 0xFE]).expect("written");
        write(
            dir.path(),
            "bad.sgmodule",
            "#!name=bad\n[Rule]\n#!REQUIREMENT CORE_VERSION>= DOMAIN,bad.test,DIRECT\n",
        );
        let mut input = enabled("ios");
        for name in ["bytes", "bad"] {
            input.settings.insert(
                name.to_string(),
                ModuleSetting {
                    enabled: true,
                    arguments: Default::default(),
                },
            );
        }
        let (_, loaded) = load_with(dir.path(), input);
        assert!(!loaded.diagnostics.has_errors());
        assert_eq!(loaded.config.modules.len(), 3);
        for info in &loaded.config.modules {
            assert!(!info.applied, "{} is not in effect", info.name);
        }
        let ios = loaded
            .config
            .modules
            .iter()
            .find(|m| m.name == "ios")
            .expect("ios is listed");
        assert_eq!(ios.outcome.as_ref().expect_err("refused"), &"for ios only");
        let bytes = loaded
            .config
            .modules
            .iter()
            .find(|m| m.name == "bytes")
            .expect("bytes is listed");
        assert_eq!(
            bytes.outcome.as_ref().expect_err("unreadable"),
            &"the file is not UTF-8"
        );
        let bad = loaded
            .config
            .modules
            .iter()
            .find(|m| m.name == "bad")
            .expect("bad is listed");
        assert!(
            bad.outcome
                .as_ref()
                .expect_err("the requirement is not read")
                .contains("requirement")
        );
        let said: Vec<_> = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::W_MODULE_NOT_APPLIED)
            .collect();
        assert_eq!(said.len(), 3);
        let refused = said
            .iter()
            .find(|d| d.hint == Some(HINT_SYSTEM))
            .expect("the ios module is refused");
        assert_eq!(refused.span.as_ref().map(|s| s.line), Some(2));
        assert!(said.iter().any(|d| d.hint == Some(HINT_READ)));
        let unreadable = said
            .iter()
            .find(|d| d.message.ends_with("(E0003)"))
            .expect("the requirement line is not read");
        assert_eq!(unreadable.span.as_ref().map(|s| s.line), Some(3));
    }

    #[test]
    fn a_profile_with_an_error_applies_no_module() {
        let broken = "[Rule]\nDOMAIN,profile.test,DIRECT\n";
        let dir = tempdir().expect("a temporary directory");
        let path = write(dir.path(), "t.conf", broken);
        write(
            dir.path(),
            "m.sgmodule",
            "#!name=M\n[Rule]\nDOMAIN,m.test,DIRECT\n",
        );
        let plain = load(&path, &LoadOptions::for_tests()).expect("the profile loads");
        let loaded = load(&path, &options(enabled("M"))).expect("the profile loads");
        assert_eq!(loaded.diagnostics, plain.diagnostics);
        assert!(loaded.diagnostics.has_errors());
        let info = &loaded.config.modules[0];
        assert!(!info.applied);
        assert_eq!(
            info.outcome.as_ref().expect("counted"),
            &BTreeMap::from([("Rule".to_string(), 1)])
        );
    }

    struct Broken;

    impl ModuleSource for Broken {
        fn read(&self) -> Result<ModuleInput, String> {
            Err("the state is broken".to_string())
        }
    }

    #[test]
    fn a_module_state_that_cannot_be_read_applies_no_module() {
        let dir = tempdir().expect("a temporary directory");
        let path = write(dir.path(), "t.conf", PROFILE);
        write(
            dir.path(),
            "m.sgmodule",
            "#!name=M\n[Rule]\nDOMAIN,m.test,DIRECT\n",
        );
        let opts = LoadOptions {
            modules: Some(Arc::new(Broken)),
            ..LoadOptions::for_tests()
        };
        let loaded = load(&path, &opts).expect("the profile loads");
        let said: Vec<_> = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::W_MODULE_NOT_APPLIED)
            .collect();
        assert_eq!(said.len(), 1);
        assert!(said[0].span.is_none());
        assert_eq!(said[0].hint, Some(HINT_STATE));
        assert!(!rules(&loaded).contains(&"DOMAIN,m.test,DIRECT"));
        let info = &loaded.config.modules[0];
        assert!(!info.enabled);
        assert_eq!(
            info.outcome.as_ref().expect_err("unreadable"),
            &"the module state cannot be read: the state is broken"
        );
    }

    #[test]
    fn a_disabled_module_says_nothing() {
        let dir = tempdir().expect("a temporary directory");
        let path = write(dir.path(), "t.conf", PROFILE);
        write(
            dir.path(),
            "m.sgmodule",
            "#!name=M\n#!arguments=bad-name\n[Proxy]\nX = socks5, 127.0.0.1, 8080\n[Rule]\nDOMAIN,m.test,DIRECT\n",
        );
        let plain = load(&path, &LoadOptions::for_tests()).expect("the profile loads");
        let (_, with) = load_with(dir.path(), ModuleInput::default());
        assert_eq!(with.diagnostics, plain.diagnostics);
        assert!(!with.config.modules[0].enabled);
    }

    fn codes(loaded: &Loaded) -> Vec<&'static str> {
        loaded.diagnostics.iter().map(|d| d.code).collect()
    }

    #[test]
    fn diagnostics_follow_the_order_of_design_7_2() {
        let dir = tempdir().expect("a temporary directory");
        write(
            dir.path(),
            "t.conf",
            "[General]\nno-such-key = 1\n[Rule]\nDOMAIN,profile.test,DIRECT\nFINAL,DIRECT\n",
        );
        write(
            dir.path(),
            "a.sgmodule",
            "#!name=a\n[Rule]\nDOMAIN,a.test,DIRECT\nDOMAIN,{{{nope}}}.test,DIRECT\n[Proxy]\nX = socks5, 127.0.0.1, 8080\n",
        );
        write(
            dir.path(),
            "b.sgmodule",
            "#!name=b\n#!requirement=CORE_VERSION>=999\n[Rule]\nDOMAIN,b.test,DIRECT\n",
        );
        let mut input = enabled("a");
        input.settings.insert(
            "b".to_string(),
            ModuleSetting {
                enabled: true,
                arguments: Default::default(),
            },
        );
        let (_, loaded) = load_with(dir.path(), input);
        assert_eq!(
            codes(&loaded),
            [
                codes::W_MODULE_UNDECLARED_ARGUMENT,
                codes::W_MODULE_SECTION_REFUSED,
                codes::I_MODULE_REQUIREMENT_UNMET,
                codes::W_UNKNOWN_KEY,
            ]
        );
        assert!(loaded.config.modules[0].applied);
        assert!(!loaded.config.modules[1].applied);
    }

    #[test]
    fn substituted_values_are_masked_in_diagnostics() {
        let dir = tempdir().expect("a temporary directory");
        write(dir.path(), "t.conf", PROFILE);
        write(
            dir.path(),
            "m.sgmodule",
            "#!name=m\n#!arguments=t\n[General]\n#!{{{t}}}\n[MITM]\n{{{t}}} = x\n[Rule]\nDOMAIN,m.test,DIRECT\n",
        );
        write(
            dir.path(),
            "n.sgmodule",
            "#!name=n\n#!arguments=t\n[Rule]\nDOMAIN,n.test,{{{t}}}\n",
        );
        let mut input = ModuleInput::default();
        for name in ["m", "n"] {
            let mut arguments = BTreeMap::new();
            arguments.insert("t".to_string(), "S3CR3T-t".to_string());
            input.settings.insert(
                name.to_string(),
                ModuleSetting {
                    enabled: true,
                    arguments,
                },
            );
        }
        let (_, loaded) = load_with(dir.path(), input);
        let said: Vec<&str> = loaded
            .diagnostics
            .iter()
            .map(|d| d.message.as_str())
            .collect();
        assert!(
            said.contains(&"unknown directive ignored: #!{{{t}}}"),
            "{said:?}"
        );
        assert!(
            said.contains(&"module `m` cannot change `{{{t}}}` in `[MITM]`; the line is ignored"),
            "{said:?}"
        );
        let n = loaded
            .config
            .modules
            .iter()
            .find(|m| m.name == "n")
            .expect("n is listed");
        assert!(!n.applied);
        let why = n.outcome.as_ref().expect_err("not applied");
        assert!(why.contains("{{{t}}}"), "{why}");
        let refused: Vec<&str> = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::W_MODULE_NOT_APPLIED)
            .map(|d| d.message.as_str())
            .collect();
        assert!(refused.iter().any(|m| m.contains("{{{t}}}")), "{refused:?}");
        assert!(!format!("{:?}", loaded.diagnostics).contains("S3CR3T"));
        assert!(!format!("{:?}", loaded.config.modules).contains("S3CR3T"));
    }

    #[test]
    fn masking_goes_once_from_left_to_right() {
        assert_eq!(
            mask(
                "x ab b",
                &[
                    ("a".to_string(), "ab".to_string()),
                    ("b".to_string(), "b".to_string()),
                ]
            ),
            "x {{{a}}} {{{b}}}"
        );
        assert_eq!(
            mask(
                "b",
                &[
                    ("a".to_string(), "b".to_string()),
                    ("b".to_string(), "a".to_string()),
                ]
            ),
            "{{{a}}}"
        );
        assert_eq!(mask("x", &[("a".to_string(), String::new())]), "x");
    }

    #[test]
    fn an_installed_module_cannot_name_a_local_file_and_a_local_one_can() {
        let dir = tempdir().expect("a temporary directory");
        write(dir.path(), "t.conf", PROFILE);
        write(
            dir.path(),
            "local.sgmodule",
            "#!name=L\n[Rule]\nRULE-SET,sets/x.list,DIRECT\n",
        );
        let other = installed(
            dir.path(),
            "installed.sgmodule",
            "#!name=I\n[Rule]\nRULE-SET,sets/x.list,DIRECT\n",
        );
        let mut input = enabled("L");
        input.settings.insert(
            "I".to_string(),
            ModuleSetting {
                enabled: true,
                arguments: Default::default(),
            },
        );
        input.installed.push(other);
        let (_, loaded) = load_with(dir.path(), input);
        let refused: Vec<_> = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::W_REMOTE_LOCAL_ACCESS)
            .collect();
        assert_eq!(refused.len(), 1);
        assert!(
            refused[0]
                .message
                .starts_with("a downloaded file cannot name a local file as a set"),
            "{}",
            refused[0].message
        );
        let from_local = loaded
            .config
            .rules
            .iter()
            .any(|r| *r.span.file == dir.path().join("local.sgmodule"));
        assert!(from_local, "{:?}", rules(&loaded));
        let from_installed = loaded
            .config
            .rules
            .iter()
            .any(|r| *r.span.file == dir.path().join("installed").join("installed.sgmodule"));
        assert!(!from_installed);
    }

    /// A local script of a module is read once a load, whatever number of
    /// modules the load types the profile for, and what a module substituted
    /// for an argument is masked back in what is said of it (the plan's P6 ①).
    #[test]
    fn a_local_script_is_said_once_with_its_argument_masked() {
        let dir = tempdir().expect("a temporary directory");
        write(
            dir.path(),
            "t.conf",
            "[Script]\np = type=generic, script-path=gone.js\n[Rule]\nDOMAIN,profile.test,DIRECT\nFINAL,DIRECT\n",
        );
        write(
            dir.path(),
            "m.sgmodule",
            "#!name=m\n#!arguments=dir:scripts\n[Script]\nx = type=generic, script-path={{{dir}}}/x.js\n",
        );
        // another module, so that the load types the profile three times
        write(
            dir.path(),
            "n.sgmodule",
            "#!name=n\n[Rule]\nDOMAIN,n.test,DIRECT\n",
        );
        let mut input = enabled("m");
        input.settings.insert(
            "n".to_string(),
            ModuleSetting {
                enabled: true,
                arguments: Default::default(),
            },
        );
        input
            .settings
            .get_mut("m")
            .expect("m")
            .arguments
            .insert("dir".to_string(), "S3CR3T-dir".to_string());
        let (_, loaded) = load_with(dir.path(), input);
        let said: Vec<&str> = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::W_SCRIPT_UNAVAILABLE)
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(
            said.contains(&"[Script] `p`: the script `gone.js` cannot be used: it does not exist; it has no effect until it can"),
            "{said:?}"
        );
        assert!(
            said.contains(&"[Script] `x`: the script `{{{dir}}}/x.js` cannot be used: it does not exist; it has no effect until it can"),
            "{said:?}"
        );
        // the value of the argument is nowhere, and the line is kept
        for one in loaded.diagnostics.iter() {
            for shown in [one.to_string(), format!("{one:?}")] {
                assert!(!shown.contains("S3CR3T"), "{shown}");
            }
        }
        let names: Vec<&str> = loaded
            .config
            .scripts
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, ["x", "p"], "{names:?}");
    }

    /// An installed module is downloaded text: it names no local file, a
    /// script's `script-path` among them, while a URL of the same module is
    /// kept (phase 5 M2 design 6.1).
    #[test]
    fn an_installed_module_cannot_run_a_local_script() {
        let dir = tempdir().expect("a temporary directory");
        write(dir.path(), "t.conf", PROFILE);
        let other = installed(
            dir.path(),
            "i.sgmodule",
            "#!name=i\n[Script]\nl = type=generic, script-path=l.js\nu = type=generic, script-path=http://127.0.0.1:1/u.js\n[Rule]\nDOMAIN,installed.test,DIRECT\n",
        );
        let mut input = enabled("i");
        input.installed.push(other);
        let (_, loaded) = load_with(dir.path(), input);
        let refused: Vec<_> = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::W_REMOTE_LOCAL_ACCESS)
            .collect();
        assert_eq!(refused.len(), 1, "{:#?}", loaded.diagnostics);
        assert_eq!(
            refused[0].message,
            "[Script] `l`: a downloaded file cannot run a local script; the line is ignored"
        );
        assert_eq!(
            refused[0].hint,
            Some("write the line in the local profile to run a local script")
        );
        let scripts = &loaded.config.scripts;
        let names: Vec<&str> = scripts.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["u"], "{names:?}");
        assert!(
            matches!(
                &scripts[0].source,
                crate::script::ScriptSource::Remote { .. }
            ),
            "{:#?}",
            scripts[0].source
        );
        // the module is laid as any other
        assert!(loaded.config.modules[0].applied);
        assert!(rules(&loaded).contains(&"DOMAIN,installed.test,DIRECT"));
    }

    /// A module whose rules reference a script nothing defines is laid as one
    /// with any other error: not at all, and the profile stands as it was
    /// (`phase 5 M3 design 3.2`).
    #[test]
    fn script_refs_in_a_module_keep_it_unlaid() {
        let dir = tempdir().expect("a temporary directory");
        write(dir.path(), "t.conf", PROFILE);
        write(
            dir.path(),
            "a.sgmodule",
            "#!name=a\n[Rule]\nSCRIPT,nope,DIRECT\n",
        );
        let (_, loaded) = load_with(dir.path(), enabled("a"));
        assert!(
            !loaded.diagnostics.has_errors(),
            "{:?}",
            loaded.diagnostics.clone().into_vec()
        );
        let a = loaded
            .config
            .modules
            .iter()
            .find(|m| m.name == "a")
            .expect("a is listed");
        assert!(!a.applied);
        let reason = a.outcome.as_ref().expect_err("not applied");
        assert!(reason.contains("unknown script `nope`"), "{reason}");
        let said: Vec<(&str, &str)> = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::W_MODULE_NOT_APPLIED)
            .map(|d| (d.code, d.message.as_str()))
            .collect();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].1.contains("(E0025)"), "{}", said[0].1);
        // the profile goes as it came
        assert_eq!(
            rules(&loaded),
            ["DOMAIN,profile.test,DIRECT", "FINAL,DIRECT"]
        );
    }

    /// A module's script of a name the profile has shadows the profile's: its
    /// type is the one a `SCRIPT` rule of the profile meets, so a module cannot
    /// quietly make that rule never match (`phase 5 M3 design 3.2`).
    #[test]
    fn script_refs_see_a_module_script_that_shadows_one_of_the_profile() {
        let dir = tempdir().expect("a temporary directory");
        write(
            dir.path(),
            "t.conf",
            "[Script]\ns = type=rule, script-path=http://127.0.0.1/s.js\n\
[Rule]\nSCRIPT,s,DIRECT\nFINAL,DIRECT\n",
        );
        write(
            dir.path(),
            "a.sgmodule",
            "#!name=a\n[Script]\ns = type=dns, script-path=http://127.0.0.1/s.js\n",
        );
        let (_, loaded) = load_with(dir.path(), enabled("a"));
        // the profile alone is a good one: the error is the module's
        assert!(
            !loaded.diagnostics.has_errors(),
            "{:?}",
            loaded.diagnostics.clone().into_vec()
        );
        let a = loaded
            .config
            .modules
            .iter()
            .find(|m| m.name == "a")
            .expect("a is listed");
        assert!(!a.applied);
        let reason = a.outcome.as_ref().expect_err("not applied");
        assert!(reason.contains("not `rule`"), "{reason}");
        // and the script the load has is the profile's own
        let names: Vec<(&str, &str)> = loaded
            .config
            .scripts
            .iter()
            .map(|s| (s.name.as_str(), s.kind.name()))
            .collect();
        assert_eq!(names, [("s", "rule")]);
    }

    /// A profile that references a script only a module defines needs it of its
    /// own: the module brings it too late, and no module is laid (`E0007` reads
    /// the same way, `phase 5 M3 design 3.2`).
    #[test]
    fn script_refs_of_the_profile_alone_need_its_own_scripts() {
        let dir = tempdir().expect("a temporary directory");
        write(
            dir.path(),
            "t.conf",
            "[Rule]\nSCRIPT,m,DIRECT\nFINAL,DIRECT\n",
        );
        write(
            dir.path(),
            "a.sgmodule",
            "#!name=a\n[Script]\nm = type=rule, script-path=http://127.0.0.1/m.js\n",
        );
        let (_, loaded) = load_with(dir.path(), enabled("a"));
        let found: Vec<(&str, String)> = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::E_UNKNOWN_SCRIPT_REF)
            .map(|d| (d.code, d.message.clone()))
            .collect();
        assert_eq!(
            found,
            [(
                codes::E_UNKNOWN_SCRIPT_REF,
                "rule references unknown script `m`".to_string()
            )]
        );
        assert!(
            loaded.config.modules.iter().all(|m| !m.applied),
            "a profile with an error of its own applies no module"
        );
    }
}
