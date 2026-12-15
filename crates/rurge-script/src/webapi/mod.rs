//! The WebAPI subset a script may use (phase 5 M4 design 8, M4-D30 to M4-D32):
//! `atob` / `btoa`, `TextEncoder` / `TextDecoder`, `URL` / `URLSearchParams`,
//! the `crypto` calls and the `fetch` adapter over `ScriptHost::http_request`.
//!
//! Everything here is plain Rust on the packages the lock file already holds
//! (`base64`, `url`, `ring`, `serde_json`); the JavaScript bindings that hand
//! these calls to a script are M4b's, after the owner answers the phase 5
//! design's Q1. No message here repeats what a script passed in: a key, a
//! plaintext, a URL path or query, a header value (phase 5 design 11).

use std::fmt;

pub mod base64;
pub mod crypto;
pub mod encoding;
pub mod fetch;
pub mod url;

/// Why a WebAPI call failed: the shape of the exceptions the browser raises,
/// in fixed English (phase 5 M4 design 8.1 to 8.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebApiError {
    /// The input holds a character the call does not take (`DOMException`
    /// `InvalidCharacterError`).
    InvalidCharacter,
    /// A value outside the range the call accepts (`RangeError`).
    Range(String),
    /// A value of the wrong kind (`TypeError`).
    Type(String),
    /// More than the quota a call may use, as in `crypto.getRandomValues`
    /// (`QuotaExceededError`).
    QuotaExceeded,
    /// A call the platform does not support, such as a 192-bit AES-GCM key
    /// (`NotSupportedError`).
    NotSupported(String),
    /// Data the call cannot use (`DataError`).
    Data(String),
    /// An operation that failed for a reason the caller cannot see
    /// (`OperationError`).
    Operation(String),
    /// `fetch` with `redirect: "error"` met a redirect.
    RedirectDisallowed,
    /// The host refused the request (phase 5 M4 design 7.1).
    Http(crate::host::HttpError),
}

impl fmt::Display for WebApiError {
    /// The message of the variant. Each message is one the WebAPI code writes
    /// itself, never text a script supplied.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WebApiError::InvalidCharacter => f.write_str("invalid character"),
            WebApiError::Range(message)
            | WebApiError::Type(message)
            | WebApiError::NotSupported(message)
            | WebApiError::Data(message)
            | WebApiError::Operation(message) => f.write_str(message),
            WebApiError::QuotaExceeded => f.write_str("quota exceeded"),
            WebApiError::RedirectDisallowed => f.write_str("redirect not allowed"),
            WebApiError::Http(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for WebApiError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            WebApiError::Http(error) => Some(error),
            _ => None,
        }
    }
}

impl From<crate::host::HttpError> for WebApiError {
    fn from(error: crate::host::HttpError) -> Self {
        WebApiError::Http(error)
    }
}
