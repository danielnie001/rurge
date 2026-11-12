//! Modules: the `.sgmodule` files whose lines a profile takes on
//! (`phase 5 M1 design 4`). A module is read (`read`), laid over the profile
//! (`overlay`), and found, one after another, by the load.

use std::collections::BTreeMap;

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

#[allow(dead_code)] // used by the load from task 3 of the phase 5 / M1a plan on
pub(crate) mod overlay;
#[allow(dead_code)] // used by the load from task 3 of the phase 5 / M1a plan on
pub(crate) mod read;
