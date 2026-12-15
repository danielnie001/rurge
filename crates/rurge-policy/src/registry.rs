//! Name → outbound resolution (M3 design §5, M1 design 6.2; phase 2 M3
//! design 5.5, 5.6). Built for every config generation and every
//! subscription update; `resolve` is a table walk — through an automatic
//! group it also works out every member's standing and builds a test case
//! per member (phase 2 M3 design §6).

use crate::assemble::Assembly;
use crate::auto::{AutoGroups, SelectCtx, Standing, fallback, load_balance, url_test};
use crate::cell::{ChainConnector, RegistryCell};
use crate::factory::{BuildError, OutboundFactory};
use crate::selections::SelectionTable;
use crate::smart::{Candidate, Health, ROUND_INTERVAL, ROUND_SAMPLE, SiteMemory, rank, sample};
use crate::testbook::{MAX_CONCURRENT_TESTS, TestCase, TestMode, TestResult};
use rurge_config::rule::PolicyRef;
use rurge_config::spec::{
    BlockQuic, CommonOpts, GroupSpec, IpVersion, NotImplemented, PolicySpec, ProtoSpec,
};
use rurge_config::wireguard::WireGuardSection;
use rurge_config::{
    Builtin, Config, GroupKind, KeystoreType, NetworkCell, NetworkFacts, PolicyKind, Span,
};
use rurge_net::connector::{Connector, Target};
use rurge_proto::{Direct, OutboundRef, Reject, RejectKind};
use rustls::RootCertStore;
use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{BuildHasher, DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use url::Url;

/// Deeper chains than this are treated as a defect (a group cycle resolves
/// to REJECT before it gets that deep).
pub const MAX_DEPTH: usize = 16;

/// What kind of outbound a resolution ended at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalKind {
    Direct,
    Reject,
    Proxy,
}

/// Why a resolution ended where it did, when that needs saying.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// The resolution ends at what rurge does not implement (the terminal
    /// policy's protocol, a variant of it, an `external` policy that
    /// downloaded text defines, or `DEVICE`): the outbound is REJECT.
    Unsupported(String),
    /// A group on a cycle of groups, written out (`A → B → A`): REJECT.
    GroupCycle(String),
    /// A group without members; `substituted` when DIRECT stood in for it.
    EmptyGroup { substituted: bool },
}

/// What the session log says (M3 design 5.6).
impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Note::Unsupported(kind) => write!(f, "policy protocol not implemented: {kind}"),
            Note::GroupCycle(cycle) => write!(f, "policy group cycle: {cycle}"),
            Note::EmptyGroup { substituted: true } => {
                f.write_str("policy group has no members; DIRECT substituted")
            }
            Note::EmptyGroup { substituted: false } => f.write_str("policy group has no members"),
        }
    }
}

/// What a group without members resolves to (M3-D3): DIRECT, as in Surge,
/// unless `--empty-group-reject` asks for REJECT.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EmptyGroup {
    #[default]
    Direct,
    Reject,
}

/// How a policy or group is written, for the control plane. Secrets
/// included: whoever shows it redacts it.
#[derive(Clone, PartialEq, Eq)]
pub struct Line {
    pub is_group: bool,
    /// A policy's type keyword or a group's kind keyword.
    pub keyword: &'static str,
    /// Right of `name =`: as written, as imported, or — for `M (via R)` —
    /// M's with `underlying-proxy` set.
    pub definition: String,
}

/// `definition` never appears: it may hold a password or a subscription
/// token (M3-D7, P18).
impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Line")
            .field("is_group", &self.is_group)
            .field("keyword", &self.keyword)
            .finish_non_exhaustive()
    }
}

impl Line {
    fn policy(kind: PolicyKind, definition: &str) -> Line {
        Line {
            is_group: false,
            keyword: kind.keyword(),
            definition: definition.to_string(),
        }
    }
}

/// A group as the control plane shows it.
pub struct GroupInfo<'a> {
    pub kind: GroupKind,
    pub hidden: bool,
    /// As assembled.
    pub members: &'a [String],
}

#[derive(Clone)]
pub struct Resolution {
    pub chain: Vec<String>,
    pub outbound: OutboundRef,
    pub terminal: TerminalKind,
    pub note: Option<Note>,
    /// An `evaluate-before-use` group on the way that has not had its first
    /// round of tests: the dial waits for it and resolves again (M3 design
    /// 6.3). The outermost such group when there are several.
    pub pending: Option<String>,
    /// The `smart` group on the way, when a dial went through one: what it
    /// picked and whom to try next (phase 2 M3c design 6.4). There is one at
    /// most: a `smart` group takes no groups.
    pub smart: Option<SmartPick>,
}

/// A dial through a `smart` group (M3c design 6.4): the group, the member it
/// picked, and the members to try, in order, when that one does not connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartPick {
    pub group: String,
    pub member: String,
    pub retry: Vec<String>,
}

/// What `choose` found for a group.
struct Choice {
    member: String,
    /// The group wants its first round of tests before it is used
    /// (`evaluate-before-use`).
    pending: bool,
    /// A `smart` group's dial: the members to try after `member`, in order.
    retry: Option<Vec<String>>,
}

impl Choice {
    fn plain(member: String) -> Choice {
        Choice {
            member,
            pending: false,
            retry: None,
        }
    }
}

/// A number below `n`, drawn the way `load-balance` draws.
pub fn random_below(n: usize) -> usize {
    RandomState::new().hash_one(Instant::now()) as usize % n.max(1)
}

enum Terminal {
    Direct,
    Reject(RejectKind),
}

enum Entry {
    /// A `direct` / `reject*` alias without options of its own.
    Alias(Terminal),
    /// A built proxy, or a `direct` alias with socket options.
    Outbound {
        outbound: OutboundRef,
        proxy: bool,
        // Boxed: `Fingerprint` embeds a whole `PolicySpec`, which would
        // otherwise make this variant much larger than the others.
        fingerprint: Box<Fingerprint>,
    },
    /// A protocol, or a variant of one, that rurge does not implement:
    /// REJECT (W0007 at load). `what` is what the session log says about it.
    Unsupported { kind: PolicyKind, what: String },
    Group {
        spec: Arc<GroupSpec>,
        members: Vec<String>,
        /// The cycle it is on, written out: it resolves to REJECT.
        cycle: Option<String>,
        /// A `smart` group's `policy-priority` factor of each member, in
        /// member order; empty for the other kinds.
        factors: Vec<f64>,
    },
}

/// What a `wireguard` policy's test may take on top of its timeout: the
/// test may be what starts the tunnel (manual).
const WIREGUARD_START: Duration = Duration::from_secs(10);

/// How a policy is tested (M3 design 6.1; phase 2 M4 design 6.7), worked
/// out as the registry is built.
struct TestSpec {
    /// `None`: the test URL does not parse, and the policy never passes.
    mode: Option<TestMode>,
    timeout: Duration,
    /// What a result is good for (`TestCase::key`).
    key: u64,
}

impl TestSpec {
    /// The key is what the policy is — its definition, and the section of
    /// a `wireguard` policy — and how it is tested (`how`: the URL, or
    /// `native`).
    fn new(
        definition: &str,
        section: Option<&WireGuardSection>,
        mode: Option<TestMode>,
        how: &str,
        timeout: Duration,
    ) -> TestSpec {
        let mut h = DefaultHasher::new();
        (definition, section, how, timeout).hash(&mut h);
        TestSpec {
            mode,
            timeout,
            key: h.finish(),
        }
    }

    /// A test at `url`.
    fn at(
        definition: &str,
        section: Option<&WireGuardSection>,
        url: &str,
        timeout: Duration,
    ) -> TestSpec {
        let mode = Url::parse(url).ok().map(TestMode::Url);
        TestSpec::new(definition, section, mode, url, timeout)
    }
}

pub struct PolicyRegistry {
    entries: HashMap<String, Entry>,
    order: Vec<String>,
    lines: HashMap<String, Line>,
    direct: OutboundRef,
    /// What the factory captured by value when `direct` was built
    /// (`OutboundFactory::environment`).
    environment: String,
    rejects: [OutboundRef; 4],
    selections: Arc<SelectionTable>,
    empty_group: EmptyGroup,
    auto: Arc<AutoGroups>,
    /// By policy name; `DIRECT` for the built-in.
    tests: HashMap<String, TestSpec>,
    /// What verifies an `https` test URL (`OutboundFactory::roots`).
    roots: Arc<RootCertStore>,
    /// The network now, which the `subnet` groups choose by (phase 3 M1
    /// design 6.2). Unknown until `with_network` hands the registry a cell
    /// somebody keeps up to date.
    network: Arc<NetworkCell>,
    /// `[General] subnet-exp-wifi-always-match` of the profile built from.
    wifi_always_match: bool,
}

/// What `build` fills in, name by name.
#[derive(Default)]
struct Table {
    entries: HashMap<String, Entry>,
    order: Vec<String>,
    lines: HashMap<String, Line>,
    tests: HashMap<String, TestSpec>,
}

impl Table {
    fn add(&mut self, name: &str, entry: Entry, line: Line) {
        self.entries.insert(name.to_string(), entry);
        self.order.push(name.to_string());
        self.lines.insert(name.to_string(), line);
    }

    /// Takes `names` out again, with everything kept about them.
    fn forget(&mut self, names: &HashSet<&str>) {
        if names.is_empty() {
            return;
        }
        self.order.retain(|name| !names.contains(name.as_str()));
        for name in names {
            self.entries.remove(*name);
            self.lines.remove(*name);
            self.tests.remove(*name);
        }
    }
}

fn reject_slot(kind: RejectKind) -> usize {
    match kind {
        RejectKind::Reject => 0,
        RejectKind::Drop => 1,
        RejectKind::NoDrop => 2,
        RejectKind::TinyGif => 3,
    }
}

/// What the session log says about a policy that has no spec: what its
/// line asks for that is not implemented, else its protocol.
fn unsupported_text(kind: PolicyKind, why: Option<&NotImplemented>) -> String {
    why.map_or_else(|| kind.keyword().to_string(), NotImplemented::note)
}

fn alias_terminal(kind: PolicyKind) -> Option<Terminal> {
    match kind {
        PolicyKind::Direct => Some(Terminal::Direct),
        PolicyKind::Reject => Some(Terminal::Reject(RejectKind::Reject)),
        PolicyKind::RejectDrop => Some(Terminal::Reject(RejectKind::Drop)),
        PolicyKind::RejectNoDrop => Some(Terminal::Reject(RejectKind::NoDrop)),
        PolicyKind::RejectTinyGif => Some(Terminal::Reject(RejectKind::TinyGif)),
        _ => None,
    }
}

/// Whether a `direct` alias needs an outbound of its own: a socket's options,
/// or a `block-quic` of its own, which the engine reads off the policy's spec
/// (phase 3 M5 design 6.2: under `all-proxy` and `per-policy` a DIRECT-kind
/// policy's own parameter is what counts).
/// `allow_other_interface` is not part of the predicate: it only says what to
/// do when `interface` is unavailable, so on its own it changes nothing.
fn needs_an_outbound(common: &CommonOpts) -> bool {
    common.interface.is_some()
        || common.tos != 0
        || common.ip_version != IpVersion::default()
        || common.block_quic != BlockQuic::default()
}

/// Everything an outbound was built from. Two generations that agree on it
/// may share the outbound (M2 design 7.1). No `Debug`: it holds the policy's
/// credentials and the keystore item's.
#[derive(PartialEq)]
struct Fingerprint {
    /// Without its span: an unrelated edit above the line moves it.
    spec: PolicySpec,
    /// The keystore item the policy uses (`client-cert`, an `ssh`
    /// `private-key`), by content.
    keystore: Option<(KeystoreType, String, Option<String>)>,
    environment: String,
}

fn fingerprint(spec: &PolicySpec, cfg: &Config, environment: &str) -> Fingerprint {
    let mut spec = spec.clone();
    spec.span = Span::new(Arc::from(Path::new("")), 0);
    let keystore = spec
        .proto
        .keystore_item()
        .and_then(|name| cfg.keystore.iter().find(|item| item.name == name))
        .map(|item| (item.kind, item.base64.clone(), item.password.clone()));
    Fingerprint {
        spec,
        keystore,
        environment: environment.to_string(),
    }
}

fn build_one(
    spec: &PolicySpec,
    factory: &dyn OutboundFactory,
    cell: &Arc<RegistryCell>,
) -> Result<OutboundRef, BuildError> {
    let connector: Arc<dyn Connector> = match spec.common.underlying_proxy.as_deref() {
        // This policy's own `interface` / `allow-other-interface` / `tos` /
        // `ip-version` have no effect here: socket options belong to the hop
        // that opens the socket, which is `name` or a hop below it.
        Some(name) => Arc::new(ChainConnector::new(cell.clone(), name)),
        None => factory.direct_connector(&spec.common),
    };
    factory
        .build(spec, connector)
        .map_err(|e| BuildError::new(format!("policy `{}`: {}", spec.name, e.message)))
}

/// A `smart` group's members: the proxies among `members` — the manual has
/// it ignore a nested group, a built-in policy and a `direct` / `reject*`
/// alias, which is said once per build — each with its `policy-priority`
/// factor, the first pattern that matches deciding (M3c design 6.1).
fn smart_members(
    spec: &GroupSpec,
    members: Vec<String>,
    entries: &HashMap<String, Entry>,
) -> (Vec<String>, Vec<f64>) {
    let (kept, ignored): (Vec<String>, Vec<String>) = members.into_iter().partition(|m| {
        matches!(
            entries.get(m.as_str()),
            Some(Entry::Outbound { proxy: true, .. } | Entry::Unsupported { .. })
        )
    });
    if !ignored.is_empty() {
        tracing::info!(
            group = %spec.name,
            ignored = %ignored.join(", "),
            "a smart group takes proxy policies only; the others are ignored"
        );
    }
    let factors = kept
        .iter()
        .map(|m| {
            spec.priority
                .iter()
                .find(|p| p.pattern.regex.is_match(m).unwrap_or(false))
                .map_or(1.0, |p| p.factor)
        })
        .collect();
    (kept, factors)
}

/// The warning about the members a group loses with a relay that was left
/// out names this many of them at most. A subscription is somebody else's
/// content and may hold thousands behind one relay: the rest are only
/// counted, as a subscription's skipped lines are
/// (`subscription::MAX_SKIPPED_LISTED`).
const MAX_DANGLING_NAMED: usize = 20;

/// The imported and the derived policies whose `underlying-proxy` leads to
/// one of `failed` — those of them that could not be built — however many
/// of their own kind lie between: none of these could be dialled. A relay
/// the profile wrote ends the walk: its own chain stays within the profile,
/// where a policy that cannot be built fails the whole build, and a group
/// picks its member only when it is dialled.
fn dangling<'a>(assembly: &'a Assembly, failed: &HashSet<String>) -> HashSet<&'a str> {
    let mut dangling: HashSet<&str> = HashSet::new();
    if failed.is_empty() {
        return dangling;
    }
    let imported = assembly
        .imported
        .iter()
        .filter_map(|i| Some((i.policy.name.as_str(), i.spec.as_ref()?)));
    let derived = assembly
        .derived
        .iter()
        .map(|d| (d.spec.name.as_str(), &d.spec));
    // relay → those dialled through it
    let mut over: HashMap<&str, Vec<&str>> = HashMap::new();
    for (name, spec) in imported.chain(derived) {
        if let Some(relay) = spec.common.underlying_proxy.as_deref() {
            over.entry(relay).or_default().push(name);
        }
    }
    let mut gone: Vec<&str> = failed.iter().map(String::as_str).collect();
    while let Some(relay) = gone.pop() {
        for &name in over.get(relay).into_iter().flatten() {
            if !failed.contains(name) && dangling.insert(name) {
                gone.push(name);
            }
        }
    }
    dangling
}

/// Every group on a cycle, with the cycle written out; each cycle is said
/// once per build.
fn on_cycle(assembly: &Assembly) -> HashMap<&str, String> {
    let mut out = HashMap::new();
    for cycle in &assembly.cycles {
        let text = cycle.join(" → ");
        tracing::warn!(cycle = %text, "policy group cycle; the groups on it behave as REJECT");
        // the last group is the first one again
        for group in &cycle[..cycle.len().saturating_sub(1)] {
            out.entry(group.as_str()).or_insert_with(|| text.clone());
        }
    }
    out
}

impl PolicyRegistry {
    /// `cell` is where the chain connectors built here will look the
    /// registry up at dial time; the caller stores the result into it.
    /// `previous` is the generation being replaced: a policy whose
    /// fingerprint did not change keeps the outbound it had there, pools and
    /// all (M2 design 7.1). `previous` must have been built against this same
    /// `cell`: a reused outbound keeps the chain connectors it was built
    /// with, and they resolve through that cell. The groups take their
    /// members from `assembly`, which also brings the imported and the
    /// derived policies (M3 design 5.5). The automatic groups pick by the
    /// test results `auto` keeps (M3 design 6.4).
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        cfg: &Config,
        assembly: &Assembly,
        factory: &dyn OutboundFactory,
        cell: &Arc<RegistryCell>,
        selections: Arc<SelectionTable>,
        previous: Option<&PolicyRegistry>,
        empty_group: EmptyGroup,
        auto: &Arc<AutoGroups>,
    ) -> Result<PolicyRegistry, BuildError> {
        let environment = factory.environment();
        // the built-in DIRECT is kept as long as what it was built with: a
        // UDP association's new flows keep its carrier, and so their source
        // port (full cone)
        let direct = match previous {
            Some(p) if p.environment == environment => p.direct.clone(),
            _ => Arc::new(Direct::new(
                factory.direct_connector(&CommonOpts::default()),
            )),
        };
        let outbound_entry = |spec: &PolicySpec, proxy: bool| -> Result<Entry, BuildError> {
            let fingerprint = fingerprint(spec, cfg, &environment);
            let kept = match previous.and_then(|p| p.entries.get(&spec.name)) {
                Some(Entry::Outbound {
                    outbound,
                    fingerprint: before,
                    ..
                }) if **before == fingerprint => Some(outbound.clone()),
                _ => None,
            };
            let outbound = match kept {
                Some(outbound) => outbound,
                None => build_one(spec, factory, cell)?,
            };
            Ok(Entry::Outbound {
                outbound,
                proxy,
                fingerprint: Box::new(fingerprint),
            })
        };
        let policy_entry =
            |kind: PolicyKind, spec: Option<&PolicySpec>, why: Option<&NotImplemented>| {
                Ok::<Entry, BuildError>(match (alias_terminal(kind), spec) {
                    (Some(Terminal::Direct), Some(spec)) if needs_an_outbound(&spec.common) => {
                        outbound_entry(spec, false)?
                    }
                    (Some(terminal), _) => Entry::Alias(terminal),
                    (None, Some(spec)) => outbound_entry(spec, true)?,
                    // no spec: what rurge does not implement
                    (None, None) => Entry::Unsupported {
                        kind,
                        what: unsupported_text(kind, why),
                    },
                })
            };
        // How each policy is tested: its own `test-url` / `test-timeout`,
        // else the profile's (M3 design 6.1). A REJECT and a protocol not
        // implemented never pass, so they have none.
        let test_spec = |kind: PolicyKind, spec: Option<&PolicySpec>, definition: &str| {
            let direct = match (alias_terminal(kind), spec) {
                (Some(Terminal::Direct), _) => true,
                (Some(Terminal::Reject(_)), _) | (None, None) => return None,
                (None, Some(_)) => false,
            };
            let common = spec.map(|s| &s.common);
            let own_url = common.and_then(|c| c.test_url.as_deref());
            let (url, timeout) =
                cfg.general
                    .test_target(own_url, common.and_then(|c| c.test_timeout), direct);
            let Some(ProtoSpec::WireGuard(wireguard)) = spec.map(|s| &s.proto) else {
                return Some(TestSpec::at(definition, None, url, timeout));
            };
            let section = &wireguard.section;
            // `test-timeout` takes any number of seconds
            let timeout = timeout.saturating_add(WIREGUARD_START);
            // without a `dns-server` or a `test-url` of its own: a handshake
            // with the peers (phase 2 M4 design 6.7)
            Some(if section.dns_servers.is_empty() && own_url.is_none() {
                let first = &section.peers[0].endpoint;
                let mode = TestMode::Native(Target::new(first.host.clone(), first.port));
                TestSpec::new(definition, Some(section), Some(mode), "native", timeout)
            } else {
                TestSpec::at(definition, Some(section), url, timeout)
            })
        };
        let mut table = Table::default();
        let (url, timeout) = cfg.general.test_target(None, None, true);
        table.tests.insert(
            "DIRECT".to_string(),
            TestSpec::at("DIRECT", None, url, timeout),
        );
        // The profile's own policies: the dry build has made a failure here a
        // load error, so one fails the whole generation.
        for p in &cfg.policies {
            let spec = cfg.spec(&p.name);
            let entry = policy_entry(p.kind, spec, cfg.not_implemented.get(&p.name))?;
            table.add(&p.name, entry, Line::policy(p.kind, &p.definition));
            if let Some(t) = test_spec(p.kind, spec, &p.definition) {
                table.tests.insert(p.name.clone(), t);
            }
        }
        // What subscriptions brought in and the `M (via R)` of relayed groups:
        // a failure leaves that policy out and nothing else (M3-D6). Only the
        // name is logged: the factory's error text may quote a value of the
        // imported line or of the modifier (M3-D7).
        let mut failed: HashSet<String> = HashSet::new();
        let mut left_out = |name: &str| {
            tracing::warn!(policy = %name, "policy cannot be built; it is left out");
            failed.insert(name.to_string());
        };
        for i in &assembly.imported {
            match policy_entry(i.policy.kind, i.spec.as_ref(), i.not_implemented.as_ref()) {
                Ok(entry) => {
                    table.add(
                        &i.policy.name,
                        entry,
                        Line::policy(i.policy.kind, &i.policy.definition),
                    );
                    if let Some(t) = test_spec(i.policy.kind, i.spec.as_ref(), &i.policy.definition)
                    {
                        table.tests.insert(i.policy.name.clone(), t);
                    }
                }
                Err(_) => left_out(&i.policy.name),
            }
        }
        for d in &assembly.derived {
            match outbound_entry(&d.spec, true) {
                Ok(entry) => {
                    table.add(
                        &d.spec.name,
                        entry,
                        Line::policy(d.spec.kind, &d.definition),
                    );
                    if let Some(t) = test_spec(d.spec.kind, Some(&d.spec), &d.definition) {
                        table.tests.insert(d.spec.name.clone(), t);
                    }
                }
                Err(_) => left_out(&d.spec.name),
            }
        }
        // One of them chained through a policy that was left out would fail
        // every dial (`the policy no longer exists`): it goes as well.
        let dangling = dangling(assembly, &failed);
        table.forget(&dangling);
        let on_cycle = on_cycle(assembly);
        let groups: HashSet<&str> = cfg.group_specs.iter().map(|g| g.name.as_str()).collect();
        for g in &cfg.group_specs {
            let assembled = assembly.members_of(&g.name);
            // said once per group and by name only (M3-D7), as the assembly
            // says it of an import whose relay it left out itself
            let mut lost = assembled
                .iter()
                .map(String::as_str)
                .filter(|m| dangling.contains(*m));
            let named: Vec<&str> = lost.by_ref().take(MAX_DANGLING_NAMED).collect();
            let more = lost.count();
            if !named.is_empty() {
                let mut members = named.join(", ");
                if more > 0 {
                    members += &format!(" and {more} more");
                }
                tracing::warn!(
                    group = %g.name,
                    count = named.len() + more,
                    members = %members,
                    "members whose `underlying-proxy` leads to a policy that was left out are left out too"
                );
            }
            // a member whose policy was left out is left out too
            let members: Vec<String> = assembled
                .iter()
                .filter(|m| {
                    groups.contains(m.as_str())
                        || table.entries.contains_key(m.as_str())
                        || !matches!(PolicyRef::parse(m), PolicyRef::Named(_))
                })
                .cloned()
                .collect();
            let (members, factors) = if g.kind == GroupKind::Smart {
                smart_members(g, members, &table.entries)
            } else {
                (members, Vec::new())
            };
            let cycle = on_cycle.get(g.name.as_str()).cloned();
            if cycle.is_none() && members.is_empty() {
                let note = Note::EmptyGroup {
                    substituted: empty_group == EmptyGroup::Direct,
                };
                tracing::warn!(group = %g.name, "{note}");
            }
            let definition = cfg
                .groups
                .iter()
                .find(|written| written.name == g.name)
                .map(|written| written.definition.clone())
                .unwrap_or_default();
            let line = Line {
                is_group: true,
                keyword: g.kind.keyword(),
                definition,
            };
            let entry = Entry::Group {
                spec: Arc::new(g.clone()),
                members,
                cycle,
                factors,
            };
            table.add(&g.name, entry, line);
        }
        let rejects = [
            Arc::new(Reject::new(RejectKind::Reject)) as OutboundRef,
            Arc::new(Reject::new(RejectKind::Drop)) as OutboundRef,
            Arc::new(Reject::new(RejectKind::NoDrop)) as OutboundRef,
            Arc::new(Reject::new(RejectKind::TinyGif)) as OutboundRef,
        ];
        Ok(PolicyRegistry {
            entries: table.entries,
            order: table.order,
            lines: table.lines,
            direct,
            environment,
            rejects,
            selections,
            empty_group,
            auto: auto.clone(),
            tests: table.tests,
            roots: factory.roots(),
            network: Arc::new(NetworkCell::new(NetworkFacts::default())),
            wifi_always_match: cfg.general.subnet_exp_wifi_always_match,
        })
    }

    /// Makes the `subnet` groups look at `network` instead of an unknown one.
    /// A group reads the cell at every choice, so a network stored in it
    /// applies from the next choice on; the cell outlives the registry, and
    /// every generation of a running profile is given the same one.
    pub fn with_network(mut self, network: Arc<NetworkCell>) -> PolicyRegistry {
        self.network = network;
        self
    }

    /// The network has changed (phase 3 M1 design 5): every outbound may drop
    /// what it kept of the old one, the groups that pick by their tests test
    /// again when they are used next, and a `subnet` group loses its
    /// override (`AutoGroups::network_changed`). The registry looks at the
    /// new network through the cell, which the caller has stored it in.
    pub fn network_changed(&self) {
        for name in &self.order {
            if let Some(Entry::Outbound { outbound, .. }) = self.entries.get(name.as_str()) {
                outbound.network_changed();
            }
        }
        let groups: Vec<GroupSpec> = self
            .group_names()
            .iter()
            .filter_map(|name| self.group_spec(name))
            .cloned()
            .collect();
        self.auto.network_changed(&groups);
    }

    pub fn direct(&self) -> OutboundRef {
        self.direct.clone()
    }

    pub fn reject(&self, kind: RejectKind) -> OutboundRef {
        self.rejects[reject_slot(kind)].clone()
    }

    pub fn names(&self) -> Vec<String> {
        self.order.clone()
    }

    /// Non-allocating membership check: every configured policy / group name
    /// (not builtins). Used on the per-connection dial path, where cloning
    /// the whole table via `names()` would allocate for every session.
    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    /// Every policy that is not a group, in the order they were built: the
    /// profile's, the imported ones, then the derived ones.
    pub fn policy_names(&self) -> Vec<String> {
        self.order
            .iter()
            .filter(|n| !matches!(self.entries.get(n.as_str()), Some(Entry::Group { .. })))
            .cloned()
            .collect()
    }

    /// Every group, in profile order.
    pub fn group_names(&self) -> Vec<String> {
        self.order
            .iter()
            .filter(|n| matches!(self.entries.get(n.as_str()), Some(Entry::Group { .. })))
            .cloned()
            .collect()
    }

    pub fn group(&self, name: &str) -> Option<GroupInfo<'_>> {
        match self.entries.get(name)? {
            Entry::Group { spec, members, .. } => Some(GroupInfo {
                kind: spec.kind,
                hidden: spec.hidden,
                members,
            }),
            _ => None,
        }
    }

    /// The group's definition, as the automatic groups' overrides keep it.
    pub fn group_spec(&self, name: &str) -> Option<&GroupSpec> {
        match self.entries.get(name)? {
            Entry::Group { spec, .. } => Some(spec),
            _ => None,
        }
    }

    /// The automatic groups' state this registry picks by.
    pub fn auto(&self) -> &Arc<AutoGroups> {
        &self.auto
    }

    /// The members of `group` as assembled; `None` when it is not a group.
    pub fn members(&self, group: &str) -> Option<&[String]> {
        self.group(group).map(|g| g.members)
    }

    /// How `name` is written; `None` for a built-in.
    pub fn line(&self, name: &str) -> Option<&Line> {
        self.lines.get(name)
    }

    /// What `name` was built from: a proxy, or a `direct` alias with socket
    /// options of its own.
    pub fn spec(&self, name: &str) -> Option<&PolicySpec> {
        match self.entries.get(name)? {
            Entry::Outbound { fingerprint, .. } => Some(&fingerprint.spec),
            _ => None,
        }
    }

    /// The member `group` points at right now, as the control plane shows
    /// it: nothing changes for asking (no test is started, `url-test` does
    /// not move). `None` when `group` is not a group or has no members.
    pub fn current_member(&self, group: &str) -> Option<String> {
        self.choose(group, &SelectCtx::default(), false, 0)
            .map(|choice| choice.member)
    }

    /// The member of `group`, as a dial picks it. `select`: the live
    /// selection while it names a member, else the first member. The
    /// automatic groups: an override while it names a member, else by the
    /// test results (M3 design 6.4) — and when those are older than the
    /// group's `interval`, or a member that is not a group has none, a round
    /// is asked for. `smart`: by what its book knows (M3c design 6.2), with
    /// the members to try next. `live` is a dial: only then may `url-test`
    /// move the member it holds and a round be asked for, and only then is
    /// it said whether the group wants its first round before it is used
    /// (`evaluate-before-use`).
    fn choose(&self, group: &str, ctx: &SelectCtx, live: bool, depth: usize) -> Option<Choice> {
        let Some(Entry::Group {
            spec,
            members,
            factors,
            ..
        }) = self.entries.get(group)
        else {
            return None;
        };
        match spec.kind {
            GroupKind::Select => {
                let selected = self.selections.get(group).filter(|m| members.contains(m));
                selected
                    .or_else(|| members.first().cloned())
                    .map(Choice::plain)
            }
            GroupKind::UrlTest | GroupKind::Fallback | GroupKind::LoadBalance => {
                // an override stands, and asks for no test (M3 design 6.3)
                if let Some(member) = self.auto.override_of(group, members) {
                    return Some(Choice::plain(member));
                }
                let last = self.auto.last_round(group);
                let pending = live && spec.test.evaluate_before_use && last.is_none();
                let standings: Vec<(String, Standing)> = members
                    .iter()
                    .map(|m| (m.clone(), self.standing(m, depth + 1)))
                    .collect();
                // a member that is not a group and has no result for what it
                // is now — a new one, or one a reload or a subscription
                // update changed — asks for a round too (M3 design 6.3)
                let untested = standings.iter().any(|(m, s)| {
                    *s == Standing::Unknown
                        && !matches!(self.entries.get(m.as_str()), Some(Entry::Group { .. }))
                });
                if live && (untested || last.is_none_or(|t| t.elapsed() >= spec.test.interval)) {
                    self.auto.wake(group);
                }
                let member = match spec.kind {
                    GroupKind::UrlTest => {
                        let pick =
                            url_test(&standings, self.auto.pick(group).as_deref(), &spec.test)?;
                        if live {
                            self.auto.set_pick(group, &pick);
                        }
                        pick
                    }
                    GroupKind::Fallback => fallback(&standings, &spec.test)?,
                    _ if live => load_balance(&standings, &spec.test, ctx)?,
                    // the views: the first that passes stands for the group
                    _ => fallback(&standings, &spec.test)?,
                };
                Some(Choice {
                    member,
                    pending,
                    retry: None,
                })
            }
            GroupKind::Smart => {
                // an override stands, asks for no test and has nobody to try
                // after it (M3c design 6.2)
                if let Some(member) = self.auto.override_of(group, members) {
                    return Some(Choice::plain(member));
                }
                let now = Instant::now();
                // a member whose protocol rurge does not implement never
                // works: it is no candidate, and stands in only when no
                // member can work at all (M3c design 6.1)
                let candidates: Vec<Candidate<'_>> = members
                    .iter()
                    .zip(factors)
                    .filter_map(|(m, &factor)| match self.entries.get(m.as_str()) {
                        Some(Entry::Outbound { outbound, .. }) => Some(Candidate {
                            name: m,
                            health: self.auto.smart.health(m, outbound, now),
                            factor,
                        }),
                        _ => None,
                    })
                    .collect();
                if candidates.is_empty() {
                    return members.first().cloned().map(Choice::plain);
                }
                if !live {
                    // the control plane's view: the most used lately, else the
                    // first in line (M3c design 8.3)
                    let member = self
                        .auto
                        .smart
                        .most_used(group, members, now)
                        .into_iter()
                        .next()
                        .or_else(|| {
                            rank(&candidates, &SiteMemory::default(), |_| 0).map(|r| r.pick)
                        })?;
                    return Some(Choice::plain(member));
                }
                let last = self.auto.last_round(group);
                // a member no round can test (its test URL does not parse)
                // becomes known through sessions only: it asks for no round
                let unknown = candidates.iter().any(|c| {
                    matches!(c.health, Health::Unknown { .. }) && self.test_slot(c.name).is_some()
                });
                if unknown || last.is_none_or(|t| t.elapsed() >= ROUND_INTERVAL) {
                    self.auto.wake(group);
                }
                let site = ctx
                    .host
                    .as_deref()
                    .map_or_else(SiteMemory::default, |host| self.auto.smart.site(host, now));
                let ranking = rank(&candidates, &site, random_below)?;
                Some(Choice {
                    member: ranking.pick,
                    pending: spec.test.evaluate_before_use && last.is_none(),
                    retry: Some(ranking.retry),
                })
            }
            // `subnet` (phase 3 M1 design 6.2): an override stands; else the
            // policy of the first condition the network matches; else the
            // `default`. The network is read at every choice and the group
            // keeps nothing of its own. A condition whose policy the
            // registry has not (the load has said so) is passed over.
            GroupKind::Subnet => {
                if let Some(member) = self.auto.override_of(group, members) {
                    return Some(Choice::plain(member));
                }
                if members.is_empty() {
                    return None;
                }
                let subnet = spec.subnet.as_ref()?;
                let network = self.network.load();
                let policy = subnet
                    .conditions
                    .iter()
                    .find(|(expr, policy)| {
                        members.contains(policy) && expr.matches(&network, self.wifi_always_match)
                    })
                    .map_or(&subnet.default, |(_, policy)| policy);
                Some(Choice::plain(policy.clone()))
            }
        }
    }

    /// What the `smart` groups know of `member` now; a protocol rurge does
    /// not implement never works (M3c design 6.1).
    fn smart_health(&self, member: &str, now: Instant) -> Health {
        match self.entries.get(member) {
            Some(Entry::Outbound { outbound, .. }) => self.auto.smart.health(member, outbound, now),
            _ => Health::Failed(None),
        }
    }

    /// What the tests say of `name`: its own last result, or — a group — its
    /// pick's, the average of those that pass for `load-balance` (M3 design
    /// 6.4). A REJECT, a protocol not implemented and a test URL that does
    /// not parse never pass.
    fn standing(&self, name: &str, depth: usize) -> Standing {
        if depth > MAX_DEPTH {
            return Standing::Failed;
        }
        if let PolicyRef::Named(n) = PolicyRef::parse(name)
            && let Some(Entry::Group {
                spec,
                members,
                cycle,
                ..
            }) = self.entries.get(&n)
        {
            if cycle.is_some() {
                return Standing::Failed;
            }
            if spec.kind == GroupKind::LoadBalance {
                let all: Vec<Standing> = members
                    .iter()
                    .map(|m| self.standing(m, depth + 1))
                    .collect();
                let passing: Vec<Duration> =
                    all.iter().filter_map(|s| s.passes(&spec.test)).collect();
                if passing.is_empty() {
                    return if all.iter().all(|s| *s == Standing::Unknown) {
                        Standing::Unknown
                    } else {
                        Standing::Failed
                    };
                }
                return Standing::Passed(passing.iter().sum::<Duration>() / passing.len() as u32);
            }
            return match self.choose(&n, &SelectCtx::default(), false, depth) {
                Some(choice) => self.standing(&choice.member, depth + 1),
                None => Standing::Unknown,
            };
        }
        match self.test_slot(name) {
            Some((policy, test)) => match self.auto.tests.outcome(policy, test.key) {
                Some(Ok(score)) => Standing::Passed(score),
                Some(Err(())) => Standing::Failed,
                None => Standing::Unknown,
            },
            None => Standing::Failed,
        }
    }

    /// Where `name`'s test results are kept — under the policy, `DIRECT` for
    /// the built-in and its desktop stand-ins, and its definition's key —
    /// when it can be tested at all. Nothing is built or cloned: a dial reads
    /// every member's result through this (M3c design 6.5).
    fn test_slot<'a>(&'a self, name: &'a str) -> Option<(&'a str, &'a TestSpec)> {
        let policy = match self.entries.get(name) {
            Some(Entry::Alias(Terminal::Direct) | Entry::Outbound { .. }) => name,
            Some(_) => return None,
            None => match PolicyRef::parse(name) {
                PolicyRef::Builtin(b) if RejectKind::from_builtin(b).is_none() => "DIRECT",
                _ => return None,
            },
        };
        let test = self.tests.get(policy)?;
        test.mode.as_ref()?;
        Some((policy, test))
    }

    /// How to test `name` now (M3 design 6.1): through its outbound, at its
    /// test URL or its own way (phase 2 M4 design 6.7). `None` for what never
    /// passes — a REJECT, a protocol not implemented, a test URL that does
    /// not parse — and for a group.
    pub fn test_case(&self, name: &str) -> Option<TestCase> {
        let (policy, test) = self.test_slot(name)?;
        let outbound = match self.entries.get(policy) {
            Some(Entry::Outbound { outbound, .. }) => outbound.clone(),
            // DIRECT — on the desktop also the iOS-only built-ins that stand
            // in for it — and a `direct` alias without options of its own
            _ => self.direct(),
        };
        Some(TestCase {
            mode: test.mode.clone()?,
            timeout: test.timeout,
            key: test.key,
            roots: self.roots.clone(),
            policy: policy.to_string(),
            outbound,
        })
    }

    /// The last test result of `name` that still counts.
    pub fn test_result(&self, name: &str) -> Option<TestResult> {
        let (policy, test) = self.test_slot(name)?;
        self.auto.tests.result(policy, test.key)
    }

    /// The members of `group` that pass their tests now; of a `smart` group,
    /// those that are healthy (M3c design 5.4).
    pub fn available(&self, group: &str) -> Vec<String> {
        let Some(Entry::Group { spec, members, .. }) = self.entries.get(group) else {
            return Vec::new();
        };
        if spec.kind == GroupKind::Smart {
            let now = Instant::now();
            return members
                .iter()
                .filter(|m| matches!(self.smart_health(m, now), Health::Healthy(_)))
                .cloned()
                .collect();
        }
        members
            .iter()
            .filter(|m| self.standing(m, 1).passes(&spec.test).is_some())
            .cloned()
            .collect()
    }

    /// How long a round of tests of `group` may take: its tests run
    /// `MAX_CONCURRENT_TESTS` at a time, each within its own timeout; a big
    /// `smart` group's round tests a sample.
    pub fn round_timeout(&self, group: &str) -> Duration {
        let policies = self.sample_of(group).unwrap_or_else(|| {
            let mut groups = Vec::new();
            let mut policies = Vec::new();
            self.gather(group, 0, &mut groups, &mut policies);
            policies
        });
        let timeouts: Vec<Duration> = policies
            .iter()
            .filter_map(|p| self.test_slot(p))
            .map(|(_, test)| test.timeout)
            .collect();
        let longest = timeouts.iter().max().copied().unwrap_or_default();
        // `test-timeout` takes any number of seconds
        longest.saturating_mul(timeouts.len().div_ceil(MAX_CONCURRENT_TESTS) as u32)
    }

    /// Tests every member of `group` now — the members of the groups in it
    /// too — and records the round for each of those groups; the members of
    /// `group` that pass (M3 design 6.3, 6.6). Every test runs on its own
    /// task (`TestBook::test`).
    pub async fn test_group(&self, group: &str) -> Vec<String> {
        let mut groups = Vec::new();
        let mut policies = Vec::new();
        self.gather(group, 0, &mut groups, &mut policies);
        self.round(group, groups, policies).await
    }

    /// The round a dial asked for: `test_group`, but of a `smart` group
    /// with more than `ROUND_SAMPLE` members only a sample (M3c design 8.1).
    pub async fn test_round(&self, group: &str) -> Vec<String> {
        match self.sample_of(group) {
            Some(policies) => self.round(group, vec![group.to_string()], policies).await,
            None => self.test_group(group).await,
        }
    }

    /// The members a regular round of `group` tests when it is a `smart`
    /// group with more than `ROUND_SAMPLE` members a round can test.
    fn sample_of(&self, group: &str) -> Option<Vec<String>> {
        let Some(Entry::Group { spec, members, .. }) = self.entries.get(group) else {
            return None;
        };
        if spec.kind != GroupKind::Smart {
            return None;
        }
        // a member no round can test (a protocol rurge does not implement, a
        // test URL that does not parse) takes no place in the sample
        let testable: Vec<String> = members
            .iter()
            .filter(|m| self.test_slot(m).is_some())
            .cloned()
            .collect();
        if testable.len() <= ROUND_SAMPLE {
            return None;
        }
        let used = self.auto.smart.most_used(group, &testable, Instant::now());
        Some(sample(&testable, &used, |m| self.tested_at(m)))
    }

    /// When `name` was last tested, for what it is now.
    fn tested_at(&self, name: &str) -> Option<Instant> {
        let (policy, test) = self.test_slot(name)?;
        self.auto.tests.result(policy, test.key).map(|r| r.at)
    }

    /// Tests `policies` and records the round for `groups`; the members of
    /// `group` that pass. A round that is under way when the network changes
    /// is recorded for none of the groups that change asked to test again
    /// (`AutoGroups::round_ended`).
    async fn round(
        &self,
        group: &str,
        mut groups: Vec<String>,
        policies: Vec<String>,
    ) -> Vec<String> {
        if groups.is_empty() {
            // a reload took the group away after the round was asked for:
            // the request still ends, or it would stand in the way of the
            // next one for a group of that name
            groups.push(group.to_string());
        }
        // the network the round begins on
        let began = self.auto.epoch();
        let tests: Vec<_> = policies
            .iter()
            .filter_map(|p| self.test_case(p))
            .map(|case| {
                let book = self.auto.tests.clone();
                tokio::spawn(async move { book.test(case).await })
            })
            .collect();
        for test in tests {
            let _ = test.await;
        }
        self.auto.round_ended(&groups, began);
        self.available(group)
    }

    /// The groups a round of `group` covers and the policies it tests.
    fn gather(
        &self,
        group: &str,
        depth: usize,
        groups: &mut Vec<String>,
        policies: &mut Vec<String>,
    ) {
        if depth > MAX_DEPTH || groups.iter().any(|g| g == group) {
            return;
        }
        let Some(Entry::Group { members, cycle, .. }) = self.entries.get(group) else {
            return;
        };
        groups.push(group.to_string());
        if cycle.is_some() {
            return;
        }
        for m in members {
            if let Some(Entry::Group { .. }) = self.entries.get(m.as_str()) {
                self.gather(m, depth + 1, groups, policies);
            } else if !policies.contains(m) {
                policies.push(m.clone());
            }
        }
    }

    pub fn resolve(&self, policy: &PolicyRef) -> Resolution {
        self.resolve_with(policy, &SelectCtx::default())
    }

    /// `resolve`, for a dial that knows its target: `load-balance` with
    /// `persistent=true` picks by the host (M3 design 6.4).
    pub fn resolve_with(&self, policy: &PolicyRef, ctx: &SelectCtx) -> Resolution {
        let mut chain = Vec::new();
        match policy {
            PolicyRef::Builtin(b) => self.builtin(*b, &mut chain),
            PolicyRef::Device(name) => self.device(name, &mut chain),
            PolicyRef::Named(name) => self.named(name, &mut chain, 0, self.empty_group, ctx, true),
        }
    }

    /// `name` as the `underlying-proxy` of another policy. A relay is set so
    /// that traffic does not leave directly: a group without members refuses
    /// here, whatever `EmptyGroup` says for a group dialled for itself.
    pub fn resolve_relay(&self, name: &str) -> Resolution {
        self.named(
            name,
            &mut Vec::new(),
            0,
            EmptyGroup::Reject,
            &SelectCtx::default(),
            true,
        )
    }

    /// Where `name` as an `underlying-proxy` leads now, as the control plane
    /// sees it: nothing changes for asking (no test is started, `url-test`
    /// does not move). A tunnel over it watches this to follow a change of
    /// the effective policy.
    pub fn relay_now(&self, name: &str) -> Resolution {
        self.named(
            name,
            &mut Vec::new(),
            0,
            EmptyGroup::Reject,
            &SelectCtx::default(),
            false,
        )
    }

    /// A member of a `smart` group on its own: what a dial tries after the
    /// member the group picked did not connect (M3c design §7). Its chain is
    /// the member alone.
    pub fn resolve_member(&self, member: &str) -> Resolution {
        self.named(
            member,
            &mut Vec::new(),
            0,
            self.empty_group,
            &SelectCtx::default(),
            true,
        )
    }

    fn device(&self, name: &str, chain: &mut Vec<String>) -> Resolution {
        chain.push(format!("DEVICE:{name}"));
        self.rejected(chain, Some(Note::Unsupported("DEVICE".to_string())))
    }

    fn builtin(&self, b: Builtin, chain: &mut Vec<String>) -> Resolution {
        chain.push(b.name().to_string());
        if b == Builtin::Direct {
            return self.done(chain, self.direct(), TerminalKind::Direct, None);
        }
        if let Some(kind) = RejectKind::from_builtin(b) {
            return self.done(chain, self.reject(kind), TerminalKind::Reject, None);
        }
        // CELLULAR / CELLULAR-ONLY / HYBRID / NO-HYBRID: iOS-only, DIRECT on desktop (W0009 at load).
        chain.push("DIRECT".to_string());
        self.done(chain, self.direct(), TerminalKind::Direct, None)
    }

    /// `live`: a dial, as for `choose`.
    fn named(
        &self,
        name: &str,
        chain: &mut Vec<String>,
        depth: usize,
        empty: EmptyGroup,
        ctx: &SelectCtx,
        live: bool,
    ) -> Resolution {
        chain.push(name.to_string());
        if depth > MAX_DEPTH {
            tracing::error!(
                policy = name,
                "policy chain deeper than {MAX_DEPTH}; treating as REJECT"
            );
            return self.rejected(chain, None);
        }
        match self.entries.get(name) {
            None => {
                tracing::error!(
                    policy = name,
                    "policy not found in registry; treating as REJECT"
                );
                self.rejected(chain, None)
            }
            Some(Entry::Alias(Terminal::Direct)) => {
                chain.push("DIRECT".to_string());
                self.done(chain, self.direct(), TerminalKind::Direct, None)
            }
            Some(Entry::Alias(Terminal::Reject(kind))) => {
                chain.push(kind.name().to_string());
                self.done(chain, self.reject(*kind), TerminalKind::Reject, None)
            }
            Some(Entry::Outbound {
                outbound,
                proxy: true,
                ..
            }) => self.done(chain, outbound.clone(), TerminalKind::Proxy, None),
            Some(Entry::Outbound {
                outbound,
                proxy: false,
                ..
            }) => {
                chain.push("DIRECT".to_string());
                self.done(chain, outbound.clone(), TerminalKind::Direct, None)
            }
            Some(Entry::Unsupported { kind, what }) => {
                chain.push(format!("!unsupported:{}", kind.keyword()));
                self.rejected(chain, Some(Note::Unsupported(what.clone())))
            }
            Some(Entry::Group {
                cycle: Some(cycle), ..
            }) => self.rejected(chain, Some(Note::GroupCycle(cycle.clone()))),
            Some(Entry::Group { .. }) => match self.choose(name, ctx, live, depth) {
                Some(choice) => {
                    let mut resolution = match PolicyRef::parse(&choice.member) {
                        PolicyRef::Builtin(b) => self.builtin(b, chain),
                        PolicyRef::Device(d) => self.device(&d, chain),
                        PolicyRef::Named(n) => self.named(&n, chain, depth + 1, empty, ctx, live),
                    };
                    if choice.pending {
                        resolution.pending = Some(name.to_string());
                    }
                    if let Some(retry) = choice.retry {
                        resolution.smart = Some(SmartPick {
                            group: name.to_string(),
                            member: choice.member,
                            retry,
                        });
                    }
                    resolution
                }
                None => self.empty(chain, empty),
            },
        }
    }

    /// A group without members: DIRECT stands in, or REJECT (M3-D3).
    fn empty(&self, chain: &mut Vec<String>, empty: EmptyGroup) -> Resolution {
        match empty {
            EmptyGroup::Direct => {
                chain.push("DIRECT".to_string());
                let note = Note::EmptyGroup { substituted: true };
                self.done(chain, self.direct(), TerminalKind::Direct, Some(note))
            }
            EmptyGroup::Reject => {
                self.rejected(chain, Some(Note::EmptyGroup { substituted: false }))
            }
        }
    }

    fn rejected(&self, chain: &mut Vec<String>, note: Option<Note>) -> Resolution {
        chain.push(RejectKind::Reject.name().to_string());
        self.done(
            chain,
            self.reject(RejectKind::Reject),
            TerminalKind::Reject,
            note,
        )
    }

    fn done(
        &self,
        chain: &mut Vec<String>,
        outbound: OutboundRef,
        terminal: TerminalKind,
        note: Option<Note>,
    ) -> Resolution {
        Resolution {
            chain: std::mem::take(chain),
            outbound,
            terminal,
            note,
            pending: None,
            smart: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::{Snapshots, assemble};
    use crate::selections::GroupSelections;
    use crate::subscription;
    use crate::testing::FakeFactory;
    use rurge_config::HostName;
    use rurge_config::config::{LoadOptions, from_text};
    use rurge_config::{NetKind, Primary, Remote, RemoteSource, WifiLink};
    use rurge_net::connector::{ConnectOpts, Target};
    use std::future::Future;
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::task::Poll;
    use std::time::SystemTime;
    use url::Url;

    const PROFILE: &str = "[General]\nloglevel = notify\n[Proxy]\n\
HK = tailscale, section-name=ts\n\
D = direct\nCorp = direct, interface=eth9\nBlock = reject-tinygif\n\
EntryA = socks5, a.example, 1080\nEntryB = socks5, b.example, 1080\n\
Exit = http, exit.example, 8080, underlying-proxy=Hop\n\
Mid = socks5, m.example, 1080, underlying-proxy=EntryA\n\
Deep = http, d.example, 80, underlying-proxy=Mid\n\
[Proxy Group]\nAuto = url-test, HK, D\nPick = select, HK, D, DIRECT\nOuter = select, Pick, Auto\n\
Emptyish = select, Block\nHop = select, EntryA, EntryB\n[Rule]\nFINAL,Pick\n";

    struct Built {
        registry: Arc<PolicyRegistry>,
        factory: FakeFactory,
        table: Arc<SelectionTable>,
    }

    fn built(selections: GroupSelections) -> Built {
        let loaded = from_text(PROFILE, Path::new("t.conf"), &LoadOptions::for_tests());
        assert!(
            !loaded.diagnostics.has_errors(),
            "{:?}",
            loaded
                .diagnostics
                .iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
        );
        let factory = FakeFactory::new();
        let cell = RegistryCell::new();
        let table = Arc::new(SelectionTable::new(selections));
        let registry = Arc::new(
            PolicyRegistry::build(
                &loaded.config,
                &assemble(&loaded.config, &Snapshots::new()),
                &factory,
                &cell,
                table.clone(),
                None,
                EmptyGroup::Direct,
                &crate::testing::auto_groups(),
            )
            .expect("builds"),
        );
        cell.store(registry.clone());
        Built {
            registry,
            factory,
            table,
        }
    }

    fn chain(r: &Resolution) -> Vec<&str> {
        r.chain.iter().map(String::as_str).collect()
    }

    #[test]
    fn builtins_and_aliases() {
        let reg = built(GroupSelections::new()).registry;
        let d = reg.resolve(&PolicyRef::Builtin(Builtin::Direct));
        assert_eq!(
            (chain(&d), d.outbound.name(), d.terminal, d.note.clone()),
            (vec!["DIRECT"], "DIRECT", TerminalKind::Direct, None)
        );
        let r = reg.resolve(&PolicyRef::Builtin(Builtin::RejectTinyGif));
        assert_eq!(
            (chain(&r), r.outbound.name(), r.terminal),
            (
                vec!["REJECT-TINYGIF"],
                "REJECT-TINYGIF",
                TerminalKind::Reject
            )
        );
        let cell = reg.resolve(&PolicyRef::Builtin(Builtin::Cellular));
        assert_eq!(
            (chain(&cell), cell.outbound.name()),
            (vec!["CELLULAR", "DIRECT"], "DIRECT")
        );
        // a plain alias shares the built-in DIRECT …
        let alias = reg.resolve(&PolicyRef::parse("D"));
        assert_eq!(chain(&alias), vec!["D", "DIRECT"]);
        assert!(Arc::ptr_eq(&alias.outbound, &reg.direct()));
        // … an alias with socket options owns its outbound
        let corp = reg.resolve(&PolicyRef::parse("Corp"));
        assert_eq!(
            (chain(&corp), corp.outbound.name(), corp.terminal),
            (vec!["Corp", "DIRECT"], "DIRECT", TerminalKind::Direct)
        );
        assert!(!Arc::ptr_eq(&corp.outbound, &reg.direct()));
        let block = reg.resolve(&PolicyRef::parse("Block"));
        assert_eq!(
            (chain(&block), block.outbound.name(), block.terminal),
            (
                vec!["Block", "REJECT-TINYGIF"],
                "REJECT-TINYGIF",
                TerminalKind::Reject
            )
        );
        assert_eq!(
            reg.names(),
            vec![
                "HK", "D", "Corp", "Block", "EntryA", "EntryB", "Exit", "Mid", "Deep", "Auto",
                "Pick", "Outer", "Emptyish", "Hop"
            ]
        );
        assert!(reg.contains("HK") && !reg.contains("Nope"));
    }

    /// Each of the four iOS-only built-ins goes DIRECT, naming itself in the
    /// chain, and carries no note: the load has warned of it already.
    #[test]
    fn every_ios_only_built_in_goes_direct() {
        let reg = built(GroupSelections::new()).registry;
        for name in ["CELLULAR", "CELLULAR-ONLY", "HYBRID", "NO-HYBRID"] {
            let resolved = reg.resolve(&PolicyRef::parse(name));
            assert_eq!(chain(&resolved), vec![name, "DIRECT"], "{name}");
            assert_eq!(
                (resolved.outbound.name(), resolved.terminal, resolved.note),
                ("DIRECT", TerminalKind::Direct, None),
                "{name}"
            );
        }
    }

    /// A `[Proxy]` line can name a built-in policy by one of the five type
    /// keywords, and what it is called then is that policy; a `direct` alias
    /// takes the common parameters, and carries them.
    #[test]
    fn every_built_in_policy_can_be_written_as_an_alias() {
        let registry = generation(
            "[Proxy]\nOn = direct\nOff = reject\nHold = reject-drop\nNever = reject-no-drop\n\
Pixel = reject-tinygif\nCorp-VPN = direct, interface = utun0\n[Rule]\nFINAL,DIRECT\n",
            &FakeFactory::new(),
            None,
        );
        for (alias, built_in, terminal) in [
            ("On", "DIRECT", TerminalKind::Direct),
            ("Off", "REJECT", TerminalKind::Reject),
            ("Hold", "REJECT-DROP", TerminalKind::Reject),
            ("Never", "REJECT-NO-DROP", TerminalKind::Reject),
            ("Pixel", "REJECT-TINYGIF", TerminalKind::Reject),
            ("Corp-VPN", "DIRECT", TerminalKind::Direct),
        ] {
            let resolved = registry.resolve(&PolicyRef::parse(alias));
            assert_eq!(chain(&resolved), vec![alias, built_in], "{alias}");
            assert_eq!(
                (resolved.outbound.name(), resolved.terminal),
                (built_in, terminal),
                "{alias}"
            );
        }
        // the plain alias is the built-in itself, the one with a parameter is
        // a DIRECT of its own
        assert!(Arc::ptr_eq(
            &outbound_of(&registry, "On"),
            &registry.direct()
        ));
        assert!(!Arc::ptr_eq(
            &outbound_of(&registry, "Corp-VPN"),
            &registry.direct()
        ));
    }

    #[test]
    fn a_proxy_policy_resolves_to_its_own_outbound() {
        let reg = built(GroupSelections::new()).registry;
        let a = reg.resolve(&PolicyRef::parse("EntryA"));
        assert_eq!(
            (chain(&a), a.outbound.name(), a.terminal, a.note.clone()),
            (vec!["EntryA"], "EntryA", TerminalKind::Proxy, None)
        );
        let hop = reg.resolve(&PolicyRef::parse("Hop"));
        assert_eq!(
            (chain(&hop), hop.terminal),
            (vec!["Hop", "EntryA"], TerminalKind::Proxy)
        );
    }

    #[test]
    fn unsupported_protocols_and_devices_reject_with_a_note() {
        let reg = built(GroupSelections::new()).registry;
        let hk = reg.resolve(&PolicyRef::parse("HK"));
        assert_eq!(chain(&hk), vec!["HK", "!unsupported:tailscale", "REJECT"]);
        assert_eq!(
            (hk.outbound.name(), hk.terminal, hk.note.clone()),
            (
                "REJECT",
                TerminalKind::Reject,
                Some(Note::Unsupported("tailscale".into()))
            )
        );
        let dev = reg.resolve(&PolicyRef::parse("DEVICE:Living Room"));
        assert_eq!(chain(&dev), vec!["DEVICE:Living Room", "REJECT"]);
        assert_eq!(dev.note, Some(Note::Unsupported("DEVICE".into())));
        let missing = reg.resolve(&PolicyRef::Named("Nope".to_string()));
        assert_eq!(
            (chain(&missing), missing.note.clone()),
            (vec!["Nope", "REJECT"], None)
        );
        // a group falling through to an unsupported member keeps the whole
        // chain, whichever kind of group it is
        assert_eq!(
            chain(&reg.resolve(&PolicyRef::parse("Pick"))),
            vec!["Pick", "HK", "!unsupported:tailscale", "REJECT"]
        );
        assert_eq!(
            chain(&reg.resolve(&PolicyRef::parse("Auto"))),
            vec!["Auto", "HK", "!unsupported:tailscale", "REJECT"]
        );
    }

    #[test]
    fn a_line_that_asks_for_what_is_not_implemented_says_why_it_rejects() {
        let text = "[Proxy]\nOld = vmess, a.test, 443, username=0233d11c-15a4-47d3-ade3-48ffca0ce119\n\
SS = ss, 1.2.3.4, 8388, encrypt-method=aes-128-gcm, password=x\n\
Stream = ss, 1.2.3.4, 8388, encrypt-method=rc4-md5, password=x\n\
Gone = ss, 1.2.3.4, 8388, encrypt-method=bf-cfb, password=x\n\
Snell1 = snell, 1.2.3.4, 443, psk=x\n\
Snell6 = snell, 1.2.3.4, 443, psk=x, version=6\n[Rule]\nFINAL,DIRECT\n";
        let registry = generation(text, &FakeFactory::new(), None);
        // a `vmess` line without `vmess-aead=true` is a proxy all the same:
        // it gets the AEAD handshake
        let old = registry.resolve(&PolicyRef::parse("Old"));
        assert_eq!(
            (old.terminal, old.note.clone()),
            (TerminalKind::Proxy, None)
        );
        assert_eq!(chain(&old), ["Old"]);
        // an `ss` is a proxy with an AEAD method and with a stream cipher
        // alike; only a cipher Surge no longer lists is not supported
        for name in ["SS", "Stream"] {
            let ss = registry.resolve(&PolicyRef::parse(name));
            assert_eq!(
                (ss.terminal, ss.note.clone()),
                (TerminalKind::Proxy, None),
                "{name}"
            );
            assert_eq!(chain(&ss), [name]);
        }
        let gone = registry.resolve(&PolicyRef::parse("Gone"));
        assert_eq!(gone.terminal, TerminalKind::Reject);
        assert_eq!(chain(&gone), ["Gone", "!unsupported:ss", "REJECT"]);
        assert_eq!(
            gone.note.clone().unwrap().to_string(),
            "policy protocol not implemented: ss (bf-cfb)"
        );
        // a `snell` line without `version` is version 1, a proxy like the
        // other versions rurge speaks; version 6 is not one of them
        let snell = registry.resolve(&PolicyRef::parse("Snell1"));
        assert_eq!(
            (snell.terminal, snell.note.clone()),
            (TerminalKind::Proxy, None)
        );
        assert_eq!(chain(&snell), ["Snell1"]);
        let snell = registry.resolve(&PolicyRef::parse("Snell6"));
        assert_eq!(snell.terminal, TerminalKind::Reject);
        assert_eq!(chain(&snell), ["Snell6", "!unsupported:snell", "REJECT"]);
        assert_eq!(
            snell.note.clone().unwrap().to_string(),
            "policy protocol not implemented: snell v6"
        );
    }

    /// An `external` policy that a downloaded text defines is never started:
    /// it rejects, and the session log says it is the downloaded text and not
    /// a missing protocol.
    #[test]
    fn an_external_policy_from_downloaded_text_rejects_and_says_why() {
        struct Downloaded;
        impl RemoteSource for Downloaded {
            fn get(&self, _: &Url) -> Remote {
                Remote::Text {
                    text: "[Proxy]\nExt = external, exec=/bin/true, local-port=1080\n".to_string(),
                    path: PathBuf::from("/cache/1.conf"),
                    fetched_at: SystemTime::UNIX_EPOCH,
                }
            }
        }
        let mut opts = LoadOptions::for_tests();
        opts.remote = Some(Arc::new(Downloaded));
        let loaded = from_text(
            "[Proxy]\n#!include https://example.com/p.conf\nHere = socks5, here.example, 1080\n[Rule]\nFINAL,DIRECT\n",
            Path::new("t.conf"),
            &opts,
        );
        assert!(
            !loaded.diagnostics.has_errors(),
            "{:?}",
            loaded
                .diagnostics
                .iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
        );
        let registry = PolicyRegistry::build(
            &loaded.config,
            &assemble(&loaded.config, &Snapshots::new()),
            &FakeFactory::new(),
            &RegistryCell::new(),
            Arc::new(SelectionTable::new(GroupSelections::new())),
            None,
            EmptyGroup::Direct,
            &crate::testing::auto_groups(),
        )
        .expect("builds");
        let ext = registry.resolve(&PolicyRef::parse("Ext"));
        assert_eq!(ext.terminal, TerminalKind::Reject);
        assert_eq!(chain(&ext), ["Ext", "!unsupported:external", "REJECT"]);
        assert_eq!(
            ext.note.clone().unwrap().to_string(),
            "policy protocol not implemented: external (downloaded text)"
        );
        let here = registry.resolve(&PolicyRef::parse("Here"));
        assert_eq!(
            (here.terminal, here.note.clone()),
            (TerminalKind::Proxy, None)
        );
    }

    #[test]
    fn groups_read_the_live_table() {
        let mut saved = GroupSelections::new();
        saved.set("Pick", "DIRECT");
        saved.set("Outer", "Pick");
        saved.set("Auto", "D"); // ignored: not a select group
        saved.set("Emptyish", "Gone"); // not a member any more
        let b = built(saved);
        let reg = &b.registry;
        let picked = reg.resolve(&PolicyRef::parse("Pick"));
        assert_eq!(chain(&picked), vec!["Pick", "DIRECT"]);
        assert_eq!(picked.outbound.name(), "DIRECT");
        assert_eq!(
            chain(&reg.resolve(&PolicyRef::parse("Outer"))),
            vec!["Outer", "Pick", "DIRECT"]
        );
        assert_eq!(chain(&reg.resolve(&PolicyRef::parse("Auto")))[1], "HK");
        let emptyish = reg.resolve(&PolicyRef::parse("Emptyish"));
        assert_eq!(
            (chain(&emptyish), emptyish.note.clone()),
            (vec!["Emptyish", "Block", "REJECT-TINYGIF"], None)
        );
        assert_eq!(reg.current_member("Pick").as_deref(), Some("DIRECT"));
        assert_eq!(reg.current_member("Emptyish").as_deref(), Some("Block"));
        assert_eq!(reg.current_member("Auto").as_deref(), Some("HK"));
        assert_eq!(reg.current_member("D"), None, "not a group");
        // no rebuild: the very next resolve sees the change
        b.table.set("Pick", "D");
        assert_eq!(
            chain(&reg.resolve(&PolicyRef::parse("Pick"))),
            vec!["Pick", "D", "DIRECT"]
        );
        assert_eq!(reg.current_member("Pick").as_deref(), Some("D"));
    }

    /// M1 design §8: switch the selection between two dials and the entry
    /// node of the chain follows.
    #[tokio::test]
    async fn the_entry_of_a_chain_follows_the_group_selection() {
        let b = built(GroupSelections::new());
        let exit = b.registry.resolve(&PolicyRef::parse("Exit"));
        assert_eq!(
            (chain(&exit), exit.terminal),
            (vec!["Exit"], TerminalKind::Proxy)
        );
        let target = Target::new(HostName::parse("site.example"), 443);
        exit.outbound
            .connect_tcp(&target, &ConnectOpts::default())
            .await
            .unwrap();
        b.table.set("Hop", "EntryB");
        exit.outbound
            .connect_tcp(&target, &ConnectOpts::default())
            .await
            .unwrap();
        assert_eq!(
            b.factory.connector.seen(),
            [
                "Exit -> site.example:443",
                // the exit's server is reached through the entry, by name
                "EntryA -> exit.example:8080",
                "dial a.example:1080",
                "Exit -> site.example:443",
                "EntryB -> exit.example:8080",
                "dial b.example:1080",
            ]
        );
    }

    /// Three hops: each one dials the hop below it, and only the bottom hop
    /// reaches a real socket — with its own server as the target.
    #[tokio::test]
    async fn a_three_hop_chain_hands_each_server_to_the_hop_below() {
        let b = built(GroupSelections::new());
        let deep = b.registry.resolve(&PolicyRef::parse("Deep"));
        assert_eq!(
            (chain(&deep), deep.terminal),
            (vec!["Deep"], TerminalKind::Proxy)
        );
        deep.outbound
            .connect_tcp(
                &Target::new(HostName::parse("site.example"), 443),
                &ConnectOpts::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            b.factory.connector.seen(),
            [
                "Deep -> site.example:443",
                "Mid -> d.example:80",
                "EntryA -> m.example:1080",
                "dial a.example:1080",
            ]
        );
    }

    #[test]
    fn a_policy_that_cannot_be_built_fails_the_whole_registry() {
        let loaded = from_text(PROFILE, Path::new("t.conf"), &LoadOptions::for_tests());
        let factory = FakeFactory {
            broken: Some("EntryB"),
            ..FakeFactory::new()
        };
        let e = PolicyRegistry::build(
            &loaded.config,
            &assemble(&loaded.config, &Snapshots::new()),
            &factory,
            &RegistryCell::new(),
            Arc::new(SelectionTable::default()),
            None,
            EmptyGroup::Direct,
            &crate::testing::auto_groups(),
        )
        .err()
        .expect("EntryB does not build");
        assert_eq!(e.message, "policy `EntryB`: boom");
    }

    fn generation(
        text: &str,
        factory: &FakeFactory,
        previous: Option<&PolicyRegistry>,
    ) -> PolicyRegistry {
        let loaded = from_text(text, Path::new("t.conf"), &LoadOptions::for_tests());
        assert!(
            !loaded.diagnostics.has_errors(),
            "{:?}",
            loaded
                .diagnostics
                .iter()
                .map(|d| d.to_string())
                .collect::<Vec<_>>()
        );
        PolicyRegistry::build(
            &loaded.config,
            &assemble(&loaded.config, &Snapshots::new()),
            factory,
            &RegistryCell::new(),
            Arc::new(SelectionTable::new(GroupSelections::new())),
            previous,
            EmptyGroup::Direct,
            &crate::testing::auto_groups(),
        )
        .expect("builds")
    }

    fn outbound_of(registry: &PolicyRegistry, name: &str) -> OutboundRef {
        registry.resolve(&PolicyRef::parse(name)).outbound
    }

    const REUSE: &str = "[Proxy]\nA = socks5, a.example, 1080, username=u, password=p\n\
B = https, b.example, 443, client-cert=cert1\nCorp = direct, interface=eth9\n\
[Keystore]\ncert1 = type=p12, base64=QUJD, password=x\n[Rule]\nFINAL,DIRECT\n";

    #[test]
    fn an_untouched_policy_keeps_its_outbound_across_a_reload() {
        let factory = FakeFactory::new();
        let first = generation(REUSE, &factory, None);
        // an unrelated line is added above: every span moves, nothing else does
        let moved = REUSE.replace("[Proxy]\n", "[Proxy]\nNew = http, n.example, 80\n");
        let second = generation(&moved, &factory, Some(&first));
        // the built-in DIRECT too: a UDP association's new flows keep its
        // carrier, and the carrier its source port
        for name in ["A", "B", "Corp", "DIRECT"] {
            assert!(
                Arc::ptr_eq(&outbound_of(&first, name), &outbound_of(&second, name)),
                "{name} was rebuilt"
            );
        }
        // without a previous generation everything is new
        let alone = generation(&moved, &factory, None);
        assert!(!Arc::ptr_eq(
            &outbound_of(&first, "A"),
            &outbound_of(&alone, "A")
        ));
    }

    #[test]
    fn a_changed_parameter_keystore_item_or_environment_rebuilds() {
        let factory = FakeFactory::new();
        let first = generation(REUSE, &factory, None);
        // A's own parameter
        let second = generation(
            &REUSE.replace("password=p", "password=q"),
            &factory,
            Some(&first),
        );
        assert!(!Arc::ptr_eq(
            &outbound_of(&first, "A"),
            &outbound_of(&second, "A")
        ));
        assert!(Arc::ptr_eq(
            &outbound_of(&first, "B"),
            &outbound_of(&second, "B")
        ));
        // the content of the keystore item B refers to
        let second = generation(
            &REUSE.replace("base64=QUJD", "base64=QUJE"),
            &factory,
            Some(&first),
        );
        assert!(!Arc::ptr_eq(
            &outbound_of(&first, "B"),
            &outbound_of(&second, "B")
        ));
        assert!(Arc::ptr_eq(
            &outbound_of(&first, "A"),
            &outbound_of(&second, "A")
        ));
        // what the factory captured by value
        let other = FakeFactory {
            environment: "other",
            ..FakeFactory::new()
        };
        let second = generation(REUSE, &other, Some(&first));
        for name in ["A", "B", "Corp", "DIRECT"] {
            assert!(
                !Arc::ptr_eq(&outbound_of(&first, name), &outbound_of(&second, name)),
                "{name} survived a change of environment"
            );
        }
    }

    /// A new key under the same keystore name rebuilds the `ssh` policy:
    /// the old session would go on logging in with the old key.
    #[test]
    fn a_changed_ssh_private_key_rebuilds_the_policy() {
        let text = "[Proxy]\nS = ssh, s.example, 22, username=u, private-key=key1\n\
[Keystore]\nkey1 = type=openssh-private-key, base64=QUJD\n[Rule]\nFINAL,DIRECT\n";
        let factory = FakeFactory::new();
        let first = generation(text, &factory, None);
        let same = generation(text, &factory, Some(&first));
        assert!(Arc::ptr_eq(
            &outbound_of(&first, "S"),
            &outbound_of(&same, "S")
        ));
        let changed = generation(
            &text.replace("base64=QUJD", "base64=QUJE"),
            &factory,
            Some(&first),
        );
        assert!(!Arc::ptr_eq(
            &outbound_of(&first, "S"),
            &outbound_of(&changed, "S")
        ));
    }

    const SUBSCRIBED: &str = "[Proxy]\nRelay = http, r.example, 80\nA = http, a.example, 80\n\
[Proxy Group]\nSub = select, A, policy-path=https://sub.example/nodes, underlying-proxy=Relay, hidden=true\n\
Plain = select, DIRECT, policy-path=https://sub.example/nodes\n[Rule]\nFINAL,Sub\n";

    /// One generation of `SUBSCRIBED`, the subscription serving `nodes`,
    /// built on `previous` into `cell`.
    fn subscribed(
        nodes: &str,
        factory: &FakeFactory,
        cell: &Arc<RegistryCell>,
        previous: Option<&PolicyRegistry>,
    ) -> PolicyRegistry {
        let loaded = from_text(SUBSCRIBED, Path::new("t.conf"), &LoadOptions::for_tests());
        assert!(!loaded.diagnostics.has_errors());
        let cfg = loaded.config;
        let path = cfg.group_specs[0].import.policy_path.clone().unwrap();
        let snapshots = Snapshots::from([(path, Arc::new(subscription::parse(nodes)))]);
        PolicyRegistry::build(
            &cfg,
            &assemble(&cfg, &snapshots),
            factory,
            cell,
            Arc::new(SelectionTable::default()),
            previous,
            EmptyGroup::Direct,
            &crate::testing::auto_groups(),
        )
        .expect("builds")
    }

    #[test]
    fn imported_and_derived_policies_are_entries_of_their_own() {
        let factory = FakeFactory::new();
        let reg = subscribed(
            "N1 = http, n1.example, 80\nN2 = socks5, n2.example, 1080",
            &factory,
            &RegistryCell::new(),
            None,
        );
        assert_eq!(
            reg.policy_names(),
            [
                "Relay",
                "A",
                "N1",
                "N2",
                "A (via Relay)",
                "N1 (via Relay)",
                "N2 (via Relay)"
            ]
        );
        assert_eq!(reg.group_names(), ["Sub", "Plain"]);
        let sub = reg.group("Sub").unwrap();
        assert_eq!(
            (sub.kind, sub.hidden, sub.members),
            (
                GroupKind::Select,
                true,
                &[
                    "A (via Relay)".to_string(),
                    "N1 (via Relay)".to_string(),
                    "N2 (via Relay)".to_string()
                ][..]
            )
        );
        assert_eq!(
            reg.members("Plain"),
            Some(&["DIRECT".to_string(), "N1".to_string(), "N2".to_string()][..])
        );
        let n2 = reg.line("N2").unwrap();
        assert_eq!(
            (n2.is_group, n2.keyword, n2.definition.as_str()),
            (false, "socks5", "socks5, n2.example, 1080")
        );
        assert_eq!(
            reg.line("N1 (via Relay)").unwrap().definition,
            "http, n1.example, 80, underlying-proxy=Relay"
        );
        assert!(reg.line("Sub").unwrap().is_group);
        assert_eq!(reg.line("DIRECT"), None);
        assert_eq!(
            reg.spec("N1 (via Relay)")
                .unwrap()
                .common
                .underlying_proxy
                .as_deref(),
            Some("Relay")
        );
        assert!(reg.spec("Sub").is_none());
    }

    /// A subscription update keeps every outbound whose line did not change,
    /// the derived ones included (M3 design 5.7).
    #[test]
    fn an_update_keeps_the_outbounds_of_lines_that_did_not_change() {
        let factory = FakeFactory::new();
        let cell = RegistryCell::new();
        let first = subscribed(
            "N1 = http, n1.example, 80\nN2 = http, n2.example, 80",
            &factory,
            &cell,
            None,
        );
        let second = subscribed(
            "N1 = http, n1.example, 80\nN2 = http, moved.example, 80\nN3 = http, n3.example, 80",
            &factory,
            &cell,
            Some(&first),
        );
        for same in ["N1", "N1 (via Relay)", "A", "A (via Relay)", "Relay"] {
            assert!(
                Arc::ptr_eq(&outbound_of(&first, same), &outbound_of(&second, same)),
                "{same} was rebuilt"
            );
        }
        for changed in ["N2", "N2 (via Relay)"] {
            assert!(!Arc::ptr_eq(
                &outbound_of(&first, changed),
                &outbound_of(&second, changed)
            ));
        }
        assert!(second.contains("N3 (via Relay)"));
    }

    #[tokio::test]
    async fn a_derived_policy_dials_through_the_group_relay() {
        let factory = FakeFactory::new();
        let cell = RegistryCell::new();
        let reg = Arc::new(subscribed(
            "N1 = http, n1.example, 80",
            &factory,
            &cell,
            None,
        ));
        cell.store(reg.clone());
        let n1 = reg.resolve(&PolicyRef::parse("Sub"));
        assert_eq!(
            (chain(&n1), n1.terminal),
            (vec!["Sub", "A (via Relay)"], TerminalKind::Proxy)
        );
        reg.resolve(&PolicyRef::parse("N1 (via Relay)"))
            .outbound
            .connect_tcp(
                &Target::new(HostName::parse("site.example"), 443),
                &ConnectOpts::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            factory.connector.seen(),
            [
                "N1 (via Relay) -> site.example:443",
                "Relay -> n1.example:80",
                "dial r.example:80",
            ]
        );
        cell.clear();
    }

    #[test]
    fn an_imported_policy_that_cannot_be_built_is_left_out() {
        let factory = FakeFactory {
            broken: Some("N2"),
            ..FakeFactory::new()
        };
        let reg = subscribed(
            "N1 = http, n1.example, 80\nN2 = http, n2.example, 80",
            &factory,
            &RegistryCell::new(),
            None,
        );
        assert!(!reg.contains("N2"));
        assert_eq!(
            reg.members("Plain"),
            Some(&["DIRECT".to_string(), "N1".to_string()][..])
        );
    }

    /// A derived `M (via R)` that cannot be built is left out just like an
    /// imported policy: the group keeps its other members.
    #[test]
    fn a_derived_policy_that_cannot_be_built_is_left_out_of_its_group() {
        let factory = FakeFactory {
            broken: Some("A (via Relay)"),
            ..FakeFactory::new()
        };
        let reg = subscribed(
            "N1 = http, n1.example, 80",
            &factory,
            &RegistryCell::new(),
            None,
        );
        assert!(!reg.contains("A (via Relay)"));
        assert_eq!(
            reg.members("Sub"),
            Some(&["N1 (via Relay)".to_string()][..])
        );
    }

    /// Keeps the message and the fields of every warning and error.
    struct Warnings(Arc<std::sync::Mutex<Vec<String>>>);

    impl tracing::Subscriber for Warnings {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            *metadata.level() <= tracing::Level::WARN
        }

        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            let mut line = WarningLine::default();
            event.record(&mut line);
            self.0
                .lock()
                .unwrap()
                .push(format!("{}{}", line.message, line.fields));
        }

        fn enter(&self, _: &tracing::span::Id) {}

        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[derive(Default)]
    struct WarningLine {
        message: String,
        fields: String,
    }

    impl tracing::field::Visit for WarningLine {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
            if field.name() == "message" {
                self.message = format!("{value:?}");
            } else {
                self.fields += &format!(" {}={value:?}", field.name());
            }
        }
    }

    /// `build`'s result, and what it warned about on the way.
    fn warned<T>(build: impl FnOnce() -> T) -> (T, Vec<String>) {
        let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
        let capturing = tracing::subscriber::set_default(Warnings(lines.clone()));
        // While one dispatcher alone is registered, tracing-core asks only
        // the thread that first reaches a call site whether it is wanted: a
        // site another test reaches first would stay shut on this thread
        // too. With a second one it asks every dispatcher.
        let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
        let built = build();
        drop(capturing);
        let lines = lines.lock().unwrap().clone();
        (built, lines)
    }

    /// What a subscription line holds besides its name: none of it may show
    /// in a warning (M3-D7).
    const LINE_VALUES: [&str; 6] = [
        "x.example",
        "y.example",
        "z.example",
        "s3cretX",
        "s3cretY",
        "8443",
    ];

    /// X cannot be built: Y, which is dialled through X, and Z, which is
    /// dialled through Y, would fail every dial (`via X: the policy no longer
    /// exists`). They are left out with X, whatever the order of the lines,
    /// and the group says so once. A policy relayed through one that was
    /// built stays, and so do the copies the other group derived on its own
    /// relay: their chain does not go through X.
    #[test]
    fn an_imported_policy_relayed_through_one_that_was_left_out_is_left_out_too() {
        let factory = FakeFactory {
            broken: Some("X"),
            ..FakeFactory::new()
        };
        let (reg, warnings) = warned(|| {
            subscribed(
                "Z = http, z.example, 8443, underlying-proxy=Y\n\
Y = http, y.example, 8443, password=s3cretY, underlying-proxy=X\n\
X = http, x.example, 8443, password=s3cretX\n\
Fine = http, f.example, 80\nOver = http, o.example, 80, underlying-proxy=Fine",
                &factory,
                &RegistryCell::new(),
                None,
            )
        });
        for gone in ["X", "Y", "Z"] {
            assert!(!reg.contains(gone), "{gone}");
            assert!(reg.line(gone).is_none(), "{gone}");
            assert!(reg.test_case(gone).is_none(), "{gone}");
        }
        assert_eq!(
            reg.members("Plain").unwrap(),
            strings(&["DIRECT", "Fine", "Over"])
        );
        assert_eq!(
            reg.members("Sub").unwrap(),
            strings(&[
                "A (via Relay)",
                "Z (via Relay)",
                "Y (via Relay)",
                "X (via Relay)",
                "Fine (via Relay)",
                "Over (via Relay)"
            ])
        );
        assert_eq!(
            reg.policy_names(),
            [
                "Relay",
                "A",
                "Fine",
                "Over",
                "A (via Relay)",
                "Z (via Relay)",
                "Y (via Relay)",
                "X (via Relay)",
                "Fine (via Relay)",
                "Over (via Relay)"
            ]
        );
        assert_eq!(
            warnings,
            [
                "policy cannot be built; it is left out policy=X",
                "members whose `underlying-proxy` leads to a policy that was left out are left out too group=Plain count=2 members=Z, Y",
            ]
        );
        for warning in &warnings {
            for value in LINE_VALUES {
                assert!(!warning.contains(value), "{warning}");
            }
        }
    }

    /// A subscription is somebody else's content and may hold thousands of
    /// lines behind one relay: the warning names the first twenty members
    /// it leaves out and counts them all.
    #[test]
    fn the_warning_names_twenty_members_at_most_and_counts_them_all() {
        let factory = FakeFactory {
            broken: Some("X"),
            ..FakeFactory::new()
        };
        let names: Vec<String> = (1..=25).map(|i| format!("N{i:02}")).collect();
        let mut nodes = String::from("X = http, x.example, 8443\n");
        for name in &names {
            nodes += &format!("{name} = http, n.example, 80, underlying-proxy=X\n");
        }
        let (reg, warnings) = warned(|| subscribed(&nodes, &factory, &RegistryCell::new(), None));
        assert_eq!(reg.members("Plain").unwrap(), strings(&["DIRECT"]));
        assert_eq!(
            warnings,
            [
                "policy cannot be built; it is left out policy=X".to_string(),
                format!(
                    "members whose `underlying-proxy` leads to a policy that was left out are left out too group=Plain count=25 members={} and 5 more",
                    names[..20].join(", ")
                ),
            ]
        );
    }

    /// A derived `M (via R)` whose relay was left out goes the same way. No
    /// profile gives a group a relay that a subscription brought in (the
    /// loader wants a name of the profile, `E0007`), so the entry is made by
    /// hand here: the registry takes any assembly.
    #[test]
    fn a_derived_policy_whose_relay_was_left_out_is_left_out_too() {
        let loaded = from_text(SUBSCRIBED, Path::new("t.conf"), &LoadOptions::for_tests());
        assert!(!loaded.diagnostics.has_errors());
        let cfg = loaded.config;
        let path = cfg.group_specs[0].import.policy_path.clone().unwrap();
        let nodes = "X = http, x.example, 8443, password=s3cretX\nFine = http, f.example, 80";
        let snapshots = Snapshots::from([(path, Arc::new(subscription::parse(nodes)))]);
        let mut assembly = assemble(&cfg, &snapshots);
        let mut spec = cfg.spec("A").expect("A has a spec").clone();
        spec.name = "A (via X)".to_string();
        spec.common.underlying_proxy = Some("X".to_string());
        assembly.derived.push(crate::assemble::Derived {
            spec,
            definition: "http, a.example, 80, underlying-proxy=X".to_string(),
        });
        let plain = assembly.members.get_mut("Plain").expect("a group");
        plain.push("A (via X)".to_string());
        let factory = FakeFactory {
            broken: Some("X"),
            ..FakeFactory::new()
        };
        let (reg, warnings) = warned(|| {
            PolicyRegistry::build(
                &cfg,
                &assembly,
                &factory,
                &RegistryCell::new(),
                Arc::new(SelectionTable::default()),
                None,
                EmptyGroup::Direct,
                &crate::testing::auto_groups(),
            )
            .expect("builds")
        });
        assert!(!reg.contains("A (via X)"));
        assert_eq!(reg.members("Plain").unwrap(), strings(&["DIRECT", "Fine"]));
        assert!(reg.contains("A (via Relay)") && reg.contains("X (via Relay)"));
        assert_eq!(
            warnings,
            [
                "policy cannot be built; it is left out policy=X",
                "members whose `underlying-proxy` leads to a policy that was left out are left out too group=Plain count=1 members=A (via X)",
            ]
        );
    }

    #[test]
    fn a_group_on_a_cycle_rejects_and_names_the_cycle() {
        let text = "[Proxy]\nA = http, a.example, 80\n[Proxy Group]\nP = select, Q\nQ = select, P\n\
K = select, P, A\n[Rule]\nFINAL,K\n";
        let reg = generation(text, &FakeFactory::new(), None);
        let p = reg.resolve(&PolicyRef::parse("P"));
        assert_eq!(
            (chain(&p), p.terminal, p.note.clone()),
            (
                vec!["P", "REJECT"],
                TerminalKind::Reject,
                Some(Note::GroupCycle("P → Q → P".into()))
            )
        );
        assert_eq!(p.note.unwrap().to_string(), "policy group cycle: P → Q → P");
        let q = reg.resolve(&PolicyRef::parse("Q"));
        assert_eq!(q.note, Some(Note::GroupCycle("P → Q → P".into())));
        // a group that is not on it rejects only when it picks the member that is
        let k = reg.resolve(&PolicyRef::parse("K"));
        assert_eq!(chain(&k), vec!["K", "P", "REJECT"]);
        assert_eq!(k.note, Some(Note::GroupCycle("P → Q → P".into())));
    }

    /// A group that merely contains a cyclic member is unaffected once it
    /// picks another: only actually landing on the cycle rejects.
    #[test]
    fn a_group_that_picks_around_a_cyclic_member_is_unaffected() {
        let text = "[Proxy]\nA = http, a.example, 80\n[Proxy Group]\nP = select, Q\nQ = select, P\n\
K = select, P, A\n[Rule]\nFINAL,K\n";
        let loaded = from_text(text, Path::new("t.conf"), &LoadOptions::for_tests());
        assert!(!loaded.diagnostics.has_errors());
        let mut selections = GroupSelections::new();
        selections.set("K", "A");
        let reg = PolicyRegistry::build(
            &loaded.config,
            &assemble(&loaded.config, &Snapshots::new()),
            &FakeFactory::new(),
            &RegistryCell::new(),
            Arc::new(SelectionTable::new(selections)),
            None,
            EmptyGroup::Direct,
            &crate::testing::auto_groups(),
        )
        .expect("builds");
        let k = reg.resolve(&PolicyRef::parse("K"));
        assert_eq!(
            (chain(&k), k.terminal, k.note.clone()),
            (vec!["K", "A"], TerminalKind::Proxy, None)
        );
    }

    #[test]
    fn an_empty_group_stands_in_direct_or_rejects() {
        let text =
            "[Proxy Group]\nG = select, policy-path=https://sub.example/g\n[Rule]\nFINAL,G\n";
        let loaded = from_text(text, Path::new("t.conf"), &LoadOptions::for_tests());
        let cfg = loaded.config;
        let assembly = assemble(&cfg, &Snapshots::new());
        let build = |empty_group| {
            PolicyRegistry::build(
                &cfg,
                &assembly,
                &FakeFactory::new(),
                &RegistryCell::new(),
                Arc::new(SelectionTable::default()),
                None,
                empty_group,
                &crate::testing::auto_groups(),
            )
            .expect("builds")
        };
        let direct = build(EmptyGroup::Direct).resolve(&PolicyRef::parse("G"));
        assert_eq!(
            (chain(&direct), direct.terminal),
            (vec!["G", "DIRECT"], TerminalKind::Direct)
        );
        assert_eq!(
            direct.note.unwrap().to_string(),
            "policy group has no members; DIRECT substituted"
        );
        let reject = build(EmptyGroup::Reject).resolve(&PolicyRef::parse("G"));
        assert_eq!(
            (chain(&reject), reject.terminal),
            (vec!["G", "REJECT"], TerminalKind::Reject)
        );
        assert_eq!(
            reject.note.unwrap().to_string(),
            "policy group has no members"
        );
    }

    /// A group whose member is itself an empty group resolves through it to
    /// the DIRECT stand-in; picking a different, ordinary member is
    /// unaffected by that.
    #[test]
    fn a_group_whose_member_is_an_empty_group_resolves_through_the_stand_in() {
        let text = "[Proxy]\nA = http, a.example, 80\n\
[Proxy Group]\nE = select, policy-path=https://sub.example/e\nH = select, E, A\n[Rule]\nFINAL,H\n";
        let loaded = from_text(text, Path::new("t.conf"), &LoadOptions::for_tests());
        assert!(!loaded.diagnostics.has_errors());
        let build = |selections| {
            PolicyRegistry::build(
                &loaded.config,
                &assemble(&loaded.config, &Snapshots::new()),
                &FakeFactory::new(),
                &RegistryCell::new(),
                Arc::new(SelectionTable::new(selections)),
                None,
                EmptyGroup::Direct,
                &crate::testing::auto_groups(),
            )
            .expect("builds")
        };
        let h = build(GroupSelections::new()).resolve(&PolicyRef::parse("H"));
        assert_eq!(
            (chain(&h), h.terminal, h.note.clone()),
            (
                vec!["H", "E", "DIRECT"],
                TerminalKind::Direct,
                Some(Note::EmptyGroup { substituted: true })
            )
        );
        let mut selections = GroupSelections::new();
        selections.set("H", "A");
        let picked = build(selections).resolve(&PolicyRef::parse("H"));
        assert_eq!(
            (chain(&picked), picked.terminal, picked.note.clone()),
            (vec!["H", "A"], TerminalKind::Proxy, None)
        );
    }

    /// A relay is set so that traffic does not leave directly: an empty
    /// group used as one refuses, whatever `EmptyGroup` says — also when it
    /// is reached through a group that picks it. Dialled for itself, the
    /// group still stands in DIRECT.
    #[test]
    fn an_empty_group_as_a_relay_rejects() {
        let text = "[Proxy]\nA = http, a.example, 80\n\
[Proxy Group]\nE = select, policy-path=https://sub.example/e\nH = select, E, A\n[Rule]\nFINAL,H\n";
        let reg = generation(text, &FakeFactory::new(), None);
        let top = reg.resolve(&PolicyRef::parse("E"));
        assert_eq!(
            (top.terminal, top.note),
            (
                TerminalKind::Direct,
                Some(Note::EmptyGroup { substituted: true })
            )
        );
        for (relay, expected) in [("E", vec!["E", "REJECT"]), ("H", vec!["H", "E", "REJECT"])] {
            let r = reg.resolve_relay(relay);
            assert_eq!(
                (chain(&r), r.terminal, r.note.clone()),
                (
                    expected,
                    TerminalKind::Reject,
                    Some(Note::EmptyGroup { substituted: false })
                ),
                "{relay}"
            );
        }
        // anything else resolves as a policy would
        let a = reg.resolve_relay("A");
        assert_eq!((chain(&a), a.terminal), (vec!["A"], TerminalKind::Proxy));
    }

    const AUTO: &str = "[Proxy]\nA = http, a.example, 80\nB = http, b.example, 80\nC = http, c.example, 80\n\
[Proxy Group]\nU = url-test, A, B, C\nF = fallback, A, B, C\nL = load-balance, A, B, C, persistent=true\n\
N = fallback, A, B\nOuter = url-test, N, C\nAvg = load-balance, B, C\n\
E = url-test, A, B, evaluate-before-use=true\nS = select, E\n[Rule]\nFINAL,U\n";

    /// As if `name`'s last test had passed in `ms`, or failed.
    fn seed(reg: &PolicyRegistry, name: &str, ms: Option<u64>) {
        let case = reg.test_case(name).expect("a policy that is tested");
        let outcome = ms
            .map(Duration::from_millis)
            .ok_or_else(|| "refused".to_string());
        reg.auto().tests.record(&case.policy, case.key, outcome);
    }

    fn picked(reg: &PolicyRegistry, group: &str) -> String {
        reg.resolve(&PolicyRef::parse(group))
            .chain
            .get(1)
            .cloned()
            .unwrap_or_default()
    }

    /// Phase 2 M3 design 6.4: the fastest that passes, the first that
    /// passes, any that passes — the first member (`load-balance`: any) when
    /// nothing passes or nothing was tested yet.
    #[test]
    fn the_automatic_groups_pick_by_the_tests() {
        let reg = generation(AUTO, &FakeFactory::new(), None);
        assert_eq!(picked(&reg, "U"), "A", "nothing tested: the first");
        assert_eq!(picked(&reg, "F"), "A");
        seed(&reg, "A", None);
        seed(&reg, "B", Some(200));
        seed(&reg, "C", Some(50));
        assert_eq!(picked(&reg, "U"), "C");
        assert_eq!(picked(&reg, "F"), "B");
        let ctx = SelectCtx {
            host: Some("example.com".into()),
        };
        let first = reg.resolve_with(&PolicyRef::parse("L"), &ctx).chain[1].clone();
        assert!(first == "B" || first == "C", "{first}");
        for _ in 0..10 {
            assert_eq!(
                reg.resolve_with(&PolicyRef::parse("L"), &ctx).chain[1],
                first,
                "persistent: one host, one member"
            );
        }
        // the views answer the same, and move nothing
        assert_eq!(reg.current_member("U").as_deref(), Some("C"));
        assert_eq!(reg.current_member("L").as_deref(), Some("B"));
        assert_eq!(reg.available("U"), ["B", "C"]);
    }

    /// A group scores as its pick; a `load-balance` group as the average of
    /// the members that pass (M3 design 6.4).
    #[test]
    fn a_group_member_scores_by_its_pick() {
        let reg = generation(AUTO, &FakeFactory::new(), None);
        seed(&reg, "A", None);
        seed(&reg, "B", Some(100));
        seed(&reg, "C", Some(300));
        assert_eq!(
            reg.resolve(&PolicyRef::parse("Outer")).chain,
            ["Outer", "N", "B"],
            "N scores as B, 100 ms"
        );
        assert_eq!(
            reg.standing("Avg", 0),
            Standing::Passed(Duration::from_millis(200))
        );
    }

    /// A dial asks for a round of the group whose results are older than its
    /// `interval` (none yet: older than anything); the views ask for
    /// nothing. Once the round is in — every member with a result — nothing
    /// more is asked until the interval has passed.
    #[test]
    fn a_dial_asks_for_a_round_and_the_views_do_not() {
        let reg = generation(AUTO, &FakeFactory::new(), None);
        reg.current_member("U");
        assert!(reg.auto().requested().is_empty());
        reg.resolve(&PolicyRef::parse("U"));
        assert_eq!(reg.auto().requested(), ["U"]);
        for name in ["A", "B", "C"] {
            seed(&reg, name, Some(10));
        }
        reg.auto().round_done(&["U".to_string()]);
        reg.resolve(&PolicyRef::parse("U"));
        assert!(reg.auto().requested().is_empty());
    }

    /// A member without a result for what it is now — a new one, or one a
    /// reload or a subscription update changed — asks for a round even when
    /// the group's last round is recent (M3 design 6.3).
    #[test]
    fn a_member_without_a_result_asks_for_a_round() {
        let reg = generation(AUTO, &FakeFactory::new(), None);
        for name in ["A", "B", "C"] {
            seed(&reg, name, Some(10));
        }
        reg.auto().round_done(&["U".to_string()]);
        let _ = reg.resolve(&PolicyRef::parse("U"));
        assert!(
            reg.auto().requested().is_empty(),
            "every member tested, the round fresh"
        );
        // C's result is gone, as if its test URL had changed
        reg.auto().tests.invalidate_all();
        seed(&reg, "A", Some(10));
        seed(&reg, "B", Some(10));
        let _ = reg.resolve(&PolicyRef::parse("U"));
        assert_eq!(reg.auto().requested(), ["U"]);
    }

    /// `evaluate-before-use`: until its first round is in, a dial that goes
    /// through the group is told to wait for it (M3 design 6.3).
    #[test]
    fn evaluate_before_use_waits_for_the_first_round() {
        let reg = generation(AUTO, &FakeFactory::new(), None);
        assert_eq!(
            reg.resolve(&PolicyRef::parse("S")).pending.as_deref(),
            Some("E")
        );
        assert_eq!(reg.resolve(&PolicyRef::parse("U")).pending, None);
        reg.auto().round_done(&["E".to_string()]);
        assert_eq!(reg.resolve(&PolicyRef::parse("E")).pending, None);
    }

    /// An override stands while it names a member, and asks for no test.
    #[test]
    fn an_override_stands_and_asks_for_no_round() {
        let reg = generation(AUTO, &FakeFactory::new(), None);
        seed(&reg, "B", Some(10));
        let spec = reg.group_spec("U").expect("a group").clone();
        reg.auto().set_override(&spec, "A");
        assert_eq!(picked(&reg, "U"), "A");
        assert_eq!(reg.current_member("U").as_deref(), Some("A"));
        assert!(reg.auto().requested().is_empty());
        reg.auto().set_override(&spec, "Gone");
        assert_eq!(picked(&reg, "U"), "B");
    }

    /// An override whose member is gone from the group is said once, however
    /// many dials find it so.
    #[test]
    fn an_override_whose_member_is_gone_is_said_once() {
        let reg = generation(AUTO, &FakeFactory::new(), None);
        let spec = reg.group_spec("U").expect("a group").clone();
        reg.auto().set_override(&spec, "Gone");
        let ((), warnings) = warned(|| {
            for _ in 0..3 {
                assert_eq!(picked(&reg, "U"), "A", "nothing tested: the first");
            }
        });
        assert_eq!(
            warnings,
            [
                "the overriding member is gone from the group; the override has no effect \
                 group=\"U\" member=Gone"
            ]
        );
    }

    /// A round tests every member of the group and of the groups in it,
    /// and is recorded for each of those groups.
    #[tokio::test]
    async fn a_round_tests_every_member_of_the_group_and_its_groups() {
        let reg = generation(AUTO, &FakeFactory::new(), None);
        let available = reg.test_group("Outer").await;
        // the fake outbounds lead nowhere: every test fails
        assert!(available.is_empty());
        for name in ["A", "B", "C"] {
            assert!(reg.test_result(name).is_some_and(|r| r.outcome.is_err()));
        }
        assert!(reg.auto().last_round("Outer").is_some());
        assert!(reg.auto().last_round("N").is_some());
        assert!(reg.auto().last_round("U").is_none());
        // REJECT and DIRECT: never passes, and tested like the rest
        assert!(reg.test_case("REJECT").is_none());
        assert_eq!(
            reg.test_case("DIRECT").map(|c| c.policy).as_deref(),
            Some("DIRECT")
        );
    }

    /// A section with the test keys, its peer at `wg.test:51820`.
    fn wireguard_section(name: &str, mtu: u16, extra: &str) -> String {
        format!(
            "[WireGuard {name}]\nprivate-key = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=\n\
self-ip = 10.9.0.2\nmtu = {mtu}\n{extra}\
peer = (public-key = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=, allowed-ips = 0.0.0.0/0, endpoint = wg.test:51820)\n"
        )
    }

    /// A `wireguard` policy without a `dns-server` or a `test-url` of its
    /// own is tested by a handshake, which goes to its first peer; either
    /// makes it a test at a URL. Both may take 10 seconds more, and an
    /// edited section is another test (phase 2 M4 design 6.7).
    #[test]
    fn a_wireguard_policy_is_tested_by_a_handshake_unless_it_can_fetch_a_url() {
        let text = |mtu: u16| {
            format!(
                "[General]\nproxy-test-url = http://127.0.0.1:9/\ntest-timeout = 3\n\
[Proxy]\nN = wireguard, section-name=plain\nU = wireguard, section-name=plain, test-url=http://t.test/\n\
D = wireguard, section-name=dns\n[Rule]\nFINAL,DIRECT\n{}{}",
                wireguard_section("plain", mtu, ""),
                wireguard_section("dns", 1280, "dns-server = 10.0.0.53\n")
            )
        };
        let reg = generation(&text(1280), &FakeFactory::new(), None);
        let case = |reg: &PolicyRegistry, name: &str| reg.test_case(name).expect("tested");
        assert_eq!(
            case(&reg, "N").mode,
            TestMode::Native(Target::new(HostName::parse("wg.test"), 51820))
        );
        assert_eq!(
            case(&reg, "U").mode,
            TestMode::Url(Url::parse("http://t.test/").unwrap())
        );
        assert_eq!(
            case(&reg, "D").mode,
            TestMode::Url(Url::parse("http://127.0.0.1:9/").unwrap())
        );
        for name in ["N", "U", "D"] {
            assert_eq!(case(&reg, name).timeout, Duration::from_secs(13), "{name}");
        }
        let edited = generation(&text(1400), &FakeFactory::new(), None);
        assert_ne!(case(&edited, "N").key, case(&reg, "N").key);
        assert_eq!(
            case(&edited, "D").key,
            case(&reg, "D").key,
            "its own section is the same"
        );
    }

    /// A round's tests run eight at a time, each within its own timeout.
    #[test]
    fn a_round_may_take_a_timeout_per_eight_tests() {
        let members: Vec<String> = (1..=9).map(|i| format!("P{i}")).collect();
        let proxies: String = members
            .iter()
            .map(|m| format!("{m} = http, 127.0.0.1, 80\n"))
            .collect();
        let profile = format!(
            "[Proxy]\n{proxies}Slow = http, 127.0.0.1, 80, test-timeout=7\n[Proxy Group]\n\
             Two = url-test, P1, P2\nNine = url-test, {}\nWithSlow = fallback, P1, Slow, REJECT\n\
             Nothing = fallback, REJECT\n[Rule]\nFINAL,DIRECT\n",
            members.join(", ")
        );
        let reg = generation(&profile, &FakeFactory::new(), None);
        assert_eq!(reg.round_timeout("Two"), Duration::from_secs(5));
        assert_eq!(reg.round_timeout("Nine"), Duration::from_secs(10));
        assert_eq!(reg.round_timeout("WithSlow"), Duration::from_secs(7));
        assert_eq!(reg.round_timeout("Nothing"), Duration::ZERO);
    }

    /// `[General] test-timeout` takes any number of seconds: a round of
    /// more than eight tests, each within the largest of them, may take as
    /// long as a `Duration` can say, and no longer.
    #[test]
    fn a_round_of_tests_with_an_absurd_timeout_is_bounded_by_the_longest_duration() {
        let members: Vec<String> = (1..=9).map(|i| format!("P{i}")).collect();
        let proxies: String = members
            .iter()
            .map(|m| format!("{m} = http, 127.0.0.1, 80\n"))
            .collect();
        let profile = format!(
            "[General]\ntest-timeout = {}\n[Proxy]\n{proxies}[Proxy Group]\n\
             Nine = url-test, {}\n[Rule]\nFINAL,DIRECT\n",
            u64::MAX,
            members.join(", ")
        );
        let reg = generation(&profile, &FakeFactory::new(), None);
        assert_eq!(
            reg.test_case("P1").unwrap().timeout,
            Duration::from_secs(u64::MAX)
        );
        assert_eq!(reg.round_timeout("Nine"), Duration::MAX);
    }

    /// The ten seconds a `wireguard` policy's test may take more are added
    /// to whatever `test-timeout` says: the profile loads with the largest
    /// too.
    #[test]
    fn a_wireguard_policy_with_an_absurd_test_timeout_is_built() {
        let profile = format!(
            "[General]\ntest-timeout = {}\n[Proxy]\nW = wireguard, section-name=plain\n\
             [Rule]\nFINAL,DIRECT\n{}",
            u64::MAX,
            wireguard_section("plain", 1280, "")
        );
        let reg = generation(&profile, &FakeFactory::new(), None);
        assert_eq!(reg.test_case("W").unwrap().timeout, Duration::MAX);
    }

    /// A round asked for a group that a reload then took away still ends
    /// the request: a group of that name is tested again when asked.
    #[tokio::test]
    async fn a_round_of_a_group_that_is_gone_ends_the_request() {
        let reg = generation(AUTO, &FakeFactory::new(), None);
        reg.auto().wake("Gone");
        assert_eq!(reg.auto().requested(), ["Gone"]);
        assert!(reg.test_group("Gone").await.is_empty());
        assert!(reg.auto().requested().is_empty());
    }

    const SMART: &str = "[General]\nproxy-test-url = http://127.0.0.1:9/\ninternet-test-url = http://127.0.0.1:9/\n\
[Proxy]\nA = http, a.example, 80\nB = http, b.example, 80\nC = http, c.example, 80\nD = direct\n\
[Proxy Group]\nSel = select, A, B\nS = smart, A, B, C, Sel, DIRECT, D, policy-priority=\"C:0.5\"\n\
Only = smart, Sel, DIRECT, D\nE = smart, A, B, evaluate-before-use=true\nOuter = select, S\n\
[Rule]\nFINAL,S\n";

    /// As if a session through `name` had its first byte back in `ms`.
    fn smart_seed(reg: &PolicyRegistry, name: &str, ms: u64) {
        let outbound = outbound_of(reg, name);
        reg.auto()
            .smart
            .sample(name, &outbound, Duration::from_millis(ms), Instant::now());
    }

    fn smart_fail(reg: &PolicyRegistry, name: &str) {
        let outbound = outbound_of(reg, name);
        for _ in 0..crate::smart::FAILED_IN_A_ROW {
            reg.auto().smart.failure(name, &outbound, Instant::now());
        }
    }

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// A `smart` group takes proxies only: a nested group, a built-in and a
    /// `direct` alias are left out; with none left it is an empty group
    /// (M3c design 6.1).
    #[test]
    fn a_smart_group_takes_proxies_only() {
        let reg = generation(SMART, &FakeFactory::new(), None);
        assert_eq!(reg.members("S").unwrap(), strings(&["A", "B", "C"]));
        assert!(reg.members("Only").unwrap().is_empty());
        let empty = reg.resolve(&PolicyRef::parse("Only"));
        assert_eq!(empty.chain, ["Only", "DIRECT"]);
        assert_eq!(empty.smart, None);
    }

    /// A dial picks by what the book knows — `policy-priority` scales C's
    /// 150 ms to 75 ms — and brings the members to try next along, through a
    /// group that holds the `smart` one too (M3c design 6.2, 6.4).
    #[test]
    fn a_dial_picks_by_the_smart_book_and_brings_the_others_along() {
        let reg = generation(SMART, &FakeFactory::new(), None);
        smart_seed(&reg, "A", 300);
        smart_seed(&reg, "B", 100);
        smart_seed(&reg, "C", 150);
        let r = reg.resolve(&PolicyRef::parse("S"));
        assert_eq!(r.chain, ["S", "C"]);
        assert_eq!(r.terminal, TerminalKind::Proxy);
        assert_eq!(
            r.smart,
            Some(SmartPick {
                group: "S".to_string(),
                member: "C".to_string(),
                retry: strings(&["B", "A"]),
            })
        );
        let outer = reg.resolve(&PolicyRef::parse("Outer"));
        assert_eq!(outer.chain, ["Outer", "S", "C"]);
        assert_eq!(outer.smart.map(|p| p.group).as_deref(), Some("S"));
    }

    #[test]
    fn a_member_on_its_own_resolves_to_itself() {
        let reg = generation(SMART, &FakeFactory::new(), None);
        let r = reg.resolve_member("B");
        assert_eq!(r.chain, ["B"]);
        assert_eq!(r.terminal, TerminalKind::Proxy);
        assert_eq!(r.smart, None);
    }

    /// An override stands: no ranking, nobody to try next, no test asked for.
    #[test]
    fn an_override_of_a_smart_group_stands_alone() {
        let reg = generation(SMART, &FakeFactory::new(), None);
        reg.auto().set_override(reg.group_spec("S").unwrap(), "A");
        let r = reg.resolve(&PolicyRef::parse("S"));
        assert_eq!(r.chain, ["S", "A"]);
        assert_eq!(r.smart, None);
        assert!(reg.auto().requested().is_empty());
    }

    /// A dial asks for a round while a member is not known yet; the control
    /// plane's view does not (M3c design 8.1).
    #[test]
    fn a_dial_asks_for_a_round_while_a_member_is_unknown() {
        let reg = generation(SMART, &FakeFactory::new(), None);
        let _ = reg.current_member("S");
        assert!(reg.auto().requested().is_empty(), "the view asks nothing");
        let _ = reg.resolve(&PolicyRef::parse("S"));
        assert_eq!(reg.auto().requested(), ["S"]);
        reg.auto().round_done(&["S".to_string()]);
        for name in ["A", "B", "C"] {
            smart_seed(&reg, name, 100);
        }
        let _ = reg.resolve(&PolicyRef::parse("S"));
        assert!(
            reg.auto().requested().is_empty(),
            "all known, the round fresh"
        );
    }

    /// The view shows the member used most lately, else the first in line
    /// (M3c design 8.3).
    #[test]
    fn the_view_of_a_smart_group_is_its_most_used_member() {
        let reg = generation(SMART, &FakeFactory::new(), None);
        smart_seed(&reg, "A", 50);
        smart_seed(&reg, "B", 100);
        assert_eq!(reg.current_member("S").as_deref(), Some("A"));
        let now = Instant::now();
        reg.auto().smart.used("S", "B", now);
        reg.auto().smart.used("S", "B", now);
        reg.auto().smart.used("S", "A", now);
        assert_eq!(reg.current_member("S").as_deref(), Some("B"));
    }

    /// Of a `smart` group, the healthy members are available; the first
    /// dial of an `evaluate-before-use` one waits for a round (M3c design
    /// 8.1).
    #[test]
    fn a_smart_group_is_available_by_its_health() {
        let reg = generation(SMART, &FakeFactory::new(), None);
        smart_seed(&reg, "A", 100);
        smart_fail(&reg, "B");
        assert_eq!(reg.available("S"), ["A"]);
        let r = reg.resolve(&PolicyRef::parse("E"));
        assert_eq!(r.pending.as_deref(), Some("E"));
        reg.auto().round_done(&["E".to_string()]);
        assert_eq!(reg.resolve(&PolicyRef::parse("E")).pending, None);
    }

    const SMART_UNSUPPORTED: &str = "[General]\nproxy-test-url = http://127.0.0.1:9/\ninternet-test-url = http://127.0.0.1:9/\n\
[Proxy]\nU = tailscale, section-name=ts\nA = http, a.example, 80\nB = http, b.example, 80\n\
[Proxy Group]\nS = smart, U, A, B\nOnlyU = smart, U\n[Rule]\nFINAL,S\n";

    /// A member whose protocol rurge does not implement never works: it is
    /// no candidate — not even when every working member failed at the site
    /// — and stands in only when no member can work at all (M3c design 6.1).
    #[test]
    fn a_member_that_never_works_stands_in_only_when_nothing_else_can() {
        let reg = generation(SMART_UNSUPPORTED, &FakeFactory::new(), None);
        let now = Instant::now();
        for name in ["A", "B"] {
            let outbound = outbound_of(&reg, name);
            let smart = &reg.auto().smart;
            smart.sample(name, &outbound, Duration::from_millis(100), now);
            smart.report_failure(name, &outbound, Some("x.test"), now);
        }
        let ctx = SelectCtx {
            host: Some("x.test".into()),
        };
        let r = reg.resolve_with(&PolicyRef::parse("S"), &ctx);
        assert_eq!(r.terminal, TerminalKind::Proxy, "{:?}", r.chain);
        let pick = r.smart.expect("a smart pick");
        assert!(pick.member == "A" || pick.member == "B", "{pick:?}");
        assert!(!pick.retry.contains(&"U".to_string()), "{pick:?}");
        let only = reg.resolve(&PolicyRef::parse("OnlyU"));
        assert_eq!(
            only.chain,
            ["OnlyU", "U", "!unsupported:tailscale", "REJECT"]
        );
        assert_eq!(only.smart, None);
    }

    /// A round a dial asks for tests twelve members of a big `smart` group;
    /// one asked for by hand, all of them (M3c design 8.1).
    #[tokio::test]
    async fn a_regular_round_of_a_big_smart_group_tests_a_sample() {
        let mut profile = String::from(
            "[General]\nproxy-test-url = http://127.0.0.1:9/\ninternet-test-url = http://127.0.0.1:9/\n[Proxy]\n",
        );
        let names: Vec<String> = (0..ROUND_SAMPLE + 5).map(|i| format!("P{i}")).collect();
        for name in &names {
            profile += &format!("{name} = http, {name}.example, 80\n");
        }
        profile += &format!(
            "[Proxy Group]\nBig = smart, {}\n[Rule]\nFINAL,Big\n",
            names.join(", ")
        );
        let reg = generation(&profile, &FakeFactory::new(), None);
        let tested = |reg: &PolicyRegistry| {
            names
                .iter()
                .filter(|n| reg.test_result(n).is_some())
                .count()
        };
        reg.test_round("Big").await;
        assert_eq!(tested(&reg), ROUND_SAMPLE);
        assert!(reg.auto().last_round("Big").is_some());
        let timeout = reg.test_case("P0").unwrap().timeout;
        assert_eq!(
            reg.round_timeout("Big"),
            timeout * 2,
            "12 tests, 8 at a time — all 17 would take three"
        );
        reg.test_group("Big").await;
        assert_eq!(tested(&reg), names.len());
    }

    /// Members a round cannot test — a protocol rurge does not implement —
    /// take no place in a big group's sample: two regular rounds test every
    /// member that can be tested (M3c design 8.1).
    #[tokio::test]
    async fn members_no_round_can_test_take_no_place_in_the_sample() {
        let mut profile = String::from(
            "[General]\nproxy-test-url = http://127.0.0.1:9/\ninternet-test-url = http://127.0.0.1:9/\n[Proxy]\n",
        );
        let unsupported: Vec<String> = (0..ROUND_SAMPLE / 2 + 1).map(|i| format!("U{i}")).collect();
        for name in &unsupported {
            profile += &format!("{name} = tailscale, section-name={name}\n");
        }
        let names: Vec<String> = (0..ROUND_SAMPLE + 5).map(|i| format!("P{i}")).collect();
        for name in &names {
            profile += &format!("{name} = http, {name}.example, 80\n");
        }
        profile += &format!(
            "[Proxy Group]\nBig = smart, {}, {}\n[Rule]\nFINAL,Big\n",
            unsupported.join(", "),
            names.join(", ")
        );
        let reg = generation(&profile, &FakeFactory::new(), None);
        let tested = |reg: &PolicyRegistry| {
            names
                .iter()
                .filter(|n| reg.test_result(n).is_some())
                .count()
        };
        reg.test_round("Big").await;
        assert_eq!(tested(&reg), ROUND_SAMPLE);
        reg.test_round("Big").await;
        assert_eq!(tested(&reg), names.len());
    }

    /// A member whose test URL does not parse is known through sessions
    /// only: while it is not known yet, a dial asks for no round for it
    /// (M3c design 8.1).
    #[test]
    fn a_member_no_round_can_test_asks_for_no_round() {
        let profile = "[General]\nproxy-test-url = http://127.0.0.1:9/\ninternet-test-url = http://127.0.0.1:9/\n\
[Proxy]\nA = http, a.example, 80\nX = http, x.example, 80, test-url=http://[\n\
[Proxy Group]\nS = smart, A, X\n[Rule]\nFINAL,S\n";
        let reg = generation(profile, &FakeFactory::new(), None);
        let _ = reg.resolve(&PolicyRef::parse("S"));
        assert_eq!(reg.auto().requested(), ["S"], "the first round");
        reg.auto().round_done(&["S".to_string()]);
        smart_seed(&reg, "A", 100);
        let _ = reg.resolve(&PolicyRef::parse("S"));
        assert!(reg.auto().requested().is_empty());
    }

    /// A `subnet` group with two conditions and a default, beside the groups
    /// a network change does and does not touch: `U`, `F` and `E` pick by
    /// their tests, `Sm` by what its sessions found.
    const NETWORK: &str = "[Proxy]\nA = http, a.example, 80\nB = http, b.example, 80\nC = http, c.example, 80\n\
[Proxy Group]\nNet = subnet, SSID:Home = A, TYPE:WIRED = B, default = C\n\
U = url-test, A, B, C\nF = fallback, A, B, C\nE = url-test, A, B, evaluate-before-use=true\n\
Sm = smart, A, B, C\n[Rule]\nFINAL,Net\n";

    /// On Wi-Fi, the one interface, joined to `ssid`.
    fn wifi_facts(ssid: &str) -> NetworkFacts {
        NetworkFacts {
            primary: Some(Primary {
                interface: "wlan0".to_string(),
                kind: NetKind::Wifi,
                routers: Vec::new(),
            }),
            wifi: Some(WifiLink {
                interface: "wlan0".to_string(),
                ssid: Some(ssid.to_string()),
                bssid: None,
            }),
            ..NetworkFacts::default()
        }
    }

    /// On a cable, no Wi-Fi link.
    fn wired_facts() -> NetworkFacts {
        NetworkFacts {
            primary: Some(Primary {
                interface: "eth0".to_string(),
                kind: NetKind::Wired,
                routers: Vec::new(),
            }),
            wifi: None,
            ..NetworkFacts::default()
        }
    }

    /// Phase 3 M1 design 6.2: the first condition the network matches gives
    /// the policy, none matching gives the `default`, and the choice follows
    /// the network as it is stored.
    #[test]
    fn a_subnet_group_picks_by_the_network() {
        let network = Arc::new(NetworkCell::new(NetworkFacts::default()));
        let reg = generation(NETWORK, &FakeFactory::new(), None).with_network(network.clone());
        // nothing is known of the network: no condition matches
        assert_eq!(picked(&reg, "Net"), "C");
        network.store(wifi_facts("Home"));
        assert_eq!(picked(&reg, "Net"), "A");
        network.store(wired_facts());
        assert_eq!(picked(&reg, "Net"), "B");
        // two conditions match: the one written first
        network.store(NetworkFacts {
            wifi: wifi_facts("Home").wifi,
            ..wired_facts()
        });
        assert_eq!(picked(&reg, "Net"), "A");
        // none does
        network.store(wifi_facts("Elsewhere"));
        assert_eq!(picked(&reg, "Net"), "C");
        // the views say the same, and a group that is not tested asks for no round
        assert_eq!(reg.current_member("Net").as_deref(), Some("C"));
        let dial = reg.resolve(&PolicyRef::parse("Net"));
        assert_eq!(
            (chain(&dial), dial.terminal),
            (vec!["Net", "C"], TerminalKind::Proxy)
        );
        assert_eq!(dial.pending, None);
        assert!(reg.auto().requested().is_empty());
    }

    /// A registry nobody gave a network to has an unknown one.
    #[test]
    fn a_registry_without_a_network_resolves_a_subnet_group_to_its_default() {
        let reg = generation(NETWORK, &FakeFactory::new(), None);
        assert_eq!(picked(&reg, "Net"), "C");
        assert_eq!(reg.current_member("Net").as_deref(), Some("C"));
    }

    /// `subnet-exp-wifi-always-match` comes with the profile the registry is
    /// built from: the Wi-Fi link counts even when it is not the interface
    /// the traffic leaves by, unless the setting says it does not.
    #[test]
    fn a_subnet_group_reads_subnet_exp_wifi_always_match() {
        let away = NetworkFacts {
            primary: wired_facts().primary,
            wifi: wifi_facts("Home").wifi,
            ..NetworkFacts::default()
        };
        for (setting, member) in [("true", "A"), ("false", "B")] {
            let text = format!("[General]\nsubnet-exp-wifi-always-match = {setting}\n{NETWORK}");
            let reg = generation(&text, &FakeFactory::new(), None)
                .with_network(Arc::new(NetworkCell::new(away.clone())));
            assert_eq!(picked(&reg, "Net"), member, "{setting}");
        }
    }

    /// A condition whose policy the registry does not have is passed over
    /// (the load has said so already): the network may match it, and it
    /// still gives no policy.
    #[test]
    fn a_condition_whose_policy_is_gone_is_skipped() {
        let loaded = from_text(NETWORK, Path::new("t.conf"), &LoadOptions::for_tests());
        assert!(!loaded.diagnostics.has_errors());
        let mut cfg = loaded.config;
        let net = cfg
            .group_specs
            .iter_mut()
            .find(|g| g.name == "Net")
            .expect("a group");
        net.subnet.as_mut().expect("a subnet group").conditions[0].1 = "Gone".to_string();
        net.members[0] = "Gone".to_string();
        let network = Arc::new(NetworkCell::new(wifi_facts("Home")));
        let reg = PolicyRegistry::build(
            &cfg,
            &assemble(&cfg, &Snapshots::new()),
            &FakeFactory::new(),
            &RegistryCell::new(),
            Arc::new(SelectionTable::default()),
            None,
            EmptyGroup::Direct,
            &crate::testing::auto_groups(),
        )
        .expect("builds")
        .with_network(network.clone());
        assert_eq!(reg.members("Net"), Some(&strings(&["B", "C"])[..]));
        // `SSID:Home` matches and has no policy; `TYPE:WIRED` does not match
        assert_eq!(picked(&reg, "Net"), "C");
        network.store(NetworkFacts {
            wifi: wifi_facts("Home").wifi,
            ..wired_facts()
        });
        assert_eq!(picked(&reg, "Net"), "B");
    }

    /// Phase 3 M1 design 6.2: an override stands over what the network says,
    /// asks for no test, and goes when the network changes.
    #[test]
    fn a_subnet_group_can_be_overridden_until_the_network_changes() {
        let network = Arc::new(NetworkCell::new(wired_facts()));
        let reg = generation(NETWORK, &FakeFactory::new(), None).with_network(network.clone());
        assert_eq!(picked(&reg, "Net"), "B");
        let spec = reg.group_spec("Net").expect("a group").clone();
        reg.auto().set_override(&spec, "A");
        assert_eq!(picked(&reg, "Net"), "A");
        assert_eq!(reg.current_member("Net").as_deref(), Some("A"));
        assert!(reg.auto().requested().is_empty());
        // the network is stored anew, nobody has said it changed: it stands
        network.store(wifi_facts("Elsewhere"));
        assert_eq!(picked(&reg, "Net"), "A");
        // it has changed
        reg.network_changed();
        assert_eq!(picked(&reg, "Net"), "C");
        // another can be set, and cleared
        reg.auto().set_override(&spec, "B");
        assert_eq!(picked(&reg, "Net"), "B");
        assert!(reg.auto().clear_override("Net"));
        assert_eq!(picked(&reg, "Net"), "C");
    }

    /// Phase 3 M1 design 5: a network change asks the groups that pick by
    /// their tests to test again when they are used next — what the last
    /// round found stays, and they pick by it until the new one is in.
    #[test]
    fn a_network_change_restarts_the_tests_but_keeps_the_results() {
        let reg = generation(NETWORK, &FakeFactory::new(), None);
        seed(&reg, "A", None);
        seed(&reg, "B", Some(200));
        seed(&reg, "C", Some(50));
        reg.auto().round_done(&strings(&["U", "F", "Sm"]));
        assert_eq!(picked(&reg, "U"), "C");
        assert_eq!(picked(&reg, "F"), "B");
        assert!(reg.auto().requested().is_empty(), "the rounds are fresh");

        reg.network_changed();
        assert_eq!(reg.auto().last_round("U"), None);
        assert_eq!(reg.auto().last_round("F"), None);
        // the results are not gone: until the new round is in, the old one picks
        assert_eq!(reg.current_member("U").as_deref(), Some("C"));
        assert_eq!(picked(&reg, "U"), "C");
        assert_eq!(picked(&reg, "F"), "B");
        // the next use asks for the round
        assert_eq!(reg.auto().requested(), ["F", "U"]);
        // a `smart` group's are not touched: the manual says nothing of it
        assert!(reg.auto().last_round("Sm").is_some());
        // the round comes in, the groups are fresh again
        reg.auto().round_done(&strings(&["U", "F"]));
        assert_eq!(picked(&reg, "U"), "C");
        assert!(reg.auto().requested().is_empty());
    }

    /// A group that is to be evaluated before it is used waits for a round
    /// of its tests again after a network change, as it did at its first use
    /// (phase 3 M1 design 5).
    #[test]
    fn evaluate_before_use_waits_again_after_a_network_change() {
        let reg = generation(NETWORK, &FakeFactory::new(), None);
        let pending = |reg: &PolicyRegistry| reg.resolve(&PolicyRef::parse("E")).pending;
        assert_eq!(pending(&reg).as_deref(), Some("E"));
        reg.auto().round_done(&strings(&["E"]));
        assert_eq!(pending(&reg), None);
        reg.network_changed();
        assert_eq!(pending(&reg).as_deref(), Some("E"));
        reg.auto().round_done(&strings(&["E"]));
        assert_eq!(pending(&reg), None);
    }

    /// `future` polled once, now.
    async fn poll_once<F: Future + Unpin>(future: &mut F) -> Poll<F::Output> {
        std::future::poll_fn(|cx| Poll::Ready(Pin::new(&mut *future).poll(cx))).await
    }

    /// A round that is under way when the network changes began on the old
    /// network: when it ends it is no round of the new one, so it does not
    /// stand for the retest the change asked for, and the next use of the
    /// group asks for another (phase 3 M1 design 5).
    #[tokio::test]
    async fn a_round_under_way_when_the_network_changes_does_not_count() {
        let reg = generation(NETWORK, &FakeFactory::new(), None);
        let rounds = reg.auto().rounds();
        let mut round = Box::pin(reg.test_group("U"));
        // The round has begun and has spawned its tests; on this runtime
        // they do not run before the next await, so it is under way still.
        assert!(poll_once(&mut round).await.is_pending());
        reg.network_changed();
        round.await;
        assert_eq!(reg.auto().last_round("U"), None);
        // what waits for a round is woken to look again
        assert!(rounds.has_changed().unwrap());
        // the next use of the group asks for another
        let _ = reg.resolve(&PolicyRef::parse("U"));
        assert_eq!(reg.auto().requested(), ["U"]);
        // one that begins after the change counts
        reg.test_group("U").await;
        assert!(reg.auto().last_round("U").is_some());
        assert!(reg.auto().requested().is_empty());
    }

    /// Every outbound the registry holds hears of a network change, once:
    /// the profile's, the imported and the derived (phase 3 M1 design 5).
    #[test]
    fn a_network_change_reaches_every_outbound() {
        let factory = FakeFactory::new();
        let reg = subscribed(
            "N1 = http, n1.example, 80\nN2 = socks5, n2.example, 1080",
            &factory,
            &RegistryCell::new(),
            None,
        );
        let told = || -> Vec<String> {
            let mut told: Vec<String> = factory
                .connector
                .seen()
                .into_iter()
                .filter(|line| line.ends_with(" network changed"))
                .collect();
            told.sort();
            told
        };
        assert!(told().is_empty());
        reg.network_changed();
        let mut every: Vec<String> = reg
            .policy_names()
            .iter()
            .map(|name| format!("{name} network changed"))
            .collect();
        every.sort();
        assert_eq!(every.len(), 7, "{every:?}");
        assert_eq!(told(), every);
    }

    #[test]
    fn selections_api() {
        let mut s = GroupSelections::new();
        assert!(s.is_empty());
        s.set("G", "A");
        assert_eq!(s.get("G"), Some("A"));
        assert_eq!(s.get("X"), None);
        let s2 = GroupSelections::from_map(HashMap::from([("G".to_string(), "B".to_string())]));
        assert_eq!(s2.get("G"), Some("B"));
    }
}
