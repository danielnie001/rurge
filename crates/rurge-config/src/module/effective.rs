//! The profile in effect as text: what `rurge check --effective` prints
//! (`phase 5 M1 design 9`).

use crate::module::ModuleInfo;
use crate::text::{Entry, Origin, Profile};

/// The profile in effect as text a load can read again, each run of lines
/// marked with where it came from (phase 5 M1 design 9). `shown_path` is
/// the profile as the user named it.
pub fn render_effective(effective: &Profile, modules: &[ModuleInfo], shown_path: &str) -> String {
    let mut out = format!("# effective profile of {shown_path}\n");
    applied(&mut out, modules);
    not_applied(&mut out, modules);
    for (index, section) in effective.sections.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push('[');
        out.push_str(&section.name);
        out.push_str("]\n");
        // A section of the profile's own lines carries no mark: the output is
        // then the profile as it reads, with nothing to explain.
        if !section
            .active_entries()
            .any(|entry| matches!(entry.origin, Origin::Module(_)))
        {
            for entry in section.active_entries() {
                out.push_str(&entry.raw);
                out.push('\n');
            }
            continue;
        }
        // One mark before each run of consecutive lines from the same place,
        // so that every line of a section that has module lines says where it
        // came from, and the output still reads as a profile.
        let mut last: Option<String> = None;
        for entry in section.active_entries() {
            let mark = mark(entry);
            if last.as_deref() != Some(mark.as_str()) {
                out.push_str(&mark);
                out.push('\n');
                last = Some(mark);
            }
            out.push_str(&entry.raw);
            out.push('\n');
        }
    }
    out
}

/// The modules whose lines are in effect, in the order they were laid, which
/// is the order of their names.
fn applied(out: &mut String, modules: &[ModuleInfo]) {
    let mut names: Vec<&str> = modules
        .iter()
        .filter(|m| m.applied)
        .map(|m| m.name.as_str())
        .collect();
    if names.is_empty() {
        return;
    }
    names.sort_unstable();
    let list: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    out.push_str("# modules applied, in this order: ");
    out.push_str(&list.join(", "));
    out.push('\n');
}

/// The modules that are on and whose lines are not in effect, in the order of
/// `modules`: those the profile's own error kept out have no reason to give.
fn not_applied(out: &mut String, modules: &[ModuleInfo]) {
    let list: Vec<String> = modules
        .iter()
        .filter(|m| m.enabled && !m.applied)
        .map(|m| match &m.outcome {
            Err(reason) => format!("`{}` ({reason})", m.name),
            Ok(_) => format!("`{}`", m.name),
        })
        .collect();
    if list.is_empty() {
        return;
    }
    out.push_str("# modules enabled and not applied: ");
    out.push_str(&list.join(", "));
    out.push('\n');
}

/// Where a line came from, as the profile in effect marks it.
fn mark(entry: &Entry) -> String {
    match &entry.origin {
        Origin::Module(module) => format!("# module `{}`", module.name),
        // An included line, a downloaded one and a line of the managed copy
        // are the profile's own text in effect (phase 5 M1 design 9).
        Origin::Main | Origin::Include(_) | Origin::Remote(_) | Origin::Managed(_) => {
            "# profile".to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{LoadOptions, load};
    use crate::module::{ModuleInput, ModuleSetting};
    use crate::text::{ModuleKind, ModuleOrigin, parse_str};
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tempfile::tempdir;

    /// The output of `the_effective_profile_of_design_9`, one line per
    /// element (phase 5 M1 design 9, as the phase 5 / M1a plan's P7 ①
    /// corrects it).
    const E2: &[&str] = &[
        "# effective profile of main.conf",
        "# modules applied, in this order: `A`, `B`",
        "# modules enabled and not applied: `C` (for ios only)",
        "[General]",
        "# profile",
        "loglevel = notify",
        "# module `B`",
        "always-real-ip = *.srv.nintendo.net, *.stun.playstation.net",
        "",
        "[Rule]",
        "# module `B`",
        "DOMAIN,b.example,DIRECT",
        "# module `A`",
        "DOMAIN,a.example,DIRECT",
        "# profile",
        "DOMAIN-SUFFIX,example,REJECT",
        "FINAL,DIRECT",
    ];

    fn write(dir: &std::path::Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, text).expect("the file is written");
        path
    }

    /// A profile read from text, with every line coming from the profile
    /// itself.
    fn profile_of(text: &str) -> Profile {
        parse_str(
            text,
            Arc::from(std::path::Path::new("t.conf")),
            Origin::Main,
        )
        .0
    }

    fn module_origin(name: &str) -> Origin {
        Origin::Module(Arc::new(ModuleOrigin {
            name: name.to_string(),
            kind: ModuleKind::Local,
        }))
    }

    #[test]
    fn the_effective_profile_of_design_9() {
        let dir = tempdir().expect("a temporary directory");
        write(
            dir.path(),
            "main.conf",
            "[General]\nloglevel = notify\n[Rule]\nDOMAIN-SUFFIX,example,REJECT\nFINAL,DIRECT\n",
        );
        write(
            dir.path(),
            "A.sgmodule",
            "#!name=A\n[Rule]\nDOMAIN,a.example,DIRECT\n",
        );
        write(
            dir.path(),
            "B.sgmodule",
            "#!name=B\n[General]\nalways-real-ip = *.srv.nintendo.net, *.stun.playstation.net\n[Rule]\nDOMAIN,b.example,DIRECT\n",
        );
        write(
            dir.path(),
            "C.sgmodule",
            "#!name=C\n#!system=ios\n[Rule]\nDOMAIN,c.example,DIRECT\n",
        );
        let settings: BTreeMap<String, ModuleSetting> = ["A", "B", "C"]
            .into_iter()
            .map(|name| {
                (
                    name.to_string(),
                    ModuleSetting {
                        enabled: true,
                        arguments: BTreeMap::new(),
                    },
                )
            })
            .collect();
        let opts = LoadOptions {
            modules: Some(Arc::new(ModuleInput {
                settings,
                installed: Vec::new(),
            })),
            ..LoadOptions::for_tests()
        };
        let loaded = load(&dir.path().join("main.conf"), &opts).expect("the profile loads");
        assert!(
            !loaded.diagnostics.has_errors(),
            "{:#?}",
            loaded.diagnostics
        );
        let mut want = E2.join("\n");
        want.push('\n');
        assert_eq!(
            render_effective(&loaded.effective, &loaded.config.modules, "main.conf"),
            want
        );
    }

    #[test]
    fn a_section_of_the_profile_alone_has_no_mark() {
        let profile = profile_of("[General]\nloglevel = notify\n[Rule]\nFINAL,DIRECT\n");
        assert_eq!(
            render_effective(&profile, &[], "t.conf"),
            "# effective profile of t.conf\n[General]\nloglevel = notify\n\n[Rule]\nFINAL,DIRECT\n"
        );
    }

    #[test]
    fn the_header_of_the_profile_is_not_printed() {
        let profile = profile_of(
            "#!MANAGED-CONFIG https://sub.example/p.conf interval=43200\n#!NOTE x\n[Rule]\nFINAL,DIRECT\n",
        );
        assert_eq!(profile.header.len(), 2, "{:#?}", profile.header);
        assert_eq!(
            render_effective(&profile, &[], "t.conf"),
            "# effective profile of t.conf\n[Rule]\nFINAL,DIRECT\n"
        );
    }

    #[test]
    fn a_disabled_line_is_not_printed() {
        let mut profile = profile_of(
            "[Rule]\nDOMAIN,off.test,DIRECT #!REQUIREMENT CORE_VERSION>=999\nDOMAIN,on.test,DIRECT\nFINAL,DIRECT\n",
        );
        let rule = profile.section_mut("Rule").expect("a [Rule] section");
        rule.entries[0].disabled = true;
        let out = render_effective(&profile, &[], "t.conf");
        assert!(!out.contains("off.test"), "{out}");
        assert!(out.contains("DOMAIN,on.test,DIRECT"), "{out}");
    }

    #[test]
    fn lines_of_an_include_are_marked_as_the_profile() {
        let mut profile = profile_of(
            "[Rule]\nDOMAIN,a.test,DIRECT\nDOMAIN,b.test,DIRECT\nDOMAIN,c.test,DIRECT\nFINAL,DIRECT\n",
        );
        let rule = profile.section_mut("Rule").expect("a [Rule] section");
        rule.entries[0].origin = Origin::Include(Arc::from(std::path::Path::new("inc.conf")));
        rule.entries[1].origin = module_origin("m");
        assert_eq!(
            render_effective(&profile, &[], "t.conf"),
            "# effective profile of t.conf\n[Rule]\n# profile\nDOMAIN,a.test,DIRECT\n# module `m`\nDOMAIN,b.test,DIRECT\n# profile\nDOMAIN,c.test,DIRECT\nFINAL,DIRECT\n"
        );
    }
}
