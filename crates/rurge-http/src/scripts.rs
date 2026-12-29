//! The HTTP scripts of a generation, and what they are given and give back
//! (`phase 5 M3 design 4.2`, 7.4, 9.3, 10.5): the two kinds of script the
//! engine runs — one before the request leaves, one after the answer came —
//! and the host trait that runs them (implemented by the engine's script host
//! in production and by test doubles in unit tests).
//!
//! Nothing here runs JavaScript, reads a profile or reaches the engine: the
//! types hold HTTP's own, and the checks a script's answer is put through
//! before it is applied live here, so that both sides are the same code.

use crate::mitm::OriginTls;
use crate::rewrite::{REQUEST, REWRITE_HANDSHAKE};
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use rurge_config::mitm::MitmConfig;
use rurge_config::script::Script;
use rurge_net::BoxFuture;
use rurge_proto::BuildError;
use rurge_proto::transport::tls::origin_client_config;
use rustls::RootCertStore;
use rustls::client::ClientConfig;
use rustls::pki_types::ServerName;
use std::fmt;
use std::sync::Arc;

/// Headers a script gives back: each name with its value's bytes, in the
/// order it gave them (`phase 5 M3 design 4.2`, 9.3).
pub type Fields = Vec<(String, Vec<u8>)>;

/// What an `http-request` script is given (`phase 5 M3 design 7.4`). Its
/// `Debug` is written by hand, as for every type here that holds headers, a
/// body or a URL: header names only, a body's length only, a URL only as
/// `rurge_config::remote::origin` shows it (`phase 5 M3 design 12`).
#[derive(Clone)]
pub struct RequestInput {
    /// The request's record id; its response script gets the same.
    pub id: u64,
    /// The URL after URL Rewrite.
    pub url: String,
    pub method: Method,
    /// The end-to-end headers; an HTTP/2 request's authority as `host`.
    pub headers: HeaderMap,
    /// Only when the script requires the body and it was buffered, is not
    /// empty and, unless the script is in binary mode, is UTF-8.
    pub body: Option<Bytes>,
}

/// What an `http-response` script is given (`phase 5 M3 design 8`).
#[derive(Clone)]
pub struct ResponseInput {
    pub id: u64,
    pub url: String,
    pub method: Method,
    pub request_headers: HeaderMap,
    pub status: StatusCode,
    pub headers: HeaderMap,
    /// Present only for a buffered response with visible trailing fields.
    pub trailers: Option<HeaderMap>,
    pub body: Option<Bytes>,
}

/// A direct answer from an `http-request` script.
#[derive(Clone)]
pub struct Reply {
    pub status: Option<u16>,
    pub headers: Option<Fields>,
    pub trailers: Option<Fields>,
    pub body: Option<Bytes>,
}

/// What the host read from one run of an `http-request` script (`phase 5 M3
/// design 4.3`).
#[derive(Clone)]
pub enum RequestAnswer {
    /// All three `None`: go on unchanged.
    Change {
        url: Option<String>,
        headers: Option<Fields>,
        body: Option<Bytes>,
    },
    Respond(Reply),
    Abort,
    /// Go on unchanged, with why.
    NoEffect(String),
    /// What it gave cannot be read: fail closed (`phase 5 M3 design 9.2`).
    Invalid(String),
}

/// The same for an `http-response` script.
#[derive(Clone)]
pub enum ResponseAnswer {
    Change {
        status: Option<u16>,
        headers: Option<Fields>,
        /// None preserves upstream fields, an empty list clears them.
        trailers: Option<Fields>,
        body: Option<Bytes>,
    },
    Abort,
    NoEffect(String),
    Invalid(String),
}

/// An answer with the script's `console` lines when it runs with `debug`.
#[derive(Clone)]
pub struct Answered<A> {
    pub answer: A,
    pub log: Vec<String>,
    /// How many lines were already dropped before reaching `log` (for example
    /// by `rurge-script`'s bounded `Lines` buffer).
    pub dropped: usize,
}

/// Runs the HTTP scripts; implemented by the engine's script host in
/// production and by test doubles in unit tests. No time limit of its own:
/// the script's `timeout` bounds it (`phase 5 M3 design 4.1`).
pub trait HttpScripts: Send + Sync {
    fn request<'a>(
        &'a self,
        script: &'a Arc<Script>,
        input: RequestInput,
    ) -> BoxFuture<'a, Answered<RequestAnswer>>;
    fn response<'a>(
        &'a self,
        script: &'a Arc<Script>,
        input: ResponseInput,
    ) -> BoxFuture<'a, Answered<ResponseAnswer>>;
}

/// Origin-side TLS configurations carried by `HttpScripting` so an
/// `http-request` script can retarget a plain `http://` request to `https://`
/// even in a generation with no rewrite sections (`phase 5 M3 design 19`,
/// M3a deferred item #1).
pub struct OriginTlsConfig {
    config: Arc<ClientConfig>,
    h1: Arc<ClientConfig>,
}

impl OriginTlsConfig {
    /// Builds the origin-side TLS configurations using the same ALPN and
    /// certificate verification rules as `Rewrite::build`.
    pub fn build(
        mitm: &MitmConfig,
        roots: Arc<RootCertStore>,
    ) -> Result<OriginTlsConfig, BuildError> {
        let alpn: &[&[u8]] = if mitm.h2 {
            &[b"h2", b"http/1.1"]
        } else {
            &[b"http/1.1"]
        };
        let config = origin_client_config(Arc::clone(&roots), mitm.skip_server_cert_verify, alpn)?;
        let h1 = if mitm.h2 {
            origin_client_config(roots, mitm.skip_server_cert_verify, &[b"http/1.1"])?
        } else {
            Arc::clone(&config)
        };
        Ok(OriginTlsConfig { config, h1 })
    }

    /// The TLS an `http-request` script's `https://` target dials with
    /// (`REWRITE_HANDSHAKE`, 30 s).
    pub(crate) fn origin_tls(&self, name: ServerName<'static>) -> OriginTls {
        OriginTls {
            config: Arc::clone(&self.config),
            h1: Arc::clone(&self.h1),
            name,
            wait: REWRITE_HANDSHAKE,
        }
    }
}

/// One generation's HTTP scripts and their host, handed to each request in
/// `Routed::Go` (`phase 5 M3 design 7.1`).
pub struct HttpScripting {
    pub requests: Vec<Arc<Script>>,
    pub responses: Vec<Arc<Script>>,
    pub host: Arc<dyn HttpScripts>,
    tls: Option<OriginTlsConfig>,
}

impl HttpScripting {
    fn build(
        scripts: impl IntoIterator<Item = Arc<Script>>,
        host: Arc<dyn HttpScripts>,
        tls: Option<OriginTlsConfig>,
    ) -> Option<HttpScripting> {
        let mut requests = Vec::new();
        let mut responses = Vec::new();
        for script in scripts {
            match &script.kind {
                rurge_config::script::ScriptKind::HttpRequest(_) => requests.push(script),
                rurge_config::script::ScriptKind::HttpResponse(_) => responses.push(script),
                _ => {}
            }
        }
        if requests.is_empty() && responses.is_empty() {
            return None;
        }
        Some(HttpScripting {
            requests,
            responses,
            host,
            tls,
        })
    }

    /// Keeps the `http-request` and `http-response` scripts in their order;
    /// `None` when there is neither. Carries no origin TLS configuration
    /// (for plain-HTTP unit tests).
    pub fn new(
        scripts: impl IntoIterator<Item = Arc<Script>>,
        host: Arc<dyn HttpScripts>,
    ) -> Option<HttpScripting> {
        Self::build(scripts, host, None)
    }

    /// Keeps the `http-request` and `http-response` scripts in their order
    /// together with the generation's origin TLS configuration; `None` when
    /// there is neither.
    pub fn with_tls(
        scripts: impl IntoIterator<Item = Arc<Script>>,
        host: Arc<dyn HttpScripts>,
        tls: OriginTlsConfig,
    ) -> Option<HttpScripting> {
        Self::build(scripts, host, Some(tls))
    }

    /// Origin TLS for a script-retargeted `https://` URL, when configured.
    pub(crate) fn origin_tls(&self, name: ServerName<'static>) -> Option<OriginTls> {
        self.tls.as_ref().map(|tls| tls.origin_tls(name))
    }
}

/// What a `Debug` writes for a URL it cannot read (`phase 5 M3 design 12`).
const ELLIPSIS: &str = "…";

/// A URL as a `Debug` may show it (`phase 5 M3 design 12`): its scheme and its
/// authority, without the user name, the password, the path or the query — the
/// shape `rurge_config::remote::origin` writes, which needs a URL this crate
/// does not parse. Anything that does not read as `scheme://authority` is
/// `…`.
fn shown_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return ELLIPSIS.to_string();
    };
    let reads_as_scheme = !scheme.is_empty()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !reads_as_scheme {
        return ELLIPSIS.to_string();
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let authority = match authority.rfind('@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    if authority.is_empty() {
        return ELLIPSIS.to_string();
    }
    format!("{scheme}://{authority}/{ELLIPSIS}")
}

/// Header names only: a value may be a credential (`phase 5 M3 design 12`).
struct HeaderNames<'a>(&'a HeaderMap);

impl fmt::Debug for HeaderNames<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.keys().map(HeaderName::as_str))
            .finish()
    }
}

/// The names of the headers a script gave back, and no value of one.
struct FieldNames<'a>(&'a Fields);

impl fmt::Debug for FieldNames<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(name, _)| name))
            .finish()
    }
}

impl fmt::Debug for RequestInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestInput")
            .field("id", &self.id)
            .field("url", &shown_url(&self.url))
            .field("method", &self.method)
            .field("headers", &HeaderNames(&self.headers))
            .field("body", &self.body.as_ref().map(Bytes::len))
            .finish()
    }
}

impl fmt::Debug for ResponseInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResponseInput")
            .field("id", &self.id)
            .field("url", &shown_url(&self.url))
            .field("method", &self.method)
            .field("request_headers", &HeaderNames(&self.request_headers))
            .field("status", &self.status)
            .field("headers", &HeaderNames(&self.headers))
            .field("trailer_count", &self.trailers.as_ref().map(HeaderMap::len))
            .field("body", &self.body.as_ref().map(Bytes::len))
            .finish()
    }
}

impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reply")
            .field("status", &self.status)
            .field("headers", &self.headers.as_ref().map(FieldNames))
            .field("trailer_count", &self.trailers.as_ref().map(Vec::len))
            .field("body", &self.body.as_ref().map(Bytes::len))
            .finish()
    }
}

impl fmt::Debug for RequestAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestAnswer::Change { url, headers, body } => f
                .debug_struct("Change")
                .field("url", &url.as_deref().map(shown_url))
                .field("headers", &headers.as_ref().map(FieldNames))
                .field("body", &body.as_ref().map(Bytes::len))
                .finish(),
            RequestAnswer::Respond(reply) => f.debug_tuple("Respond").field(reply).finish(),
            RequestAnswer::Abort => f.write_str("Abort"),
            RequestAnswer::NoEffect(why) => f.debug_tuple("NoEffect").field(why).finish(),
            RequestAnswer::Invalid(why) => f.debug_tuple("Invalid").field(why).finish(),
        }
    }
}

impl fmt::Debug for ResponseAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResponseAnswer::Change {
                status,
                headers,
                trailers,
                body,
            } => f
                .debug_struct("Change")
                .field("status", status)
                .field("headers", &headers.as_ref().map(FieldNames))
                .field("trailer_count", &trailers.as_ref().map(Vec::len))
                .field("body", &body.as_ref().map(Bytes::len))
                .finish(),
            ResponseAnswer::Abort => f.write_str("Abort"),
            ResponseAnswer::NoEffect(why) => f.debug_tuple("NoEffect").field(why).finish(),
            ResponseAnswer::Invalid(why) => f.debug_tuple("Invalid").field(why).finish(),
        }
    }
}

/// The answer, and how many lines of `console` output came with it: what a
/// script printed may be a credential, and only the counts are safe to show.
impl<A: fmt::Debug> fmt::Debug for Answered<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Answered")
            .field("answer", &self.answer)
            .field("log", &self.log.len())
            .field("dropped", &self.dropped)
            .finish()
    }
}

/// At most this many `console` lines of one run become notes, each cut at
/// `LOG_LINE_MAX` bytes on a character's boundary and ending with `CUT`
/// (`phase 5 M3 design 9.5`; the same values as `rurge-script`'s log file,
/// which this crate does not depend on).
pub(crate) const LOG_LINES: usize = 16;
pub(crate) const LOG_LINE_MAX: usize = 512 * 1024;
pub(crate) const CUT: &str = " [truncated]";

/// The limit on the body an `http-request` or `http-response` script is given
/// (`phase 5 M3 design 7.3`, 8.2): its `max-size`, and `-1` or anything above
/// the hard limit is the hard limit itself.
pub(crate) fn script_limit(http: &rurge_config::script::HttpScript) -> u64 {
    match http.max_size {
        rurge_config::script::MaxSize::Bytes(bytes) => bytes.min(REQUEST.bytes),
        rurge_config::script::MaxSize::Unlimited => REQUEST.bytes,
    }
}

/// The headers a script gave back, as a `HeaderMap` (`phase 5 M3 design 9.3`):
/// a name that cannot be one, or a value that cannot be one, is the reason the
/// request or the answer fails closed — the reason names neither
/// (`phase 5 M3 design 9.2`).
pub(crate) fn fields(given: &Fields) -> Result<HeaderMap, &'static str> {
    let mut headers = HeaderMap::new();
    for (name, value) in given {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| W4)?;
        let value = HeaderValue::from_bytes(value).map_err(|_| W5)?;
        headers.append(name, value);
    }
    Ok(headers)
}

/// Reads the `Content-Length` of headers a script gave back against the length
/// of the body rurge holds (`phase 5 M3 design 9.1`): the line is written when
/// the script wrote none, and anything but one line naming that length is why
/// the request or the answer fails closed.
pub(crate) fn frame_whole(headers: &mut HeaderMap, len: usize) -> Result<(), &'static str> {
    let given: Vec<&HeaderValue> = headers.get_all(header::CONTENT_LENGTH).iter().collect();
    if given.is_empty() {
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
        return Ok(());
    }
    if given.len() > 1 {
        return Err(W7);
    }
    match given[0].to_str() {
        Ok(text) if text.trim() == len.to_string() => Ok(()),
        _ => Err(W7),
    }
}

/// Whether the `Content-Length` lines of `after` are exactly those of
/// `before`, in order (`phase 5 M3 design 9.1`): without the whole body a
/// script has no say in how the message is framed.
pub(crate) fn same_lengths(before: &HeaderMap, after: &HeaderMap) -> bool {
    let lengths = |headers: &HeaderMap| -> Vec<Vec<u8>> {
        headers
            .get_all(header::CONTENT_LENGTH)
            .iter()
            .map(|value| value.as_bytes().to_vec())
            .collect()
    };
    lengths(before) == lengths(after)
}

/// The reasons a script's answer is not one rurge can send (`phase 5 M3
/// design 9.2`, the phase 5 / M3a plan's P5, its table after the plan): the
/// URL it gave cannot be read or is no URL of HTTP's.
pub(crate) const W1: &str = "the url cannot be read";
pub(crate) const W2: &str = "the url is not http or https";
/// Fallback reason when an `https://` target has neither connection origin TLS,
/// rewrite TLS, nor `HttpScripting` origin TLS (production always passes
/// `OriginTlsConfig` via `HttpScripting::with_tls`).
pub(crate) const NO_ORIGIN_TLS: &str =
    "the url needs TLS, and no origin TLS configuration is available";
/// A `204` or a `304` cannot carry a body.
pub(crate) const W3: &str = "a 204 or 304 answer cannot have a body";
/// A header name that is not one.
pub(crate) const W4: &str = "a header name is not valid";
/// A header value that is not one.
pub(crate) const W5: &str = "a header value is not valid";
/// `Transfer-Encoding` is never a script's to write: the headers it was given
/// never had it.
pub(crate) const W6: &str = "the headers have Transfer-Encoding";
/// `Content-Length` does not name the length of the body rurge holds.
pub(crate) const W7: &str = "Content-Length does not match the body";
/// `Content-Length` changed while rurge does not hold the whole body.
pub(crate) const W8: &str = "Content-Length changed without the whole body";
/// A status outside `200` to `999`.
pub(crate) const W9: &str = "the status is not between 200 and 999";
/// A body over the hard limit of a request.
pub(crate) const W10: &str = "the body is over 32 MiB";
/// A status an answer cannot have (`phase 5 M3 design 8.4`): `200` to `599`
/// alone, so that `1xx` and `101` are none of a script's.
pub(crate) const Y1: &str = "the status is not between 200 and 599";

pub(crate) fn trailers(fields: &Fields) -> Option<HeaderMap> {
    crate::headers::trailers(|| {
        fields
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_slice()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_body_limit_keeps_the_hard_cap_even_when_unlimited() {
        use rurge_config::script::{HttpScript, MaxSize};

        let mut script = HttpScript {
            pattern: rurge_config::rule::Pattern::new(".*").unwrap(),
            requires_body: true,
            max_size: MaxSize::Unlimited,
            binary_body_mode: false,
            full_header_mode: false,
        };
        const CAP: u64 = 32 * 1024 * 1024;
        assert_eq!(script_limit(&script), CAP);
        script.max_size = MaxSize::Bytes(CAP + 1);
        assert_eq!(script_limit(&script), CAP);
        script.max_size = MaxSize::Bytes(CAP - 1);
        assert_eq!(script_limit(&script), CAP - 1);
    }

    /// The credential marker every crate's tests use (`crates/rurge-config/
    /// tests/secrets.rs`): what a `Debug` must never show.
    const MARKER: &str = "S3CR3T";

    /// Every type here that holds headers, a body or a URL shows no value of
    /// one (`phase 5 M3 design 12`): header names, a body's length, and a URL
    /// as its origin alone.
    #[test]
    fn request_script_values_are_debugged_without_their_values() {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static(MARKER));
        let input = RequestInput {
            id: 7,
            url: format!("http://a.test/x?q={MARKER}"),
            method: Method::POST,
            headers,
            body: Some(Bytes::from_static(MARKER.as_bytes())),
        };
        let shown = format!("{input:?}");
        assert!(!shown.contains(MARKER), "{shown}");
        assert!(shown.contains("authorization"), "{shown}");
        assert!(shown.contains("http://a.test/…"), "{shown}");
        assert!(shown.contains('6'), "the body's length: {shown}");

        let mut response_headers = HeaderMap::new();
        response_headers.insert(header::SET_COOKIE, HeaderValue::from_static(MARKER));
        let response = ResponseInput {
            id: 7,
            url: format!("http://a.test/x?q={MARKER}"),
            method: Method::POST,
            request_headers: HeaderMap::new(),
            status: StatusCode::OK,
            trailers: Some(response_headers.clone()),
            headers: response_headers,
            body: Some(Bytes::from_static(MARKER.as_bytes())),
        };
        let shown = format!("{response:?}");
        assert!(!shown.contains(MARKER), "{shown}");
        assert!(shown.contains("set-cookie"), "{shown}");

        let reply = Reply {
            status: Some(201),
            trailers: Some(vec![("x-end".to_string(), MARKER.as_bytes().to_vec())]),
            headers: Some(vec![("x-a".to_string(), MARKER.as_bytes().to_vec())]),
            body: Some(Bytes::from_static(MARKER.as_bytes())),
        };
        let shown = format!("{reply:?}");
        assert!(!shown.contains(MARKER), "{shown}");

        let answer = RequestAnswer::Change {
            url: Some(format!("http://a.test/x?q={MARKER}")),
            headers: Some(vec![("x-a".to_string(), MARKER.as_bytes().to_vec())]),
            body: Some(Bytes::from_static(MARKER.as_bytes())),
        };
        let shown = format!("{answer:?}");
        assert!(!shown.contains(MARKER), "{shown}");

        let answer = ResponseAnswer::Change {
            status: Some(201),
            trailers: Some(vec![("x-end".to_string(), MARKER.as_bytes().to_vec())]),
            headers: Some(vec![("x-a".to_string(), MARKER.as_bytes().to_vec())]),
            body: Some(Bytes::from_static(MARKER.as_bytes())),
        };
        let shown = format!("{answer:?}");
        assert!(!shown.contains(MARKER), "{shown}");

        let answered = Answered {
            answer: RequestAnswer::Change {
                url: None,
                headers: None,
                body: None,
            },
            log: vec![MARKER.to_string()],
            dropped: 4,
        };
        let shown = format!("{answered:?}");
        assert!(!shown.contains(MARKER), "{shown}");
        assert!(shown.contains("dropped: 4"), "{shown}");
    }
}
