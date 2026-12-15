//! The network the machine is on now (phase 3 / M1 design §3): the interface
//! the default route leaves by with its gateways and kind, the DNS servers, the
//! Wi-Fi link's SSID and BSSID, and hints that it may have changed.
//!
//! Best effort and silent: what the system does not say, or says in a way that
//! is not understood, is absent — no primary interface, no Wi-Fi link, no name
//! — and nothing fails. As in `sysproxy` and `sysinfo`, what each platform
//! reads is compiled and unit-tested on every host: the readers take a
//! `Host` (programs, files, the interface table), and only the real one
//! touches the system.
//!
//! This crate knows no other crate of rurge, so the types here are its own;
//! the executable turns a [`Snapshot`] into what the engine looks at.

mod host;
mod linux;
mod macos;
mod parse;
mod watch;
mod windows;

use crate::dirs::Os;
use crate::dns::without_rurge_space;
use host::{Host, RealHost};
use macos::PortCache;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

pub use watch::hints;

/// `file:<path>` swaps the machine for a JSON file (end-to-end tests).
pub const BACKEND_ENV: &str = "RURGE_NETWORK_BACKEND";

/// What kind of link the primary interface is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetKind {
    Wifi,
    Wired,
    /// Anything else: a tunnel, a modem, an interface of a kind the platform
    /// would not name.
    #[default]
    Other,
}

/// The interface the traffic leaves by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Primary {
    pub interface: String,
    #[serde(default)]
    pub kind: NetKind,
    /// The default gateways of the interface: the IPv4 one first, then the
    /// IPv6 one.
    #[serde(default)]
    pub routers: Vec<IpAddr>,
}

/// A Wi-Fi adapter that is associated with an access point.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wifi {
    pub interface: String,
    /// `None`: the platform would not say (no permission to see it, or it is
    /// redacted).
    #[serde(default)]
    pub ssid: Option<String>,
    #[serde(default)]
    pub bssid: Option<String>,
}

/// The IPv4 side of the network: the interface the IPv4 default route leaves
/// by, its address there and its router (phase 5 M4 design 3.1).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct V4 {
    pub interface: String,
    /// The interface's main IPv4 address: no loopback, no unspecified and no
    /// link-local (APIPA) one (design 3.2).
    pub address: Option<Ipv4Addr>,
    pub router: Option<Ipv4Addr>,
}

/// The IPv6 side of the network: the interface the IPv6 default route leaves
/// by and the address there (phase 5 M4 design 3.1).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct V6 {
    pub interface: String,
    /// The interface's main IPv6 address, the full 128 bits: a privacy address
    /// rotates its low 64 bits by itself (design 3.4).
    pub address: Option<Ipv6Addr>,
}

/// The network as far as it is known. The SSID, the BSSID, the gateways and
/// the addresses say where the machine is: they are for the debug log at
/// most. `Snapshot::default()` knows nothing.
///
/// This is also the shape of the file of the test backend (`file:<path>`);
/// every field may be left out of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    /// The interface of the IPv4 default route — of the IPv6 one when there is
    /// no IPv4 default route; `None` when there is neither.
    pub primary: Option<Primary>,
    /// The Wi-Fi link, when an adapter is associated with an access point.
    pub wifi: Option<Wifi>,
    /// The DNS servers of the system, the first one the preferred.
    pub dns: Vec<IpAddr>,
    /// What says which network the primary interface is on: its IPv4
    /// addresses, and the /64 prefix of its IPv6 addresses that are not
    /// link-local — the rest of a privacy address changes by itself every few
    /// hours, and that is no change of network. Sorted, each once.
    pub addresses: Vec<IpAddr>,
    /// The IPv4 default route's interface, address and router (phase 5 M4
    /// design 3.1); `None` when there is no IPv4 default route.
    pub v4: Option<V4>,
    /// The IPv6 default route's interface and address (phase 5 M4 design
    /// 3.1); `None` when there is no IPv6 default route.
    pub v6: Option<V6>,
}

impl Snapshot {
    /// What [`read_quick`] would say of a network that is this one.
    fn quick(&self) -> Quick {
        Quick {
            primary: self.primary.clone(),
            dns: self.dns.clone(),
            addresses: self.addresses.clone(),
            v4: self.v4.clone(),
            // the full 128 bits: a privacy address that rotates its low 64
            // bits is a change the watch has to see (design 3.4)
            v6: self.v6.clone(),
            wireless: self
                .wifi
                .iter()
                .map(|wifi| wifi.interface.clone())
                .collect(),
        }
    }

    /// Whether `other` is the same network: the primary interface, the Wi-Fi
    /// link, the DNS servers, the addresses that say which network it is, the
    /// IPv4 side, and the IPv6 interface with the /64 prefix of its address.
    /// The low 64 bits of an IPv6 address rotate by themselves, which is no
    /// change of network (phase 5 M4 design 3.4).
    pub fn same_network(&self, other: &Snapshot) -> bool {
        self.primary == other.primary
            && self.wifi == other.wifi
            && self.dns == other.dns
            && self.addresses == other.addresses
            && self.v4 == other.v4
            && self
                .v6
                .as_ref()
                .map(|v6| (v6.interface.as_str(), v6.address.map(mask_v6_64)))
                == other
                    .v6
                    .as_ref()
                    .map(|v6| (v6.interface.as_str(), v6.address.map(mask_v6_64)))
    }
}

/// What the cheap sources say about the network: enough to tell that it has
/// changed, not what the Wi-Fi link is called. Two of them are equal when the
/// system has not told anything different.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quick {
    pub(crate) primary: Option<Primary>,
    pub(crate) dns: Vec<IpAddr>,
    pub(crate) addresses: Vec<IpAddr>,
    pub(crate) v4: Option<V4>,
    /// The full 128-bit address: masking it here would hide a privacy address
    /// rotating its low 64 bits, and `watch` would never wake `follow`
    /// (design 3.4).
    pub(crate) v6: Option<V6>,
    /// The wireless interfaces that are up — macOS: that there are —, where
    /// the Wi-Fi link is looked for. Sorted.
    pub(crate) wireless: Vec<String>,
}

/// What [`read`] and [`read_quick`] leave out.
#[derive(Clone, Debug, Default)]
pub struct ReadOpts {
    /// Interfaces that are neither the primary interface nor the Wi-Fi link,
    /// whatever the system says of them (the virtual adapter while the enhanced
    /// mode is on). The file backend has no use for it: its file says what the
    /// network is.
    pub exclude: Vec<String>,
}

/// Where the network comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backend {
    /// The machine.
    Platform,
    /// A JSON file in the shape of [`Snapshot`], which is read at every look
    /// and never touches the machine. Not there, or not understood, is a
    /// network that is not known.
    File(PathBuf),
}

/// The backend `RURGE_NETWORK_BACKEND` asks for: the machine when it is not
/// set. A value that is not `file:<path>` is an error: falling back to the
/// machine would let a typo in a test read the real network.
pub fn backend_from_env() -> Result<Backend, String> {
    match std::env::var_os(BACKEND_ENV) {
        None => Ok(Backend::Platform),
        Some(value) => parse_backend(&value.to_string_lossy()),
    }
}

/// The backend a value names: `file:<path>`, and nothing else. The value is
/// the one `RURGE_NETWORK_BACKEND` holds, or the one the executable is given by
/// an option that is backed by the variable: an unknown one is refused in the
/// same words either way.
pub fn parse_backend(value: &str) -> Result<Backend, String> {
    match value.strip_prefix("file:") {
        Some(path) if !path.is_empty() => Ok(Backend::File(PathBuf::from(path))),
        _ => Err(format!(
            "unknown {BACKEND_ENV} value `{value}` (expected file:<path>)"
        )),
    }
}

/// Reads the network. Blocking: it may run programs, each for two seconds at
/// most.
pub fn read(backend: &Backend, opts: &ReadOpts) -> Snapshot {
    match backend {
        Backend::Platform => read_on(Os::current(), &RealHost, opts, &macos::PORTS),
        Backend::File(path) => file_snapshot(path),
    }
}

/// Reads the cheap sources only — on Windows and Linux no program is run —,
/// for telling whether the network has changed.
pub fn read_quick(backend: &Backend, opts: &ReadOpts) -> Quick {
    match backend {
        Backend::Platform => quick_on(Os::current(), &RealHost, opts, &macos::PORTS),
        Backend::File(path) => file_snapshot(path).quick(),
    }
}

fn quick_on(os: Os, host: &dyn Host, opts: &ReadOpts, ports: &PortCache) -> Quick {
    let mut quick = match os {
        Os::Windows => windows::quick(host, opts),
        Os::MacOs => macos::quick(host, opts, ports),
        Os::Unix => linux::quick(host, opts),
    };
    // The DNS servers rurge's own address space holds are no server to ask
    // (design 6.3, P11). Both reads come through here, and so does `read`,
    // which has its Wi-Fi link out of the same quick look.
    quick.dns = without_rurge_space(quick.dns);
    quick
}

fn read_on(os: Os, host: &dyn Host, opts: &ReadOpts, ports: &PortCache) -> Snapshot {
    let quick = quick_on(os, host, opts, ports);
    let wifi = match os {
        Os::Windows => windows::wifi(host, &quick),
        Os::MacOs => macos::wifi(host, &quick),
        Os::Unix => linux::wifi(host, &quick),
    };
    Snapshot {
        primary: quick.primary,
        wifi,
        dns: quick.dns,
        addresses: quick.addresses,
        v4: quick.v4,
        v6: quick.v6,
    }
}

fn file_snapshot(path: &Path) -> Snapshot {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) => {
            // a file that is not there is how a test says the network is not known
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::debug!(reason = ?e.kind(), "cannot read the network file");
            }
            return Snapshot::default();
        }
    };
    // an old file may say nothing of `v4`: it is derived, but only when the
    // key is left out — `"v4": null` is the file saying there is none
    // (phase 5 M4 design 3.5)
    let value: serde_json::Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => {
            // where, not what: the text may be a name that is not to be logged
            tracing::debug!(
                category = ?e.classify(),
                line = e.line(),
                column = e.column(),
                "the network file is not a network"
            );
            return Snapshot::default();
        }
    };
    let has_v4_key = value
        .as_object()
        .is_some_and(|object| object.contains_key("v4"));
    let mut snapshot: Snapshot = serde_json::from_value(value).unwrap_or_else(|e| {
        tracing::debug!(
            category = ?e.classify(),
            line = e.line(),
            column = e.column(),
            "the network file is not a network"
        );
        Snapshot::default()
    });
    if !has_v4_key && snapshot.v4.is_none() {
        snapshot.v4 = derived_v4(&snapshot);
    }
    // as what the platform says is: the address space of rurge is no server
    // of the system's (design 6.3, P11)
    snapshot.dns = without_rurge_space(snapshot.dns);
    snapshot
}

/// The IPv4 side an old file implies: its primary interface, the first IPv4
/// router of it and the interface's first usable address. `None` when the
/// primary interface has no IPv4 router — an IPv6-only network has no IPv4
/// side (phase 5 M4 design 3.5).
fn derived_v4(snapshot: &Snapshot) -> Option<V4> {
    let primary = snapshot.primary.as_ref()?;
    let router = primary.routers.iter().find_map(|router| match router {
        IpAddr::V4(v4) => Some(*v4),
        IpAddr::V6(_) => None,
    })?;
    Some(V4 {
        interface: primary.interface.clone(),
        address: pick_primary_v4_addr(snapshot.addresses.iter().copied()),
        router: Some(router),
    })
}

/// What says which network an interface is on, out of its addresses: the IPv4
/// ones, and the /64 prefix of the IPv6 ones that are not link-local. Sorted,
/// each once.
fn network_addresses(addresses: impl IntoIterator<Item = IpAddr>) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = addresses
        .into_iter()
        .filter_map(|ip| match ip {
            IpAddr::V4(v4) => (!v4.is_loopback() && !v4.is_unspecified()).then_some(ip),
            IpAddr::V6(v6) => {
                let kept = !v6.is_loopback()
                    && !v6.is_unspecified()
                    && !v6.is_unicast_link_local()
                    && !v6.is_multicast();
                kept.then(|| {
                    // the first 64 bits are the network, the rest the interface
                    let mut segments = v6.segments();
                    segments[4..].fill(0);
                    IpAddr::V6(Ipv6Addr::from(segments))
                })
            }
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The first 64 bits of an IPv6 address, the rest zero: the network part of
/// it, the interface part the privacy addresses rotate (design 3.4).
fn mask_v6_64(address: Ipv6Addr) -> Ipv6Addr {
    let mut segments = address.segments();
    segments[4..].fill(0);
    Ipv6Addr::from(segments)
}

/// Whether `a` is in the global unicast range, `2000::/3`: the first three
/// bits of its first group are `001`. Stricter than
/// [`crate::dns::is_global_v6`] on purpose: `64:ff9b::/96` and
/// `::ffff:0:0/96` are not in it, so they do not take the place of a unique
/// local address (phase 5 M4 design 3.2).
fn is_global_unicast_v6(a: Ipv6Addr) -> bool {
    a.segments()[0] >> 13 == 0b001
}

/// The main IPv4 address of an interface: the first one that is not a loopback,
/// not unspecified and not link-local (APIPA, `169.254.0.0/16`).
pub(crate) fn pick_primary_v4_addr(addrs: impl IntoIterator<Item = IpAddr>) -> Option<Ipv4Addr> {
    addrs.into_iter().find_map(|ip| match ip {
        IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_unspecified() && !v4.is_link_local() => {
            Some(v4)
        }
        _ => None,
    })
}

/// The main IPv6 address of an interface: the first global unicast one, else
/// the first unique local one, never a link-local, loopback, unspecified or
/// multicast one.
pub(crate) fn pick_primary_v6_addr(addrs: impl IntoIterator<Item = IpAddr>) -> Option<Ipv6Addr> {
    let mut unique_local = None;
    for ip in addrs {
        let IpAddr::V6(v6) = ip else { continue };
        if v6.is_loopback()
            || v6.is_unspecified()
            || v6.is_unicast_link_local()
            || v6.is_multicast()
        {
            continue;
        }
        if is_global_unicast_v6(v6) {
            return Some(v6);
        }
        if unique_local.is_none() && v6.is_unique_local() {
            unique_local = Some(v6);
        }
    }
    unique_local
}

/// The addresses of a list, each once, in the order they come.
fn unique_in_order(addresses: &[IpAddr]) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = Vec::new();
    for address in addresses {
        if !out.contains(address) {
            out.push(*address);
        }
    }
    out
}

/// The wireless interfaces with the primary one, when it is one of them,
/// first.
fn primary_first(wireless: &[String], primary: Option<&str>) -> Vec<String> {
    let mut ordered = wireless.to_vec();
    if let Some(at) = ordered
        .iter()
        .position(|name| Some(name.as_str()) == primary)
    {
        let first = ordered.remove(at);
        ordered.insert(0, first);
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            primary: Some(Primary {
                interface: "en0".to_string(),
                kind: NetKind::Wifi,
                routers: vec![ip("192.0.2.1"), ip("fe80::1")],
            }),
            wifi: Some(Wifi {
                interface: "en0".to_string(),
                ssid: Some("ExampleNet".to_string()),
                bssid: None,
            }),
            dns: vec![ip("192.0.2.53")],
            addresses: vec![ip("192.0.2.10")],
            ..Snapshot::default()
        }
    }

    #[test]
    fn the_file_backend_reads_what_the_test_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("network.json");
        std::fs::write(&path, serde_json::to_string(&snapshot()).unwrap()).unwrap();
        let backend = Backend::File(path.clone());
        assert_eq!(read(&backend, &ReadOpts::default()), snapshot());

        // by hand, with only what the test cares about
        std::fs::write(
            &path,
            r#"{"primary": {"interface": "eth0", "kind": "wired", "routers": ["10.0.0.1"]}}"#,
        )
        .unwrap();
        assert_eq!(
            read(&backend, &ReadOpts::default()),
            Snapshot {
                primary: Some(Primary {
                    interface: "eth0".to_string(),
                    kind: NetKind::Wired,
                    routers: vec![ip("10.0.0.1")],
                }),
                v4: Some(V4 {
                    interface: "eth0".to_string(),
                    // the file says nothing of the interface's addresses
                    address: None,
                    router: Some("10.0.0.1".parse().unwrap()),
                }),
                ..Snapshot::default()
            }
        );
        // a primary interface that says nothing but its name is of no kind and has no router
        std::fs::write(
            &path,
            r#"{"primary": {"interface": "tun0"}, "wifi": {"interface": "wlan0"}}"#,
        )
        .unwrap();
        let read = read(&backend, &ReadOpts::default());
        assert_eq!(
            read.primary.map(|p| (p.kind, p.routers)),
            Some((NetKind::Other, vec![]))
        );
        assert_eq!(
            read.wifi,
            Some(Wifi {
                interface: "wlan0".to_string(),
                ssid: None,
                bssid: None
            })
        );
    }

    /// The addresses of rurge's own space are no DNS server to ask, whichever
    /// source said them (design 6.3, P11): the responder is there while the
    /// enhanced mode is on, and the system DNS may still point at it for a
    /// while after a crash.
    #[test]
    fn a_snapshot_leaves_out_dns_servers_in_rurges_space() {
        // a file that names the responder beside a server of somebody else's
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("network.json");
        let mut written = snapshot();
        written.dns = vec![ip("198.18.0.2"), ip("192.0.2.53"), ip("fd00:6152::2")];
        std::fs::write(&path, serde_json::to_string(&written).unwrap()).unwrap();
        let backend = Backend::File(path);
        let read = read(&backend, &ReadOpts::default());
        assert_eq!(read.dns, vec![ip("192.0.2.53")]);
        // the cheap look says the same of it
        assert_eq!(read_quick(&backend, &ReadOpts::default()).dns, read.dns);

        // and a machine that names it does too (the readers of the three
        // platforms are followed by the one place that leaves it out)
        use host::testing::FakeHost;
        let host = FakeHost::default().with_file(
            "/etc/resolv.conf",
            "nameserver 198.18.0.2\nnameserver 192.0.2.53\n",
        );
        let ports = PortCache::new();
        assert_eq!(
            read_on(Os::Unix, &host, &ReadOpts::default(), &ports).dns,
            vec![ip("192.0.2.53")]
        );
        assert_eq!(
            quick_on(Os::Unix, &host, &ReadOpts::default(), &ports).dns,
            vec![ip("192.0.2.53")]
        );
    }

    /// The file is read at every look, so a test changes the network by
    /// writing it; the cheap look sees the same change.
    #[test]
    fn the_file_backend_follows_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("network.json");
        let backend = Backend::File(path.clone());
        let opts = ReadOpts::default();
        std::fs::write(&path, serde_json::to_string(&snapshot()).unwrap()).unwrap();
        let before = read_quick(&backend, &opts);
        assert_eq!(before, read_quick(&backend, &opts));
        let mut other = snapshot();
        other.wifi.as_mut().unwrap().ssid = Some("OtherNet".to_string());
        other.dns = vec![ip("192.0.2.54")];
        std::fs::write(&path, serde_json::to_string(&other).unwrap()).unwrap();
        assert_eq!(read(&backend, &opts), other);
        assert_ne!(before, read_quick(&backend, &opts));
    }

    #[test]
    fn a_missing_file_is_an_unknown_network() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("network.json");
        let backend = Backend::File(path.clone());
        assert_eq!(read(&backend, &ReadOpts::default()), Snapshot::default());
        assert_eq!(read_quick(&backend, &ReadOpts::default()), Quick::default());
        // a file that is not a network is the same
        for text in [
            "",
            "not json",
            "[1, 2]",
            r#"{"primary": {"kind": "wired"}}"#,
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(
                read(&backend, &ReadOpts::default()),
                Snapshot::default(),
                "{text}"
            );
        }
    }

    #[test]
    fn an_unknown_backend_value_is_refused() {
        for value in ["bogus", "file", "file:", "FILE:/x.json", "platform", ""] {
            let error = parse_backend(value).unwrap_err();
            assert!(error.contains("file:<path>"), "{value}: {error}");
            assert!(error.contains(BACKEND_ENV), "{value}: {error}");
        }
        assert_eq!(
            parse_backend("file:/tmp/n.json"),
            Ok(Backend::File(PathBuf::from("/tmp/n.json")))
        );
        // everything after the first `file:` is the path
        assert_eq!(
            parse_backend("file:C:\\n\\n.json"),
            Ok(Backend::File(PathBuf::from("C:\\n\\n.json")))
        );
    }

    #[test]
    fn the_addresses_that_say_which_network_it_is_leave_out_what_changes_by_itself() {
        let list = [
            "2001:db8:0:7:1111:2222:3333:4444",
            "192.0.2.10",
            "fe80::1",
            "::1",
            "2001:db8:0:7:5555:6666:7777:8888",
            "192.0.2.10",
            "fd00:0:0:9:a:b:c:d",
            "198.51.100.7",
            "::",
        ]
        .map(ip);
        assert_eq!(
            network_addresses(list),
            [
                "192.0.2.10",
                "198.51.100.7",
                "2001:db8:0:7::",
                "fd00:0:0:9::"
            ]
            .map(ip)
        );
        assert_eq!(network_addresses([]), Vec::<IpAddr>::new());
    }

    fn adapter(name: &str, kind: windows::AdapterKind, gateway: &str) -> windows::AdapterView {
        windows::AdapterView {
            name: name.to_string(),
            kind,
            up: true,
            gateways: vec![ip(gateway)],
            dns: vec![ip("192.0.2.53")],
            addresses: vec![ip("192.0.2.10")],
            metric_v4: 25,
            metric_v6: 25,
        }
    }

    /// The reader of a platform is chosen by the platform it is asked to read,
    /// not by the one the test runs on: the whole of each is a snapshot here.
    #[test]
    fn each_platform_is_read_by_its_own_reader() {
        use host::testing::FakeHost;

        let wifi = |interface: &str| Wifi {
            interface: interface.to_string(),
            ssid: Some("Example Net".to_string()),
            bssid: Some("00:00:5e:00:53:02".to_string()),
        };
        let expected = |interface: &str, kind: NetKind, wifi: Option<Wifi>| Snapshot {
            primary: Some(Primary {
                interface: interface.to_string(),
                kind,
                routers: vec![ip("192.0.2.1")],
            }),
            wifi,
            dns: vec![ip("192.0.2.53")],
            addresses: vec![ip("192.0.2.10")],
            v4: Some(V4 {
                interface: interface.to_string(),
                address: Some("192.0.2.10".parse().unwrap()),
                router: Some("192.0.2.1".parse().unwrap()),
            }),
            v6: None,
        };

        let windows = FakeHost::default()
            .with_adapter(adapter("Wi-Fi", windows::AdapterKind::Wifi, "192.0.2.1"))
            .with_command(
                &windows::wlan_ask(None).line(),
                "    Name : Wi-Fi\n    SSID : Example Net\n    BSSID : 00:00:5e:00:53:02\n",
            );
        assert_eq!(
            read_on(
                Os::Windows,
                &windows,
                &ReadOpts::default(),
                &PortCache::new()
            ),
            expected("Wi-Fi", NetKind::Wifi, Some(wifi("Wi-Fi")))
        );

        let linux = FakeHost::default()
            .with_file(
                "/proc/net/route",
                "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\n\
                 wlan0\t00000000\t010200C0\t0003\t0\t0\t10\t00000000\n",
            )
            .with_file("/sys/class/net/wlan0/wireless", "")
            .with_file("/sys/class/net/wlan0/operstate", "up\n")
            .with_file("/etc/resolv.conf", "nameserver 192.0.2.53\n")
            .with_address("wlan0", "192.0.2.10")
            .with_command(
                "iw dev wlan0 link",
                "Connected to 00:00:5e:00:53:02 (on wlan0)\n\tSSID: Example Net\n",
            );
        assert_eq!(
            read_on(Os::Unix, &linux, &ReadOpts::default(), &PortCache::new()),
            expected("wlan0", NetKind::Wifi, Some(wifi("wlan0")))
        );

        let mac = FakeHost::default()
            .with_command(
                "route -n get default",
                "    gateway: 192.0.2.1\n  interface: en0\n",
            )
            .with_command(
                "networksetup -listallhardwareports",
                "Hardware Port: Wi-Fi\nDevice: en0\n",
            )
            .with_command(
                "ipconfig getsummary en0",
                "  SSID : Example Net\n  BSSID : 0:0:5e:0:53:2\n",
            )
            .with_file("/etc/resolv.conf", "nameserver 192.0.2.53\n")
            .with_address("en0", "192.0.2.10");
        assert_eq!(
            read_on(Os::MacOs, &mac, &ReadOpts::default(), &PortCache::new()),
            expected("en0", NetKind::Wifi, Some(wifi("en0")))
        );

        // A machine that is one platform's is nothing to the readers of the
        // others (`resolv.conf` is the one thing macOS and Linux share).
        let nothing = Snapshot::default();
        assert_eq!(
            read_on(Os::Windows, &linux, &ReadOpts::default(), &PortCache::new()),
            nothing
        );
        for os in [Os::Unix, Os::MacOs] {
            assert_eq!(
                read_on(os, &windows, &ReadOpts::default(), &PortCache::new()),
                nothing,
                "{os:?}"
            );
        }
    }

    /// What holds on any machine, whatever its network is. Read-only: on
    /// Windows a Wi-Fi adapter that is up has `netsh wlan show interfaces` run,
    /// on the others the programs of the platform that only look.
    fn holds_anywhere(snapshot: &Snapshot) {
        if let Some(primary) = &snapshot.primary {
            assert!(!primary.interface.is_empty(), "{primary:?}");
            assert!(
                primary
                    .routers
                    .iter()
                    .all(|router| !router.is_unspecified()),
                "{primary:?}"
            );
        }
        if let Some(wifi) = &snapshot.wifi {
            assert!(!wifi.interface.is_empty(), "{wifi:?}");
        }
        // sorted, each once, and the interface-specific half of an IPv6 address is not in them
        assert!(
            snapshot.addresses.windows(2).all(|pair| pair[0] < pair[1]),
            "{:?}",
            snapshot.addresses
        );
        for address in &snapshot.addresses {
            if let IpAddr::V6(v6) = address {
                assert_eq!(v6.segments()[4..], [0; 4], "{v6}");
                assert!(!v6.is_unicast_link_local(), "{v6}");
            }
        }
        let mut dns = snapshot.dns.clone();
        dns.dedup();
        assert_eq!(dns, snapshot.dns);
    }

    #[test]
    fn reading_this_machine_does_not_panic() {
        let opts = ReadOpts::default();
        let first = read(&Backend::Platform, &opts);
        holds_anywhere(&first);
        let _ = read_quick(&Backend::Platform, &opts);
        // What is left out never appears: not as the primary interface, not as
        // the Wi-Fi link.
        if let Some(primary) = &first.primary {
            let opts = ReadOpts {
                exclude: vec![primary.interface.clone()],
            };
            let second = read(&Backend::Platform, &opts);
            holds_anywhere(&second);
            assert!(
                second
                    .primary
                    .as_ref()
                    .is_none_or(|other| other.interface != primary.interface),
                "{second:?}"
            );
            assert!(
                second
                    .wifi
                    .as_ref()
                    .is_none_or(|other| other.interface != primary.interface),
                "{second:?}"
            );
        }
    }

    #[test]
    fn the_primary_interface_is_the_first_to_be_asked_about_the_wifi() {
        let wireless = ["wlan0", "wlan1", "wlan2"].map(String::from);
        assert_eq!(
            primary_first(&wireless, Some("wlan1")),
            ["wlan1", "wlan0", "wlan2"]
        );
        assert_eq!(
            primary_first(&wireless, Some("eth0")),
            ["wlan0", "wlan1", "wlan2"]
        );
        assert_eq!(primary_first(&wireless, None), ["wlan0", "wlan1", "wlan2"]);
        assert_eq!(primary_first(&[], Some("eth0")), Vec::<String>::new());
    }

    fn v6(interface: &str, address: &str) -> V6 {
        V6 {
            interface: interface.to_string(),
            address: Some(address.parse().unwrap()),
        }
    }

    /// A loopback, an unspecified and a link-local (APIPA) address are no
    /// address to use; the first one left is.
    #[test]
    fn pick_primary_v4_addr_skips_apipa_loopback_and_unspecified() {
        let list = [
            "127.0.0.1",
            "0.0.0.0",
            "169.254.10.20",
            "198.51.100.7",
            "192.0.2.10",
        ]
        .map(ip);
        assert_eq!(
            pick_primary_v4_addr(list),
            Some("198.51.100.7".parse().unwrap())
        );
        // only APIPA addresses are none
        assert_eq!(
            pick_primary_v4_addr(["169.254.1.2", "169.254.10.20"].map(ip)),
            None
        );
        // an IPv6 address is no IPv4 address
        assert_eq!(pick_primary_v4_addr([ip("2001:db8::1")]), None);
        assert_eq!(pick_primary_v4_addr([]), None);
    }

    /// A global unicast address (`2000::/3`) comes first; a unique local one
    /// when there is none; a NAT64 prefix (`64:ff9b::/96`) is in neither, and
    /// a link-local one is never taken.
    #[test]
    fn pick_primary_v6_addr_prefers_2000_slash_3_over_ula_and_ignores_64_ff9b() {
        assert_eq!(
            pick_primary_v6_addr([ip("64:ff9b::1"), ip("fd00::1")]),
            Some("fd00::1".parse().unwrap())
        );
        assert_eq!(
            pick_primary_v6_addr([ip("fd00::1"), ip("2001:db8::1")]),
            Some("2001:db8::1".parse().unwrap())
        );
        assert_eq!(
            pick_primary_v6_addr([ip("fd00::1")]),
            Some("fd00::1".parse().unwrap())
        );
        assert_eq!(pick_primary_v6_addr([ip("fe80::1")]), None);
        assert_eq!(pick_primary_v6_addr([ip("::1")]), None);
        assert_eq!(pick_primary_v6_addr([ip("192.0.2.10")]), None);
        assert_eq!(pick_primary_v6_addr([]), None);
    }

    /// The two networks differ in the low 64 bits of the IPv6 address alone:
    /// the same network. A prefix, an interface, the IPv4 side or the DNS
    /// servers changing is another one.
    #[test]
    fn snapshot_same_network_masks_v6_host_bits_but_detects_prefix_or_v4_change() {
        let mut first = snapshot();
        first.v6 = Some(v6("en0", "2001:db8:0:7:1111:2222:3333:4444"));
        let mut rotated = first.clone();
        rotated.v6 = Some(v6("en0", "2001:db8:0:7:5555:6666:7777:8888"));
        assert!(first.same_network(&rotated));
        assert_ne!(first, rotated, "the full address is what is kept");

        let mut elsewhere = first.clone();
        elsewhere.v6 = Some(v6("en0", "2001:db8:0:8:1111:2222:3333:4444"));
        assert!(!first.same_network(&elsewhere), "another /64 prefix");

        let mut other_interface = first.clone();
        other_interface.v6 = Some(v6("en5", "2001:db8:0:7:1111:2222:3333:4444"));
        assert!(!first.same_network(&other_interface), "another interface");

        let mut other_v4 = first.clone();
        other_v4.v4 = Some(V4 {
            interface: "en0".to_string(),
            address: Some("192.0.2.11".parse().unwrap()),
            router: Some("192.0.2.1".parse().unwrap()),
        });
        assert!(!first.same_network(&other_v4), "another IPv4 side");

        let mut other_dns = first.clone();
        other_dns.dns = vec![ip("192.0.2.54")];
        assert!(!first.same_network(&other_dns), "another DNS server");
    }

    /// `Quick` keeps the full 128 bits of the IPv6 address, so that a privacy
    /// address rotating its low 64 bits is a change the watch sees.
    #[test]
    fn quick_preserves_full_v6_address_so_privacy_rotation_changes_quick() {
        let mut first = snapshot();
        first.v6 = Some(v6("en0", "2001:db8:0:7:1111:2222:3333:4444"));
        let mut rotated = first.clone();
        rotated.v6 = Some(v6("en0", "2001:db8:0:7:5555:6666:7777:8888"));
        assert!(first.same_network(&rotated));
        assert_ne!(
            first.quick(),
            rotated.quick(),
            "the watch has to see the rotation"
        );
        assert_eq!(
            rotated.quick().v6,
            Some(v6("en0", "2001:db8:0:7:5555:6666:7777:8888"))
        );
    }

    /// An old file that says nothing of `v4` gets one derived from its primary
    /// interface and addresses — without APIPA —, but a file that says
    /// `"v4": null` or has no IPv4 router does not.
    #[test]
    fn file_snapshot_derives_v4_only_when_v4_key_is_omitted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("network.json");
        let backend = Backend::File(path.clone());
        std::fs::write(
            &path,
            r#"{"primary": {"interface": "eth0", "kind": "wired", "routers": ["10.0.0.1"]},
                "addresses": ["169.254.1.1", "192.0.2.5"]}"#,
        )
        .unwrap();
        assert_eq!(
            read(&backend, &ReadOpts::default()).v4,
            Some(V4 {
                interface: "eth0".to_string(),
                address: Some("192.0.2.5".parse().unwrap()),
                router: Some("10.0.0.1".parse().unwrap()),
            })
        );

        // a file of the new shape says what it means, even nothing
        std::fs::write(
            &path,
            r#"{"primary": {"interface": "eth0", "kind": "wired", "routers": ["10.0.0.1"]},
                "addresses": ["192.0.2.5"], "v4": null}"#,
        )
        .unwrap();
        assert_eq!(read(&backend, &ReadOpts::default()).v4, None);

        // an IPv6-only network has no IPv4 side to derive
        std::fs::write(
            &path,
            r#"{"primary": {"interface": "wlan0", "routers": ["fe80::1"]},
                "addresses": ["192.0.2.5"]}"#,
        )
        .unwrap();
        assert_eq!(read(&backend, &ReadOpts::default()).v4, None);
    }
}
