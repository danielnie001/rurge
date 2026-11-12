//! Modules: the `.sgmodule` files whose lines a profile takes on
//! (`phase 5 M1 design 4`). A module is read (`read`), laid over the profile
//! (`overlay`), and found, one after another, by the load.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::SystemTime;

/// The largest module file rurge reads: the local file, the installed file,
/// and the download that installs one (`phase 5 M1 design 4.1`).
pub const MAX_MODULE_BYTES: u64 = 4 * 1024 * 1024;

pub use crate::text::{ModuleKind, ModuleOrigin};

/// The stored settings of one module: whether it is on, and the values of the
/// arguments it declares, by name. A value may be a token or a password, so
/// `Debug` shows the names of the arguments and not their values
/// (`phase 5 M1 design 14`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ModuleSetting {
    pub enabled: bool,
    pub arguments: BTreeMap<String, String>,
}

impl std::fmt::Debug for ModuleSetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleSetting")
            .field("enabled", &self.enabled)
            .field(
                "arguments",
                &self.arguments.keys().collect::<Vec<&String>>(),
            )
            .finish()
    }
}

pub(crate) mod effective;
pub(crate) mod load;
pub(crate) mod overlay;
pub(crate) mod read;

pub use effective::render_effective;
pub use read::{ModuleHead, module_head};

/// The settings and the installed modules of one load: the state a caller
/// keeps, read once each load (`phase 5 M1 design 5.1`).
pub trait ModuleSource: Send + Sync {
    /// The stored settings and the installed modules as they are now
    /// (phase 5 M1 design 5.1). The error says why the state cannot be read
    /// and quotes nothing of it.
    fn read(&self) -> Result<ModuleInput, String>;
}

/// `Debug` shows the names of the arguments and no value: it goes through
/// the one of `ModuleSetting`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleInput {
    pub settings: BTreeMap<String, ModuleSetting>,
    pub installed: Vec<InstalledModule>,
}

/// A fixed state: what a test, or a caller that keeps the state itself, gives.
impl ModuleSource for ModuleInput {
    fn read(&self) -> Result<ModuleInput, String> {
        Ok(self.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledModule {
    pub file: PathBuf,
    pub fallback_name: String,
}

/// One module a load found (phase 5 M1 design 7.3). It holds no value of an
/// argument: `arguments` are the declared names, and a load-error is masked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleInfo {
    pub name: String,
    pub kind: ModuleKind,
    pub path: PathBuf,
    /// The stored setting.
    pub enabled: bool,
    /// Its lines are in effect.
    pub applied: bool,
    pub description: Option<String>,
    pub category: Option<String>,
    pub header: BTreeMap<String, String>,
    pub arguments: Vec<String>,
    pub modified: Option<SystemTime>,
    /// The lines laid, or that would be laid, by the section name the module
    /// writes; or the load-error.
    pub outcome: Result<BTreeMap<String, usize>, String>,
}
