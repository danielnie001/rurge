//! Laying one read module over a profile (`phase 5 M1 design 6`): which of the
//! module's lines the profile takes on, and where they go.

use crate::diagnostic::{Diagnostic, Diagnostics, codes};
use crate::text::{Entry, Profile, Section, section_kind};
use crate::value::{split_definition, split_fields, starts_with_ci};
use std::collections::BTreeMap;

/// The hint of a key of `[MITM]` a module may not change (`phase 5 M1
/// design 8`).
const HINT_MITM_KEY: &str = "a module may change only hostname, client-source-address, skip-server-cert-verify, tcp-connection and h2 in [MITM]";

/// The hint of a `FINAL` rule a module may not add.
const HINT_FINAL: &str =
    "the FINAL rule of the profile stays the last rule; remove the line from the module";

/// The keys of `[MITM]` a module may change; every other key, the ones that
/// name a certificate included, is refused (`phase 5 M1 design 6`).
const MITM_KEYS: &[&str] = &[
    "hostname",
    "client-source-address",
    "skip-server-cert-verify",
    "tcp-connection",
    "h2",
];

/// How a module's section is laid on the profile (`phase 5 M1 design 6`).
/// `Rules` is `Front` with the `FINAL` rule left out: only the classification
/// and the line decide that, and `[Rule]` is the one section where it matters.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Treatment {
    /// The line replaces the first line of its key, or goes to the end.
    KeyValue,
    /// `[MITM]`: the five keys above, laid as a key-value section.
    MitmKeys,
    /// The module's section replaces every section of its name.
    Whole,
    /// The lines join the end of the first section of their name.
    RulesetLines,
    /// `[Rule]`: like `Front`, but no `FINAL` rule.
    Rules,
    /// The lines go to the front of the first section of their name.
    Front,
    /// A section a module cannot change.
    Refused,
}

/// What a module may do with a section of the profile (`phase 5 M1 design 6`).
fn treatment(section: &str) -> Treatment {
    if ["General", "Ponte", "DHCP"]
        .iter()
        .any(|name| name.eq_ignore_ascii_case(section))
    {
        Treatment::KeyValue
    } else if section.eq_ignore_ascii_case("MITM") {
        Treatment::MitmKeys
    } else if section.eq_ignore_ascii_case("MTProto")
        || section.eq_ignore_ascii_case("Snell Server")
        || starts_with_ci(section, "WireGuard ")
        || starts_with_ci(section, "Tailscale ")
    {
        Treatment::Whole
    } else if starts_with_ci(section, "Ruleset ") {
        Treatment::RulesetLines
    } else if section.eq_ignore_ascii_case("Rule") {
        Treatment::Rules
    } else if [
        "Script",
        "URL Rewrite",
        "Header Rewrite",
        "Body Rewrite",
        "Map Local",
        "Host",
        "IP Rewrite",
        "SSID Setting",
        "Panel",
    ]
    .iter()
    .any(|name| name.eq_ignore_ascii_case(section))
    {
        Treatment::Front
    } else {
        Treatment::Refused
    }
}

/// Whether one of a module's lines is laid (`phase 5 M1 design 6`): a
/// `[MITM]` line only for the five keys, a `[Rule]` line only when it is no
/// `FINAL` rule, and nothing for a section the module cannot change.
fn laid(treatment: Treatment, entry: &Entry) -> bool {
    match treatment {
        Treatment::Refused => false,
        Treatment::MitmKeys => match split_definition(&entry.raw) {
            Some((key, _)) => MITM_KEYS.iter().any(|name| name.eq_ignore_ascii_case(key)),
            None => true,
        },
        Treatment::Rules => !is_final(&entry.raw),
        _ => true,
    }
}

/// A `FINAL` rule: the first field of the line, as the rule parser reads the
/// fields, is `FINAL` in any case (`phase 5 M1 design 22.9`). `FINALIST` is no
/// `FINAL` rule, and neither is a `FINAL` anywhere but in the first field.
fn is_final(raw: &str) -> bool {
    split_fields(raw)
        .first()
        .is_some_and(|field| field.text.eq_ignore_ascii_case("FINAL"))
}

/// The lines of one section of a module that are laid, in the module's order.
fn laid_lines(treatment: Treatment, section: &Section) -> Vec<&Entry> {
    section
        .active_entries()
        .filter(|entry| laid(treatment, entry))
        .collect()
}

/// A value written with `%APPEND%` or `%INSERT%`: `true` for `%APPEND%`, and
/// the value after the mark. The word is upper case, and white space or the
/// end of the line follows it (`phase 5 M1 design 6`); `%append%` or
/// `%APPEND%x` is a value written as it is.
fn marker(value: &str) -> Option<(bool, &str)> {
    let (append, rest) = match value.strip_prefix("%APPEND%") {
        Some(rest) => (true, rest),
        None => (false, value.strip_prefix("%INSERT%")?),
    };
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        Some((append, rest.trim()))
    } else {
        None
    }
}

/// The value a line writes, without the mark; `None` for a line that cannot be
/// split.
fn value_of(raw: &str) -> Option<&str> {
    let (_, value) = split_definition(raw)?;
    Some(match marker(value) {
        Some((_, rest)) => rest,
        None => value,
    })
}

/// A line of a key-value section as it is written: `<key> = <value>`, without
/// a space after `=` when the value is empty (`phase 5 M1 design 6`).
fn line_of(key: &str, value: &str) -> String {
    if value.is_empty() {
        format!("{key} =")
    } else {
        format!("{key} = {value}")
    }
}

/// The line a module's line becomes, with the module's position and origin and
/// no requirement of its own.
fn built(entry: &Entry, raw: String, template: Option<String>) -> Entry {
    Entry {
        raw,
        span: entry.span.clone(),
        origin: entry.origin.clone(),
        requirement: None,
        disabled: false,
        template,
    }
}

/// The values a key-value line joins, and the same line with the module's
/// placeholders kept (`phase 5 M1 design 6`, `phase 5 M1 design 14`).
struct Joined {
    value: String,
    template: Option<String>,
}

/// Joins the value of the module's line with the values of the lines of the
/// profile it replaces: the words at the front for `%INSERT%`, at the end
/// otherwise, `, ` between them, empty values left out. The template is joined
/// the same way, each value taken from the line before the arguments were
/// substituted into it when it has a template.
fn joined(key: &str, entry: &Entry, marker: Option<(bool, &str)>, old: &[&Entry]) -> Joined {
    let mut order: Vec<(&str, Option<&str>)> = Vec::new();
    let module = [(entry.raw.as_str(), entry.template.as_deref())];
    let old: Vec<(&str, Option<&str>)> = old
        .iter()
        .map(|line| (line.raw.as_str(), line.template.as_deref()))
        .collect();
    match marker {
        Some((false, _)) => {
            order.extend(module);
            order.extend(old);
        }
        Some((true, _)) => {
            order.extend(old);
            order.extend(module);
        }
        None => order.extend(module),
    }
    let mut values: Vec<&str> = Vec::new();
    let mut templates: Vec<&str> = Vec::new();
    let mut has_template = false;
    for (raw, template) in order {
        let Some(value) = value_of(raw) else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        values.push(value);
        match template.and_then(value_of) {
            Some(template) => {
                has_template = true;
                templates.push(template);
            }
            None => templates.push(value),
        }
    }
    Joined {
        value: values.join(", "),
        template: has_template.then(|| line_of(key, &templates.join(", "))),
    }
}

/// The lines of one key-value section of a module as they are laid
/// (`phase 5 M1 design 6`). `target` is the first section of that name in the
/// profile; when the profile has none, the section is made and laid the same
/// way, and comes back for `overlay` to put at the end.
fn lay_key_values(
    target: Option<&mut Section>,
    module: &Section,
    lines: &[&Entry],
) -> Option<Section> {
    let mut made = Section {
        name: module.name.clone(),
        kind: section_kind(&module.name),
        span: module.span.clone(),
        entries: Vec::new(),
    };
    let is_new = target.is_none();
    let section = match target {
        Some(section) => section,
        None => &mut made,
    };
    let mut keys: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    // A line a requirement of the profile turns off does not count as a line
    // of its key: it stays where it is, and its value is not joined
    // (`phase 5 M1 design 22.10`).
    for (index, entry) in section.entries.iter().enumerate() {
        if entry.disabled {
            continue;
        }
        if let Some((key, _)) = split_definition(&entry.raw) {
            keys.entry(key.to_ascii_lowercase())
                .or_default()
                .push(index);
        }
    }
    let mut dropped = vec![false; section.entries.len()];
    for entry in lines {
        let Some((key, value)) = split_definition(&entry.raw) else {
            // A line that cannot be split goes to the end of the section, for
            // the type that reads the section to report (`phase 5 M1 design 6`).
            section.entries.push((*entry).clone());
            dropped.push(false);
            continue;
        };
        let lower = key.to_ascii_lowercase();
        let marker = marker(value);
        let at = keys.get(&lower).cloned().unwrap_or_default();
        let Some(first) = at.first().copied() else {
            // A line written as it is goes in as it is, template and all
            // (`phase 5 M1 design 6`).
            let entry = match marker {
                None => (*entry).clone(),
                Some(_) => {
                    let joined = joined(key, entry, marker, &[]);
                    built(entry, line_of(key, &joined.value), joined.template)
                }
            };
            section.entries.push(entry);
            dropped.push(false);
            keys.entry(lower)
                .or_default()
                .push(section.entries.len() - 1);
            continue;
        };
        let old: Vec<&Entry> = at.iter().map(|index| &section.entries[*index]).collect();
        let joined = joined(key, entry, marker, &old);
        section.entries[first] = built(entry, line_of(key, &joined.value), joined.template);
        for index in &at[1..] {
            dropped[*index] = true;
        }
        keys.insert(lower, vec![first]);
    }
    let mut index = 0;
    section.entries.retain(|_| {
        let keep = !dropped[index];
        index += 1;
        keep
    });
    is_new.then_some(made)
}

/// The `W0045` of one line a module may not lay (`phase 5 M1 design 8`).
fn line_refused(how: Treatment, entry: &Entry, name: &str) -> Diagnostic {
    match how {
        Treatment::MitmKeys => {
            let key = split_definition(&entry.raw).map_or("", |(key, _)| key);
            Diagnostic::warning(
                codes::W_MODULE_LINE_REFUSED,
                format!("module `{name}` cannot change `{key}` in `[MITM]`; the line is ignored"),
            )
            .with_hint(HINT_MITM_KEY)
        }
        _ => Diagnostic::warning(
            codes::W_MODULE_LINE_REFUSED,
            format!("module `{name}` cannot add a `FINAL` rule; the line is ignored"),
        )
        .with_hint(HINT_FINAL),
    }
}

/// Lays one read module on `target` (phase 5 M1 design 6). The lines laid, by
/// the section name the module writes.
pub(crate) fn overlay(
    target: &mut Profile,
    module: &Profile,
    name: &str,
    diags: &mut Diagnostics,
) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    // The sections of the profile by their name in ASCII lowercase, so that a
    // module with many sections does not scan the profile once per section.
    let mut at: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, section) in target.sections.iter().enumerate() {
        at.entry(section.name.to_ascii_lowercase())
            .or_default()
            .push(index);
    }
    // Sections are taken out at the end, so the indices of `at` stay right
    // while the module's sections are laid.
    let mut dropped = vec![false; target.sections.len()];
    for section in &module.sections {
        let how = treatment(&section.name);
        if how == Treatment::Refused {
            diags.push(
                Diagnostic::warning(
                    codes::W_MODULE_SECTION_REFUSED,
                    format!(
                        "module `{name}` cannot change `[{}]`; the section is ignored",
                        section.name
                    ),
                )
                .at(section.span.clone()),
            );
            continue;
        }
        let lines = laid_lines(how, section);
        if matches!(how, Treatment::MitmKeys | Treatment::Rules) {
            for entry in section.active_entries().filter(|entry| !laid(how, entry)) {
                diags.push(line_refused(how, entry, name).at(entry.span.clone()));
            }
        }
        if lines.is_empty() {
            continue;
        }
        counts.insert(section.name.clone(), lines.len());
        let found = at
            .get(&section.name.to_ascii_lowercase())
            .cloned()
            .unwrap_or_default();
        let entries = || -> Vec<Entry> { lines.iter().map(|entry| (*entry).clone()).collect() };
        match how {
            Treatment::KeyValue | Treatment::MitmKeys => {
                let first = found.first().map(|index| &mut target.sections[*index]);
                if let Some(new) = lay_key_values(first, section, &lines) {
                    target.sections.push(new);
                }
            }
            Treatment::Whole => {
                let whole = Section {
                    name: section.name.clone(),
                    kind: section.kind,
                    span: section.span.clone(),
                    entries: entries(),
                };
                match found.first() {
                    Some(&first) => {
                        target.sections[first] = whole;
                        for index in &found[1..] {
                            dropped[*index] = true;
                        }
                    }
                    None => target.sections.push(whole),
                }
            }
            Treatment::RulesetLines | Treatment::Front | Treatment::Rules => {
                let at_front = how != Treatment::RulesetLines;
                let new = Section {
                    name: section.name.clone(),
                    kind: section_kind(&section.name),
                    span: section.span.clone(),
                    entries: entries(),
                };
                match found.first() {
                    Some(&first) => {
                        let entries = &mut target.sections[first].entries;
                        if at_front {
                            drop(entries.splice(0..0, new.entries));
                        } else {
                            entries.extend(new.entries);
                        }
                    }
                    None => target.sections.push(new),
                }
            }
            Treatment::Refused => {}
        }
    }
    let mut index = 0;
    target.sections.retain(|_| {
        let keep = !dropped.get(index).copied().unwrap_or(false);
        index += 1;
        keep
    });
    counts
}

/// What `overlay` would lay, without a target and without diagnostics.
pub(crate) fn count(module: &Profile) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for section in &module.sections {
        let how = treatment(&section.name);
        if how == Treatment::Refused {
            continue;
        }
        let lines = laid_lines(how, section);
        if lines.is_empty() {
            continue;
        }
        counts.insert(section.name.clone(), lines.len());
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{ModuleKind, ModuleOrigin, Origin, parse_str};
    use std::path::Path;
    use std::sync::Arc;

    fn profile(text: &str) -> Profile {
        let (profile, diags) = parse_str(text, Arc::from(Path::new("main.conf")), Origin::Main);
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        profile
    }

    fn module(text: &str) -> Profile {
        let (profile, diags) = parse_str(
            text,
            Arc::from(Path::new(PATH)),
            Origin::Module(Arc::new(ModuleOrigin {
                name: "m".to_string(),
                kind: ModuleKind::Local,
            })),
        );
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        profile
    }

    fn module_with_requirements(text: &str) -> Profile {
        let mut profile = module(text);
        let mut diags = Diagnostics::default();
        crate::requirement::apply(
            &mut profile,
            &crate::requirement::Environment::fixed(),
            &mut diags,
        );
        assert!(!diags.has_errors(), "{:?}", diags.into_vec());
        profile
    }

    fn read_module(text: &str, arguments: &[(&str, &str)]) -> Profile {
        let settings = BTreeMap::from([(
            "m".to_string(),
            crate::module::ModuleSetting {
                enabled: true,
                arguments: arguments
                    .iter()
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect(),
            },
        )]);
        let read = crate::module::read::read_text(
            text,
            Path::new(PATH),
            ModuleKind::Local,
            "m",
            &settings,
            &crate::requirement::Environment::fixed(),
        );
        let text = read.text.expect("the module is read");
        assert!(!text.diagnostics.has_errors(), "{:?}", text.diagnostics);
        text.profile
    }

    fn lay(target: &str, text: &str) -> (Profile, Diagnostics, BTreeMap<String, usize>) {
        let mut target = profile(target);
        let module = module(text);
        let mut diags = Diagnostics::default();
        let counts = overlay(&mut target, &module, "m", &mut diags);
        (target, diags, counts)
    }

    fn lines(profile: &Profile, name: &str) -> Vec<String> {
        profile
            .section(name)
            .map(|section| section.entries.iter().map(|e| e.raw.clone()).collect())
            .unwrap_or_default()
    }

    fn names(profile: &Profile) -> Vec<String> {
        profile.sections.iter().map(|s| s.name.clone()).collect()
    }

    fn said(diags: &Diagnostics) -> Vec<(&'static str, String, u32)> {
        diags
            .iter()
            .map(|d| {
                (
                    d.code,
                    d.message.clone(),
                    d.span.as_ref().map_or(0, |span| span.line),
                )
            })
            .collect()
    }

    fn table(pairs: &[(&str, usize)]) -> BTreeMap<String, usize> {
        pairs
            .iter()
            .map(|(name, n)| (name.to_string(), *n))
            .collect()
    }

    const PATH: &str = "m.sgmodule";

    #[test]
    fn a_key_value_line_replaces_the_first_line_of_its_key_in_place() {
        let (target, diags, counts) = lay(
            "[General]\na = 1\nB = 2\nc = 3\nb = 4\n",
            "#!name=m\n[General]\nb=9\n",
        );
        assert_eq!(said(&diags), []);
        assert_eq!(lines(&target, "General"), ["a = 1", "b = 9", "c = 3"]);
        assert_eq!(counts, table(&[("General", 1)]));
        let entry = &target.section("General").unwrap().entries[1];
        assert_eq!(entry.raw, "b = 9");
        assert_eq!(entry.span.file.as_ref(), Path::new(PATH));
        assert_eq!(entry.span.line, 3);
        assert!(matches!(entry.origin, Origin::Module(_)));
    }

    #[test]
    fn a_new_key_goes_to_the_end_of_its_section() {
        let (target, diags, counts) = lay("[General]\na = 1\n", "[General]\nb = 2\n");
        assert_eq!(said(&diags), []);
        assert_eq!(lines(&target, "General"), ["a = 1", "b = 2"]);
        assert_eq!(counts, table(&[("General", 1)]));
    }

    #[test]
    fn a_section_the_profile_lacks_goes_to_the_end() {
        let (target, diags, counts) = lay("[General]\na = 1\n", "[DHCP]\nx = 1\n");
        assert_eq!(said(&diags), []);
        assert_eq!(names(&target), ["General", "DHCP"]);
        let section = target.section("DHCP").unwrap();
        assert_eq!(section.kind, crate::text::SectionKind::KeyValue);
        assert_eq!(section.span.file.as_ref(), Path::new(PATH));
        assert_eq!(section.span.line, 1);
        assert_eq!(lines(&target, "DHCP"), ["x = 1"]);
        assert_eq!(counts, table(&[("DHCP", 1)]));

        let (target, diags, counts) =
            lay("[General]\na = 1\n", "[DHCP]\nx=1\nx = %APPEND% 2\ny=3\n");
        assert_eq!(said(&diags), []);
        assert_eq!(lines(&target, "DHCP"), ["x = 1, 2", "y=3"]);
        assert_eq!(counts, table(&[("DHCP", 3)]));
    }

    #[test]
    fn append_joins_the_old_values_and_the_module_value() {
        let (target, diags, counts) = lay(
            "[General]\nalways-real-ip = a, b\nalways-real-ip =\nalways-real-ip = c\n",
            "[General]\nalways-real-ip = %APPEND% d, e\n",
        );
        assert_eq!(said(&diags), []);
        assert_eq!(
            lines(&target, "General"),
            ["always-real-ip = a, b, c, d, e"]
        );
        assert_eq!(counts, table(&[("General", 1)]));

        let mut target = profile(
            "[General]\ndns-server = 1.1.1.1 #!REQUIREMENT CORE_VERSION>=999\ndns-server = 8.8.8.8\n",
        );
        crate::requirement::apply(
            &mut target,
            &crate::requirement::Environment::fixed(),
            &mut Diagnostics::default(),
        );
        let module = module("[General]\ndns-server = %APPEND% 9.9.9.9\n");
        let mut diags = Diagnostics::default();
        overlay(&mut target, &module, "m", &mut diags);
        let shown: Vec<(&str, bool)> = target
            .section("General")
            .unwrap()
            .entries
            .iter()
            .map(|entry| (entry.raw.as_str(), entry.disabled))
            .collect();
        assert_eq!(
            shown,
            [
                ("dns-server = 1.1.1.1", true),
                ("dns-server = 8.8.8.8, 9.9.9.9", false)
            ]
        );
    }

    #[test]
    fn insert_puts_the_module_value_first() {
        let (target, diags, _) = lay(
            "[General]\nalways-real-ip = a, b\nalways-real-ip =\nalways-real-ip = c\n",
            "[General]\nalways-real-ip = %INSERT% d, e\n",
        );
        assert_eq!(said(&diags), []);
        assert_eq!(
            lines(&target, "General"),
            ["always-real-ip = d, e, a, b, c"]
        );
    }

    #[test]
    fn a_marker_without_an_old_line_adds_the_value() {
        let (target, diags, counts) = lay(
            "[General]\na = 1\n",
            "[General]\nalways-real-ip = %APPEND% d, e\n",
        );
        assert_eq!(said(&diags), []);
        assert_eq!(
            lines(&target, "General"),
            ["a = 1", "always-real-ip = d, e"]
        );
        assert_eq!(counts, table(&[("General", 1)]));
    }

    #[test]
    fn a_marker_with_nothing_after_it_keeps_the_old_value() {
        let (target, diags, counts) = lay(
            "[General]\nskip-proxy = a, b\n",
            "[General]\nskip-proxy = %APPEND%\n",
        );
        assert_eq!(said(&diags), []);
        assert_eq!(lines(&target, "General"), ["skip-proxy = a, b"]);
        assert_eq!(counts, table(&[("General", 1)]));
        let entry = &target.section("General").unwrap().entries[0];
        assert_eq!(entry.span.file.as_ref(), Path::new(PATH));
    }

    #[test]
    fn a_marker_is_the_upper_case_word_followed_by_white_space() {
        let (target, diags, _) = lay(
            "[General]\na = 1\nb = 2\n",
            "[General]\na = %append% x\nb = %APPEND%x\n",
        );
        assert_eq!(said(&diags), []);
        assert_eq!(
            lines(&target, "General"),
            ["a = %append% x", "b = %APPEND%x"]
        );
    }

    #[test]
    fn a_line_that_cannot_be_split_goes_to_the_end() {
        let (target, diags, counts) = lay("[General]\na = 1\n", "[General]\noops\n");
        assert_eq!(said(&diags), []);
        assert_eq!(lines(&target, "General"), ["a = 1", "oops"]);
        assert_eq!(counts, table(&[("General", 1)]));
    }

    #[test]
    fn mitm_takes_the_five_keys_and_refuses_the_others() {
        let (target, diags, counts) = lay(
            "[MITM]\nhostname = old.test\nca-p12 = old\n",
            "[MITM]\nhostname = %APPEND% a.test\nClient-Source-Address = 10.0.0.0/8\nskip-server-cert-verify = true\ntcp-connection = true\nh2 = true\nca-p12 = x\nca-passphrase = y\nhostname-disabled = z\n",
        );
        assert_eq!(counts, table(&[("MITM", 5)]));
        assert_eq!(
            lines(&target, "MITM"),
            [
                "hostname = old.test, a.test",
                "ca-p12 = old",
                "Client-Source-Address = 10.0.0.0/8",
                "skip-server-cert-verify = true",
                "tcp-connection = true",
                "h2 = true",
            ]
        );
        assert_eq!(
            said(&diags),
            [
                (
                    "W0045",
                    "module `m` cannot change `ca-p12` in `[MITM]`; the line is ignored"
                        .to_string(),
                    7
                ),
                (
                    "W0045",
                    "module `m` cannot change `ca-passphrase` in `[MITM]`; the line is ignored"
                        .to_string(),
                    8
                ),
                (
                    "W0045",
                    "module `m` cannot change `hostname-disabled` in `[MITM]`; the line is ignored"
                        .to_string(),
                    9
                ),
            ]
        );
        let hints: Vec<Option<&str>> = diags.iter().map(|d| d.hint).collect();
        assert_eq!(hints, [Some(HINT_MITM_KEY); 3]);
    }

    #[test]
    fn a_whole_section_replaces_every_section_of_its_name() {
        let (target, diags, counts) = lay(
            "[General]\na = 1\n[WireGuard home]\nold = 1\n[Rule]\nDOMAIN,x.test,DIRECT\n[WireGuard home]\nold = 2\n",
            "#!name=m\n[WireGuard home]\nprivate-key = key\n",
        );
        assert_eq!(said(&diags), []);
        assert_eq!(names(&target), ["General", "WireGuard home", "Rule"]);
        assert_eq!(lines(&target, "WireGuard home"), ["private-key = key"]);
        let section = target.section("WireGuard home").unwrap();
        assert_eq!(section.span.line, 2);
        assert_eq!(section.kind, crate::text::SectionKind::KeyValue);
        assert_eq!(counts, table(&[("WireGuard home", 1)]));

        for name in ["Snell Server", "MTProto", "Tailscale x"] {
            let text = format!("[{name}]\nnew = 1\n");
            let (target, diags, counts) = lay("[General]\na = 1\n", &text);
            assert_eq!(said(&diags), [], "{name}");
            assert_eq!(names(&target), ["General", name], "{name}");
            assert_eq!(lines(&target, name), ["new = 1"], "{name}");
            assert_eq!(counts, table(&[(name, 1)]), "{name}");
        }
    }

    #[test]
    fn ruleset_lines_join_the_first_section_of_their_name() {
        let (target, diags, counts) = lay(
            "[Ruleset s]\nhttps://a.test/1.list\nhttps://a.test/2.list\n",
            "[Ruleset s]\nhttps://a.test/3.list\nhttps://a.test/4.list\n[Ruleset t]\nhttps://a.test/5.list\n",
        );
        assert_eq!(said(&diags), []);
        assert_eq!(
            lines(&target, "Ruleset s"),
            [
                "https://a.test/1.list",
                "https://a.test/2.list",
                "https://a.test/3.list",
                "https://a.test/4.list",
            ]
        );
        assert_eq!(names(&target), ["Ruleset s", "Ruleset t"]);
        assert_eq!(lines(&target, "Ruleset t"), ["https://a.test/5.list"]);
        assert_eq!(
            target.section("Ruleset t").unwrap().kind,
            crate::text::SectionKind::Ordered
        );
        assert_eq!(counts, table(&[("Ruleset s", 2), ("Ruleset t", 1)]));
    }

    #[test]
    fn sections_a_module_cannot_change_are_refused() {
        let (target, diags, counts) = lay(
            "[General]\na = 1\n",
            "[Proxy]\na = 1\n[Proxy Group]\nb = 2\n[Keystore]\nc = 3\n[Port Forwarding]\nd = 4\n[Testing]\ne = 5\n[Replica]\nf = 6\n[Whatever]\ng = 7\n",
        );
        assert_eq!(names(&target), ["General"]);
        assert_eq!(lines(&target, "General"), ["a = 1"]);
        assert!(counts.is_empty(), "{counts:?}");
        let want: Vec<(&'static str, String, u32)> = [
            ("Proxy", 1),
            ("Proxy Group", 3),
            ("Keystore", 5),
            ("Port Forwarding", 7),
            ("Testing", 9),
            ("Replica", 11),
            ("Whatever", 13),
        ]
        .into_iter()
        .map(|(name, line)| {
            (
                "W0044",
                format!("module `m` cannot change `[{name}]`; the section is ignored"),
                line,
            )
        })
        .collect();
        assert_eq!(said(&diags), want);
        let hint = Some("a module may change only the sections the Surge manual lists for modules");
        assert_eq!(diags.iter().map(|d| d.hint).collect::<Vec<_>>(), [hint; 7]);
    }

    #[test]
    fn a_section_without_an_active_line_is_left_out() {
        let mut target = profile("[General]\na = 1\n[Rule]\nOLD,DIRECT\n[WireGuard x]\nold = 1\n");
        let module = module_with_requirements(
            "[General]\nb = 3\n[Rule]\nDOMAIN,a.test,DIRECT #!REQUIREMENT CORE_VERSION>=999\n[WireGuard x]\nnew = 2 #!REQUIREMENT CORE_VERSION>=999\n",
        );
        let mut diags = Diagnostics::default();
        let counts = overlay(&mut target, &module, "m", &mut diags);
        assert_eq!(said(&diags), []);
        assert_eq!(lines(&target, "General"), ["a = 1", "b = 3"]);
        assert_eq!(lines(&target, "Rule"), ["OLD,DIRECT"]);
        assert_eq!(names(&target), ["General", "Rule", "WireGuard x"]);
        assert_eq!(lines(&target, "WireGuard x"), ["old = 1"]);
        assert_eq!(counts, table(&[("General", 1)]));
    }

    #[test]
    fn section_names_are_matched_without_case() {
        let (target, diags, counts) = lay("[Rule]\nOLD,DIRECT\n", "[rule]\nDOMAIN,a.test,DIRECT\n");
        assert_eq!(said(&diags), []);
        assert_eq!(
            lines(&target, "Rule"),
            ["DOMAIN,a.test,DIRECT", "OLD,DIRECT"]
        );
        assert_eq!(counts, table(&[("rule", 1)]));
    }

    #[test]
    fn ordered_lines_go_to_the_front_in_their_order() {
        for name in [
            "Rule",
            "Host",
            "URL Rewrite",
            "Header Rewrite",
            "Body Rewrite",
            "IP Rewrite",
            "Map Local",
            "Script",
            "SSID Setting",
            "Panel",
        ] {
            let text = format!("[{name}]\nx1\nx2\n");
            let target_text = format!("[{name}]\nold1\nold2\n");
            let (target, diags, counts) = lay(&target_text, &text);
            assert_eq!(said(&diags), [], "{name}");
            assert_eq!(lines(&target, name), ["x1", "x2", "old1", "old2"], "{name}");
            assert_eq!(counts, table(&[(name, 2)]), "{name}");
        }
        let (target, _, _) = lay("[General]\na = 1\n", "[Map Local]\nx1\n");
        assert_eq!(names(&target), ["General", "Map Local"]);
        assert_eq!(lines(&target, "Map Local"), ["x1"]);
    }

    #[test]
    fn final_is_not_laid() {
        let (target, diags, counts) = lay(
            "[Rule]\nDOMAIN,old.test,DIRECT\n[Host]\nold.test = 127.0.0.1\n",
            "[Rule]\nFINAL,DIRECT\nfinal,REJECT\nFINAL\nFINALIST,a.test,DIRECT\nDOMAIN,final.test,DIRECT\n[Host]\nFINAL,DIRECT\n",
        );
        assert_eq!(
            said(&diags),
            [
                (
                    "W0045",
                    "module `m` cannot add a `FINAL` rule; the line is ignored".to_string(),
                    2
                ),
                (
                    "W0045",
                    "module `m` cannot add a `FINAL` rule; the line is ignored".to_string(),
                    3
                ),
                (
                    "W0045",
                    "module `m` cannot add a `FINAL` rule; the line is ignored".to_string(),
                    4
                ),
            ]
        );
        let hints: Vec<Option<&str>> = diags.iter().map(|d| d.hint).collect();
        assert_eq!(hints, [Some(HINT_FINAL); 3]);
        assert_eq!(
            lines(&target, "Rule"),
            [
                "FINALIST,a.test,DIRECT",
                "DOMAIN,final.test,DIRECT",
                "DOMAIN,old.test,DIRECT",
            ]
        );
        assert_eq!(
            lines(&target, "Host"),
            ["FINAL,DIRECT", "old.test = 127.0.0.1"]
        );
        assert_eq!(counts, table(&[("Rule", 2), ("Host", 1)]));

        let (target, diags, counts) = lay(
            "[Rule]\nDOMAIN,old.test,DIRECT\n",
            "[Rule]\nFINAL ,DIRECT\n\"FINAL\",DIRECT\n, FINAL, REJECT\n",
        );
        let refused: Vec<(&str, u32)> = said(&diags)
            .into_iter()
            .map(|(code, _, line)| (code, line))
            .collect();
        assert_eq!(refused, [("W0045", 2), ("W0045", 3), ("W0045", 4)]);
        assert_eq!(lines(&target, "Rule"), ["DOMAIN,old.test,DIRECT"]);
        assert_eq!(counts, table(&[]));
    }

    #[test]
    fn the_template_of_a_joined_line_is_joined_from_the_templates() {
        let mut target = profile("[MITM]\nhostname = a.test\n");
        let first = read_module(
            "#!name=m\n#!arguments=h\n[MITM]\nhostname = %APPEND% {{{h}}}.test\n",
            &[("h", "S3CR3T")],
        );
        let mut diags = Diagnostics::default();
        let counts = overlay(&mut target, &first, "m", &mut diags);
        assert_eq!(said(&diags), []);
        assert_eq!(counts, table(&[("MITM", 1)]));
        let entry = &target.section("MITM").unwrap().entries[0];
        assert_eq!(entry.raw, "hostname = a.test, S3CR3T.test");
        assert_eq!(
            entry.template.as_deref(),
            Some("hostname = a.test, {{{h}}}.test")
        );

        let module = module("[MITM]\nhostname = %APPEND% b.test\n");
        let mut target = profile("[MITM]\nhostname = a.test\n");
        let mut diags = Diagnostics::default();
        overlay(&mut target, &module, "m", &mut diags);
        let entry = &target.section("MITM").unwrap().entries[0];
        assert_eq!(entry.raw, "hostname = a.test, b.test");
        assert_eq!(entry.template, None);

        let mut target = profile("[General]\na = 1\n");
        let module = read_module(
            "#!name=m\n#!arguments=v\n[General]\nb={{{v}}}\n",
            &[("v", "S")],
        );
        let mut diags = Diagnostics::default();
        overlay(&mut target, &module, "m", &mut diags);
        let entry = &target.section("General").unwrap().entries[1];
        assert_eq!(entry.raw, "b=S");
        assert_eq!(entry.template.as_deref(), Some("b={{{v}}}"));
    }

    #[test]
    fn count_says_what_overlay_lays() {
        let module = module_with_requirements(
            "[General]\na = 1\n[MITM]\nhostname = a.test\nca-p12 = x\n[Rule]\nDOMAIN,a.test,DIRECT\nFINAL,DIRECT\n[Host]\nx.test = 127.0.0.1\n[WireGuard x]\nprivate-key = k\n[Ruleset s]\nhttps://a.test/1.list\n[Proxy]\na = 1\n[Panel]\nOLD,LIVE #!REQUIREMENT CORE_VERSION>=999\n",
        );
        let mut target = profile("[General]\na = 0\n");
        let mut diags = Diagnostics::default();
        let laid = overlay(&mut target, &module, "m", &mut diags);
        assert_eq!(laid, count(&module));
        assert_eq!(
            laid,
            table(&[
                ("General", 1),
                ("MITM", 1),
                ("Rule", 1),
                ("Host", 1),
                ("WireGuard x", 1),
                ("Ruleset s", 1),
            ])
        );
        assert_eq!(
            said(&diags),
            [
                (
                    "W0045",
                    "module `m` cannot change `ca-p12` in `[MITM]`; the line is ignored"
                        .to_string(),
                    5
                ),
                (
                    "W0045",
                    "module `m` cannot add a `FINAL` rule; the line is ignored".to_string(),
                    8
                ),
                (
                    "W0044",
                    "module `m` cannot change `[Proxy]`; the section is ignored".to_string(),
                    15
                ),
            ]
        );
    }
}
