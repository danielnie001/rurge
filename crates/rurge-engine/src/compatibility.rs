//! Compatibility versions shared by requirement expressions, scripts and metrics.

/// Reported as `CORE_VERSION` to requirement expressions (see FR-CFG-08).
/// The manual ties 22 to the `smart` group, which rurge has. It ties 20 to
/// Body Rewrite and inline Map Local, which rurge has from phase 4 M3b (the
/// jq form of Body Rewrite aside, `W0042`).
pub const CORE_VERSION: u64 = 22;

/// Surge version and build number corresponding to a `CORE_VERSION`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurgeVersion {
    pub version: &'static str,
    pub build: &'static str,
}

/// Maps `CORE_VERSION` to the corresponding Surge Mac version and build string
/// exposed via `$environment["surge-version"]` and `$environment["surge-build"]`.
pub fn surge_version_for(core_version: u64) -> Option<SurgeVersion> {
    match core_version {
        22 => Some(SurgeVersion {
            version: "5.7.0",
            build: "5007000",
        }),
        _ => None,
    }
}
