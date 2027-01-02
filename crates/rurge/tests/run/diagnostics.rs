use super::{
    API_GENERAL, Duration, TestServer, api_call, api_port, http_get, rurge, spawn_daemon,
    wait_for_exit, write_conf,
};
use rurge_dns::testing::MockDns;
use rurge_rules::geoip::{ASN_FILE, COUNTRY_FILE, DbKind, GeoDb};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Output;

fn command(data: &Path, port: u16, args: &[&str]) -> assert_cmd::Command {
    let mut cmd = rurge();
    cmd.args(args)
        .args(["-r", &format!("127.0.0.1:{port}"), "--data-dir"])
        .arg(data)
        .env("RURGE_CLI_PASSWORD", "k")
        .timeout(Duration::from_secs(10));
    cmd
}

#[test]
fn geoip_uses_the_live_rule_databases_and_keeps_their_dates_on_a_miss() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write_conf(dir.path(), API_GENERAL);
    let data = dir.path().join("data");
    let db = data.join("geoip");
    std::fs::create_dir_all(&db).unwrap();
    let install = |fixture: &str, file: &str, kind| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../rurge-rules/tests/fixtures")
            .join(fixture);
        let bytes = std::fs::read(path).unwrap();
        std::fs::write(db.join(file), &bytes).unwrap();
        GeoDb::validate(&bytes, kind).unwrap()
    };
    let country = install("GeoIP2-Country-Test.mmdb", COUNTRY_FILE, DbKind::Country);
    let asn = install("GeoLite2-ASN-Test.mmdb", ASN_FILE, DbKind::Asn);
    let mut daemon = spawn_daemon(&conf, &data);
    let port = api_port(&daemon);
    let client = dir.path().join("empty-client");
    let lookup = |ip: &str| {
        let out = command(&client, port, &["geoip", ip, "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice::<Value>(&out).unwrap()
    };
    assert_eq!(
        lookup("::ffff:89.160.20.112"),
        json!({
            "address": "89.160.20.112", "country": "SE", "asn": 29518, "organization": "Bredband2 AB",
            "geoip-db-date": country, "asn-db-date": asn,
        })
    );
    assert_eq!(
        lookup("2001:0218:0:0:0:0:0:1"),
        json!({
            "address": "2001:218::1", "country": "JP", "asn": null, "organization": null,
            "geoip-db-date": country, "asn-db-date": asn,
        })
    );
    command(&client, port, &["geoip", "127.0.0.1"])
        .assert()
        .success()
        .stdout(format!(
            "address: 127.0.0.1\ncountry: -\nasn: -\norganization: -\n\
         geoip-db-date (unix): {country}\nasn-db-date (unix): {asn}\n"
        ));
    assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
    assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
}

#[test]
fn geoip_reports_missing_databases_as_null() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write_conf(dir.path(), API_GENERAL);
    let data = dir.path().join("data");
    let mut daemon = spawn_daemon(&conf, &data);
    let port = api_port(&daemon);
    let out = command(&data, port, &["geoip", "::1", "--json", "--password-stdin"])
        .env("RURGE_CLI_PASSWORD", "wrong")
        .write_stdin("k\r\n")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(
        serde_json::from_slice::<Value>(&out).unwrap(),
        json!({
            "address": "::1", "country": null, "asn": null, "organization": null,
            "geoip-db-date": null, "asn-db-date": null,
        })
    );
    assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
    assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
}

#[tokio::test]
async fn flush_dns_clears_only_after_authentication_and_the_cache_can_refill() {
    let dns = MockDns::spawn().await;
    dns.set("cached.test", &["127.0.0.1"], &[], 120);
    let origin = TestServer::spawn().await;
    origin.set("/local", "served on loopback");
    let url = format!(
        "http://cached.test:{}/local",
        origin.url("/").port().unwrap()
    );
    let upstream = dns.addr();
    tokio::task::spawn_blocking(move || {
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("test.conf");
        let data = dir.path().join("data");
        std::fs::write(
            &conf,
            format!(
                "[General]\n{API_GENERAL}\ndns-server = {upstream}\nipv6 = false\n\
             [Rule]\nIP-CIDR,127.0.0.1/32,DIRECT\nFINAL,REJECT\n"
            ),
        )
        .unwrap();
        let mut daemon = spawn_daemon(&conf, &data);
        let port = api_port(&daemon);
        let cached = || {
            let (status, body) = api_call(port, "GET", "/v1/dns", "k", None);
            assert_eq!(status, 200);
            let snapshot: Value = serde_json::from_str(&body).unwrap();
            snapshot["dnsCache"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["domain"] == "cached.test")
        };
        assert!(http_get(daemon.http, &url).contains("served on loopback"));
        assert!(cached());
        command(&data, port, &["flush", "dns", "--password-stdin"])
            .write_stdin("wrong\n")
            .assert()
            .code(2)
            .stdout("");
        assert!(cached());
        command(&data, port, &["flush", "dns", "--json"])
            .assert()
            .success()
            .stdout("{\"ok\":true}\n");
        assert!(!cached());
        assert!(http_get(daemon.http, &url).contains("served on loopback"));
        assert!(cached());
        assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
        assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
    })
    .await
    .unwrap();
}

async fn remote(api: &TestServer, args: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = command(dir.path(), api.url("/").port().unwrap(), args);
    cmd.env("RURGE_CLI_PASSWORD", "PRIVATE-key");
    tokio::task::spawn_blocking(move || cmd.output().unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn only_literal_ips_and_the_dns_flush_target_are_accepted() {
    let api = TestServer::spawn().await;
    for args in [
        &["geoip", "localhost"][..],
        &["geoip", "127.0.0.1&ip=::1"],
        &["geoip", "127.0.0.1:80"],
        &["geoip", "fe80::1%en0"],
        &["geoip"],
        &["flush", "all"],
        &["flush", "dns", "other"],
    ] {
        let out = remote(&api, args).await;
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty() && !String::from_utf8_lossy(&out.stderr).contains("PRIVATE"));
    }
    assert!(api.requests().is_empty());
    api.set("/v1/dns/flush", "{}");
    let out = remote(&api, &["flush", "dns"]).await;
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
    let reqs = api.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(reqs[0].path, "/v1/dns/flush");
    assert_eq!(reqs[0].header("x-key"), Some("PRIVATE-key"));
}

fn record() -> Value {
    json!({
        "address": "::1", "country": "SE", "asn": 29518, "organization": "Example\nOrg\u{1b}",
        "geoip-db-date": 1234, "asn-db-date": null
    })
}

#[tokio::test]
async fn geoip_filters_extra_fields_and_escapes_text_only() {
    let api = TestServer::spawn().await;
    let mut body = record();
    body["extra"] = json!("PRIVATE");
    api.set("/v1/geoip", body.to_string());
    let read = remote(&api, &["geoip", "::1", "--json"]).await;
    assert!(read.status.success() && read.stderr.is_empty(), "{read:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&read.stdout).unwrap(),
        record()
    );
    let text = remote(&api, &["geoip", "::1"]).await;
    assert!(text.status.success() && text.stderr.is_empty(), "{text:?}");
    assert_eq!(
        text.stdout,
        b"address: ::1\ncountry: SE\nasn: 29518\norganization: Example\\nOrg\\u{1b}\n\
          geoip-db-date (unix): 1234\nasn-db-date (unix): -\n"
    );
    let requests = api.requests();
    assert_eq!(requests.len(), 2);
    for req in requests {
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, "/v1/geoip");
        assert_eq!(req.header("x-key"), Some("PRIVATE-key"));
    }
}

#[tokio::test]
async fn malformed_or_rejected_responses_never_leak_or_repeat_a_request() {
    let api = TestServer::spawn().await;
    let lookup = &["geoip", "::1", "--json"][..];
    let flush = &["flush", "dns", "--json"][..];
    let mut bad = vec![json!(["::1", "SE", 29518, "Example", 1234, null])];
    for key in record().as_object().unwrap().keys() {
        let mut missing = record();
        missing.as_object_mut().unwrap().remove(key);
        bad.push(missing);
    }
    for (key, value) in [
        ("address", json!("::2")),
        ("country", json!(false)),
        ("organization", json!({})),
        ("asn", json!(4_294_967_296_u64)),
        ("geoip-db-date", json!(-1)),
        ("asn-db-date", json!("unknown")),
    ] {
        let mut item = record();
        item[key] = value;
        bad.push(item);
    }
    for body in bad {
        api.set("/v1/geoip", body.to_string());
        let out = remote(&api, lookup).await;
        assert_eq!(out.status.code(), Some(1), "{body}");
        assert!(out.stdout.is_empty() && !out.stderr.is_empty());
    }
    for (args, path, status, body, exit, unknown) in [
        (lookup, "/v1/geoip", 401, "PRIVATE", 2, false),
        (lookup, "/v1/geoip", 200, "PRIVATE", 1, false),
        (
            flush,
            "/v1/dns/flush",
            200,
            r#"{"error":"PRIVATE"}"#,
            1,
            true,
        ),
        (flush, "/v1/dns/flush", 202, "{}", 1, true),
        (flush, "/v1/dns/flush", 403, "PRIVATE", 2, false),
        (flush, "/v1/dns/flush", 500, "PRIVATE", 1, false),
    ] {
        api.set(path, body);
        api.set_status(path, status);
        let before = api.requests().len();
        let out = remote(&api, args).await;
        assert_eq!(out.status.code(), Some(exit), "{out:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.stdout.is_empty() && !err.is_empty() && !err.contains("PRIVATE"));
        assert_eq!(err.contains("unknown"), unknown, "{err}");
        assert_eq!(api.requests().len(), before + 1);
    }
}
