//! Every example under `tests/modules/` loads, and what the load gives — the
//! profile in effect, the diagnostics and the modules — matches its snapshot
//! (`phase 5 M1 design 16`).

use rurge_config::config::{LoadOptions, load};
use rurge_config::diagnostic::Diagnostic;
use rurge_config::module::{InstalledModule, ModuleInfo, ModuleInput, ModuleSetting};
use rurge_config::text::ModuleKind;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/modules")
        .canonicalize()
        .expect("tests/modules exists")
}

/// The examples, by directory name.
fn examples() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(examples_dir())
        .expect("tests/modules can be listed")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    assert!(!dirs.is_empty(), "no example under tests/modules");
    dirs
}

/// The modules a local directory holds, by file name.
fn module_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .is_some_and(|x| x.to_string_lossy().eq_ignore_ascii_case("sgmodule"))
        })
        .collect();
    files.sort();
    files
}

/// The settings of an example: `{"enabled": ["name", …], "arguments":
/// {"name": {"argument": "value"}}}`. A name is on when it is listed under
/// `enabled`, and off when it only has arguments; a module no name is listed
/// for is off.
fn settings_of(dir: &Path) -> BTreeMap<String, ModuleSetting> {
    let Ok(text) = fs::read_to_string(dir.join("settings.json")) else {
        return BTreeMap::new();
    };
    let value: Value = serde_json::from_str(&text).expect("settings.json is JSON");
    let mut settings: BTreeMap<String, ModuleSetting> = BTreeMap::new();
    let enabled = value.get("enabled").and_then(Value::as_array);
    if let Some(names) = enabled {
        for name in names {
            let name = name.as_str().expect("an enabled name is a string");
            settings.entry(name.to_string()).or_default().enabled = true;
        }
    }
    if let Some(arguments) = value.get("arguments").and_then(Value::as_object) {
        for (name, pairs) in arguments {
            let pairs = pairs
                .as_object()
                .expect("arguments of a name are an object");
            let setting = settings.entry(name.clone()).or_default();
            for (argument, value) in pairs {
                let value = value.as_str().expect("an argument value is a string");
                setting
                    .arguments
                    .insert(argument.clone(), value.to_string());
            }
        }
    }
    settings
}

/// Render a diagnostic with the file relative to the example, as `corpus.rs`
/// does; the order is the order of the load.
fn render(d: &Diagnostic, root: &Path) -> String {
    let location = d
        .span
        .as_ref()
        .map(|s| {
            let rel = s
                .file
                .strip_prefix(root)
                .unwrap_or(&s.file)
                .to_string_lossy()
                .replace('\\', "/");
            format!(" {rel}:{}", s.line)
        })
        .unwrap_or_default();
    let hint = d
        .hint
        .as_ref()
        .map(|hint| format!("\n  hint: {hint}"))
        .unwrap_or_default();
    format!("{}[{}]{location}: {}{hint}", d.severity, d.code, d.message)
}

/// One module of the load, on one line: which place its text came from,
/// whether it is on, whether its lines are in effect, and what it laid — or
/// why it laid nothing.
fn line_of(module: &ModuleInfo) -> String {
    let kind = match module.kind {
        ModuleKind::Local => "local",
        ModuleKind::Installed => "installed",
    };
    let enabled = if module.enabled {
        "enabled"
    } else {
        "disabled"
    };
    let applied = if module.applied {
        "applied"
    } else {
        "not applied"
    };
    let last = match &module.outcome {
        Ok(sections) => sections
            .iter()
            .map(|(name, count)| format!("{name} {count}"))
            .collect::<Vec<String>>()
            .join(", "),
        Err(error) => format!("load-error: {error}"),
    };
    format!("{} | {kind} | {enabled} | {applied} | {last}", module.name)
}

/// Replaces every absolute path a snapshot would show with the one relative to
/// the example, so that the snapshot is the same on every platform: the module
/// files first (the longer path), then the example directory itself.
fn portable(text: &str, dir: &Path, files: &[PathBuf]) -> String {
    let mut out = text.to_string();
    for file in files {
        let shown = file.display().to_string();
        let rel = file
            .strip_prefix(dir)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/");
        out = out.replace(&shown, &rel);
    }
    out.replace(&dir.display().to_string(), ".")
}

#[test]
fn every_example_matches_its_snapshot() {
    let root = examples_dir();
    for dir in examples() {
        let name = dir
            .file_name()
            .expect("an example has a name")
            .to_string_lossy()
            .to_string();
        let installed: Vec<InstalledModule> = module_files(&dir.join("installed"))
            .into_iter()
            .map(|file| {
                let whole = file
                    .file_name()
                    .expect("a module file has a name")
                    .to_string_lossy()
                    .to_string();
                let fallback_name = whole
                    .strip_suffix(".sgmodule")
                    .filter(|stem| !stem.is_empty())
                    .unwrap_or(&whole)
                    .to_string();
                InstalledModule {
                    file,
                    fallback_name,
                }
            })
            .collect();
        let opts = LoadOptions {
            modules: Some(Arc::new(ModuleInput {
                settings: settings_of(&dir),
                installed,
            })),
            ..LoadOptions::for_tests()
        };
        let loaded = load(&dir.join("profile.conf"), &opts).expect("the profile loads");
        // Every absolute path a snapshot could show: the example's own modules
        // and the installed ones, which are the only files either names.
        let mut files = module_files(&dir);
        files.extend(module_files(&dir.join("installed")));
        files.sort_by_key(|file| std::cmp::Reverse(file.display().to_string().len()));

        let effective: Vec<String> = rurge_config::module::render_effective(
            &loaded.effective,
            &loaded.config.modules,
            "profile.conf",
        )
        .lines()
        .map(str::to_string)
        .collect();
        let diagnostics: Vec<String> = loaded
            .diagnostics
            .iter()
            .map(|d| render(d, &root))
            .collect();
        let modules: Vec<String> = loaded.config.modules.iter().map(line_of).collect();
        let snapshot = (
            effective
                .iter()
                .map(|line| portable(line, &dir, &files))
                .collect::<Vec<String>>(),
            diagnostics
                .iter()
                .map(|line| portable(line, &dir, &files))
                .collect::<Vec<String>>(),
            modules
                .iter()
                .map(|line| portable(line, &dir, &files))
                .collect::<Vec<String>>(),
        );
        insta::assert_yaml_snapshot!(format!("modules__{name}"), snapshot);
    }
}
