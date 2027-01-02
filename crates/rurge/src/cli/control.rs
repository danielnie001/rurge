//! `rurge reload | stop | status`: clients of the daemon's HTTP API (M4 §7).

use super::api_client::{ApiClient, ClientError};
use crate::capabilities;
use anyhow::{Context, anyhow};
use clap::Args;
use rurge_config::config::{LoadOptions, Platform, load};
use rurge_engine::modules::disk_modules;
use rurge_engine::profile::disk_remote;
use serde_json::{Value, json};
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub const NOT_CONFIGURED: &str = "http-api is not configured; add \"http-api = <key>@127.0.0.1:6171\" to [General] or pass --remote/--key (reload can also be triggered by SIGHUP or --watch)";

#[derive(Args)]
pub struct ControlArgs {
    /// Profile whose [General] http-api names the daemon
    #[arg(short = 'c', long = "config", value_name = "FILE")]
    pub config: Option<PathBuf>,
    /// Plain HTTP API address, e.g. 127.0.0.1:6171 (ignores the profile)
    #[arg(short = 'r', long, value_name = "IP:PORT")]
    pub remote: Option<SocketAddr>,
    /// API key. Defaults to RURGE_CLI_PASSWORD, then RURGE_API_KEY, then the profile
    #[arg(long, value_name = "KEY")]
    key: Option<String>,
    /// Read the API key from the first line of stdin instead of the environment or profile
    #[arg(long, conflicts_with = "key")]
    password_stdin: bool,
    /// Evaluate the profile as if running on this platform
    #[arg(long, value_parser = super::check::parse_platform)]
    pub platform: Option<Platform>,
    /// Data directory the profile's downloaded sources are read from: a
    /// managed profile names its http-api in the copy kept there (default:
    /// the platform data dir)
    #[arg(long, env = "RURGE_DATA_DIR", value_name = "DIR")]
    pub data_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct StatusArgs {
    #[command(flatten)]
    pub control: ControlArgs,
    /// Print the raw API responses as one JSON object
    #[arg(long)]
    pub json: bool,
}

/// A wildcard bind is reached on the loopback of the same family.
pub(crate) fn connect_addr(addr: SocketAddr) -> SocketAddr {
    match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => {
            SocketAddr::new(Ipv4Addr::LOCALHOST.into(), addr.port())
        }
        IpAddr::V6(ip) if ip.is_unspecified() => {
            SocketAddr::new(Ipv6Addr::LOCALHOST.into(), addr.port())
        }
        _ => addr,
    }
}

/// The profile `-c` names, read the way the daemon reads it
/// (`resolve_endpoint`, `rurge mitm ca export`).
///
/// `platform` evaluates the profile as if on another system, as the daemon is
/// not the only reader; `data_dir` is where the downloaded sources are, and
/// the copy of a managed profile that the daemon really runs on.
pub(crate) fn load_profile(
    config: &Path,
    platform: Option<Platform>,
    data_dir: Option<&Path>,
) -> anyhow::Result<rurge_config::config::Loaded> {
    let platform = platform.unwrap_or_else(Platform::current);
    let data_dir = data_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(rurge_platform::dirs::data_dir);
    let opts = LoadOptions {
        environment: super::environment(platform, capabilities::CORE_VERSION),
        platform,
        capabilities: capabilities::current(),
        // what the daemon runs on, which is the copy of a managed profile
        // while there is one
        remote: Some(disk_remote(&data_dir)),
        // the modules the data directory enables, and the local ones
        // beside the profile
        modules: Some(disk_modules(&data_dir)),
    };
    load(config, &opts).with_context(|| format!("cannot read {}", config.display()))
}

/// Where the daemon's API is and how to reach it.
struct Endpoint {
    addr: SocketAddr,
    profile_key: Option<String>,
    /// The MITM CA's certificate (DER) when `http-api-tls` is on: the one
    /// root the API's certificate is checked against (phase 4 M2 design 14.2).
    ca: Option<Vec<u8>>,
}

/// `ca` is the profile's MITM CA when `http-api-tls` is on
/// (`the phase 4 / M2c plan's P14`): the root the API's certificate is checked
/// against, read from the profile the daemon runs on (through `load_profile`,
/// so the copy in the data directory of a managed profile too). `--remote`
/// names no profile and gets none (phase 4 M2 design 14.3).
fn resolve_endpoint(args: &ControlArgs) -> anyhow::Result<Endpoint> {
    if let Some(remote) = args.remote {
        return Ok(Endpoint {
            addr: connect_addr(remote),
            profile_key: None,
            ca: None,
        });
    }
    let Some(config) = &args.config else {
        return Err(anyhow!("{NOT_CONFIGURED}"));
    };
    let loaded = load_profile(config, args.platform, args.data_dir.as_deref())?;
    let Some(api) = loaded.config.general.http_api else {
        return Err(anyhow!("{NOT_CONFIGURED}"));
    };
    let ca = if loaded.config.general.http_api_tls {
        // the same CA the daemon signs with, and the same message `W0040`
        // gives when this profile cannot start the API
        match rurge_http::mitm::Authority::load(&loaded.config.mitm, &loaded.config.keystore) {
            Ok(Some(authority)) => Some(authority.ca_der().to_vec()),
            Ok(None) => return Err(anyhow!("{}", rurge_http::mitm::API_TLS_NO_CA)),
            Err(problem) => return Err(anyhow!("{}", problem.message)),
        }
    } else {
        None
    };
    Ok(Endpoint {
        addr: connect_addr(api.addr),
        profile_key: Some(api.key),
        ca,
    })
}

fn stdin_password() -> anyhow::Result<String> {
    use std::io::Read;

    const MAX_BYTES: usize = 8192;
    let mut bytes = io::stdin().lock().bytes();
    let mut next = || {
        bytes
            .next()
            .transpose()
            .context("cannot read --password-stdin")
    };
    let mut line = Vec::new();
    while let Some(byte) = next()? {
        if byte == b'\n' {
            break;
        }
        if byte == b'\r' {
            anyhow::ensure!(
                next()? == Some(b'\n'),
                "--password-stdin requires LF after CR"
            );
            break;
        }
        anyhow::ensure!(
            line.len() < MAX_BYTES,
            "--password-stdin exceeds {MAX_BYTES} bytes"
        );
        line.push(byte);
    }
    String::from_utf8(line).map_err(|_| anyhow!("--password-stdin is not valid UTF-8"))
}

fn control_key(args: &ControlArgs, profile_key: Option<String>) -> anyhow::Result<String> {
    use std::env::{self, VarError};

    fn env_key(name: &str) -> anyhow::Result<Option<String>> {
        match env::var(name) {
            Ok(key) => Ok(Some(key)),
            Err(VarError::NotPresent) => Ok(None),
            Err(VarError::NotUnicode(_)) => Err(anyhow!("{name} is not valid Unicode")),
        }
    }

    if let Some(key) = &args.key {
        return Ok(key.clone());
    }
    let (source, key) = if args.password_stdin {
        ("--password-stdin", stdin_password()?)
    } else if let Some(key) = env_key("RURGE_CLI_PASSWORD")? {
        ("RURGE_CLI_PASSWORD", key)
    } else {
        return env_key("RURGE_API_KEY")?.or(profile_key).context(
            "--remote needs --key, --password-stdin, RURGE_CLI_PASSWORD or RURGE_API_KEY",
        );
    };

    anyhow::ensure!(
        !key.is_empty()
            && key.trim_ascii() == key
            && key.bytes().all(|b| (b' '..=b'~').contains(&b)),
        "{source} must be nonempty printable ASCII without leading or trailing spaces"
    );
    Ok(key)
}

pub(crate) fn client(args: &ControlArgs) -> anyhow::Result<ApiClient> {
    let endpoint = resolve_endpoint(args)?;
    let key = control_key(args, endpoint.profile_key)?;
    match &endpoint.ca {
        Some(ca) => ApiClient::with_tls(endpoint.addr, key, ca),
        None => Ok(ApiClient::new(endpoint.addr, key)),
    }
}

pub(super) fn escaped(text: &str, keep_newlines: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() && !(keep_newlines && c == '\n') {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

pub(super) fn print_output(kind: &str, output: &str) -> ExitCode {
    match writeln!(io::stdout().lock(), "{output}") {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: cannot write {kind} output: {e}");
            ExitCode::FAILURE
        }
    }
}

pub(super) fn finish_request(
    reply: Result<(u16, Value), ClientError>,
    kind: &str,
    unknown: Option<&str>,
    output: impl FnOnce(Value) -> Option<String>,
    rejection: impl FnOnce(u16, Option<&str>) -> &'static str,
) -> ExitCode {
    match request_result(reply, kind, unknown, output, rejection) {
        Ok(text) => print_output(kind, &text),
        Err(code) => code,
    }
}

pub(super) fn request_result<T>(
    reply: Result<(u16, Value), ClientError>,
    kind: &str,
    unknown: Option<&str>,
    decode: impl FnOnce(Value) -> Option<T>,
    rejection: impl FnOnce(u16, Option<&str>) -> &'static str,
) -> Result<T, ExitCode> {
    let rejected = |status, error| {
        let reason = match status {
            401 => "authentication failed. Check the API key",
            403 => "API access denied",
            _ => rejection(status, error),
        };
        eprintln!("error: {reason} (HTTP {status})");
        ExitCode::from(if matches!(status, 401 | 403) { 2 } else { 1 })
    };
    match reply {
        Ok((200, body)) => {
            if let Some(value) = decode(body) {
                return Ok(value);
            }
            eprintln!("error: invalid {kind} response (HTTP 200)");
        }
        Ok((status @ 201..=299, _)) => eprintln!("error: unexpected HTTP {status}"),
        Err(ClientError::BodyLost {
            status: status @ 200..=299,
        }) => eprintln!("error: incomplete response (HTTP {status})"),
        Ok((status, body)) => return Err(rejected(status, body["error"].as_str())),
        Err(ClientError::BodyLost { status }) => return Err(rejected(status, None)),
        Err(ClientError::BadBody(_)) => eprintln!("error: invalid JSON response"),
        Err(ClientError::Unreachable(_)) => eprintln!("error: cannot reach the rurge daemon"),
        Err(e @ ClientError::Timeout(_)) => eprintln!("error: {e}"),
    }
    if let Some(message) = unknown {
        eprintln!("{message}");
    }
    Err(ExitCode::FAILURE)
}

/// Maps transport failures and non-2xx answers to the exit codes of §7;
/// `Ok(body)` only for 2xx.
pub(crate) fn expect_2xx(
    client: &ApiClient,
    result: Result<(u16, Value), ClientError>,
) -> Result<Value, ExitCode> {
    match result {
        Ok((status, body)) if (200..300).contains(&status) => Ok(body),
        Ok((status, body)) => {
            let message = body["error"].as_str().unwrap_or("").to_string();
            eprintln!(
                "error: rurge at {} answered {status}: {message}",
                client.base()
            );
            Err(ExitCode::from(if status == 401 || status == 403 {
                2
            } else {
                1
            }))
        }
        Err(e) => {
            eprintln!("error: cannot reach rurge at {}: {e}", client.base());
            Err(ExitCode::from(1))
        }
    }
}

pub(crate) fn block_on<T>(fut: impl std::future::Future<Output = T>) -> anyhow::Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    Ok(runtime.block_on(fut))
}

/// What a reload answered (`ReloadJson`): the line of `rurge reload` when it
/// is `ok`, and when it is not, that line too (`after_change` false) or the
/// one that says the change is saved (`after_change` true, `phase 5 M1 design
/// 12`). The exit code is the same in both cases: 0 when `ok`, else 1.
pub(crate) fn print_reload(reload: &Value, after_change: bool) -> ExitCode {
    let errors = reload["errors"].as_u64().unwrap_or(0);
    let warnings = reload["warnings"].as_u64().unwrap_or(0);
    if reload["ok"].as_bool().unwrap_or(false) {
        println!("reloaded: {errors} error(s), {warnings} warning(s)");
        ExitCode::SUCCESS
    } else if after_change {
        eprintln!(
            "the change is saved, but the reload failed: {errors} error(s); the running configuration is unchanged"
        );
        ExitCode::from(1)
    } else {
        eprintln!("reload failed: {errors} error(s); the running configuration is unchanged");
        ExitCode::from(1)
    }
}

pub fn reload(args: ControlArgs) -> anyhow::Result<ExitCode> {
    let client = client(&args)?;
    block_on(async {
        let body = match expect_2xx(&client, client.post("/v1/profiles/reload", json!({})).await) {
            Ok(b) => b,
            Err(code) => return code,
        };
        print_reload(&body, false)
    })
}

pub fn stop(args: ControlArgs) -> anyhow::Result<ExitCode> {
    let client = client(&args)?;
    block_on(async {
        let result = client.post("/v1/stop", json!({})).await;
        // §7: the daemon answers `{}` and then exits, so it may close the
        // connection before the body is fully read. Behind a 2xx status that
        // still means the stop was accepted.
        if let Err(ClientError::BodyLost { status }) = &result
            && (200..300).contains(status)
        {
            println!("stop requested");
            return ExitCode::SUCCESS;
        }
        match expect_2xx(&client, result) {
            Ok(_) => {
                println!("stop requested");
                ExitCode::SUCCESS
            }
            Err(code) => code,
        }
    })
}

pub(super) fn fmt_bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut value = n as f64 / 1024.0;
    let mut unit = UNITS[0];
    for u in &UNITS[1..] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = u;
    }
    format!("{value:.1} {unit}")
}

/// The four-line status block of design §7.
fn status_text(base: &str, v: &Value) -> String {
    let mode = v["outbound"]["mode"].as_str().unwrap_or("?");
    let global = v["global"]["policy"].as_str().unwrap_or("none");
    let policies = v["policies"]["proxies"].as_array().map_or(0, Vec::len)
        + v["policies"]["policy-groups"]
            .as_array()
            .map_or(0, Vec::len);
    let rules = v["rules"]["rules"].as_array().map_or(0, Vec::len);
    let active = v["requests"]["requests"].as_array().map_or(0, Vec::len);
    let t = &v["traffic"]["total"];
    let n = |k: &str| t[k].as_u64().unwrap_or(0);
    format!(
        "rurge at {base}\nmode: {mode} (global policy: {global})\npolicies: {policies}   rules: {rules}   active requests: {active}\ntraffic: in {}, out {} (in {}/s, out {}/s)\n",
        fmt_bytes(n("in")),
        fmt_bytes(n("out")),
        fmt_bytes(n("inCurrentSpeed")),
        fmt_bytes(n("outCurrentSpeed")),
    )
}

pub fn status(args: StatusArgs) -> anyhow::Result<ExitCode> {
    let client = client(&args.control)?;
    block_on(async {
        let mut combined = serde_json::Map::new();
        for (name, path) in [
            ("outbound", "/v1/outbound"),
            ("global", "/v1/outbound/global"),
            ("policies", "/v1/policies"),
            ("rules", "/v1/rules"),
            ("requests", "/v1/requests/active"),
            ("traffic", "/v1/traffic"),
        ] {
            match expect_2xx(&client, client.get(path).await) {
                Ok(body) => {
                    combined.insert(name.to_string(), body);
                }
                Err(code) => return code,
            }
        }
        let combined = Value::Object(combined);
        if args.json {
            println!("{}", serde_json::to_string_pretty(&combined).expect("json"));
        } else {
            print!("{}", status_text(client.base(), &combined));
        }
        ExitCode::SUCCESS
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_binds_are_reached_on_loopback() {
        assert_eq!(
            connect_addr("0.0.0.0:6171".parse().unwrap()).to_string(),
            "127.0.0.1:6171"
        );
        assert_eq!(
            connect_addr("[::]:6171".parse().unwrap()).to_string(),
            "[::1]:6171"
        );
        assert_eq!(
            connect_addr("10.0.0.2:6171".parse().unwrap()).to_string(),
            "10.0.0.2:6171"
        );
    }

    #[test]
    fn bytes_are_human_readable() {
        assert_eq!(fmt_bytes(0), "0 B");
        assert_eq!(fmt_bytes(1023), "1023 B");
        assert_eq!(fmt_bytes(1024), "1.0 KiB");
        assert_eq!(fmt_bytes(12_897_484), "12.3 MiB");
        assert_eq!(fmt_bytes(5 * 1024 * 1024 * 1024), "5.0 GiB");
    }

    #[test]
    fn status_text_matches_the_design() {
        let text = status_text(
            "http://127.0.0.1:6171",
            &serde_json::json!({
                "outbound": {"mode": "rule"},
                "global": {"policy": null},
                "policies": {"proxies": ["DIRECT", "HK"], "policy-groups": ["Pick"]},
                "rules": {"rules": [{}, {}, {}]},
                "requests": {"requests": [{}]},
                "traffic": {"total": {"in": 12_897_484, "out": 1_153_434, "inCurrentSpeed": 8397, "outCurrentSpeed": 614}}
            }),
        );
        assert_eq!(
            text,
            "rurge at http://127.0.0.1:6171\nmode: rule (global policy: none)\npolicies: 3   rules: 3   active requests: 1\ntraffic: in 12.3 MiB, out 1.1 MiB (in 8.2 KiB/s, out 614 B/s)\n"
        );
    }

    #[test]
    fn remote_address_ignores_the_profile_and_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let with = dir.path().join("with.conf");
        std::fs::write(
            &with,
            "[General]\nhttp-api = abc@0.0.0.0:6171\n[Rule]\nFINAL,DIRECT\n",
        )
        .unwrap();
        let without = dir.path().join("without.conf");
        std::fs::write(&without, "[General]\n[Rule]\nFINAL,DIRECT\n").unwrap();
        let args = |config: Option<&std::path::Path>, remote: Option<&str>| ControlArgs {
            config: config.map(|p| p.to_path_buf()),
            remote: remote.map(|r| r.parse().unwrap()),
            key: None,
            password_stdin: false,
            platform: None,
            data_dir: None,
        };
        let e = resolve_endpoint(&args(Some(&with), Some("127.0.0.1:1"))).unwrap();
        assert_eq!(e.addr.to_string(), "127.0.0.1:1");
        assert!(e.profile_key.is_none());
        let e = resolve_endpoint(&args(Some(&with), None)).unwrap();
        assert_eq!(e.addr.to_string(), "127.0.0.1:6171");
        assert_eq!(e.profile_key.as_deref(), Some("abc"));
        // a profile without `http-api-tls` has nothing to check the API's
        // certificate against
        assert_eq!(e.ca, None);
        let e = resolve_endpoint(&args(Some(&without), None))
            .err()
            .expect("a profile without http-api is an error")
            .to_string();
        assert_eq!(e, NOT_CONFIGURED);
        assert_eq!(
            resolve_endpoint(&args(None, None))
                .err()
                .expect("nothing to reach is an error")
                .to_string(),
            NOT_CONFIGURED
        );
    }

    /// `http-api-tls` puts the profile's MITM CA's certificate in the
    /// endpoint, and a profile whose CA cannot be used is an error before any
    /// request goes out (`the phase 4 / M2c plan's P14`): the message names
    /// the problem and never the material.
    #[test]
    fn an_https_endpoint_needs_a_usable_ca() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let g = rurge_http::mitm::generate().unwrap();
        let profile = |name: &str, tls: bool, mitm: &str| {
            let path = dir.path().join(name);
            std::fs::write(
                &path,
                format!(
                    "[General]\nhttp-api = abc@127.0.0.1:6171\nhttp-api-tls = {tls}\n[Rule]\nFINAL,DIRECT\n{mitm}"
                ),
            )
            .unwrap();
            path
        };
        let args = |config: &std::path::Path| ControlArgs {
            config: Some(config.to_path_buf()),
            remote: None,
            key: None,
            password_stdin: false,
            platform: None,
            data_dir: Some(data.clone()),
        };

        let with_ca = profile("with.conf", true, &g.conf);
        let e = resolve_endpoint(&args(&with_ca)).unwrap();
        assert_eq!(e.ca.as_deref(), Some(g.der.as_slice()));

        let plain = profile("plain.conf", false, &g.conf);
        assert_eq!(resolve_endpoint(&args(&plain)).unwrap().ca, None);

        let no_ca = profile("none.conf", true, "");
        assert_eq!(
            resolve_endpoint(&args(&no_ca))
                .err()
                .expect("no CA is an error")
                .to_string(),
            rurge_http::mitm::API_TLS_NO_CA
        );

        let broken = profile(
            "broken.conf",
            true,
            "[MITM]\nca-p12 = QUJDRA\nca-passphrase = pw-7d1f\n",
        );
        let message = resolve_endpoint(&args(&broken))
            .err()
            .expect("a broken CA is an error")
            .to_string();
        assert!(message.contains("MITM is off"), "{message}");
        assert!(!message.contains("QUJDRA"), "the message carries ca-p12");
        assert!(
            !message.contains("pw-7d1f"),
            "the message carries the passphrase"
        );

        let remote = ControlArgs {
            config: None,
            remote: Some("127.0.0.1:6171".parse().unwrap()),
            key: Some("k".to_string()),
            password_stdin: false,
            platform: None,
            data_dir: None,
        };
        assert_eq!(resolve_endpoint(&remote).unwrap().ca, None);
    }

    /// A managed profile names its API in the downloaded copy, which is in
    /// the data directory: the endpoint is read from there, and a directory
    /// without the copy leaves nothing to read.
    #[test]
    fn a_managed_profile_names_its_api_in_the_copy_in_the_data_directory() {
        let dir = tempfile::tempdir().unwrap();
        let link = url::Url::parse("https://sources.example/profile.conf").unwrap();
        let pointer = dir.path().join("managed.conf");
        std::fs::write(&pointer, format!("#!MANAGED-CONFIG {link}\n")).unwrap();
        let data = dir.path().join("data");
        rurge_net::testing::seed_cache(
            &data,
            &link,
            b"[General]\nhttp-api = abc@127.0.0.1:6171\n[Rule]\nFINAL,DIRECT\n",
            std::time::SystemTime::now() - std::time::Duration::from_secs(3600),
        );
        let args = |data_dir: &std::path::Path| ControlArgs {
            config: Some(pointer.clone()),
            remote: None,
            key: None,
            password_stdin: false,
            platform: None,
            data_dir: Some(data_dir.to_path_buf()),
        };
        let e = resolve_endpoint(&args(&data)).unwrap();
        assert_eq!(e.addr.to_string(), "127.0.0.1:6171");
        assert_eq!(e.profile_key.as_deref(), Some("abc"));
        let nothing = dir.path().join("nothing");
        assert_eq!(
            resolve_endpoint(&args(&nothing))
                .err()
                .expect("nothing to reach is an error")
                .to_string(),
            NOT_CONFIGURED
        );
        assert!(!nothing.exists(), "reading the cache creates nothing");
    }
}
