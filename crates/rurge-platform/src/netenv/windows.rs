//! Windows: the adapters the system lists (the `ipconfig` crate asks
//! `GetAdaptersAddresses`, which takes no program and is cheap), and `netsh`
//! for the Wi-Fi link. Everything but the call into the system is compiled on
//! every host.

use super::host::{Ask, Host, say_once};
use super::{
    NetKind, Primary, Quick, ReadOpts, V4, V6, Wifi, network_addresses, parse,
    pick_primary_v4_addr, pick_primary_v6_addr, unique_in_order,
};
use std::ffi::OsStr;
use std::net::IpAddr;

/// What an adapter is, from its interface type.
#[cfg_attr(not(any(windows, test)), allow(dead_code))] // told apart on Windows only
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdapterKind {
    /// IEEE 802.11.
    Wifi,
    /// Ethernet.
    Wired,
    Loopback,
    Tunnel,
    Other,
}

/// What the reader takes from an adapter of the system's list.
#[cfg_attr(not(any(windows, test)), allow(dead_code))] // listed on Windows only
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AdapterView {
    /// The name Windows shows: `Wi-Fi`, `Ethernet`.
    pub name: String,
    pub kind: AdapterKind,
    /// Its operational status is up.
    pub up: bool,
    /// The default gateways, IPv4 and IPv6 together.
    pub gateways: Vec<IpAddr>,
    pub dns: Vec<IpAddr>,
    /// The unicast addresses.
    pub addresses: Vec<IpAddr>,
    pub metric_v4: u32,
    pub metric_v6: u32,
}

/// The default gateways of an adapter that are addresses.
fn gateways(adapter: &AdapterView) -> impl Iterator<Item = IpAddr> + '_ {
    adapter
        .gateways
        .iter()
        .copied()
        .filter(|gateway| !gateway.is_unspecified())
}

/// The adapters that may carry the traffic: up, not a loopback or a tunnel,
/// and not in `exclude`.
fn candidates<'a>(
    adapters: &'a [AdapterView],
    exclude: &'a [String],
) -> impl Iterator<Item = &'a AdapterView> {
    adapters.iter().filter(move |adapter| {
        adapter.up
            && !matches!(adapter.kind, AdapterKind::Loopback | AdapterKind::Tunnel)
            && !exclude.contains(&adapter.name)
    })
}

/// The adapter of the IPv4 default route: the one with an IPv4 default gateway
/// and the lowest IPv4 metric — the first of those when several have it.
pub(crate) fn pick_primary_v4<'a>(
    adapters: &'a [AdapterView],
    exclude: &'a [String],
) -> Option<&'a AdapterView> {
    candidates(adapters, exclude)
        .filter(|adapter| gateways(adapter).any(|gateway| gateway.is_ipv4()))
        .min_by_key(|adapter| adapter.metric_v4)
}

/// The adapter of the IPv6 default route: the one with an IPv6 default gateway
/// and the lowest IPv6 metric — the first of those when several have it.
pub(crate) fn pick_primary_v6<'a>(
    adapters: &'a [AdapterView],
    exclude: &'a [String],
) -> Option<&'a AdapterView> {
    candidates(adapters, exclude)
        .filter(|adapter| gateways(adapter).any(|gateway| gateway.is_ipv6()))
        .min_by_key(|adapter| adapter.metric_v6)
}

/// The adapter the traffic leaves by: the IPv4 one, else the IPv6 one. The
/// reader asks for each side on its own; this is what the tests of the split
/// read as one.
#[cfg(test)]
pub(crate) fn pick_primary<'a>(
    adapters: &'a [AdapterView],
    exclude: &'a [String],
) -> Option<&'a AdapterView> {
    pick_primary_v4(adapters, exclude).or_else(|| pick_primary_v6(adapters, exclude))
}

/// The gateways of the primary adapter: the IPv4 ones first, then the IPv6
/// ones.
fn routers(adapter: &AdapterView) -> Vec<IpAddr> {
    let mut routers: Vec<IpAddr> = Vec::new();
    for gateway in gateways(adapter)
        .filter(IpAddr::is_ipv4)
        .chain(gateways(adapter).filter(IpAddr::is_ipv6))
    {
        if !routers.contains(&gateway) {
            routers.push(gateway);
        }
    }
    routers
}

pub(crate) fn quick(host: &dyn Host, opts: &ReadOpts) -> Quick {
    let adapters = host.adapters();
    let v4_adapter = pick_primary_v4(&adapters, &opts.exclude);
    let v6_adapter = pick_primary_v6(&adapters, &opts.exclude);
    let primary = v4_adapter.or(v6_adapter);
    let mut wireless: Vec<String> = adapters
        .iter()
        .filter(|adapter| {
            adapter.kind == AdapterKind::Wifi && adapter.up && !opts.exclude.contains(&adapter.name)
        })
        .map(|adapter| adapter.name.clone())
        .collect();
    wireless.sort();
    wireless.dedup();
    Quick {
        primary: primary.map(|adapter| Primary {
            interface: adapter.name.clone(),
            kind: match adapter.kind {
                AdapterKind::Wifi => NetKind::Wifi,
                AdapterKind::Wired => NetKind::Wired,
                AdapterKind::Loopback | AdapterKind::Tunnel | AdapterKind::Other => NetKind::Other,
            },
            routers: routers(adapter),
        }),
        dns: primary.map_or_else(Vec::new, |adapter| unique_in_order(&adapter.dns)),
        addresses: network_addresses(
            primary
                .into_iter()
                .flat_map(|a| a.addresses.iter().copied()),
        ),
        v4: v4_adapter.map(|adapter| V4 {
            interface: adapter.name.clone(),
            address: pick_primary_v4_addr(adapter.addresses.iter().copied()),
            router: gateways(adapter).find_map(|gateway| match gateway {
                IpAddr::V4(router) => Some(router),
                IpAddr::V6(_) => None,
            }),
        }),
        v6: v6_adapter.map(|adapter| V6 {
            interface: adapter.name.clone(),
            address: pick_primary_v6_addr(adapter.addresses.iter().copied()),
        }),
        wireless,
    }
}

/// Which of the wireless adapters that are up the Wi-Fi link is on: the one
/// `netsh` names (the word is in English only), else the primary, else the
/// first.
pub(crate) fn wifi_interface(
    wireless: &[String],
    primary: Option<&str>,
    named: Option<&str>,
) -> Option<String> {
    named
        .and_then(|named| {
            wireless
                .iter()
                .find(|name| name.eq_ignore_ascii_case(named))
        })
        .or_else(|| primary.and_then(|primary| wireless.iter().find(|name| *name == primary)))
        .or_else(|| wireless.first())
        .cloned()
}

/// Whether `path` is a drive, a colon and a backslash, and then names between
/// backslashes, each of letters (of any alphabet), digits, `_`, `-` and `.`,
/// none empty, `.` or `..`. Nothing `cmd` reads as more than a part of a name
/// is in such a path: not a space, a quote, `&`, `%`, `^`, `|`, `<`, `>`, `(`,
/// `)`, `;`, `,` or `=`.
fn is_plain_path(path: &str) -> bool {
    let mut chars = path.chars();
    let on_a_drive = matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(drive), Some(':'), Some('\\')) if drive.is_ascii_alphabetic()
    );
    // the three characters of the drive are ASCII: the names begin at byte 3
    on_a_drive
        && path[3..].split('\\').all(|name| {
            !matches!(name, "" | "." | "..")
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        })
}

/// The Windows directory: `SystemRoot`, or `C:\Windows` when the machine does
/// not say (as `dns::hosts_path_for` has it). It goes into a command line that
/// `cmd` reads, so a value that is more than a plain path (see
/// [`is_plain_path`]) is taken for a variable that is not set.
fn windows_directory(system_root: Option<&OsStr>) -> String {
    system_root
        .and_then(OsStr::to_str)
        .map(|root| root.trim_end_matches('\\'))
        .filter(|root| is_plain_path(root))
        .unwrap_or("C:\\Windows")
        .to_string()
}

/// The question to `netsh`, put through `cmd`.
///
/// `netsh` writes in the code page of its console and in the language of the
/// system — Chinese in GBK on a Chinese Windows —, which are neither UTF-8 nor
/// the keys read here; a console of the code page 65001 gets English and UTF-8
/// from it. The console is one of `cmd`'s own (`run_with_timeout` starts a
/// program without ours), so the terminal of the user keeps its code page.
///
/// `cmd` looks for a program named without a path in the current directory
/// before the rest of the search path, and that directory is one anybody may
/// have written to — where rurge runs elevated, a program put there is run
/// with its rights. So `cmd`, `chcp` and `netsh` are all named by their paths
/// in the Windows directory (`system_root` is the `SystemRoot` of the
/// machine), and the variable `NoDefaultCurrentDirectoryInExePath` keeps the
/// current directory out of the search for anything `cmd` still looks for.
pub(crate) fn wlan_ask(system_root: Option<&OsStr>) -> Ask {
    let system32 = format!("{}\\System32", windows_directory(system_root));
    let cmd = format!("{system32}\\cmd.exe");
    let script =
        format!("{system32}\\chcp.com 65001 >nul & {system32}\\netsh.exe wlan show interfaces");
    Ask::new(&[&cmd, "/d", "/c", &script]).with_env("NoDefaultCurrentDirectoryInExePath", "1")
}

/// The Wi-Fi link: asked about when a wireless adapter is up.
pub(crate) fn wifi(host: &dyn Host, quick: &Quick) -> Option<Wifi> {
    if quick.wireless.is_empty() {
        return None;
    }
    let link = host
        .run(&wlan_ask(host.var("SystemRoot").as_deref()))
        .and_then(|text| parse::netsh_wlan(&text));
    let primary = quick
        .primary
        .as_ref()
        .map(|primary| primary.interface.as_str());
    let named = link.as_ref().and_then(|link| link.name.as_deref());
    let interface = wifi_interface(&quick.wireless, primary, named)?;
    if link.as_ref().is_none_or(|link| link.ssid.is_none()) {
        say_once("wifi-name", || {
            tracing::debug!(
                "a Wi-Fi adapter is up but Windows gives no name for the network (it wants the \
                 permission to see where the machine is); SSID and BSSID conditions will not match"
            );
        });
    }
    let (ssid, bssid) = link.map_or((None, None), |link| (link.ssid, link.bssid));
    Some(Wifi {
        interface,
        ssid,
        bssid,
    })
}

/// The adapters Windows lists.
#[cfg(windows)]
pub(super) fn system_adapters() -> Vec<AdapterView> {
    // `ipconfig` panics on an operational status that is not one of the seven
    // it knows, so it runs on a thread of its own and a panic there is a list
    // that could not be read.
    let read = std::thread::Builder::new()
        .name("rurge-adapters".to_string())
        .spawn(|| {
            ipconfig::get_adapters()
                .map(|adapters| adapters.iter().map(view).collect::<Vec<AdapterView>>())
        });
    let outcome = match read {
        Ok(thread) => thread.join(),
        Err(e) => {
            say_once("adapters-thread", || {
                tracing::debug!(reason = ?e.kind(), "cannot start the thread that lists the network adapters");
            });
            return Vec::new();
        }
    };
    match outcome {
        Ok(Ok(adapters)) => adapters,
        Ok(Err(e)) => {
            say_once("adapters", || {
                tracing::debug!(error = %e, "cannot list the network adapters");
            });
            Vec::new()
        }
        Err(_) => {
            say_once("adapters-panic", || {
                tracing::debug!(
                    "the library that lists the network adapters panicked; they are taken as unknown"
                );
            });
            Vec::new()
        }
    }
}

#[cfg(not(windows))]
pub(super) fn system_adapters() -> Vec<AdapterView> {
    Vec::new()
}

#[cfg(windows)]
fn view(adapter: &ipconfig::Adapter) -> AdapterView {
    use ipconfig::{IfType, OperStatus};

    AdapterView {
        name: adapter.friendly_name().to_string(),
        kind: match adapter.if_type() {
            IfType::Ieee80211 => AdapterKind::Wifi,
            IfType::EthernetCsmacd => AdapterKind::Wired,
            IfType::SoftwareLoopback => AdapterKind::Loopback,
            IfType::Tunnel => AdapterKind::Tunnel,
            _ => AdapterKind::Other,
        },
        up: adapter.oper_status() == OperStatus::IfOperStatusUp,
        gateways: adapter.gateways().to_vec(),
        dns: adapter.dns_servers().to_vec(),
        addresses: adapter.ip_addresses().to_vec(),
        metric_v4: adapter.ipv4_metric(),
        metric_v6: adapter.ipv6_metric(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::host::testing::FakeHost;
    use super::super::{V4, V6};
    use super::*;

    fn adapter(
        name: &str,
        kind: AdapterKind,
        up: bool,
        gateways: &[&str],
        metric: u32,
    ) -> AdapterView {
        AdapterView {
            name: name.to_string(),
            kind,
            up,
            gateways: gateways.iter().map(|g| g.parse().unwrap()).collect(),
            dns: Vec::new(),
            addresses: Vec::new(),
            metric_v4: metric,
            metric_v6: metric,
        }
    }

    fn exclude(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn name_of(primary: Option<&AdapterView>) -> Option<&str> {
        primary.map(|adapter| adapter.name.as_str())
    }

    #[test]
    fn the_adapter_with_the_lowest_ipv4_metric_that_has_a_gateway_is_primary() {
        let adapters = [
            adapter("Wi-Fi", AdapterKind::Wifi, true, &["198.51.100.1"], 50),
            adapter("Ethernet", AdapterKind::Wired, true, &["192.0.2.1"], 25),
            adapter("Ethernet 2", AdapterKind::Wired, true, &["203.0.113.1"], 25),
        ];
        // the first of two with the same metric
        assert_eq!(name_of(pick_primary(&adapters, &[])), Some("Ethernet"));
        assert_eq!(
            name_of(pick_primary(
                &adapters,
                &exclude(&["Ethernet", "Ethernet 2"])
            )),
            Some("Wi-Fi")
        );
    }

    /// A loopback, a tunnel, an adapter that is not up, one that is left out
    /// and one that has no gateway are all in the list ahead of the one that
    /// is used, with the lower metrics.
    #[test]
    fn what_cannot_carry_the_traffic_is_not_primary() {
        let adapters = [
            adapter("Loopback", AdapterKind::Loopback, true, &["192.0.2.254"], 1),
            adapter("Teredo", AdapterKind::Tunnel, true, &["192.0.2.253"], 2),
            adapter("Cable", AdapterKind::Wired, false, &["192.0.2.252"], 3),
            adapter("Virtual", AdapterKind::Wired, true, &["192.0.2.251"], 4),
            adapter("Internal", AdapterKind::Wired, true, &[], 5),
            adapter("Wi-Fi", AdapterKind::Wifi, true, &["198.51.100.1"], 50),
        ];
        assert_eq!(
            name_of(pick_primary(&adapters, &exclude(&["Virtual"]))),
            Some("Wi-Fi")
        );
        assert_eq!(pick_primary(&adapters[..5], &exclude(&["Virtual"])), None);
        assert_eq!(pick_primary(&[], &[]), None);
    }

    /// A gateway of `::` or `0.0.0.0` is no gateway.
    #[test]
    fn an_unspecified_gateway_is_no_gateway() {
        let adapters = [adapter(
            "Ethernet",
            AdapterKind::Wired,
            true,
            &["0.0.0.0", "::"],
            25,
        )];
        assert_eq!(pick_primary(&adapters, &[]), None);
    }

    /// The IPv4 default route comes first; the IPv6 one decides only when no
    /// adapter has an IPv4 gateway, and by the IPv6 metric.
    #[test]
    fn without_an_ipv4_gateway_the_ipv6_one_decides() {
        let mut a = adapter("Ethernet", AdapterKind::Wired, true, &["fe80::1"], 10);
        a.metric_v6 = 90;
        let mut b = adapter("Wi-Fi", AdapterKind::Wifi, true, &["fe80::2"], 20);
        b.metric_v6 = 40;
        let both = [a.clone(), b.clone()];
        assert_eq!(name_of(pick_primary(&both, &[])), Some("Wi-Fi"));
        // an IPv4 gateway on the adapter with the worse metric still wins
        let mut c = adapter("Cellular", AdapterKind::Other, true, &["192.0.2.9"], 900);
        c.metric_v6 = 900;
        let three = [a, b, c];
        assert_eq!(name_of(pick_primary(&three, &[])), Some("Cellular"));
    }

    fn with(mut adapter: AdapterView, dns: &[&str], addresses: &[&str]) -> AdapterView {
        adapter.dns = dns.iter().map(|d| d.parse().unwrap()).collect();
        adapter.addresses = addresses.iter().map(|a| a.parse().unwrap()).collect();
        adapter
    }

    #[test]
    fn the_primary_adapter_gives_its_routers_dns_servers_and_addresses() {
        let ethernet = with(
            adapter(
                "Ethernet",
                AdapterKind::Wired,
                true,
                &["fe80::1", "192.0.2.1"],
                25,
            ),
            &["192.0.2.53", "2001:db8::53", "192.0.2.53"],
            &[
                "192.0.2.10",
                "fe80::aaaa:1",
                "2001:db8:0:7:1111:2222:3333:4444",
                "2001:db8:0:7:5555:6666:7777:8888",
            ],
        );
        let wifi = adapter("Wi-Fi", AdapterKind::Wifi, true, &["198.51.100.1"], 50);
        let host = FakeHost::default()
            .with_adapter(ethernet)
            .with_adapter(wifi);
        let quick = quick(&host, &ReadOpts::default());
        assert_eq!(
            quick.primary,
            Some(Primary {
                interface: "Ethernet".to_string(),
                kind: NetKind::Wired,
                // the IPv4 gateway first
                routers: vec!["192.0.2.1".parse().unwrap(), "fe80::1".parse().unwrap()],
            })
        );
        // in the order the adapter lists them, each once
        assert_eq!(
            quick.dns,
            ["192.0.2.53", "2001:db8::53"].map(|d| d.parse::<IpAddr>().unwrap())
        );
        // what says which network it is: the IPv4 address, and the prefix of the IPv6 ones
        assert_eq!(
            quick.addresses,
            ["192.0.2.10", "2001:db8:0:7::"].map(|a| a.parse::<IpAddr>().unwrap())
        );
        // a wireless adapter that is up, though it is not the primary one
        assert_eq!(quick.wireless, ["Wi-Fi"]);
    }

    #[test]
    fn the_kind_of_the_primary_follows_the_adapter() {
        for (kind, expected) in [
            (AdapterKind::Wifi, NetKind::Wifi),
            (AdapterKind::Wired, NetKind::Wired),
            (AdapterKind::Other, NetKind::Other),
        ] {
            let host =
                FakeHost::default().with_adapter(adapter("A", kind, true, &["192.0.2.1"], 1));
            let primary = quick(&host, &ReadOpts::default()).primary.unwrap();
            assert_eq!(primary.kind, expected, "{kind:?}");
        }
    }

    #[test]
    fn no_usable_adapter_is_an_unknown_network() {
        let host = FakeHost::default();
        assert_eq!(quick(&host, &ReadOpts::default()), Quick::default());
        // adapters that are down, or without a gateway, are not a network, and a
        // wireless one that is not up is not a link to ask about
        let host = FakeHost::default()
            .with_adapter(adapter(
                "Wi-Fi",
                AdapterKind::Wifi,
                false,
                &["192.0.2.1"],
                1,
            ))
            .with_adapter(adapter("Ethernet", AdapterKind::Wired, true, &[], 1));
        assert_eq!(quick(&host, &ReadOpts::default()), Quick::default());
    }

    /// What is left out is neither the primary adapter nor a link to ask about.
    #[test]
    fn an_excluded_adapter_is_neither_primary_nor_wireless() {
        let host = FakeHost::default()
            .with_adapter(adapter("Wi-Fi", AdapterKind::Wifi, true, &["192.0.2.1"], 1))
            .with_adapter(adapter("Wi-Fi 2", AdapterKind::Wifi, true, &[], 1));
        let opts = ReadOpts {
            exclude: exclude(&["Wi-Fi"]),
        };
        let quick = quick(&host, &opts);
        assert_eq!(quick.primary, None);
        assert_eq!(quick.wireless, ["Wi-Fi 2"]);
    }

    const NETSH: &str = "\
    Name                   : Wi-Fi\n\
    State                  : connected\n\
    SSID                   : ExampleNet\n\
    BSSID                  : 00:00:5e:00:53:02\n";

    /// The question the fake machine is asked when it does not say where
    /// Windows is, as it names it.
    fn wlan() -> String {
        wlan_ask(None).line()
    }

    /// Without the code page the question gets the answer of the system's own
    /// language and code page (GBK, and the keys translated). A program named
    /// without a path is looked for by `cmd` in the current directory first —
    /// a directory anybody may have written to, and rurge runs elevated in
    /// the enhanced mode —, so `cmd`, `chcp` and `netsh` are all named by
    /// their paths in the Windows directory, and the variable keeps the
    /// current directory out of the search for anything `cmd` still looks for.
    #[test]
    fn netsh_is_asked_by_absolute_path_in_a_console_of_utf_8() {
        let ask = wlan_ask(Some(OsStr::new("D:\\Win")));
        assert_eq!(
            ask.words,
            [
                "D:\\Win\\System32\\cmd.exe",
                "/d",
                "/c",
                "D:\\Win\\System32\\chcp.com 65001 >nul & D:\\Win\\System32\\netsh.exe wlan show interfaces",
            ]
        );
        assert_eq!(
            ask.env,
            [(
                "NoDefaultCurrentDirectoryInExePath".to_string(),
                "1".to_string()
            )]
        );
        // as the fake machine is told it: the variable, then the words
        assert_eq!(
            ask.line(),
            "NoDefaultCurrentDirectoryInExePath=1 D:\\Win\\System32\\cmd.exe /d /c \
             D:\\Win\\System32\\chcp.com 65001 >nul & D:\\Win\\System32\\netsh.exe wlan show interfaces"
        );
    }

    #[test]
    fn the_windows_directory_is_the_system_root_or_c_windows() {
        let root = |value: Option<&str>| windows_directory(value.map(OsStr::new));
        assert_eq!(root(Some("C:\\WINDOWS")), "C:\\WINDOWS");
        // a backslash at the end is no part of it
        assert_eq!(root(Some("D:\\Win\\")), "D:\\Win");
        // as `dns::hosts_path_for` has it when the variable is not set
        assert_eq!(root(None), "C:\\Windows");
        assert_eq!(root(Some("")), "C:\\Windows");
        // letters of other alphabets are letters
        assert_eq!(root(Some("D:\\Fen\u{ea}tres")), "D:\\Fen\u{ea}tres");
        assert_eq!(wlan_ask(None).words[0], "C:\\Windows\\System32\\cmd.exe");
    }

    /// The Windows directory goes into a command line `cmd` reads, so a value
    /// that is more than a path — a space, a quote, an `&`, a `%`, a name that
    /// stays or goes up, a path that is not on a drive — is taken for a
    /// variable that is not set: nothing in it is ever read as a command.
    #[test]
    fn a_system_root_that_is_not_a_plain_path_is_not_used() {
        for root in [
            "Windows",
            "C:Windows",
            "C:\\",
            "\\\\server\\share\\Windows",
            "C:\\Windows & calc",
            "C:\\Win dows",
            "\"C:\\Windows\"",
            "C:\\Windows%x%",
            "C:\\Windows\\..\\Other",
            "C:\\Windows\\.",
            "C:\\\\Windows",
            "C:\\Win;dows",
            "C:\\Win,dows",
            "C:\\Win=dows",
            "C:\\Win(dows)",
            "C:\\Win^dows",
            "C:\\Windows|x",
            "C:\\Windows>x",
            "C:\\Windows<x",
        ] {
            assert_eq!(
                windows_directory(Some(OsStr::new(root))),
                "C:\\Windows",
                "{root}"
            );
        }
    }

    /// The reader asks with the directory the machine says Windows is in.
    #[test]
    fn netsh_is_asked_where_the_machine_says_windows_is() {
        let asked = wlan_ask(Some(OsStr::new("D:\\Win"))).line();
        let host = FakeHost::default()
            .with_var("SystemRoot", "D:\\Win")
            .with_adapter(adapter("Wi-Fi", AdapterKind::Wifi, true, &["192.0.2.1"], 1))
            .with_command(&asked, NETSH);
        let quick = quick(&host, &ReadOpts::default());
        assert_eq!(
            wifi(&host, &quick).and_then(|link| link.ssid).as_deref(),
            Some("ExampleNet")
        );
        assert_eq!(host.calls(), [asked]);
    }

    fn wireless_host() -> FakeHost {
        FakeHost::default()
            .with_adapter(adapter("Wi-Fi", AdapterKind::Wifi, true, &["192.0.2.1"], 1))
            .with_command(&wlan(), NETSH)
    }

    #[test]
    fn a_wireless_adapter_that_is_up_is_asked_about_its_network() {
        let host = wireless_host();
        let quick = quick(&host, &ReadOpts::default());
        assert_eq!(
            wifi(&host, &quick),
            Some(Wifi {
                interface: "Wi-Fi".to_string(),
                ssid: Some("ExampleNet".to_string()),
                bssid: Some("00:00:5e:00:53:02".to_string()),
            })
        );
        assert_eq!(host.calls(), [wlan()]);
    }

    /// No wireless adapter is up: there is no link, and `netsh` is not run.
    #[test]
    fn without_a_wireless_adapter_that_is_up_netsh_is_not_run() {
        let host = FakeHost::default()
            .with_adapter(adapter(
                "Ethernet",
                AdapterKind::Wired,
                true,
                &["192.0.2.1"],
                1,
            ))
            .with_adapter(adapter("Wi-Fi", AdapterKind::Wifi, false, &[], 1))
            .with_command(&wlan(), NETSH);
        let quick = quick(&host, &ReadOpts::default());
        assert_eq!(wifi(&host, &quick), None);
        assert_eq!(host.calls(), Vec::<String>::new());
    }

    /// Windows that will not say the name of the network (no permission to see
    /// where the machine is) or a `netsh` that does not run: the adapter is
    /// up, so there is a link, and nothing is known of its name.
    #[test]
    fn a_link_whose_name_cannot_be_read_is_a_link_without_a_name() {
        let silent =
            "Network shell commands need location permission to access WLAN information.\n";
        for host in [
            FakeHost::default()
                .with_adapter(adapter("Wi-Fi", AdapterKind::Wifi, true, &["192.0.2.1"], 1))
                .with_command(&wlan(), silent),
            FakeHost::default().with_adapter(adapter(
                "Wi-Fi",
                AdapterKind::Wifi,
                true,
                &["192.0.2.1"],
                1,
            )),
        ] {
            let quick = quick(&host, &ReadOpts::default());
            assert_eq!(
                wifi(&host, &quick),
                Some(Wifi {
                    interface: "Wi-Fi".to_string(),
                    ssid: None,
                    bssid: None,
                })
            );
        }
    }

    #[test]
    fn the_link_is_on_the_adapter_netsh_names() {
        let wireless = ["Wi-Fi", "Wi-Fi 2", "Wi-Fi 3"].map(String::from);
        // the word is in English only: matched without regard to case
        assert_eq!(
            wifi_interface(&wireless, Some("Wi-Fi"), Some("wi-fi 2")).as_deref(),
            Some("Wi-Fi 2")
        );
        // not named, or named as an adapter that is not up: the primary one
        assert_eq!(
            wifi_interface(&wireless, Some("Wi-Fi 3"), None).as_deref(),
            Some("Wi-Fi 3")
        );
        assert_eq!(
            wifi_interface(&wireless, Some("Wi-Fi 3"), Some("Local Area Connection* 1")).as_deref(),
            Some("Wi-Fi 3")
        );
        // the primary one is not wireless: the first
        assert_eq!(
            wifi_interface(&wireless, Some("Ethernet"), None).as_deref(),
            Some("Wi-Fi")
        );
        assert_eq!(wifi_interface(&[], Some("Wi-Fi"), Some("Wi-Fi")), None);
    }

    /// The IPv4 default route and the IPv6 one may leave by different
    /// adapters: each side says its own interface and address, while the
    /// primary interface is still the IPv4 one.
    #[test]
    fn windows_quick_dual_stack_separate_adapters_fills_v4_and_v6() {
        let mut ethernet = adapter("Ethernet", AdapterKind::Wired, true, &["192.0.2.1"], 25);
        ethernet.addresses = ["169.254.1.2", "192.0.2.10"]
            .map(|address| address.parse().unwrap())
            .to_vec();
        ethernet.metric_v6 = 900;
        let mut wifi = adapter("Wi-Fi", AdapterKind::Wifi, true, &["fe80::1"], 900);
        wifi.metric_v6 = 40;
        wifi.addresses = ["fe80::1", "fd00::5", "2001:db8::9"]
            .map(|address| address.parse().unwrap())
            .to_vec();
        let host = FakeHost::default()
            .with_adapter(ethernet)
            .with_adapter(wifi);

        let seen = quick(&host, &ReadOpts::default());
        assert_eq!(
            seen.primary
                .as_ref()
                .map(|primary| primary.interface.as_str()),
            Some("Ethernet")
        );
        assert_eq!(
            seen.v4,
            Some(V4 {
                interface: "Ethernet".to_string(),
                address: Some("192.0.2.10".parse().unwrap()),
                router: Some("192.0.2.1".parse().unwrap()),
            })
        );
        assert_eq!(
            seen.v6,
            Some(V6 {
                interface: "Wi-Fi".to_string(),
                address: Some("2001:db8::9".parse().unwrap()),
            })
        );
    }

    /// Without an IPv4 gateway there is no IPv4 side, and a link-local IPv6
    /// address is no address to use though the interface is the IPv6 one.
    #[test]
    fn windows_quick_ipv6_only_and_link_local_only_behavior() {
        let mut ipv6_only = adapter("Wi-Fi", AdapterKind::Wifi, true, &["fe80::1"], 900);
        ipv6_only.metric_v6 = 40;
        ipv6_only.addresses = ["2001:db8::9"].map(|a| a.parse().unwrap()).to_vec();
        let seen = quick(
            &FakeHost::default().with_adapter(ipv6_only),
            &ReadOpts::default(),
        );
        assert_eq!(seen.v4, None);
        assert_eq!(
            seen.v6,
            Some(V6 {
                interface: "Wi-Fi".to_string(),
                address: Some("2001:db8::9".parse().unwrap()),
            })
        );

        let mut link_local = adapter("Ethernet", AdapterKind::Wired, true, &["fe80::1"], 900);
        link_local.metric_v6 = 40;
        link_local.addresses = ["fe80::9"].map(|a| a.parse().unwrap()).to_vec();
        let seen = quick(
            &FakeHost::default().with_adapter(link_local),
            &ReadOpts::default(),
        );
        assert_eq!(seen.v4, None);
        assert_eq!(
            seen.v6,
            Some(V6 {
                interface: "Ethernet".to_string(),
                address: None,
            })
        );
    }
}
