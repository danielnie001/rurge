//! The `fetch` adapter (phase 5 M4 design 8.5, M4-D32): a request a script
//! wrote, turned into the same `ScriptHost::http_request` call `$httpClient`
//! makes, and the answer read the way `fetch` reads one.

use std::fmt;
use std::time::Duration;

use super::WebApiError;
use crate::host::{
    HTTP_DEFAULT_TIMEOUT, HttpBody, HttpMethod, HttpRequest, HttpResponse, HttpRunBudget,
    ScriptCaller, ScriptHost,
};

/// What `fetch` does with a redirect (design 8.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FetchRedirect {
    /// Follow it, the default.
    #[default]
    Follow,
    /// Answer the redirect to the caller.
    Manual,
    /// Fail the call.
    Error,
}

/// One `fetch` request (design 8.5). `Debug` prints the origin of the URL, the
/// count of headers and the length of the body, never their content.
#[derive(Clone, PartialEq, Eq)]
pub struct FetchRequest {
    pub url: String,
    pub method: HttpMethod,
    pub headers: Vec<(String, Vec<u8>)>,
    pub body: HttpBody,
    pub redirect: FetchRedirect,
    pub timeout: Duration,
}

impl FetchRequest {
    /// A `GET` to `url` that follows redirects, with no header and no body.
    pub fn new(url: impl Into<String>) -> Self {
        FetchRequest {
            url: url.into(),
            method: HttpMethod::Get,
            headers: Vec::new(),
            body: HttpBody::Empty,
            redirect: FetchRedirect::Follow,
            timeout: HTTP_DEFAULT_TIMEOUT,
        }
    }
}

impl fmt::Debug for FetchRequest {
    /// The origin only, and counts (design 8.5, phase 5 design 11).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FetchRequest")
            .field("url", &origin_of(&self.url))
            .field("method", &self.method)
            .field("headers", &self.headers.len())
            .field("body", &self.body)
            .field("redirect", &self.redirect)
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// What a URL may show: its scheme, host and port and nothing else.
fn origin_of(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(url) => rurge_config::remote::origin(&url),
        Err(_) => "<unparsed>".to_string(),
    }
}

/// What `fetch` answered (design 8.5). `Debug` prints the status and counts.
#[derive(Clone, PartialEq, Eq)]
pub struct FetchResponse {
    inner: HttpResponse,
}

impl FetchResponse {
    /// Wrap what the host answered.
    fn from_http(inner: HttpResponse) -> Self {
        FetchResponse { inner }
    }

    /// The status code.
    pub fn status(&self) -> u16 {
        self.inner.status
    }

    /// Whether the status is 2xx (`Response.ok`).
    pub fn ok(&self) -> bool {
        (200..=299).contains(&self.inner.status)
    }

    /// Every header, as it came.
    pub fn headers(&self) -> &[(String, Vec<u8>)] {
        &self.inner.headers
    }

    /// The values of `name`, case-insensitively, joined with `", "`.
    pub fn header(&self, name: &str) -> Option<String> {
        let values: Vec<String> = self
            .inner
            .headers
            .iter()
            .filter(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| header_text(value))
            .collect();
        if values.is_empty() {
            None
        } else {
            Some(values.join(", "))
        }
    }

    /// Whether a header named `name` came, case-insensitively.
    pub fn has_header(&self, name: &str) -> bool {
        self.inner
            .headers
            .iter()
            .any(|(header, _)| header.eq_ignore_ascii_case(name))
    }

    /// The body if all a script asked for was the bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.inner.body
    }

    /// The body as text, invalid UTF-8 replaced.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.inner.body).into_owned()
    }

    /// The body as JSON.
    pub fn json(&self) -> Result<serde_json::Value, WebApiError> {
        parse_json(self.bytes())
    }
}

pub(crate) fn header_text(value: &[u8]) -> String {
    String::from_utf8_lossy(value).into_owned()
}

pub(crate) fn parse_json(body: &[u8]) -> Result<serde_json::Value, WebApiError> {
    serde_json::from_slice(body).map_err(|_| WebApiError::Type("invalid JSON body".to_string()))
}

impl fmt::Debug for FetchResponse {
    /// The status, the count of headers and the length of the body
    /// (design 8.5, phase 5 design 11).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FetchResponse")
            .field("status", &self.inner.status)
            .field("headers", &self.inner.headers.len())
            .field("body_len", &self.inner.body.len())
            .finish()
    }
}

/// `fetch`: one request through the host's `$httpClient` channel (design 8.5).
pub async fn fetch(
    host: &dyn ScriptHost,
    caller: &ScriptCaller,
    budget: &HttpRunBudget,
    req: FetchRequest,
) -> Result<FetchResponse, WebApiError> {
    let FetchRequest {
        url,
        method,
        headers,
        body,
        redirect,
        timeout,
    } = req;
    let mut request = HttpRequest::new(method, url);
    // A header table the script wrote replaced every default one; an empty one
    // leaves the choice to the host, as `$httpClient` does.
    request.headers = if headers.is_empty() {
        None
    } else {
        Some(headers)
    };
    request.body = body;
    request.timeout = timeout;
    request.auto_redirect = redirect == FetchRedirect::Follow;
    // `fetch` keeps no cookie of its own: a script that wants the cookie jar
    // uses `$httpClient` (design 8.5).
    request.auto_cookie = false;
    request.binary_mode = true;
    request.full_header_mode = true;

    let response = host.http_request(caller, budget, request).await?;
    if redirect == FetchRedirect::Error
        && matches!(response.status, 301 | 302 | 303 | 307 | 308)
        && response
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("location"))
    {
        return Err(WebApiError::RedirectDisallowed);
    }
    Ok(FetchResponse::from_http(response))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::host::{
        BoxFuture, GeoInfo, HttpError, NetworkView, Notification, NotifyError, SelectGroupDetails,
    };

    /// A host that records the request it was handed and answers with one
    /// fixed response.
    struct FakeHost {
        response: HttpResponse,
        seen: Mutex<Option<HttpRequest>>,
    }

    impl FakeHost {
        fn with(response: HttpResponse) -> Arc<Self> {
            Arc::new(FakeHost {
                response,
                seen: Mutex::new(None),
            })
        }

        fn seen(&self) -> Option<HttpRequest> {
            self.seen.lock().expect("the seen slot").clone()
        }
    }

    impl ScriptHost for FakeHost {
        fn network(&self) -> NetworkView {
            NetworkView::default()
        }

        fn geoip(&self, _ip: &str) -> GeoInfo {
            GeoInfo::default()
        }

        fn select_group_details(&self) -> SelectGroupDetails {
            SelectGroupDetails::default()
        }

        fn set_select_group_policy<'a>(
            &'a self,
            _group: &'a str,
            _policy: &'a str,
        ) -> BoxFuture<'a, bool> {
            Box::pin(async { false })
        }

        fn retest_group<'a>(
            &'a self,
            _group: &'a str,
        ) -> BoxFuture<'a, Result<Vec<String>, String>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn set_outbound_mode<'a>(&'a self, _mode: &'a str) -> BoxFuture<'a, bool> {
            Box::pin(async { false })
        }

        fn set_http_capture_enabled<'a>(&'a self, _enabled: bool) -> BoxFuture<'a, bool> {
            Box::pin(async { false })
        }

        fn set_rewrite_enabled<'a>(&'a self, _enabled: bool) -> BoxFuture<'a, bool> {
            Box::pin(async { false })
        }

        fn set_enhanced_mode_enabled<'a>(
            &'a self,
            _caller: &'a ScriptCaller,
            _enabled: bool,
        ) -> BoxFuture<'a, bool> {
            Box::pin(async { false })
        }

        fn set_cellular_mode_enabled(&self, _enabled: bool) -> bool {
            false
        }

        fn logbook(&self, _caller: &ScriptCaller, _content: &str) {}

        fn post_notification(
            &self,
            _caller: &ScriptCaller,
            _note: Notification,
        ) -> Result<String, NotifyError> {
            Err(NotifyError::TooLarge)
        }

        fn http_request<'a>(
            &'a self,
            _caller: &'a ScriptCaller,
            _budget: &'a HttpRunBudget,
            request: HttpRequest,
        ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
            *self.seen.lock().expect("the seen slot") = Some(request);
            let response = self.response.clone();
            Box::pin(async move { Ok(response) })
        }
    }

    fn caller() -> ScriptCaller {
        ScriptCaller {
            name: Arc::from("test-script"),
            session_id: Arc::from("session-1"),
            reach: rurge_config::Reach::Anywhere,
            is_notification_event: false,
        }
    }

    fn answer(status: u16, headers: Vec<(&str, &str)>, body: &[u8]) -> HttpResponse {
        HttpResponse {
            status,
            headers: headers
                .into_iter()
                .map(|(name, value)| (name.to_string(), value.as_bytes().to_vec()))
                .collect(),
            trailers: None,
            body: body.to_vec(),
        }
    }

    #[tokio::test]
    async fn fetch_maps_request_defaults_auto_cookie_false_and_reads_ok_headers_text_json() {
        let host = FakeHost::with(answer(
            200,
            vec![
                ("Content-Type", "application/json"),
                ("X-Thing", "one"),
                ("x-thing", "two"),
            ],
            br#"{"ok":true,"value":42}"#,
        ));
        let caller = caller();
        let budget = HttpRunBudget::new();
        let mut request = FetchRequest::new("https://example.com/path?q=1");
        request
            .headers
            .push(("X-Put".to_string(), b"value".to_vec()));
        request.body = HttpBody::Bytes(b"body".to_vec());

        let response = fetch(host.as_ref(), &caller, &budget, request)
            .await
            .expect("fetch");
        assert_eq!(response.status(), 200);
        assert!(response.ok());
        assert_eq!(
            response.header("content-type"),
            Some("application/json".to_string())
        );
        assert_eq!(response.header("x-thing"), Some("one, two".to_string()));
        assert_eq!(response.header("X-THING"), Some("one, two".to_string()));
        assert_eq!(response.header("x-other"), None);
        assert!(response.has_header("X-THING"));
        assert!(response.has_header("content-type"));
        assert!(!response.has_header("x-other"));
        assert_eq!(response.bytes(), br#"{"ok":true,"value":42}"#.as_slice());
        assert_eq!(response.text(), r#"{"ok":true,"value":42}"#);
        let json = response.json().expect("the body is JSON");
        assert_eq!(json["ok"], true);
        assert_eq!(json["value"], 42);
        assert_eq!(response.headers().len(), 3);

        let seen = host.seen().expect("the host saw the request");
        assert_eq!(seen.method, HttpMethod::Get);
        assert_eq!(seen.url, "https://example.com/path?q=1");
        assert!(!seen.auto_cookie);
        assert!(seen.auto_redirect);
        assert!(seen.binary_mode);
        assert!(seen.full_header_mode);
        assert_eq!(seen.timeout, HTTP_DEFAULT_TIMEOUT);
        assert_eq!(
            seen.headers,
            Some(vec![("X-Put".to_string(), b"value".to_vec())])
        );
        assert_eq!(seen.body, HttpBody::Bytes(b"body".to_vec()));
        assert_eq!(seen.policy, None);
        assert_eq!(seen.policy_descriptor, None);
        assert!(!seen.insecure);

        // A request with no header table lets the host bring its own defaults.
        fetch(
            host.as_ref(),
            &caller,
            &budget,
            FetchRequest::new("https://example.com/"),
        )
        .await
        .expect("fetch");
        assert_eq!(host.seen().expect("seen").headers, None);
    }

    #[tokio::test]
    async fn fetch_redirect_follow_and_manual_modes() {
        let host = FakeHost::with(answer(302, vec![("Location", "/next")], b""));
        let caller = caller();
        let budget = HttpRunBudget::new();
        assert_eq!(FetchRedirect::default(), FetchRedirect::Follow);

        let followed = fetch(
            host.as_ref(),
            &caller,
            &budget,
            FetchRequest::new("https://example.com/a"),
        )
        .await
        .expect("fetch");
        assert_eq!(followed.status(), 302);
        assert!(!followed.ok());
        assert!(host.seen().expect("seen").auto_redirect);

        let mut request = FetchRequest::new("https://example.com/b");
        request.redirect = FetchRedirect::Manual;
        let manual = fetch(host.as_ref(), &caller, &budget, request)
            .await
            .expect("fetch");
        assert_eq!(manual.status(), 302);
        assert!(!manual.ok());
        assert_eq!(manual.header("location"), Some("/next".to_string()));
        assert!(!host.seen().expect("seen").auto_redirect);
        assert_eq!(manual.text(), "");
        assert_eq!(manual.bytes(), b"".as_slice());
    }

    #[tokio::test]
    async fn fetch_redirect_error_rejects_3xx_with_location() {
        let caller = caller();
        let budget = HttpRunBudget::new();
        for status in [301u16, 302, 303, 307, 308] {
            let host = FakeHost::with(answer(
                status,
                vec![("Location", "https://elsewhere.example/")],
                b"",
            ));
            let mut request = FetchRequest::new("https://example.com/a");
            request.redirect = FetchRedirect::Error;
            assert_eq!(
                fetch(host.as_ref(), &caller, &budget, request).await,
                Err(WebApiError::RedirectDisallowed),
                "{status}"
            );
            assert!(!host.seen().expect("seen").auto_redirect);
        }
        // A 3xx without a `Location` is not a redirect, and a 200 is not one
        // either; both come back to the caller.
        for (status, headers) in [
            (304u16, Vec::new()),
            (300, vec![("Location", "/elsewhere")]),
            (305, vec![("Location", "/elsewhere")]),
            (200, vec![("Location", "/elsewhere")]),
        ] {
            let host = FakeHost::with(answer(status, headers, b"x"));
            let mut request = FetchRequest::new("https://example.com/a");
            request.redirect = FetchRedirect::Error;
            let response = fetch(host.as_ref(), &caller, &budget, request)
                .await
                .unwrap_or_else(|error| panic!("{status}: {error}"));
            assert_eq!(response.status(), status);
        }
    }

    #[tokio::test]
    async fn fetch_request_and_response_debug_redact_secrets() {
        let mut request =
            FetchRequest::new("https://user:S3CR3T@example.com:8443/S3CR3T?token=S3CR3T");
        request
            .headers
            .push(("x-S3CR3T".to_string(), b"S3CR3T".to_vec()));
        request.body = HttpBody::Bytes(b"S3CR3T".to_vec());
        let shown = format!("{request:?}");
        assert!(!shown.contains("S3CR3T"), "{shown}");
        assert!(!shown.contains("user"), "{shown}");
        assert!(shown.contains("https://example.com:8443/"), "{shown}");
        assert!(!shown.contains("83, 51"), "{shown}");
        assert!(shown.contains("Bytes(6 bytes)"), "{shown}");

        let host = FakeHost::with(response_with_every_secret());
        let caller = caller();
        let budget = HttpRunBudget::new();
        let response = fetch(host.as_ref(), &caller, &budget, request)
            .await
            .expect("fetch");
        let shown = format!("{response:?}");
        assert!(!shown.contains("S3CR3T"), "{shown}");
        assert!(!shown.contains("83, 51"), "{shown}");
        assert!(shown.contains("200"), "{shown}");
        assert!(shown.contains("headers: 1"), "{shown}");
        assert!(shown.contains("body_len: 6"), "{shown}");
    }

    fn response_with_every_secret() -> HttpResponse {
        HttpResponse {
            status: 200,
            headers: vec![("x-S3CR3T".to_string(), b"S3CR3T".to_vec())],
            trailers: Some(vec![("x-trailer-S3CR3T".to_string(), b"S3CR3T".to_vec())]),
            body: b"S3CR3T".to_vec(),
        }
    }
}
