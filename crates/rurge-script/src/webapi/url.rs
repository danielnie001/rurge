//! `URL` / `URLSearchParams` (phase 5 M4 design 8.3): the query table that
//! keeps its order and its duplicates, and a parsed URL whose `Debug` shows
//! nothing but its origin (phase 5 design 11).

use std::fmt;

use url::Url;

use super::WebApiError;

/// `URLSearchParams`: the query pairs in the order they were added, duplicates
/// and all (design 8.3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UrlSearchParams {
    entries: Vec<(String, String)>,
}

/// A parsed `URL` (design 8.3). `Debug` prints the origin only: the user name,
/// the password, the path and the query may each be a token.
#[derive(Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    inner: Url,
}

impl UrlSearchParams {
    /// An empty table.
    pub fn new() -> Self {
        UrlSearchParams::default()
    }

    /// The table of a query string, with or without its leading `?`.
    pub fn from_query(query: &str) -> Self {
        let query = query.strip_prefix('?').unwrap_or(query);
        UrlSearchParams {
            entries: url::form_urlencoded::parse(query.as_bytes())
                .into_owned()
                .collect(),
        }
    }

    /// A table of the pairs given.
    pub fn from_entries(entries: Vec<(String, String)>) -> Self {
        UrlSearchParams { entries }
    }

    /// Add a pair at the end.
    pub fn append(&mut self, name: impl Into<String>, value: impl Into<String>) {
        self.entries.push((name.into(), value.into()));
    }

    /// Remove the pairs named `name`, or only the one that also has `value`.
    pub fn delete(&mut self, name: &str, value: Option<&str>) {
        self.entries.retain(|(entry_name, entry_value)| {
            entry_name != name || value.is_some_and(|value| entry_value != value)
        });
    }

    /// The first value of `name`.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(entry_name, _)| entry_name == name)
            .map(|(_, value)| value.as_str())
    }

    /// Every value of `name`, in order.
    pub fn get_all(&self, name: &str) -> Vec<&str> {
        self.entries
            .iter()
            .filter(|(entry_name, _)| entry_name == name)
            .map(|(_, value)| value.as_str())
            .collect()
    }

    /// Whether a pair matches.
    pub fn has(&self, name: &str, value: Option<&str>) -> bool {
        self.entries.iter().any(|(entry_name, entry_value)| {
            entry_name == name && value.is_none_or(|value| entry_value == value)
        })
    }

    /// Replace the first pair named `name` and drop the others, or add one.
    pub fn set(&mut self, name: impl Into<String>, value: impl Into<String>) {
        let name = name.into();
        let value = value.into();
        let Some(first) = self
            .entries
            .iter()
            .position(|(entry_name, _)| *entry_name == name)
        else {
            self.entries.push((name, value));
            return;
        };
        self.entries[first].1 = value;
        let mut kept = false;
        self.entries.retain(|(entry_name, _)| {
            if *entry_name != name {
                return true;
            }
            let first_one = !kept;
            kept = true;
            first_one
        });
    }

    /// Sort by name in UTF-16 code unit order, keeping equal names in order.
    pub fn sort(&mut self) {
        self.entries
            .sort_by(|(left, _), (right, _)| left.encode_utf16().cmp(right.encode_utf16()));
    }

    /// The pairs, in order.
    pub fn entries(&self) -> &[(String, String)] {
        &self.entries
    }

    /// How many pairs there are.
    pub fn size(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are no pairs.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl fmt::Display for UrlSearchParams {
    /// The `application/x-www-form-urlencoded` serialization.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        serializer.extend_pairs(self.entries.iter());
        f.write_str(&serializer.finish())
    }
}

impl ParsedUrl {
    /// Parse `input`, resolved against `base` when one is given; anything the
    /// URL parser refuses is a `TypeError` (design 8.3).
    pub fn parse(input: &str, base: Option<&str>) -> Result<Self, WebApiError> {
        let parsed = match base {
            Some(base) => Url::parse(base).and_then(|base| base.join(input)),
            None => Url::parse(input),
        };
        parsed
            .map(|inner| ParsedUrl { inner })
            .map_err(|_| WebApiError::Type("invalid URL".to_string()))
    }

    /// The whole URL.
    pub fn href(&self) -> &str {
        self.inner.as_str()
    }

    /// Scheme, host and port only.
    pub fn origin(&self) -> String {
        self.inner.origin().ascii_serialization()
    }

    /// The scheme, with its trailing colon.
    pub fn protocol(&self) -> String {
        format!("{}:", self.inner.scheme())
    }

    /// The user name.
    pub fn username(&self) -> &str {
        self.inner.username()
    }

    /// The password, or the empty string when there is none.
    pub fn password(&self) -> &str {
        self.inner.password().unwrap_or("")
    }

    /// The host, with its port when the port is not the scheme's default.
    pub fn host(&self) -> String {
        self.inner[url::Position::BeforeHost..url::Position::AfterPort].to_string()
    }

    /// The host without its port.
    pub fn hostname(&self) -> &str {
        self.inner.host_str().unwrap_or("")
    }

    /// The explicit port, or the empty string when there is none.
    pub fn port(&self) -> String {
        self.inner
            .port()
            .map_or_else(String::new, |port| port.to_string())
    }

    /// The path.
    pub fn pathname(&self) -> &str {
        self.inner.path()
    }

    /// The query with its leading `?`, or the empty string.
    pub fn search(&self) -> String {
        self.inner
            .query()
            .map_or_else(String::new, |query| format!("?{query}"))
    }

    /// The fragment with its leading `#`, or the empty string.
    pub fn hash(&self) -> String {
        self.inner
            .fragment()
            .map_or_else(String::new, |fragment| format!("#{fragment}"))
    }

    /// The query as a table.
    pub fn search_params(&self) -> UrlSearchParams {
        UrlSearchParams::from_query(self.inner.query().unwrap_or(""))
    }

    /// The underlying URL.
    pub fn as_url(&self) -> &Url {
        &self.inner
    }

    /// Replace the path.
    pub fn set_pathname(&mut self, path: &str) {
        self.inner.set_path(path);
    }

    /// Replace the query, with or without its leading `?`.
    pub fn set_search(&mut self, search: &str) {
        let search = search.strip_prefix('?').unwrap_or(search);
        if search.is_empty() {
            self.inner.set_query(None);
        } else {
            self.inner.set_query(Some(search));
        }
    }

    /// Replace the query with the table's serialization.
    pub fn set_search_params(&mut self, params: &UrlSearchParams) {
        if params.is_empty() {
            self.inner.set_query(None);
        } else {
            self.inner.set_query(Some(&params.to_string()));
        }
    }

    /// Replace the fragment, with or without its leading `#`.
    pub fn set_hash(&mut self, hash: &str) {
        let hash = hash.strip_prefix('#').unwrap_or(hash);
        if hash.is_empty() {
            self.inner.set_fragment(None);
        } else {
            self.inner.set_fragment(Some(hash));
        }
    }

    /// Replace the user name.
    pub fn set_username(&mut self, username: &str) -> Result<(), WebApiError> {
        self.inner
            .set_username(username)
            .map_err(|_| WebApiError::Type("cannot set the username".to_string()))
    }

    /// Replace the password, or drop it with `None`.
    pub fn set_password(&mut self, password: Option<&str>) -> Result<(), WebApiError> {
        self.inner
            .set_password(password)
            .map_err(|_| WebApiError::Type("cannot set the password".to_string()))
    }

    /// Replace the port, or drop it with `None`.
    pub fn set_port(&mut self, port: Option<u16>) -> Result<(), WebApiError> {
        self.inner
            .set_port(port)
            .map_err(|_| WebApiError::Type("cannot set the port".to_string()))
    }

    /// Assign a DOM URL host, including an optional port or bracketed IPv6.
    pub fn set_host(&mut self, host: &str) -> Result<(), WebApiError> {
        url::quirks::set_host(&mut self.inner, host)
            .map_err(|_| WebApiError::Type("cannot set the host".to_string()))
    }

    /// Replace the scheme, with or without its trailing colon.
    pub fn set_protocol(&mut self, protocol: &str) -> Result<(), WebApiError> {
        url::quirks::set_protocol(&mut self.inner, protocol)
            .map_err(|_| WebApiError::Type("cannot set the protocol".to_string()))
    }

    /// Replace the host name alone.
    pub fn set_hostname(&mut self, hostname: &str) -> Result<(), WebApiError> {
        self.inner
            .set_host(Some(hostname))
            .map_err(|_| WebApiError::Type("cannot set the host".to_string()))
    }
}

impl fmt::Debug for ParsedUrl {
    /// The origin only, never the user name, the password, the path, the query
    /// or the fragment (design 8.3, phase 5 design 11).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ParsedUrl")
            .field(&rurge_config::remote::origin(&self.inner))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsed_url_resolves_relative_against_base_and_reads_components() {
        let url = ParsedUrl::parse("https://user:pw@example.com:8443/a/b?x=1&y=2#frag", None)
            .expect("parse");
        assert_eq!(
            url.href(),
            "https://user:pw@example.com:8443/a/b?x=1&y=2#frag"
        );
        assert_eq!(url.origin(), "https://example.com:8443");
        assert_eq!(url.protocol(), "https:");
        assert_eq!(url.username(), "user");
        assert_eq!(url.password(), "pw");
        assert_eq!(url.host(), "example.com:8443");
        assert_eq!(url.hostname(), "example.com");
        assert_eq!(url.port(), "8443");
        assert_eq!(url.pathname(), "/a/b");
        assert_eq!(url.search(), "?x=1&y=2");
        assert_eq!(url.hash(), "#frag");
        let params = url.search_params();
        assert_eq!(params.get("x"), Some("1"));
        assert_eq!(params.get_all("y"), vec!["2"]);
        assert_eq!(url.as_url().scheme(), "https");

        // A default port is not part of the host, and the empty parts are empty.
        let plain = ParsedUrl::parse("http://example.com", None).expect("parse");
        assert_eq!(plain.href(), "http://example.com/");
        assert_eq!(plain.host(), "example.com");
        assert_eq!(plain.hostname(), "example.com");
        assert_eq!(plain.port(), "");
        assert_eq!(plain.password(), "");
        assert_eq!(plain.username(), "");
        assert_eq!(plain.pathname(), "/");
        assert_eq!(plain.search(), "");
        assert_eq!(plain.hash(), "");
        assert_eq!(plain.origin(), "http://example.com");

        // A relative reference is resolved against the base.
        let resolved = ParsedUrl::parse("../c?z=3", Some("https://example.com/a/b"))
            .expect("parse against a base");
        assert_eq!(resolved.href(), "https://example.com/c?z=3");
        assert_eq!(resolved.pathname(), "/c");
        assert_eq!(resolved.search(), "?z=3");
        let other = ParsedUrl::parse("//other.example/x", Some("https://example.com/"))
            .expect("parse a protocol-relative reference");
        assert_eq!(other.host(), "other.example");

        match ParsedUrl::parse("not a url", None) {
            Err(WebApiError::Type(message)) => assert_eq!(message, "invalid URL"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn parsed_url_mutators_update_href_and_sync_search_params() {
        let mut url = ParsedUrl::parse("https://example.com/a?x=1", None).expect("parse");
        url.set_pathname("/b/c");
        assert_eq!(url.href(), "https://example.com/b/c?x=1");
        url.set_search("?y=2&z=3");
        assert_eq!(url.href(), "https://example.com/b/c?y=2&z=3");
        assert_eq!(url.search_params().get("y"), Some("2"));
        url.set_search("");
        assert_eq!(url.href(), "https://example.com/b/c");
        url.set_search_params(&UrlSearchParams::from_query("?k=v&k=w"));
        assert_eq!(url.search(), "?k=v&k=w");
        url.set_hash("#top");
        assert_eq!(url.hash(), "#top");
        url.set_hash("");
        assert_eq!(url.hash(), "");

        url.set_username("u").expect("username");
        url.set_password(Some("p")).expect("password");
        url.set_port(Some(9443)).expect("port");
        assert_eq!(url.href(), "https://u:p@example.com:9443/b/c?k=v&k=w");
        url.set_hostname("other.example").expect("hostname");
        assert_eq!(url.hostname(), "other.example");
        url.set_port(None).expect("port");
        assert_eq!(url.port(), "");
        url.set_password(None).expect("password");
        assert_eq!(url.password(), "");
        assert_eq!(url.host(), "other.example");
        url.set_search_params(&UrlSearchParams::new());
        assert_eq!(url.href(), "https://u@other.example/b/c");
        assert_eq!(url.search(), "");
    }

    #[test]
    fn url_search_params_preserves_order_duplicates_delete_and_set() {
        let params = UrlSearchParams::from_query("?a=1&b=2&a=3&c");
        let expected: Vec<(String, String)> = vec![
            ("a".to_string(), "1".to_string()),
            ("b".to_string(), "2".to_string()),
            ("a".to_string(), "3".to_string()),
            ("c".to_string(), String::new()),
        ];
        assert_eq!(params.entries(), expected.as_slice());
        assert_eq!(params.get("a"), Some("1"));
        assert_eq!(params.get_all("a"), vec!["1", "3"]);
        assert_eq!(params.get("missing"), None);
        assert!(params.has("c", None));
        assert!(params.has("a", Some("3")));
        assert!(!params.has("a", Some("9")));
        assert_eq!(params.size(), 4);
        assert!(!params.is_empty());
        assert_eq!(params.to_string(), "a=1&b=2&a=3&c=");

        // The reader decodes `+` and `%xx`, the writer encodes them again.
        let decoded = UrlSearchParams::from_query("q=a+b&r=%2B%26");
        assert_eq!(decoded.get("q"), Some("a b"));
        assert_eq!(decoded.get("r"), Some("+&"));
        assert_eq!(decoded.to_string(), "q=a+b&r=%2B%26");

        let mut params = UrlSearchParams::new();
        assert!(params.is_empty());
        assert_eq!(params.to_string(), "");
        params.append("a", "1");
        params.append("a", "2");
        params.append("b", "3");
        assert_eq!(params.to_string(), "a=1&a=2&b=3");
        params.delete("a", Some("1"));
        assert_eq!(params.to_string(), "a=2&b=3");
        params.append("a", "4");
        params.delete("a", None);
        assert_eq!(params.to_string(), "b=3");
        params.set("b", "30");
        assert_eq!(params.to_string(), "b=30");
        params.append("b", "31");
        params.set("b", "32");
        assert_eq!(params.to_string(), "b=32");
        params.set("c", "1");
        assert_eq!(params.to_string(), "b=32&c=1");

        let built = UrlSearchParams::from_entries(vec![
            ("x".to_string(), "1".to_string()),
            ("y".to_string(), "2".to_string()),
        ]);
        assert_eq!(built.to_string(), "x=1&y=2");
    }

    #[test]
    fn url_search_params_sort_uses_utf16_code_unit_order() {
        // U+10000 is the surrogate pair D800 DC00 in UTF-16, so it sorts
        // before U+FF00; in UTF-8 byte order it would sort after it.
        let mut params = UrlSearchParams::from_entries(vec![
            ("\u{FF00}".to_string(), "bmp".to_string()),
            ("\u{10000}".to_string(), "astral".to_string()),
            ("a".to_string(), "ascii".to_string()),
            ("\u{FF00}".to_string(), "bmp2".to_string()),
            ("\u{10001}".to_string(), "astral2".to_string()),
        ]);
        params.sort();
        let keys: Vec<&str> = params
            .entries()
            .iter()
            .map(|(key, _)| key.as_str())
            .collect();
        assert_eq!(
            keys,
            vec!["a", "\u{10000}", "\u{10001}", "\u{FF00}", "\u{FF00}"]
        );
        // Equal names keep the order they were added in.
        let values: Vec<&str> = params
            .entries()
            .iter()
            .map(|(_, value)| value.as_str())
            .collect();
        assert_eq!(values, vec!["ascii", "astral", "astral2", "bmp", "bmp2"]);
        let mut utf8_order = vec!["\u{FF00}", "\u{10000}"];
        utf8_order.sort();
        assert_eq!(utf8_order, vec!["\u{FF00}", "\u{10000}"]);
    }

    #[test]
    fn parsed_url_debug_redacts_credentials_path_and_query() {
        let url = ParsedUrl::parse(
            "https://user:S3CR3T@example.com:8443/S3CR3T?token=S3CR3T#S3CR3T",
            None,
        )
        .expect("parse");
        let shown = format!("{url:?}");
        assert!(!shown.contains("S3CR3T"), "{shown}");
        assert!(!shown.contains("user"), "{shown}");
        assert!(shown.contains("https://example.com:8443/"), "{shown}");
    }
}
