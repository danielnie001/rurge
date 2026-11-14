//! The `[Script]` lines of the generation in use, as `GET /v1/scripting` gives
//! them (phase 5 M2 design 10.2).
//!
//! M2a keeps the lines and says where each comes from; no script runs yet
//! (phase 5 M2 design 1.2), so nothing here reads the `scripting` switch: it
//! is `Engine::scripting_on` that M2b's runner reads.

use crate::engine::Engine;
use crate::external_resources::laid_modules;
use rurge_config::ScriptSource;
use rurge_net::resource::ResourceState;

/// A `[Script]` line that was kept, as `GET /v1/scripting` gives it.
#[derive(Clone, Debug)]
pub struct ScriptStatus {
    pub script: rurge_config::Script,
    /// A local script: the path it is read from; a URL script: its
    /// resource's label (`script {key8} ({origin})`), never the URL.
    pub path: String,
    pub local: bool,
    /// A local script: its text was read at load time; a URL script: its
    /// resource has a usable copy.
    pub available: bool,
    /// The module the line comes from (`null` for the profile's own).
    pub from_module: Option<String>,
}

impl Engine {
    /// The scripts of the generation in use, in the order of `[Script]`
    /// (`design 10.2`): the lines of the modules laid over the profile come
    /// first, as they do in the section.
    ///
    /// A URL script is called by the label of its resource, which shows no
    /// more of the URL than its origin: a script's URL often carries a token
    /// in its query (`design 13`). The `argument` is not part of what this
    /// gives, and neither is whether one was written.
    pub fn scripts(&self) -> Vec<ScriptStatus> {
        let runtime = self.runtime();
        let config = &runtime.config;
        let modules = laid_modules(config);
        config
            .scripts
            .iter()
            .map(|script| {
                let from_module = modules
                    .get(script.span.file.as_ref())
                    .map(|name| (*name).to_string());
                let (path, local, available) = match &script.source {
                    ScriptSource::Local { path, .. } => (
                        path.display().to_string(),
                        true,
                        matches!(config.script_texts.get(path), Some(Ok(_))),
                    ),
                    ScriptSource::Remote { .. } => match runtime.remote_scripts.get(&script.name) {
                        Some(remote) => (
                            remote.label.clone(),
                            false,
                            matches!(
                                remote.handle.current(),
                                ResourceState::Available { .. }
                                    | ResourceState::Failed {
                                        cached: Some(_),
                                        ..
                                    }
                            ),
                        ),
                        // a URL script is registered when the generation is
                        // built (`register_scripts`), so this arm is not
                        // reached: an empty path rather than a panic
                        None => (String::new(), false, false),
                    },
                };
                ScriptStatus {
                    script: script.clone(),
                    path,
                    local,
                    available,
                    from_module,
                }
            })
            .collect()
    }
}
