//! A small HTTP client for the daemon's API (M4 design §7): plain HTTP, or
//! HTTPS when `http-api-tls` is on, 5 s per request unless the call is given
//! another deadline (`post_within`), `X-Key` header, JSON in and out.

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::Request;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::pki_types::ServerName;
use serde_json::Value;
use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;
use tokio_rustls::TlsConnector;

pub(super) const TIMEOUT: Duration = Duration::from_secs(5);

/// How the client reaches the API: plain HTTP, or HTTPS with the profile's
/// MITM CA as the only root (`phase 4 M2 design 14.2`). The plain client is
/// boxed: it is much larger than the TLS one, and one of these exists for as
/// long as a command runs.
enum Transport {
    Plain(Box<Client<HttpConnector, Full<Bytes>>>),
    Tls {
        addr: SocketAddr,
        connector: TlsConnector,
        name: ServerName<'static>,
    },
}

pub struct ApiClient {
    base: String,
    key: String,
    transport: Transport,
}

#[derive(Debug)]
pub enum ClientError {
    Unreachable(String),
    /// No answer within the time the call was given.
    Timeout(Duration),
    BadBody(String),
    /// The status line arrived but the body did not (the peer closed the
    /// connection, or the deadline hit while reading it). `rurge stop` accepts
    /// this behind a 2xx: the daemon may exit before its `{}` is fully flushed.
    BodyLost {
        status: u16,
    },
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::Unreachable(e) => write!(f, "{e}"),
            ClientError::Timeout(limit) => {
                write!(f, "timed out after {} s", limit.as_secs())
            }
            ClientError::BadBody(e) => write!(f, "invalid response body: {e}"),
            ClientError::BodyLost { status } => {
                write!(
                    f,
                    "answered {status} but the connection closed before the body"
                )
            }
        }
    }
}

impl std::error::Error for ClientError {}

impl ApiClient {
    pub fn new(addr: SocketAddr, key: String) -> ApiClient {
        ApiClient {
            base: format!("http://{addr}"),
            key,
            transport: Transport::Plain(Box::new(
                Client::builder(TokioExecutor::new()).build_http(),
            )),
        }
    }

    /// HTTPS to `addr`, trusting `ca_der` alone and checking the
    /// certificate against the IP of `addr`.
    pub fn with_tls(addr: SocketAddr, key: String, ca_der: &[u8]) -> anyhow::Result<ApiClient> {
        let config = rurge_http::mitm::api::client_config(ca_der)?;
        Ok(ApiClient {
            base: format!("https://{addr}"),
            key,
            transport: Transport::Tls {
                addr,
                connector: TlsConnector::from(config),
                // rustls sends no SNI for an IP address, and the API signs for
                // the local address of the connection then (phase 4 M2 design
                // 14.1), so the address is what the certificate is checked
                // against.
                name: ServerName::IpAddress(addr.ip().into()),
            },
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub async fn get(&self, path: &str) -> Result<(u16, Value), ClientError> {
        self.call("GET", path, None, TIMEOUT).await
    }

    pub async fn post(&self, path: &str, body: Value) -> Result<(u16, Value), ClientError> {
        self.call("POST", path, Some(body), TIMEOUT).await
    }

    /// `post` that waits `limit` instead of `TIMEOUT` (`the phase 5 / M1b
    /// plan's P7 ①`): a download and the reload after it are longer than a
    /// call that only asks.
    pub async fn post_within(
        &self,
        path: &str,
        body: Value,
        limit: Duration,
    ) -> Result<(u16, Value), ClientError> {
        self.call("POST", path, Some(body), limit).await
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        limit: Duration,
    ) -> Result<(u16, Value), ClientError> {
        // What each client is given, not what goes on the wire. The plain
        // client gets an absolute URI: it takes the address to dial and the
        // `Host` header from it, and then writes the URI as origin form.
        // `client::conn` has no such step — it writes the URI it is given — so
        // the TLS branch hands it the origin form and adds `Host` itself.
        let (uri, host) = match &self.transport {
            Transport::Plain(_) => (format!("{}{path}", self.base), None),
            Transport::Tls { addr, .. } => (path.to_string(), Some(addr.to_string())),
        };
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header("x-key", &self.key);
        if let Some(host) = host {
            req = req.header("host", host);
        }
        let body = match body {
            Some(v) => {
                req = req.header("content-type", "application/json");
                Full::new(Bytes::from(v.to_string()))
            }
            None => Full::new(Bytes::new()),
        };
        let req = req
            .body(body)
            .map_err(|e| ClientError::Unreachable(e.to_string()))?;
        // One deadline for the whole exchange, not one per phase: the 5 s of a
        // plain call, or the deadline `post_within` is given. `seen_status`
        // survives the timeout so a deadline hit *after* the status line is
        // still reported as `BodyLost` rather than a bare `Timeout`.
        let mut seen_status: Option<u16> = None;
        let exchange = async {
            let resp = match &self.transport {
                Transport::Plain(client) => client
                    .request(req)
                    .await
                    .map_err(|e| ClientError::Unreachable(e.to_string()))?,
                // one connection per call: a command makes only a handful of
                // requests, which is not worth reusing a connection for
                // (`the phase 4 / M2c plan's P14`)
                Transport::Tls {
                    addr,
                    connector,
                    name,
                } => {
                    let tcp = tokio::net::TcpStream::connect(addr)
                        .await
                        .map_err(|e| ClientError::Unreachable(e.to_string()))?;
                    let tls = connector
                        .connect(name.clone(), tcp)
                        .await
                        .map_err(|e| ClientError::Unreachable(e.to_string()))?;
                    let (mut sender, connection) =
                        hyper::client::conn::http1::handshake(TokioIo::new(tls))
                            .await
                            .map_err(|e| ClientError::Unreachable(e.to_string()))?;
                    tokio::spawn(connection);
                    sender
                        .send_request(req)
                        .await
                        .map_err(|e| ClientError::Unreachable(e.to_string()))?
                }
            };
            let status = resp.status().as_u16();
            seen_status = Some(status);
            let bytes = resp
                .into_body()
                .collect()
                .await
                .map_err(|_| ClientError::BodyLost { status })?
                .to_bytes();
            let value = if bytes.is_empty() {
                Value::Null
            } else {
                match serde_json::from_slice(&bytes) {
                    Ok(value) => value,
                    Err(_) if !(200..300).contains(&status) => Value::Null,
                    Err(e) => return Err(ClientError::BadBody(e.to_string())),
                }
            };
            Ok((status, value))
        };
        let result = tokio::time::timeout(limit, exchange).await;
        match result {
            Ok(r) => r,
            Err(_) => match seen_status {
                Some(status) => Err(ClientError::BodyLost { status }),
                None => Err(ClientError::Timeout(limit)),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_name_the_failed_phase() {
        assert_eq!(
            ClientError::BodyLost { status: 200 }.to_string(),
            "answered 200 but the connection closed before the body"
        );
        assert_eq!(
            ClientError::Timeout(TIMEOUT).to_string(),
            "timed out after 5 s"
        );
        assert_eq!(
            ClientError::BadBody("eof".into()).to_string(),
            "invalid response body: eof"
        );
    }

    /// A call waits as long as it is given, not the 5 s a plain call waits: a
    /// peer that takes the connection and never answers is a `Timeout` with
    /// that deadline, and the message names it (`the phase 5 / M1b plan's P7
    /// ①`).
    #[tokio::test]
    async fn a_call_waits_as_long_as_it_is_given() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        // one connection taken and never answered: the client's deadline is
        // the only thing that ends the call
        tokio::spawn(async move {
            let _held = listener.accept().await;
            std::future::pending::<()>().await;
        });
        let client = ApiClient::new(addr, "k".to_string());
        let started = std::time::Instant::now();
        let result = client
            .post_within("/v1/x", serde_json::json!({}), Duration::from_secs(1))
            .await;
        let took = started.elapsed();
        assert!(took >= Duration::from_secs(1), "it gave up after {took:?}");
        assert!(took < Duration::from_secs(4), "it waited {took:?}");
        let problem = result.expect_err("the peer never answered");
        assert_eq!(problem.to_string(), "timed out after 1 s");
        match problem {
            ClientError::Timeout(limit) => assert_eq!(limit, Duration::from_secs(1)),
            other => panic!("expected a timeout, got {other:?}"),
        }
    }
}
