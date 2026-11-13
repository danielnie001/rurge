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

use crate::value::{split_definition, split_fields, starts_with_ci};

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
    let subject = if starts_with_ci(written, "http://") || starts_with_ci(written, "https://") {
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
    SCRIPT_TYPES
        .iter()
        .any(|script_type| script_type.eq_ignore_ascii_case(word))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
