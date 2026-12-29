//! Information panels, resolved after modules and requirements have been applied.

use crate::diagnostic::{Diagnostic, Diagnostics, codes};
use crate::text::Entry;
use crate::value::{ParamMap, split_definition, split_fields, unquote};
use crate::{Script, ScriptKind};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::time::Duration;

#[derive(Clone, PartialEq, Eq)]
pub struct Panel {
    pub name: String,
    pub initial: PanelContent,
    /// Index into the same generation's Config::scripts.
    pub script_index: Option<usize>,
    pub interval: Option<Duration>,
}

impl fmt::Debug for Panel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Panel")
            .field("interval", &self.interval)
            .finish_non_exhaustive()
    }
}

/// The only fields a panel can publish, including when supplied by a script.
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
pub struct PanelContent {
    pub title: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(rename = "icon-color", skip_serializing_if = "Option::is_none")]
    pub icon_color: Option<String>,
}

impl PanelContent {
    /// Styles take precedence over custom symbols. Reject malformed decorations
    /// so callers can choose between plain text and the previous good result.
    pub fn new(
        title: &str,
        content: &str,
        style: Option<&str>,
        icon: Option<&str>,
        color: Option<&str>,
    ) -> Option<Self> {
        let mut result = Self {
            title: title.to_owned(),
            content: content.to_owned(),
            ..Self::default()
        };
        if let Some(style) = style {
            if !matches!(style, "good" | "info" | "alert" | "error") {
                return None;
            }
            result.style = Some(style.to_owned());
        } else if let Some(icon) = icon {
            if icon.is_empty()
                || icon.len() > 128
                || !icon
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            {
                return None;
            }
            result.icon = Some(icon.to_owned());
            if let Some(color) = color {
                let hex = color.strip_prefix('#').unwrap_or(color);
                if !matches!(hex.len(), 3 | 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                result.icon_color = Some(format!("#{hex}"));
            }
        } else if color.is_some() {
            return None;
        }
        Some(result)
    }
}

pub(crate) fn parse<'a>(
    entries: impl Iterator<Item = &'a Entry>,
    scripts: &[Script],
    diags: &mut Diagnostics,
) -> Vec<Panel> {
    let generic: HashMap<_, _> = scripts
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(s.kind, ScriptKind::Generic))
        .map(|(i, s)| (s.name.as_str(), i))
        .collect();
    let mut seen = HashSet::new();
    let mut panels = Vec::new();
    for entry in entries {
        let mut warn = |code, message: &'static str| {
            diags.push(Diagnostic::warning(code, message).at(entry.span.clone()))
        };
        let Some((name, definition)) = split_definition(&entry.raw) else {
            warn(
                codes::W_INVALID_VALUE,
                "expected a named [Panel] definition",
            );
            continue;
        };
        let name = unquote(name);
        if name.trim().is_empty() || !seen.insert(name.clone()) {
            warn(
                codes::W_INVALID_VALUE,
                "empty or duplicate [Panel] name ignored",
            );
            continue;
        }
        let (params, extra) = ParamMap::from_fields(&split_fields(definition));
        if !extra.is_empty()
            || params.iter().any(|(key, _)| {
                !matches!(
                    key,
                    "title"
                        | "content"
                        | "style"
                        | "icon"
                        | "icon-color"
                        | "script-name"
                        | "update-interval"
                )
            })
        {
            warn(codes::W_UNKNOWN_KEY, "unknown [Panel] parameter ignored");
        }
        let title = params
            .get("title")
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(&name);
        let content = params
            .get("content")
            .unwrap_or_default()
            .replace("\\n", "\n");
        let initial = PanelContent::new(
            title,
            &content,
            params.get("style"),
            params.get("icon"),
            params.get("icon-color"),
        )
        .unwrap_or_else(|| {
            warn(
                codes::W_INVALID_VALUE,
                "invalid [Panel] style or icon ignored",
            );
            PanelContent {
                title: title.to_owned(),
                content,
                ..PanelContent::default()
            }
        });
        let script_index = params
            .get("script-name")
            .and_then(|s| generic.get(s).copied());
        if params.contains("script-name") && script_index.is_none() {
            warn(
                codes::W_INVALID_VALUE,
                "[Panel] script-name must reference a generic script",
            );
        }
        let interval = params
            .u32("update-interval")
            .filter(|&s| s > 0 && script_index.is_some())
            .map(|s| Duration::from_secs(s.into()));
        if params.contains("update-interval") && interval.is_none() {
            warn(
                codes::W_INVALID_VALUE,
                "[Panel] update-interval needs a generic script and positive seconds",
            );
        }
        panels.push(Panel {
            name,
            initial,
            script_index,
            interval,
        });
    }
    panels
}
