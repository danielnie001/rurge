//! The `policy-descriptor` of a `$httpClient` request (`phase 5 M4 design
//! 7.4`): a policy written out in the request, parsed and built for this one
//! request and dropped with it.
//!
//! What a script may name is bounded. `external` and `wireguard` are refused
//! for every script — the first starts an operating-system program, the
//! second would take over the tunnel the profile is running. A downloaded
//! script may not reach the user's `[Keystore]`, `[WireGuard ]` sections or
//! the profile's own policies either. Nothing of the descriptor ever leaves
//! this module: no name, no message, no diagnostic.

use crate::runtime::Runtime;
use rurge_config::Reach;
use rurge_config::policy::{PolicyKind, parse_policy};
use rurge_config::rule::PolicyRef;
use rurge_config::spec::{NameKind, ProtoSpec, SpecEnv, to_spec};
use rurge_config::{Builtin, Severity, Span};
use rurge_policy::{ChainConnector, OutboundFactory, PolicyRegistry};
use rurge_proto::OutboundRef;
use rurge_script::host::{HttpError, ScriptCaller};
use std::path::Path;
use std::sync::Arc;

/// The name a descriptor's one-off policy is built under. It is never the
/// text the script wrote: that text may hold a password (`phase 5 M4 design
/// 11`).
const DESCRIPTOR_NAME: &str = "policy-descriptor";

/// What a `policy-descriptor` asks for once it has been through the gates of
/// design 7.4: a rejection, or an outbound that lives for this request only.
pub(crate) enum EphemeralPolicy {
    Reject(Builtin),
    Outbound {
        outbound: OutboundRef,
        /// Whether the outbound is a proxy: only then does
        /// `use-local-host-item-for-proxy` pin an address for it.
        is_proxy: bool,
    },
}

/// The variant and nothing of the outbound, which holds the descriptor's
/// server, user name and password.
impl std::fmt::Debug for EphemeralPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EphemeralPolicy::Reject(_) => f.write_str("EphemeralPolicy::Reject"),
            EphemeralPolicy::Outbound { is_proxy, .. } => f
                .debug_struct("EphemeralPolicy::Outbound")
                .field("is_proxy", is_proxy)
                .finish_non_exhaustive(),
        }
    }
}

/// The fixed words of design 7.4. They never quote the descriptor: a policy
/// line holds its server, its user name and its password.
fn invalid() -> HttpError {
    HttpError::Policy("invalid policy-descriptor".to_string())
}

/// Reads `descriptor` as the policy a script asked for, under the gates of
/// design 7.4, and builds the outbound this one request goes through.
pub(crate) fn build_descriptor(
    rt: &Runtime,
    registry: &PolicyRegistry,
    caller: &ScriptCaller,
    descriptor: &str,
) -> Result<EphemeralPolicy, HttpError> {
    // a synthetic span: the line is in no file of the profile
    let span = Span::new(Arc::from(Path::new("<policy-descriptor>")), 1);
    let parsed = parse_policy(DESCRIPTOR_NAME, descriptor, &span).map_err(|_| invalid())?;
    match parsed.kind {
        // it starts an operating-system program (design 7.4, P5-D23)
        PolicyKind::External => {
            return Err(HttpError::Policy(
                "external policies are not allowed in policy-descriptor".to_string(),
            ));
        }
        // it would supersede the tunnel the profile is running (design 7.4)
        PolicyKind::WireGuard => {
            return Err(HttpError::Policy(
                "wireguard policies are not allowed in policy-descriptor".to_string(),
            ));
        }
        _ => {}
    }
    // the four keys that reach into the profile (design 7.4, M4-D25); a
    // script the user wrote themselves may use them
    const PROFILE_KEYS: [&str; 4] = [
        "client-cert",
        "private-key",
        "section-name",
        "underlying-proxy",
    ];
    if caller.reach != Reach::Anywhere {
        for key in PROFILE_KEYS {
            if !parsed.params.get_all(key).is_empty() {
                return Err(HttpError::Policy(
                    "downloaded scripts may not reference profile policies or keystore items in policy-descriptor"
                        .to_string(),
                ));
            }
        }
    }
    let anywhere = caller.reach == Reach::Anywhere;
    let lookup = |name: &str| -> Option<NameKind> {
        if let PolicyRef::Builtin(builtin) = PolicyRef::parse(name) {
            return Some(NameKind::Builtin(builtin));
        }
        if !anywhere {
            return None;
        }
        if registry.group(name).is_some() {
            return Some(NameKind::Group);
        }
        let line = registry.line(name)?;
        PolicyKind::parse(line.keyword).map(NameKind::Policy)
    };
    let env = SpecEnv {
        keystore: if anywhere { &rt.config.keystore } else { &[] },
        // `wireguard` policies are refused above, so no section is offered
        wireguard: &[],
        lookup: &lookup,
    };
    let outcome = to_spec(&parsed, &env);
    let spec = match outcome.spec {
        Some(spec)
            if !outcome
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error) =>
        {
            spec
        }
        // a build failure may quote a short password: the script gets none of
        // it (design 7.4, 11)
        _ => return Err(invalid()),
    };
    if let ProtoSpec::Reject(builtin) = spec.proto {
        // a rejection is not an outbound: the record says so and nothing is
        // built (design 7.4)
        return Ok(EphemeralPolicy::Reject(builtin));
    }
    let mut spec = spec;
    spec.name = DESCRIPTOR_NAME.to_string();
    let is_proxy = !matches!(spec.proto, ProtoSpec::Direct);
    let connector = match spec.common.underlying_proxy.as_deref() {
        // the relay the profile defines, read through the live registry: a
        // reload or a subscription update is followed at dial time
        Some(under) => Arc::new(ChainConnector::new(
            rt.shared.cell.clone(),
            under.to_string(),
        )),
        None => rt.factory.direct_connector(&spec.common),
    };
    match rt.factory.build(&spec, connector) {
        Ok(outbound) => Ok(EphemeralPolicy::Outbound { outbound, is_proxy }),
        Err(_) => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_host::refusals::{m1, m2, m3, m4};
    use crate::script_host::testing::{caller, engine_of, profile};

    async fn engine(dir: &std::path::Path) -> Arc<crate::Engine> {
        engine_of(
            dir,
            &profile(
                "",
                "P = http, 127.0.0.1, 1",
                "G = select, P",
                "FINAL,DIRECT",
            ),
            Default::default(),
        )
        .await
    }

    /// `external` is refused for every script, in one fixed sentence that says
    /// nothing of the line (design 7.4, M1).
    #[tokio::test]
    async fn policy_descriptor_rejects_external_policy() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine(dir.path()).await;
        let rt = engine.runtime();
        let registry = engine.registry();
        for reach in [Reach::Anywhere, Reach::ManagedCopy, Reach::Nowhere] {
            let error = build_descriptor(
                &rt,
                &registry,
                &caller("mine", reach),
                "external, /tmp/S3CR3T-program",
            )
            .expect_err("a refusal");
            assert_eq!(error, m1(), "{reach:?}");
            assert_eq!(
                error.to_string(),
                "external policies are not allowed in policy-descriptor",
                "the sentence is written as the design writes it"
            );
            assert!(!error.to_string().contains("S3CR3T"));
        }
    }

    /// `wireguard` is refused for every script, in one fixed sentence that
    /// says nothing of the line (design 7.4, M2).
    #[tokio::test]
    async fn policy_descriptor_rejects_wireguard_policy() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine(dir.path()).await;
        let rt = engine.runtime();
        let registry = engine.registry();
        for reach in [Reach::Anywhere, Reach::ManagedCopy, Reach::Nowhere] {
            let error = build_descriptor(
                &rt,
                &registry,
                &caller("mine", reach),
                "wireguard, 127.0.0.1, 1, private-key=S3CR3T-key, section-name=S3CR3T",
            )
            .expect_err("a refusal");
            assert_eq!(error, m2(), "{reach:?}");
            assert_eq!(
                error.to_string(),
                "wireguard policies are not allowed in policy-descriptor"
            );
        }
    }

    /// A downloaded script may name none of the four keys that reach into the
    /// profile (design 7.4, M3); the user's own script may (the keys are then
    /// read against the live keystore and registry, or the line fails M4).
    #[tokio::test]
    async fn policy_descriptor_blocks_profile_references_for_downloaded_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine(dir.path()).await;
        let rt = engine.runtime();
        let registry = engine.registry();
        let lines = [
            "https, 127.0.0.1, 1, client-cert=S3CR3T-cert",
            "ssh, 127.0.0.1, 1, private-key=S3CR3T-key",
            // a key of another protocol: the gate reads the words, not the
            // kind, and `wireguard` is refused before it (M2)
            "http, 127.0.0.1, 1, section-name=S3CR3T",
            "http, 127.0.0.1, 1, underlying-proxy=S3CR3T-relay",
        ];
        for reach in [Reach::ManagedCopy, Reach::Nowhere] {
            for line in lines {
                let error = build_descriptor(&rt, &registry, &caller("mine", reach), line)
                    .expect_err("a refusal");
                assert_eq!(error, m3(), "{reach:?}: {line}");
                assert_eq!(
                    error.to_string(),
                    "downloaded scripts may not reference profile policies or keystore items in policy-descriptor"
                );
                assert!(!error.to_string().contains("S3CR3T"));
            }
        }
        // the user's own text is held to the profile's contents, not to these
        // keys: a name the profile does not have is the failure of every
        // build, in the same words
        let error = build_descriptor(
            &rt,
            &registry,
            &caller("mine", Reach::Anywhere),
            "http, 127.0.0.1, 1, underlying-proxy=Gone",
        )
        .expect_err("a refusal");
        assert_eq!(error, m4());
        // the phrase of M3 is not the one it gets
        assert_ne!(error, m3());
    }
}
