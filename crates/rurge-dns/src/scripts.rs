//! The host a `[Host]` `script:` entry runs its script through (phase 5 M3
//! design 4.2, 6.2, 10.5): the resolver hands the script's name and the domain,
//! and the host answers with addresses, servers to ask, or the standard
//! resolution. When no host is injected (offline CLI commands), `script:`
//! entries remain in `HostMap` and fall back to standard resolution with a
//! debug note rather than matching later `[Host]` entries.

use rurge_net::BoxFuture;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

/// What the host says of one run of the script a `[Host]` `script:` entry
/// names (phase 5 M3 design 4.2, 6.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DnsAnswer {
    /// At least one address. Kept in the cache for `ttl` when it is given and
    /// more than zero (design 6.3).
    Addresses {
        addrs: Vec<IpAddr>,
        ttl: Option<Duration>,
    },
    /// Plain DNS servers to ask, at least one: the engine's host puts each
    /// address the script gives on port 53 (design 10.4), a test its own
    /// server's.
    Servers(Vec<SocketAddr>),
    /// Back to the standard resolution, with why.
    Standard(String),
}

/// Runs the `dns` script of a name for a domain; implemented by the engine's
/// script host in production and by test doubles in unit tests. No time limit
/// of its own: the script's `timeout` bounds it (design 4.1).
pub trait DnsScripts: Send + Sync {
    /// A lookup made by a script's own HTTP request must not wait on a
    /// script already in flight, even when it would never start a new run.
    fn skip_reason(&self) -> Option<&'static str> {
        None
    }

    fn run<'a>(&'a self, name: &'a str, domain: &'a str) -> BoxFuture<'a, DnsAnswer>;
}
