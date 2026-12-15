//! `$httpClient`'s cookie jar (phase 5 M4 design 7.5): one bucket a script,
//! in memory only, RFC 6265's smallest useful subset.
//!
//! Nothing here ever reaches a disk, a log line or a `Debug` output: the jar
//! prints how many buckets and cookies it holds and nothing else, because a
//! cookie value is a credential as often as not (phase 5 design P5-D24).

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};
use url::{Host, Url};

/// The most one cookie's name and value may weigh (design 7.5; RFC 6265 6.1).
pub const COOKIE_MAX_BYTES: usize = 4096;

/// How many cookies one domain of one script may keep (design 7.5).
pub const COOKIES_PER_DOMAIN: usize = 50;

/// How many cookies one script may keep (design 7.5).
pub const COOKIES_PER_SCRIPT: usize = 1000;

/// How many script buckets the jar may hold (design 7.5).
pub const COOKIE_MAX_SCRIPTS: usize = 256;

/// The jar's four bounds, so that the tests can stand on their edges without
/// building a thousand cookies (design 7.5).
#[derive(Clone, Copy, Debug)]
struct Limits {
    cookie_max_bytes: usize,
    per_domain: usize,
    per_script: usize,
    max_scripts: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            cookie_max_bytes: COOKIE_MAX_BYTES,
            per_domain: COOKIES_PER_DOMAIN,
            per_script: COOKIES_PER_SCRIPT,
            max_scripts: COOKIE_MAX_SCRIPTS,
        }
    }
}

/// One stored cookie (design 7.5).
#[derive(Clone, Debug)]
struct Cookie {
    domain: String,
    /// Stored from a `Set-Cookie` without `Domain=`: it matches its host and
    /// no other, not even a subdomain.
    host_only: bool,
    path: String,
    name: String,
    value: String,
    secure: bool,
    /// `None` is a session cookie, kept until the process ends.
    expires: Option<DateTime<Utc>>,
    /// When it was first stored: the order of the `Cookie` header and the last
    /// tie-breaker of every eviction.
    created: u64,
    /// When it last matched something: the first tie-breaker of an eviction.
    accessed: u64,
}

/// One script's cookies, and when the bucket itself last matched.
#[derive(Debug, Default)]
struct Bucket {
    cookies: Vec<Cookie>,
    accessed: u64,
}

/// Everything the jar holds.
#[derive(Debug, Default)]
struct State {
    buckets: HashMap<String, Bucket>,
    /// The stamp the next stored or matched cookie takes; it only grows.
    stamp: u64,
}

/// The cookies `$httpClient` keeps for the scripts, one bucket a script
/// (design 7.5).
#[derive(Default)]
pub struct CookieJar {
    limits: Limits,
    state: Mutex<State>,
}

impl CookieJar {
    /// An empty jar with the bounds of design 7.5.
    pub fn new() -> Self {
        CookieJar::default()
    }

    /// A jar with other bounds, for the tests' three evictions (design 7.5).
    #[allow(dead_code)]
    pub(crate) fn with_limits(
        cookie_max_bytes: usize,
        per_domain: usize,
        per_script: usize,
        max_scripts: usize,
    ) -> Self {
        CookieJar {
            limits: Limits {
                cookie_max_bytes,
                per_domain,
                per_script,
                max_scripts,
            },
            state: Mutex::new(State::default()),
        }
    }

    /// The jar's lock; a panic while holding it leaves the cookies as they
    /// were, not the jar unusable.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Stores what one response's `Set-Cookie` headers say, for the bucket of
    /// `script`, as they are read for `url` at `now` (design 7.5).
    pub fn store_from_headers(
        &self,
        script: &str,
        url: &Url,
        set_cookies: &[&[u8]],
        now: DateTime<Utc>,
    ) {
        let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
            return;
        };
        let host_is_ip = matches!(url.host(), Some(Host::Ipv4(_) | Host::Ipv6(_)));
        let default_path = default_path(url.path());
        let limits = self.limits;
        let mut state = self.lock();
        for line in set_cookies {
            let Some(spec) = read_set_cookie(line, &host, host_is_ip, &default_path, limits, now)
            else {
                continue;
            };
            let stamp = state.next_stamp();
            if spec.delete {
                if let Some(bucket) = state.buckets.get_mut(script) {
                    bucket.cookies.retain(|cookie| {
                        !(cookie.domain == spec.domain
                            && cookie.path == spec.path
                            && cookie.name == spec.name)
                    });
                }
                continue;
            }
            // A new script's bucket costs the least recently used one.
            if !state.buckets.contains_key(script) {
                if limits.max_scripts == 0 {
                    return;
                }
                while state.buckets.len() >= limits.max_scripts {
                    let victim = state
                        .buckets
                        .iter()
                        .min_by_key(|(_, bucket)| bucket.accessed)
                        .map(|(name, _)| name.clone());
                    match victim {
                        Some(name) => {
                            state.buckets.remove(&name);
                        }
                        None => break,
                    }
                }
                state.buckets.insert(script.to_string(), Bucket::default());
            }
            let bucket = state.buckets.get_mut(script).expect("the bucket is there");
            bucket.accessed = stamp;
            bucket
                .cookies
                .retain(|cookie| cookie.expires.is_none_or(|when| when > now));
            let same = bucket.cookies.iter().position(|cookie| {
                cookie.domain == spec.domain && cookie.path == spec.path && cookie.name == spec.name
            });
            match same {
                // RFC 6265 5.3: an existing cookie keeps when it was created.
                Some(index) => {
                    let cookie = &mut bucket.cookies[index];
                    cookie.value = spec.value;
                    cookie.host_only = spec.host_only;
                    cookie.secure = spec.secure;
                    cookie.expires = spec.expires;
                    cookie.accessed = stamp;
                }
                None => {
                    bucket.cookies.push(Cookie {
                        domain: spec.domain.clone(),
                        host_only: spec.host_only,
                        path: spec.path.clone(),
                        name: spec.name,
                        value: spec.value,
                        secure: spec.secure,
                        expires: spec.expires,
                        created: stamp,
                        accessed: stamp,
                    });
                    while bucket
                        .cookies
                        .iter()
                        .filter(|cookie| cookie.domain == spec.domain)
                        .count()
                        > limits.per_domain
                    {
                        match eviction_index(&bucket.cookies, Some(&spec.domain)) {
                            Some(index) => {
                                bucket.cookies.remove(index);
                            }
                            None => break,
                        }
                    }
                    while bucket.cookies.len() > limits.per_script {
                        match eviction_index(&bucket.cookies, None) {
                            Some(index) => {
                                bucket.cookies.remove(index);
                            }
                            None => break,
                        }
                    }
                }
            }
        }
    }

    /// The `Cookie` header to send for `url` from the bucket of `script` at
    /// `now`, or `None` when nothing matches (design 7.5).
    pub fn header_for(&self, script: &str, url: &Url, now: DateTime<Utc>) -> Option<String> {
        let host = url.host_str()?.to_ascii_lowercase();
        let path = url.path();
        let secure = url.scheme().eq_ignore_ascii_case("https");
        let mut state = self.lock();
        let stamp = state.next_stamp();
        let bucket = state.buckets.get_mut(script)?;
        bucket.accessed = stamp;
        bucket
            .cookies
            .retain(|cookie| cookie.expires.is_none_or(|when| when > now));
        let mut chosen: Vec<usize> = (0..bucket.cookies.len())
            .filter(|&index| sends(&bucket.cookies[index], &host, path, secure))
            .collect();
        if chosen.is_empty() {
            return None;
        }
        for &index in &chosen {
            bucket.cookies[index].accessed = stamp;
        }
        chosen.sort_by(|&one, &two| {
            let one = &bucket.cookies[one];
            let two = &bucket.cookies[two];
            two.path
                .len()
                .cmp(&one.path.len())
                .then(one.created.cmp(&two.created))
        });
        Some(
            chosen
                .iter()
                .map(|&index| {
                    let cookie = &bucket.cookies[index];
                    format!("{}={}", cookie.name, cookie.value)
                })
                .collect::<Vec<_>>()
                .join("; "),
        )
    }

    /// The `Cookie` header of `header_for` at the clock of this process: the
    /// engine's `$httpClient` has no clock of its own (`phase 5 M4 design
    /// 7.5`).
    pub fn header_for_now(&self, script: &str, url: &Url) -> Option<String> {
        self.header_for(script, url, Utc::now())
    }

    /// `store_from_headers` at the clock of this process (design 7.5).
    pub fn store_from_headers_now(&self, script: &str, url: &Url, set_cookies: &[&[u8]]) {
        self.store_from_headers(script, url, set_cookies, Utc::now());
    }

    /// How many cookies the bucket of `script` holds that are not expired now
    /// (design 7.5); the tests read it, the engine does not.
    pub fn len_for(&self, script: &str) -> usize {
        let now = Utc::now();
        let mut state = self.lock();
        let Some(bucket) = state.buckets.get_mut(script) else {
            return 0;
        };
        bucket
            .cookies
            .retain(|cookie| cookie.expires.is_none_or(|when| when > now));
        bucket.cookies.len()
    }
}

impl State {
    fn next_stamp(&mut self) -> u64 {
        self.stamp += 1;
        self.stamp
    }

    fn total(&self) -> usize {
        self.buckets
            .values()
            .map(|bucket| bucket.cookies.len())
            .sum()
    }
}

impl fmt::Debug for CookieJar {
    /// The counts and nothing else: no script name, domain, cookie name or
    /// value (design 7.5).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.lock();
        f.debug_struct("CookieJar")
            .field("scripts", &state.buckets.len())
            .field("total_cookies", &state.total())
            .finish()
    }
}

/// One accepted `Set-Cookie` line, before it is stored (design 7.5).
struct Spec {
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
    expires: Option<DateTime<Utc>>,
    /// A `Max-Age` of zero or less, or an `Expires` already past: the stored
    /// cookie of the same name, domain and path is removed and nothing takes
    /// its place.
    delete: bool,
}

/// The longest a `Max-Age` moves a cookie forward: ten years, so that a huge
/// number cannot overflow the clock (design 7.5).
const MAX_AGE_CAP: i64 = 10 * 365 * 86400;

/// Reads one `Set-Cookie` line as stored for `host` (design 7.5). `None`
/// refuses the whole line: a control character, no `name=value`, an empty
/// name, too many bytes, a domain that is no domain (a single label, a
/// leading dot left over, another site) or a `Domain=` that does not match an
/// address host.
fn read_set_cookie(
    line: &[u8],
    host: &str,
    host_is_ip: bool,
    default_path: &str,
    limits: Limits,
    now: DateTime<Utc>,
) -> Option<Spec> {
    let text = String::from_utf8_lossy(line);
    if text.contains(['\r', '\n', '\0']) {
        return None;
    }
    let mut pieces = text.split(';');
    let (raw_name, raw_value) = pieces.next()?.split_once('=')?;
    let name = raw_name.trim();
    let value = raw_value.trim();
    if name.is_empty() || name.len() + value.len() > limits.cookie_max_bytes {
        return None;
    }
    let mut domain = None;
    let mut path = None;
    let mut max_age = None;
    let mut expires = None;
    let mut secure = false;
    for attribute in pieces {
        let (key, value) = match attribute.split_once('=') {
            Some((key, value)) => (key.trim(), value.trim()),
            None => (attribute.trim(), ""),
        };
        if key.eq_ignore_ascii_case("domain") {
            if value.is_empty() {
                return None;
            }
            let bare = value.strip_prefix('.').unwrap_or(value);
            let lowered = bare.to_ascii_lowercase();
            if lowered.is_empty() || lowered.starts_with('.') {
                return None;
            }
            domain = Some(lowered);
        } else if key.eq_ignore_ascii_case("path") {
            if value.starts_with('/') {
                path = Some(value.to_string());
            }
        } else if key.eq_ignore_ascii_case("max-age") {
            if let Some(seconds) = read_max_age(value) {
                max_age = Some(seconds);
            }
        } else if key.eq_ignore_ascii_case("expires") {
            if let Some(when) = read_http_date(value) {
                expires = Some(when);
            }
        } else if key.eq_ignore_ascii_case("secure") {
            secure = true;
        }
    }
    let (domain, host_only) = match domain {
        None => (host.to_string(), true),
        Some(domain) => {
            let fits = if host_is_ip {
                domain == host
            } else {
                domain.contains('.') && (host == domain || host.ends_with(&format!(".{domain}")))
            };
            if !fits {
                return None;
            }
            (domain, host_is_ip)
        }
    };
    let path = path.unwrap_or_else(|| default_path.to_string());
    let past = expires.is_some_and(|when| when <= now);
    let (expires, delete) = match max_age {
        Some(seconds) if seconds <= 0 => (None, true),
        Some(seconds) => (
            Some(now + TimeDelta::seconds(seconds.min(MAX_AGE_CAP))),
            false,
        ),
        None => (expires, past),
    };
    Some(Spec {
        name: name.to_string(),
        value: value.to_string(),
        domain,
        host_only,
        path,
        secure,
        expires,
        delete,
    })
}

/// A `Max-Age` as RFC 6265 5.2.2 reads it: an optional `-` and ASCII digits,
/// nothing else; any other text is ignored, so `Expires` decides.
fn read_max_age(value: &str) -> Option<i64> {
    let (negative, digits) = match value.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, value),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // More digits than an `i64` holds stay at its largest: a `Max-Age` past
    // the clock is still a `Max-Age`, capped where it is stored and never
    // silently taken for a session cookie (design 7.5).
    let magnitude = digits.parse::<i64>().unwrap_or(i64::MAX);
    Some(if negative { -magnitude } else { magnitude })
}

/// An `Expires` date in any of the three formats an HTTP date comes in
/// (design 7.5): IMF-fixdate and RFC 2822 share one parser, then RFC 850, then
/// asctime. Text that is none of them makes a session cookie, not a refusal.
fn read_http_date(value: &str) -> Option<DateTime<Utc>> {
    if let Ok(when) = DateTime::parse_from_rfc2822(value) {
        return Some(when.with_timezone(&Utc));
    }
    if let Ok(when) = NaiveDateTime::parse_from_str(value, "%A, %d-%b-%y %H:%M:%S GMT") {
        return Some(when.and_utc());
    }
    NaiveDateTime::parse_from_str(value, "%a %b %e %H:%M:%S %Y")
        .ok()
        .map(|when| when.and_utc())
}

/// The path a cookie without `Path=` gets (RFC 6265 5.1.4).
fn default_path(request_path: &str) -> String {
    if !request_path.starts_with('/') {
        return "/".to_string();
    }
    match request_path.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(index) => request_path[..index].to_string(),
    }
}

/// Whether a stored cookie goes on a request to `host`, `path` over TLS or
/// not (RFC 6265 5.4).
fn sends(cookie: &Cookie, host: &str, path: &str, secure: bool) -> bool {
    let domain_fits = if cookie.host_only {
        host == cookie.domain
    } else {
        host == cookie.domain || host.ends_with(&format!(".{}", cookie.domain))
    };
    let path_fits = path == cookie.path
        || (path.starts_with(&cookie.path)
            && (cookie.path.ends_with('/')
                || path.as_bytes().get(cookie.path.len()) == Some(&b'/')));
    domain_fits && path_fits && (!cookie.secure || secure)
}

/// Which cookie an eviction takes: the least recently used one, the earliest
/// stored when two were used as long ago (design 7.5).
fn eviction_index(cookies: &[Cookie], domain: Option<&str>) -> Option<usize> {
    cookies
        .iter()
        .enumerate()
        .filter(|(_, cookie)| domain.is_none_or(|domain| cookie.domain == domain))
        .min_by_key(|(_, cookie)| (cookie.accessed, cookie.created))
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The moment every test starts from (2023-11-14T22:13:20Z).
    const T0: i64 = 1_700_000_000;

    fn at(epoch: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(epoch, 0).expect("a timestamp")
    }

    fn url(text: &str) -> url::Url {
        url::Url::parse(text).expect("a URL")
    }

    #[test]
    fn cookie_jar_host_only_vs_domain_matching() {
        let jar = CookieJar::new();
        let host = url("https://www.example.com/a");
        jar.store_from_headers("s", &host, &[b"a=1"], at(T0));
        // A cookie stored without `Domain=` belongs to its host and no other.
        assert_eq!(
            jar.header_for("s", &url("https://example.com/a"), at(T0)),
            None
        );
        assert_eq!(
            jar.header_for("s", &url("https://sub.www.example.com/a"), at(T0)),
            None
        );
        jar.store_from_headers("s", &host, &[b"b=2; Domain=.example.com"], at(T0));
        assert_eq!(jar.len_for("s"), 2);
        assert_eq!(
            jar.header_for("s", &url("https://sub.example.com/a"), at(T0))
                .as_deref(),
            Some("b=2")
        );
        assert_eq!(
            jar.header_for("s", &url("https://example.com/a"), at(T0))
                .as_deref(),
            Some("b=2")
        );
        assert_eq!(
            jar.header_for("s", &host, at(T0)).as_deref(),
            Some("a=1; b=2")
        );
        // The same name, path and domain stored first without `Domain=` is
        // host-only; a later `Domain=example.com` line replaces it and the
        // subdomain then hears of it (design 7.5).
        let bare = url("https://example.com/a");
        jar.store_from_headers("s", &bare, &[b"a=1"], at(T0 + 1));
        assert_eq!(
            jar.header_for("s", &url("https://sub.example.com/a"), at(T0 + 1))
                .as_deref(),
            Some("b=2")
        );
        jar.store_from_headers("s", &bare, &[b"a=2; Domain=example.com"], at(T0 + 1));
        assert_eq!(
            jar.header_for("s", &url("https://sub.example.com/a"), at(T0 + 1))
                .as_deref(),
            Some("b=2; a=2")
        );
    }

    #[test]
    fn cookie_jar_rejects_single_label_and_cross_site_domains() {
        let jar = CookieJar::new();
        jar.store_from_headers(
            "s",
            &url("https://a.example.com/"),
            &[
                b"x=1; Domain=com",
                b"y=2; Domain=other.com",
                b"z=3; Domain=.a.example.com",
                b"w=4; Domain=",
            ],
            at(T0),
        );
        assert_eq!(jar.len_for("s"), 1);
        assert_eq!(
            jar.header_for("s", &url("https://a.example.com/"), at(T0))
                .as_deref(),
            Some("z=3")
        );
    }

    #[test]
    fn cookie_jar_handles_ip_literal_hosts() {
        let jar = CookieJar::new();
        let host = url("http://127.0.0.1/");
        jar.store_from_headers(
            "s",
            &host,
            &[b"a=1", b"b=2; Domain=127.0.0.1", b"c=3; Domain=127.0.0.2"],
            at(T0),
        );
        assert_eq!(jar.len_for("s"), 2);
        assert_eq!(
            jar.header_for("s", &host, at(T0)).as_deref(),
            Some("a=1; b=2")
        );
        assert_eq!(jar.header_for("s", &url("http://127.0.0.2/"), at(T0)), None);
    }

    #[test]
    fn cookie_jar_default_path_and_longest_path_ordering() {
        let jar = CookieJar::new();
        let deep = url("https://example.com/a/b/c");
        jar.store_from_headers("s", &deep, &[b"deep=1"], at(T0));
        // The default path of `/a/b/c` is `/a/b` (RFC 6265 5.1.4).
        for (target, expected) in [
            ("https://example.com/a/b", Some("deep=1")),
            ("https://example.com/a/b/d", Some("deep=1")),
            ("https://example.com/a/bc", None),
            ("https://example.com/a", None),
        ] {
            assert_eq!(
                jar.header_for("s", &url(target), at(T0)).as_deref(),
                expected,
                "{target}"
            );
        }
        jar.store_from_headers("s", &deep, &[b"root=2; Path=/"], at(T0));
        assert_eq!(
            jar.header_for("s", &url("https://example.com/a/b"), at(T0))
                .as_deref(),
            Some("deep=1; root=2")
        );
        assert_eq!(
            jar.header_for("s", &url("https://example.com/"), at(T0))
                .as_deref(),
            Some("root=2")
        );
        // A `Path=` that ends with a slash matches a path below it: `/app/`
        // takes `/app/page`, not `/app` or `/apple` (RFC 6265 5.1.4). The
        // `Path=/` cookie is the only one left on those two.
        let app = url("https://example.com/app/index.html");
        jar.store_from_headers("s", &app, &[b"app=3; Path=/app/"], at(T0));
        assert_eq!(
            jar.header_for("s", &url("https://example.com/app/page"), at(T0))
                .as_deref(),
            Some("app=3; root=2")
        );
        for target in ["https://example.com/app", "https://example.com/apple"] {
            assert_eq!(
                jar.header_for("s", &url(target), at(T0)).as_deref(),
                Some("root=2"),
                "{target}"
            );
        }
    }

    #[test]
    fn cookie_jar_max_age_precedence_and_zero_deletes() {
        let jar = CookieJar::new();
        let host = url("https://example.com/");
        // `Max-Age` wins over an `Expires` that is already past.
        jar.store_from_headers(
            "s",
            &host,
            &[b"k=1; Expires=Thu, 01 Jan 1970 00:00:00 GMT; Max-Age=60"],
            at(T0),
        );
        assert_eq!(
            jar.header_for("s", &host, at(T0 + 30)).as_deref(),
            Some("k=1")
        );
        assert_eq!(jar.header_for("s", &host, at(T0 + 61)), None);
        // A `Max-Age` that is not a signed number is ignored, so `Expires`
        // alone decides; the past date drops the cookie at once.
        jar.store_from_headers(
            "s",
            &host,
            &[b"j=1; Max-Age=soon; Expires=Thu, 01 Jan 1970 00:00:00 GMT"],
            at(T0),
        );
        assert_eq!(jar.header_for("s", &host, at(T0)), None);
        // Zero and a negative `Max-Age` delete what is there.
        jar.store_from_headers("s", &host, &[b"m=1"], at(T0));
        assert_eq!(jar.len_for("s"), 1);
        jar.store_from_headers("s", &host, &[b"m=2; Max-Age=0"], at(T0));
        assert_eq!(jar.len_for("s"), 0);
        jar.store_from_headers("s", &host, &[b"m=3"], at(T0));
        jar.store_from_headers("s", &host, &[b"m=4; Max-Age=-5"], at(T0));
        assert_eq!(jar.len_for("s"), 0);
        // A `Max-Age` too large for the clock is capped at ten years, not
        // dropped to a session cookie (design 7.5).
        jar.store_from_headers(
            "s",
            &host,
            &[b"big=1; Max-Age=999999999999999999999"],
            at(T0),
        );
        // A negative one too large for the clock still deletes.
        jar.store_from_headers("s", &host, &[b"n=1"], at(T0));
        assert_eq!(
            jar.header_for("s", &host, at(T0)).as_deref(),
            Some("big=1; n=1")
        );
        jar.store_from_headers(
            "s",
            &host,
            &[b"n=2; Max-Age=-999999999999999999999"],
            at(T0),
        );
        assert_eq!(jar.header_for("s", &host, at(T0)).as_deref(), Some("big=1"));
        assert_eq!(
            jar.header_for("s", &host, at(T0 + MAX_AGE_CAP - 1))
                .as_deref(),
            Some("big=1")
        );
        assert_eq!(jar.header_for("s", &host, at(T0 + MAX_AGE_CAP + 1)), None);
    }

    #[test]
    fn cookie_jar_parses_all_three_http_date_formats_and_ignores_bad_expires() {
        let jar = CookieJar::new();
        let host = url("https://example.com/");
        // 2015-10-21T07:28:00Z.
        let expiry = 1_445_412_480;
        assert_eq!(at(expiry).to_rfc3339(), "2015-10-21T07:28:00+00:00");
        jar.store_from_headers(
            "s",
            &host,
            &[
                b"imf=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT",
                b"rfc850=1; Expires=Wednesday, 21-Oct-15 07:28:00 GMT",
                b"asctime=1; Expires=Wed Oct 21 07:28:00 2015",
                b"session=1; Expires=not a date at all",
            ],
            at(expiry - 3600),
        );
        let before = jar
            .header_for("s", &host, at(expiry - 60))
            .expect("all four before the expiry");
        for name in ["imf=1", "rfc850=1", "asctime=1", "session=1"] {
            assert!(before.contains(name), "{name} missing from {before}");
        }
        // Every dated cookie is gone one minute later; the unreadable date
        // made a session cookie, which stays.
        assert_eq!(
            jar.header_for("s", &host, at(expiry + 60)).as_deref(),
            Some("session=1")
        );
    }

    #[test]
    fn cookie_jar_secure_flag_sent_only_over_https() {
        let jar = CookieJar::new();
        jar.store_from_headers(
            "s",
            &url("https://example.com/"),
            &[b"n=1; Secure", b"p=2"],
            at(T0),
        );
        assert_eq!(
            jar.header_for("s", &url("https://example.com/"), at(T0))
                .as_deref(),
            Some("n=1; p=2")
        );
        assert_eq!(
            jar.header_for("s", &url("http://example.com/"), at(T0))
                .as_deref(),
            Some("p=2")
        );
    }

    #[test]
    fn cookie_jar_isolates_buckets_across_scripts() {
        let jar = CookieJar::new();
        let host = url("https://example.com/");
        jar.store_from_headers("alpha", &host, &[b"a=1"], at(T0));
        assert_eq!(jar.len_for("alpha"), 1);
        assert_eq!(jar.len_for("beta"), 0);
        assert_eq!(jar.header_for("beta", &host, at(T0)), None);
        jar.store_from_headers("beta", &host, &[b"b=2"], at(T0));
        assert_eq!(
            jar.header_for("alpha", &host, at(T0)).as_deref(),
            Some("a=1")
        );
        assert_eq!(
            jar.header_for("beta", &host, at(T0)).as_deref(),
            Some("b=2")
        );
    }

    #[test]
    fn cookie_jar_enforces_size_and_capacity_eviction() {
        let jar = CookieJar::new();
        let host = url("https://example.com/");
        // 4100 bytes of name and value: over the 4096-byte bound, dropped.
        let oversized = format!("{}=1234567890", "n".repeat(4090));
        jar.store_from_headers("s", &host, &[oversized.as_bytes()], at(T0));
        assert_eq!(jar.len_for("s"), 0);
        // 4090 + `=` + 5 is exactly 4096: kept.
        let exact = format!("{}=12345", "n".repeat(4090));
        jar.store_from_headers("s", &host, &[exact.as_bytes()], at(T0));
        assert_eq!(jar.len_for("s"), 1);

        // One domain of one script keeps `per_domain` cookies: the least
        // recently used one goes.
        let jar = CookieJar::with_limits(COOKIE_MAX_BYTES, 2, 1000, 256);
        jar.store_from_headers("one", &host, &[b"k1=1", b"k2=2", b"k3=3"], at(T0));
        assert_eq!(jar.len_for("one"), 2);
        assert_eq!(
            jar.header_for("one", &host, at(T0)).as_deref(),
            Some("k2=2; k3=3")
        );

        // One script keeps `per_script` cookies across domains.
        let jar = CookieJar::with_limits(COOKIE_MAX_BYTES, 10, 2, 256);
        let a = url("https://a.example.com/");
        let b = url("https://b.example.com/");
        jar.store_from_headers("one", &a, &[b"k1=1", b"k2=2"], at(T0));
        jar.store_from_headers("one", &b, &[b"m1=1"], at(T0));
        assert_eq!(jar.len_for("one"), 2);
        assert_eq!(jar.header_for("one", &a, at(T0)).as_deref(), Some("k2=2"));
        assert_eq!(jar.header_for("one", &b, at(T0)).as_deref(), Some("m1=1"));

        // The jar keeps `max_scripts` buckets: the least recently used one goes.
        let jar = CookieJar::with_limits(COOKIE_MAX_BYTES, 10, 10, 2);
        jar.store_from_headers("one", &host, &[b"a=1"], at(T0));
        jar.store_from_headers("two", &host, &[b"b=2"], at(T0));
        assert_eq!(jar.header_for("one", &host, at(T0)).as_deref(), Some("a=1"));
        jar.store_from_headers("three", &host, &[b"c=3"], at(T0));
        assert_eq!(jar.len_for("one"), 1);
        assert_eq!(jar.len_for("two"), 0);
        assert_eq!(jar.len_for("three"), 1);
        let shown = format!("{jar:?}");
        assert!(shown.contains("scripts: 2"), "{shown}");
        assert!(shown.contains("total_cookies: 2"), "{shown}");
    }

    #[test]
    fn cookie_jar_debug_redacts_all_cookie_data() {
        let jar = CookieJar::new();
        jar.store_from_headers(
            "S3CR3T-script",
            &url("https://S3CR3T.example.com/"),
            &[b"S3CR3T-name=S3CR3T-value"],
            at(T0),
        );
        assert_eq!(jar.len_for("S3CR3T-script"), 1);
        let shown = format!("{jar:?}");
        assert!(!shown.contains("S3CR3T"), "{shown}");
        assert!(shown.contains("scripts: 1"), "{shown}");
        assert!(shown.contains("total_cookies: 1"), "{shown}");
    }
}
