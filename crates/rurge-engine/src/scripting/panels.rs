//! A panel's display and refresh clock belong to one runtime generation.
use super::{manual, resolve_job_text};
use crate::{Engine, Runtime, script_hooks::take_result};
use rurge_config::panel::{Panel, PanelContent};
use rurge_script::engine::Input;
use rurge_script::runner::Outcome;
use rurge_script::value::Value;
use serde::Serialize;
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::task::JoinSet;
use tokio::time::Instant;

#[derive(Serialize)]
pub struct PanelView {
    pub name: String,
    pub dynamic: bool,
    #[serde(flatten)]
    pub display: PanelContent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelError {
    NotFound,
    Static,
    Unavailable,
    Busy,
    InvalidResult,
    Script(Outcome),
}

impl PanelError {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotFound => "no such panel",
            Self::Static => "panel has no script",
            Self::Unavailable => "scripting unavailable",
            Self::Busy => "panel refresh busy",
            Self::InvalidResult => "invalid panel result",
            Self::Script(outcome) => outcome.name(),
        }
    }
}

#[derive(Default)]
struct PanelState {
    last_attempt: Option<Instant>,
    cached: Option<PanelContent>,
    error: Option<PanelError>,
}

impl PanelState {
    fn view(&self, panel: &Panel) -> PanelView {
        PanelView {
            name: panel.name.clone(),
            dynamic: panel.script_index.is_some(),
            display: self.cached.as_ref().unwrap_or(&panel.initial).clone(),
            error: self.error.map(PanelError::message),
        }
    }
}

pub(crate) struct PanelCache(Vec<Arc<Mutex<PanelState>>>);

impl PanelCache {
    pub(crate) fn new(count: usize) -> Self {
        Self((0..count).map(|_| Arc::default()).collect())
    }
}

impl Engine {
    pub async fn panels(&self) -> Result<Vec<PanelView>, PanelError> {
        let runtime = self.runtime();
        let panels = &runtime.config.panels;
        let mut views: Vec<_> = panels
            .iter()
            .map(|p| {
                p.script_index
                    .is_none()
                    .then(|| PanelState::default().view(p))
            })
            .collect();
        let mut dynamic = panels
            .iter()
            .enumerate()
            .filter(|(_, p)| p.script_index.is_some());
        let mut pending = JoinSet::new();
        // Bound each request independently of the process-wide admission limit.
        // Keep display order even when the scripts finish in another order.
        loop {
            for (index, _) in dynamic.by_ref().take(4 - pending.len()) {
                let rt = runtime.clone();
                pending.spawn(async move {
                    let panel = &rt.config.panels[index];
                    let mut state = rt.panels.0[index].clone().lock_owned().await;
                    if panel.interval.is_some_and(|interval| {
                        state.last_attempt.is_none_or(|t| t.elapsed() >= interval)
                    }) {
                        state = run(&rt, panel, state, true).await?;
                    }
                    Ok::<_, PanelError>((index, state.view(panel)))
                });
            }
            let Some(result) = pending.join_next().await else {
                break;
            };
            let (index, view) = result.map_err(|_| PanelError::Unavailable)??;
            views[index] = Some(view);
        }
        views
            .into_iter()
            .collect::<Option<_>>()
            .ok_or(PanelError::Unavailable)
    }

    pub async fn refresh_panel(&self, name: &str) -> Result<PanelView, PanelError> {
        let runtime = self.runtime();
        let (index, panel) = runtime
            .config
            .panels
            .iter()
            .enumerate()
            .find(|(_, p)| p.name == name)
            .ok_or(PanelError::NotFound)?;
        if panel.script_index.is_none() {
            return Err(PanelError::Static);
        }
        let state = runtime.panels.0[index]
            .clone()
            .try_lock_owned()
            .map_err(|_| PanelError::Busy)?;
        let state = run(&runtime, panel, state, false).await?;
        match state.error {
            Some(error) => Err(error),
            None => Ok(state.view(panel)),
        }
    }
}

async fn run(
    rt: &Runtime,
    panel: &Panel,
    mut state: OwnedMutexGuard<PanelState>,
    automatic: bool,
) -> Result<OwnedMutexGuard<PanelState>, PanelError> {
    let Some(sr) = rt.shared.scripts.get() else {
        state.error = Some(PanelError::Unavailable);
        return Ok(state);
    };
    let Ok(slot) = sr.manual_slots.clone().try_acquire_owned() else {
        state.error = Some(PanelError::Busy);
        return Ok(state);
    };
    let script = &rt.config.scripts[panel.script_index.ok_or(PanelError::Static)?];
    let input = Input::Panel {
        name: panel.name.clone(),
        automatic,
    };
    let submission = manual::submission(script.clone(), resolve_job_text(rt, script), input);
    let report = submission.job.report.clone();
    let handle = sr.runner.submit(submission);
    // Once admitted, even a disconnected client must leave the slot and panel
    // locked until the job completes and its result has been applied.
    tokio::spawn(async move {
        let _slot = slot;
        let result = match handle.await {
            Outcome::Done => take_result(&report)
                .and_then(Result::ok)
                .and_then(display)
                .ok_or(PanelError::InvalidResult),
            other => Err(PanelError::Script(other)),
        };
        state.last_attempt = Some(Instant::now());
        match result {
            Ok(content) => {
                state.cached = Some(content);
                state.error = None;
            }
            Err(error) => state.error = Some(error),
        }
        state
    })
    .await
    .map_err(|_| PanelError::Unavailable)
}

fn display(value: Value) -> Option<PanelContent> {
    let Value::Object(fields) = value else {
        return None;
    };
    let mut title = None;
    let mut content = None;
    let mut style = None;
    let mut icon = None;
    let mut color = None;
    let mut remaining = 64 * 1024_usize;
    for (key, value) in &fields {
        let field = match key.as_str() {
            "title" => &mut title,
            "content" => &mut content,
            "style" => &mut style,
            "icon" => &mut icon,
            "icon-color" => &mut color,
            _ => continue,
        };
        let Value::String(s) = value else { return None };
        remaining = remaining.checked_sub(s.len())?;
        *field = Some(s.as_str());
    }
    let title = title.filter(|t| !t.trim().is_empty())?;
    PanelContent::new(title, content.unwrap_or_default(), style, icon, color)
}
