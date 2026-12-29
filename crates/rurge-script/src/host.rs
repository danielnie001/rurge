//! What a script may ask of rurge (phase 5 M4 design 9.1): the views it reads
//! (`$network`, `$utils`, `$surge`), the calls it makes (`$httpClient`,
//! `$notification`, the switches) and the types those calls carry.
//!
//! Nothing here knows the engine: `rurge-script` hands these shapes to a
//! `ScriptHost`, which `rurge-engine` implements. The request, response and
//! notification types print no URL path, header, body or notification text
//! when they are `Debug`-formatted (design 7.1, 6.2; phase 5 design P5-D24).

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use rurge_config::Reach;

/// A boxed future the host answers on: the trait is object-safe because every
/// call that waits is returned as one of these.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How many `$httpClient` requests one script run may have in flight (design
/// 7.2: the manual's 64, correcting the overall design's 20).
pub const HTTP_MAX_CONCURRENT: usize = 64;

/// The most one request or response body may be (design 7.2: 256 MiB, in MiB).
pub const HTTP_BODY_MAX: usize = 256 * 1024 * 1024;

/// How many redirects one request follows before it fails (design 7.6).
pub const HTTP_MAX_REDIRECTS: usize = 10;

/// The timeout a request has unless it says otherwise (design 7.1).
pub const HTTP_DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest timeout a request may ask for (design 7.1).
pub const HTTP_MAX_TIMEOUT: Duration = Duration::from_secs(300);

/// The most one notification's texts and options may weigh (design 6.2: 4 MiB,
/// in MiB).
pub const NOTIFICATION_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Who calls the host: the script's name, the session it runs for, what its
/// text may reach, and whether it was started by a notification event (which
/// may not post one, FR-SCR-10).
#[derive(Clone, Debug)]
pub struct ScriptCaller {
    pub name: Arc<str>,
    pub session_id: Arc<str>,
    pub reach: Reach,
    pub is_notification_event: bool,
}

/// `$network` (design 3.6): the Wi-Fi, the primary addresses and the DNS
/// servers. Every sub-object is always there; a part that is unknown is `None`
/// inside it, so that `$network.wifi.ssid` reads `null` rather than throwing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkView {
    pub wifi: WifiView,
    pub v4: V4View,
    pub v6: V6View,
    pub dns: Vec<String>,
}

/// `$network.wifi`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WifiView {
    pub ssid: Option<String>,
    pub bssid: Option<String>,
}

/// `$network.v4`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct V4View {
    pub primary_address: Option<String>,
    pub primary_interface: Option<String>,
    pub primary_router: Option<String>,
}

/// `$network.v6`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct V6View {
    pub primary_address: Option<String>,
    pub primary_interface: Option<String>,
}

/// What `$utils.geoip`, `$utils.ipasn` and `$utils.ipaso` read (design 4.1):
/// the country, the autonomous system and the organization of an address.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GeoInfo {
    pub country: Option<String>,
    pub asn: Option<u32>,
    pub organization: Option<String>,
}

/// What `$surge.selectGroupDetails` reads: each select group with its
/// policies, in name order, and the policy each group picked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectGroupDetails {
    pub groups: BTreeMap<String, Vec<String>>,
    pub decisions: BTreeMap<String, String>,
}

/// In-process control request. The path and JSON may contain secrets.
/// The host determines the script's provenance before dispatch.
pub struct ApiRequest {
    pub method: String,
    pub path: String,
    pub body: String,
    pub local: bool,
}

/// The methods `$httpClient` may send (design 7.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
    Head,
    Options,
    Patch,
}

impl HttpMethod {
    /// The method as it goes on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Delete => "DELETE",
            HttpMethod::Head => "HEAD",
            HttpMethod::Options => "OPTIONS",
            HttpMethod::Patch => "PATCH",
        }
    }
}

/// The body of a request (design 7.1): none, bytes the caller gave, or the
/// JSON bytes of an object the caller serialized. `Debug` prints the variant
/// and the length only: a body may be a token (P5-D24).
#[derive(Clone, Default, PartialEq, Eq)]
pub enum HttpBody {
    #[default]
    Empty,
    Bytes(Vec<u8>),
    Json(Vec<u8>),
}

impl HttpBody {
    /// How many bytes the body carries.
    pub fn len(&self) -> usize {
        match self {
            HttpBody::Empty => 0,
            HttpBody::Bytes(bytes) | HttpBody::Json(bytes) => bytes.len(),
        }
    }

    /// Whether the body carries nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl fmt::Debug for HttpBody {
    /// The variant and the length, never the bytes (design 7.1).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpBody::Empty => f.write_str("Empty"),
            HttpBody::Bytes(bytes) => write!(f, "Bytes({} bytes)", bytes.len()),
            HttpBody::Json(bytes) => write!(f, "Json({} bytes)", bytes.len()),
        }
    }
}

/// One `$httpClient` request (design 7.1).
#[derive(Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    /// The caller's own header table; when it is `Some` it replaces every
    /// default header (the manual: "If the headers field exists, it
    /// overwrites all existing header fields").
    pub headers: Option<Vec<(String, Vec<u8>)>>,
    pub body: HttpBody,
    pub timeout: Duration,
    pub policy: Option<String>,
    /// A policy written out in the request; it takes precedence over `policy`.
    pub policy_descriptor: Option<String>,
    pub insecure: bool,
    pub auto_redirect: bool,
    pub auto_cookie: bool,
    pub binary_mode: bool,
    pub full_header_mode: bool,
}

impl HttpRequest {
    /// A request of `method` to `url` with the defaults of design 7.1.
    pub fn new(method: HttpMethod, url: impl Into<String>) -> Self {
        HttpRequest {
            method,
            url: url.into(),
            headers: None,
            body: HttpBody::Empty,
            timeout: HTTP_DEFAULT_TIMEOUT,
            policy: None,
            policy_descriptor: None,
            insecure: false,
            auto_redirect: true,
            auto_cookie: true,
            binary_mode: false,
            full_header_mode: false,
        }
    }

    /// The timeout a request may have: more than zero and at most
    /// `HTTP_MAX_TIMEOUT` (design 7.1).
    pub fn validate_timeout(timeout: Duration) -> Result<Duration, HttpError> {
        if timeout.is_zero() || timeout > HTTP_MAX_TIMEOUT {
            return Err(HttpError::InvalidTimeout);
        }
        Ok(timeout)
    }
}

impl fmt::Debug for HttpRequest {
    /// The origin of the URL, the count of headers, the length of the body and
    /// a redacted descriptor; never a path, a query, a user name, a header
    /// value, a body or a descriptor (design 7.1, P5-D24).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &origin_of(&self.url))
            .field("headers", &self.headers.as_ref().map(Vec::len))
            .field("body", &self.body)
            .field("timeout", &self.timeout)
            .field("policy", &self.policy)
            .field(
                "policy_descriptor",
                &self.policy_descriptor.as_ref().map(|_| "<redacted>"),
            )
            .field("insecure", &self.insecure)
            .field("auto_redirect", &self.auto_redirect)
            .field("auto_cookie", &self.auto_cookie)
            .field("binary_mode", &self.binary_mode)
            .field("full_header_mode", &self.full_header_mode)
            .finish()
    }
}

/// What a URL may show: its scheme, host and port and nothing else, because
/// its other parts can be the token a provider issued (`rurge_config::remote`
/// says the same of a link). A URL that does not parse shows nothing at all.
fn origin_of(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(url) => rurge_config::remote::origin(&url),
        Err(_) => "<unparsed>".to_string(),
    }
}

/// What one `$httpClient` request answered (design 7.1). Header and trailer
/// names are lower case; their values are the bytes as they came.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, Vec<u8>)>,
    /// The trailer section of a chunked or HTTP/2 response, when it had a
    /// non-empty one (design 7.1, M4-D21).
    pub trailers: Option<Vec<(String, Vec<u8>)>>,
    pub body: Vec<u8>,
}

impl fmt::Debug for HttpResponse {
    /// Counts and the status only: a header, a trailer or a body may be a
    /// credential or the content a script is to read (design 7.1, P5-D24).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("headers", &self.headers.len())
            .field("trailers", &self.trailers.as_ref().map(Vec::len))
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// Why a `$httpClient` request did not produce a response (design 7.1). The
/// messages are fixed English and never repeat a URL, a header or a body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError {
    InvalidUrl,
    InvalidHeader,
    InvalidTimeout,
    RequestBodyTooLarge,
    ResponseBodyTooLarge,
    TooManyConcurrent,
    TooManyRedirects,
    /// A refusal of a policy or a policy descriptor; the message is one of the
    /// fixed ones of design 7.4.
    Policy(String),
    /// A `strict` managed profile that is suspended refuses every request.
    Suspended,
    Timeout,
    Cancelled,
    /// A transport failure, in fixed words.
    Network(String),
    Other(String),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::InvalidUrl => f.write_str("invalid URL"),
            HttpError::InvalidHeader => f.write_str("invalid header"),
            HttpError::InvalidTimeout => f.write_str("invalid timeout"),
            HttpError::RequestBodyTooLarge => f.write_str("request body exceeds the size limit"),
            HttpError::ResponseBodyTooLarge => f.write_str("response body exceeds the size limit"),
            HttpError::TooManyConcurrent => f.write_str("too many concurrent $httpClient requests"),
            HttpError::TooManyRedirects => f.write_str("too many redirects"),
            HttpError::Policy(message)
            | HttpError::Network(message)
            | HttpError::Other(message) => f.write_str(message),
            HttpError::Suspended => f.write_str("the managed profile is suspended"),
            HttpError::Timeout => f.write_str("the request timed out"),
            HttpError::Cancelled => f.write_str("the request was cancelled"),
        }
    }
}

impl std::error::Error for HttpError {}

/// How many `$httpClient` requests one script run may have in flight (design
/// 7.2). A permit is held for the length of one request and given back when it
/// is dropped; a request over the limit fails at once instead of queueing.
#[derive(Clone, Debug)]
pub struct HttpRunBudget {
    permits: Arc<tokio::sync::Semaphore>,
    max: usize,
}

impl HttpRunBudget {
    /// A run's budget: `HTTP_MAX_CONCURRENT` permits.
    pub fn new() -> Self {
        Self::with_limit(HTTP_MAX_CONCURRENT)
    }

    /// A budget of `max` permits; the tests use small ones.
    pub fn with_limit(max: usize) -> Self {
        HttpRunBudget {
            permits: Arc::new(tokio::sync::Semaphore::new(max)),
            max,
        }
    }

    /// How many requests may be in flight at once.
    pub fn max(&self) -> usize {
        self.max
    }

    /// How many more requests may start now.
    pub fn available(&self) -> usize {
        self.permits.available_permits()
    }

    /// A permit for one request, or `TooManyConcurrent` when the budget is
    /// spent; it never waits (design 7.2).
    pub fn try_acquire(&self) -> Result<HttpRunPermit, HttpError> {
        Arc::clone(&self.permits)
            .try_acquire_owned()
            .map(HttpRunPermit)
            .map_err(|_| HttpError::TooManyConcurrent)
    }
}

impl Default for HttpRunBudget {
    fn default() -> Self {
        Self::new()
    }
}

/// One request's place in the budget; dropping it gives the place back.
#[derive(Debug)]
pub struct HttpRunPermit(#[allow(dead_code)] tokio::sync::OwnedSemaphorePermit);

/// One `$notification.post` (design 6.2).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Notification {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub body: Option<String>,
    /// Echoed verbatim as `$event.data["script-options"]` when passed.
    pub script_options: Option<serde_json::Map<String, serde_json::Value>>,
}

impl Notification {
    /// Roughly how many bytes this notification weighs: the texts plus the
    /// serialized options, to be compared with `NOTIFICATION_MAX_BYTES`
    /// (design 6.2).
    pub fn approx_bytes(&self) -> usize {
        fn len(text: &Option<String>) -> usize {
            text.as_ref().map_or(0, String::len)
        }
        let options = self
            .script_options
            .as_ref()
            .and_then(|options| serde_json::to_vec(options).ok())
            .map_or(0, |bytes| bytes.len());
        len(&self.title) + len(&self.subtitle) + len(&self.body) + options
    }
}

impl fmt::Debug for Notification {
    /// How long each text is and how many options there are; never a text and
    /// never an option's value (design 6.2, P5-D24).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn len(text: &Option<String>) -> Option<usize> {
            text.as_ref().map(String::len)
        }
        f.debug_struct("Notification")
            .field("title_len", &len(&self.title))
            .field("subtitle_len", &len(&self.subtitle))
            .field("body_len", &len(&self.body))
            .field(
                "script_options_keys",
                &self.script_options.as_ref().map(serde_json::Map::len),
            )
            .finish()
    }
}

/// Why `$notification.post` did not post (design 6.1, 6.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotifyError {
    /// FR-SCR-10: a script started by a notification event may not post one.
    ForbiddenInNotificationEvent,
    /// The texts and the options together weigh more than
    /// `NOTIFICATION_MAX_BYTES`.
    TooLarge,
}

impl fmt::Display for NotifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotifyError::ForbiddenInNotificationEvent => f.write_str(
                "calling $notification.post inside a notification event script is not allowed",
            ),
            NotifyError::TooLarge => f.write_str("notification payload exceeds size limit"),
        }
    }
}

impl std::error::Error for NotifyError {}

/// What a script may ask of rurge (design 9.1). `EngineScriptHost` in
/// `rurge-engine` is the only thing behind it; `rurge-script` itself knows no
/// engine, no HTTP stack and no policy.
pub trait ScriptHost: Send + Sync {
    fn http_api(&self, _request: ApiRequest) -> BoxFuture<'_, Result<String, &'static str>> {
        Box::pin(async { Err("API unavailable") })
    }

    fn network(&self) -> NetworkView;
    fn geoip(&self, ip: &str) -> GeoInfo;
    fn select_group_details(&self) -> SelectGroupDetails;
    fn set_select_group_policy<'a>(
        &'a self,
        group: &'a str,
        policy: &'a str,
    ) -> BoxFuture<'a, bool>;
    fn retest_group<'a>(&'a self, group: &'a str) -> BoxFuture<'a, Result<Vec<String>, String>>;
    fn set_outbound_mode<'a>(&'a self, mode: &'a str) -> BoxFuture<'a, bool>;
    fn set_http_capture_enabled<'a>(&'a self, enabled: bool) -> BoxFuture<'a, bool>;
    fn set_rewrite_enabled<'a>(&'a self, enabled: bool) -> BoxFuture<'a, bool>;
    fn set_enhanced_mode_enabled<'a>(
        &'a self,
        caller: &'a ScriptCaller,
        enabled: bool,
    ) -> BoxFuture<'a, bool>;
    fn set_cellular_mode_enabled(&self, enabled: bool) -> bool;
    fn logbook(&self, caller: &ScriptCaller, content: &str);
    fn post_notification(
        &self,
        caller: &ScriptCaller,
        note: Notification,
    ) -> Result<String, NotifyError>;
    fn http_request<'a>(
        &'a self,
        caller: &'a ScriptCaller,
        budget: &'a HttpRunBudget,
        request: HttpRequest,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test's request: `S3CR3T` everywhere a request may carry one.
    fn secret_request() -> HttpRequest {
        let mut request = HttpRequest::new(
            HttpMethod::Get,
            "https://user:S3CR3T@example.com:8443/S3CR3T?token=S3CR3T",
        );
        request.headers = Some(vec![("x-S3CR3T".to_string(), b"S3CR3T".to_vec())]);
        request.body = HttpBody::Bytes(b"S3CR3T".to_vec());
        request.policy_descriptor = Some("S3CR3T".to_string());
        request
    }

    #[test]
    fn http_request_debug_redacts_url_headers_body_and_policy_descriptor() {
        let request = secret_request();
        let shown = format!("{request:?}");
        assert!(!shown.contains("S3CR3T"), "{shown}");
        // The origin stays, so that a log line still says where a request went.
        assert!(shown.contains("https://example.com:8443/"), "{shown}");
        assert!(shown.contains("<redacted>"), "{shown}");
        // The header table is a count; the body is a length, never the bytes.
        assert!(shown.contains("headers: Some(1)"), "{shown}");
        assert!(shown.contains("Bytes(6 bytes)"), "{shown}");
        assert!(!shown.contains("83, 51"), "{shown}");
        assert_eq!(request.body.len(), 6);
        assert!(!request.body.is_empty());
        assert!(HttpBody::Empty.is_empty());
        assert_eq!(HttpBody::Json(vec![b'{', b'}']).len(), 2);
    }

    #[test]
    fn http_response_debug_redacts_headers_trailers_and_body() {
        let response = HttpResponse {
            status: 200,
            headers: vec![("x-S3CR3T".to_string(), b"S3CR3T".to_vec())],
            trailers: Some(vec![("x-trailer-S3CR3T".to_string(), b"S3CR3T".to_vec())]),
            body: b"S3CR3T".to_vec(),
        };
        let shown = format!("{response:?}");
        assert!(!shown.contains("S3CR3T"), "{shown}");
        assert!(shown.contains("200"), "{shown}");
        assert!(shown.contains("headers: 1"), "{shown}");
        assert!(shown.contains("trailers: Some(1)"), "{shown}");
        assert!(shown.contains("body_len: 6"), "{shown}");
        assert!(!shown.contains("83, 51"), "{shown}");
        let bare = HttpResponse {
            status: 204,
            headers: Vec::new(),
            trailers: None,
            body: Vec::new(),
        };
        let shown = format!("{bare:?}");
        assert!(shown.contains("trailers: None"), "{shown}");
        assert!(shown.contains("body_len: 0"), "{shown}");
    }

    #[test]
    fn notification_debug_redacts_content_and_options_and_approx_bytes() {
        let mut options = serde_json::Map::new();
        options.insert("action".to_string(), serde_json::json!("S3CR3T"));
        options.insert("text".to_string(), serde_json::json!("S3CR3T too"));
        let note = Notification {
            title: Some("S3CR3T".to_string()),
            subtitle: Some("S3CR3T".to_string()),
            body: Some("S3CR3T".to_string()),
            script_options: Some(options.clone()),
        };
        let shown = format!("{note:?}");
        assert!(!shown.contains("S3CR3T"), "{shown}");
        assert!(shown.contains("title_len: Some(6)"), "{shown}");
        assert!(shown.contains("subtitle_len: Some(6)"), "{shown}");
        assert!(shown.contains("body_len: Some(6)"), "{shown}");
        assert!(shown.contains("script_options_keys: Some(2)"), "{shown}");

        let options_bytes = serde_json::to_vec(&options).expect("options serialize");
        assert_eq!(note.approx_bytes(), 6 + 6 + 6 + options_bytes.len());
        assert_eq!(Notification::default().approx_bytes(), 0);
        let bare = format!("{:?}", Notification::default());
        assert!(bare.contains("title_len: None"), "{bare}");
        assert!(bare.contains("script_options_keys: None"), "{bare}");
        assert_eq!(
            NotifyError::ForbiddenInNotificationEvent.to_string(),
            "calling $notification.post inside a notification event script is not allowed"
        );
        assert_eq!(
            NotifyError::TooLarge.to_string(),
            "notification payload exceeds size limit"
        );
    }

    #[test]
    fn http_run_budget_enforces_limit_and_releases_on_drop() {
        let budget = HttpRunBudget::with_limit(2);
        assert_eq!(budget.max(), 2);
        assert_eq!(budget.available(), 2);
        let first = budget.try_acquire().expect("first permit");
        let second = budget.try_acquire().expect("second permit");
        assert_eq!(budget.available(), 0);
        assert_eq!(
            budget.try_acquire().err(),
            Some(HttpError::TooManyConcurrent)
        );
        drop(first);
        assert_eq!(budget.available(), 1);
        let third = budget.try_acquire().expect("a permit is back");
        assert_eq!(budget.available(), 0);
        drop(second);
        drop(third);
        assert_eq!(budget.available(), 2);
        assert_eq!(HttpRunBudget::new().max(), HTTP_MAX_CONCURRENT);
        assert_eq!(HttpRunBudget::default().available(), HTTP_MAX_CONCURRENT);
    }

    #[test]
    fn validate_timeout_rejects_zero_and_over_max_accepts_bounds() {
        assert_eq!(
            HttpRequest::validate_timeout(Duration::ZERO),
            Err(HttpError::InvalidTimeout)
        );
        assert_eq!(
            HttpRequest::validate_timeout(Duration::from_secs(301)),
            Err(HttpError::InvalidTimeout)
        );
        for accepted in [
            Duration::from_millis(1),
            Duration::from_secs(5),
            Duration::from_secs(300),
        ] {
            assert_eq!(HttpRequest::validate_timeout(accepted), Ok(accepted));
        }
        assert_eq!(HttpMethod::Patch.as_str(), "PATCH");
        assert_eq!(HttpMethod::Get.as_str(), "GET");
        assert_eq!(HttpMethod::Options.as_str(), "OPTIONS");
        assert_eq!(HttpError::InvalidUrl.to_string(), "invalid URL");
    }
}
