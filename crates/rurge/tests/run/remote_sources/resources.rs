use super::*;
use serde_json::{Value, json};
use std::process::Output;

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const LIST: &str = "/v1/external_resources";
const UPDATE: &str = "/v1/external_resources/update";

fn command(data: &Path, api: u16, args: &[&str]) -> assert_cmd::Command {
    let mut cmd = rurge();
    cmd.args(args)
        .args(["-r", &format!("127.0.0.1:{api}"), "--data-dir"])
        .arg(data)
        .env("RURGE_CLI_PASSWORD", "k")
        .timeout(Duration::from_secs(15));
    cmd
}

fn parsed(out: &Output) -> Value {
    assert!(out.stderr.is_empty(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_update_uses_one_password_and_the_daemon_adopts_the_new_rules() {
    let w = Sources::new().await;
    let api = free_tcp_port();
    let link = managed_link(&w);
    let text = |rules: &str| managed_text(&link, "interval=3600", api, rules);
    let old = text("DOMAIN,old.test,REJECT\n");
    rurge_net::testing::seed_cache(
        &w.data(),
        &link,
        old.as_bytes(),
        SystemTime::now() - Duration::from_secs(60),
    );
    w.served.set(MANAGED_AT, text("DOMAIN,new.test,REJECT\n"));
    let conf = w.write(&format!("#!MANAGED-CONFIG {link}\n"));
    let original = as_it_is(&conf);
    let (mut daemon, _errors) = start_logging(&w, &w.dir.path().join("logs"));
    assert!(rules(api).contains("DOMAIN,old.test,REJECT"));
    let key = managed_item(api)["key"].as_str().unwrap().to_owned();
    let out = command(&w.data(), api, &["external-resource", "list", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let listing = parsed(&out);
    let first = &listing["defines"][0];
    assert_eq!(first["key"], key);
    assert_eq!(first["type"], "profile");
    assert_eq!(first["ready"], true);
    assert!(!listing.to_string().contains(TOKEN));
    assert!(w.served.requests().is_empty());

    let out = command(
        &w.data(),
        api,
        &["managed-profile", "update", "--json", "--password-stdin"],
    )
    .env("RURGE_CLI_PASSWORD", "wrong")
    .write_stdin("k\r\n")
    .output()
    .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(parsed(&out), json!({key.as_str(): "success"}));
    wait_for("the managed update to take effect", 30, || {
        rules(api).contains("DOMAIN,new.test,REJECT")
    });
    assert_eq!(w.served.hits(MANAGED_AT), 1);
    assert_eq!(as_it_is(&conf), original);
    stop(&mut daemon, api);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_all_skips_local_files_and_reports_offline_failures() {
    let w = Sources::new().await;
    let remote = token_link(&w, "/remote.list");
    std::fs::write(w.dir.path().join("local.list"), "DOMAIN,local.test\n").unwrap();
    let conf = w.write(&format!(
        "[General]\n{API_GENERAL}\n[Rule]\nRULE-SET,local.list,REJECT\n\
         RULE-SET,{remote},REJECT\nFINAL,REJECT\n"
    ));
    let mut daemon = spawn_daemon(&conf, &w.data());
    let api = api_port(&daemon);
    let out = command(&w.data(), api, &["external-resource", "list", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let listing = parsed(&out);
    let items = listing["defines"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{items:?}");
    assert!(!listing.to_string().contains(TOKEN));
    let key = |local: bool| {
        items.iter().find(|item| item["local"] == local).unwrap()["key"]
            .as_str()
            .unwrap()
    };
    let local = key(true);
    let remote = key(false);
    command(&w.data(), api, &["external-resource", "update", local])
        .assert()
        .success()
        .stdout(format!("{local} success\n"));
    let out = command(
        &w.data(),
        api,
        &["external-resource", "update", "all", "--json"],
    )
    .output()
    .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(parsed(&out), json!({remote: "failed"}));
    assert!(w.served.requests().is_empty());
    stop(&mut daemon, api);
}

fn item(key: &str, kind: &str) -> Value {
    json!({
        "key": key, "type": kind, "local": false, "ready": true, "updating": false,
        "updatedAt": 42, "path": "https://host.test/PRIVATE", "fromModule": "PRIVATE",
        "extra": "PRIVATE"
    })
}

async fn remote(api: &TestServer, args: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = command(dir.path(), api.url("/").port().unwrap(), args);
    cmd.env("RURGE_CLI_PASSWORD", "PRIVATE-key");
    let out = tokio::task::spawn_blocking(move || cmd.output().unwrap())
        .await
        .unwrap();
    for bytes in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("PRIVATE"));
    }
    out
}

#[tokio::test]
async fn the_list_keeps_order_and_shared_keys_without_exposing_private_fields() {
    let api = TestServer::spawn().await;
    let mut first = item(B, "profile");
    first["error"] = json!("PRIVATE");
    first["suspended"] = json!(true);
    let mut local = item(A, "data");
    local["local"] = json!(true);
    local["updating"] = json!(true);
    local["ready"] = json!(false);
    local.as_object_mut().unwrap().remove("updatedAt");
    api.set(
        LIST,
        json!({"defines": [first, item(B, "ruleset"), local], "extra": "PRIVATE"}).to_string(),
    );
    let out = remote(&api, &["external-resource", "list", "--json"]).await;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        parsed(&out),
        json!({"defines": [
            {"key": B, "type": "profile", "local": false, "ready": true, "updating": false,
             "updatedAt": 42, "suspended": true, "hasError": true},
            {"key": B, "type": "ruleset", "local": false, "ready": true, "updating": false,
             "updatedAt": 42, "suspended": false, "hasError": false},
            {"key": A, "type": "data", "local": true, "ready": false, "updating": true,
             "updatedAt": null, "suspended": false, "hasError": false}
        ]})
    );
    let out = remote(&api, &["external-resource", "list"]).await;
    assert!(out.status.success() && out.stderr.is_empty());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!(
            "{B} profile remote ready=true updating=false updatedAt=42 suspended=true hasError=true\n\
             {B} ruleset remote ready=true updating=false updatedAt=42 suspended=false hasError=false\n\
             {A} data local ready=false updating=true updatedAt=- suspended=false hasError=false\n"
        )
    );
    assert_eq!(api.hits(LIST), 2);
}

#[tokio::test]
async fn invalid_keys_make_no_request_and_an_explicit_key_makes_only_one() {
    let api = TestServer::spawn().await;
    for bad in [
        "",
        "ALL",
        " all",
        "PRIVATE",
        "https://PRIVATE/",
        "012345",
        &"g".repeat(64),
    ] {
        let out = remote(&api, &["external-resource", "update", bad]).await;
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
    assert!(api.requests().is_empty());
    api.set(UPDATE, json!({A: "success"}).to_string());
    let out = remote(&api, &["external-resource", "update", A]).await;
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, format!("{A} success\n").as_bytes());
    let requests = api.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, UPDATE);
    assert_eq!(requests[0].header("x-key"), Some("PRIVATE-key"));
}

#[tokio::test]
async fn a_mixed_update_prints_every_key_and_fails_without_retrying() {
    let api = TestServer::spawn().await;
    api.set(UPDATE, json!({B: "PRIVATE", A: "success"}).to_string());
    let out = remote(&api, &["external-resource", "update", "all", "--json"]).await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(parsed(&out), json!({A: "success", B: "failed"}));
    let out = remote(&api, &["external-resource", "update", "all"]).await;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, format!("{A} success\n{B} failed\n").as_bytes());
    api.set(UPDATE, "{}");
    let out = remote(&api, &["external-resource", "update", "all"]).await;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"no remote resources\n");
    assert_eq!(api.requests().len(), 3);
    assert_eq!(api.hits(UPDATE), 3);
}

#[tokio::test]
async fn a_managed_update_requires_one_unambiguous_profile_and_never_prints_the_lookup() {
    let api = TestServer::spawn().await;
    let mut local = item(A, "profile");
    local["local"] = json!(true);
    local.as_object_mut().unwrap().remove("updatedAt");
    for rows in [
        json!([]),
        json!([item(B, "include")]),
        json!([local]),
        json!([item(A, "profile"), item(B, "profile")]),
    ] {
        api.set(LIST, json!({"defines": rows}).to_string());
        let out = remote(&api, &["managed-profile", "update"]).await;
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("external-resource list"));
    }
    assert_eq!(api.hits(UPDATE), 0);
    api.set(
        LIST,
        json!({"defines": [item(B, "script"), item(A, "profile")]}).to_string(),
    );
    api.set(UPDATE, json!({A: "success"}).to_string());
    let out = remote(&api, &["managed-profile", "update", "--json"]).await;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(parsed(&out), json!({A: "success"}));
    let reqs = api.requests();
    assert_eq!(reqs.len(), 6);
    for req in &reqs[..5] {
        assert_eq!(req.path, LIST);
        assert_eq!(req.method, "GET");
    }
    assert_eq!(reqs[5].path, UPDATE);
    assert_eq!(reqs[5].method, "POST");
    assert!(
        reqs.iter()
            .all(|req| req.header("x-key") == Some("PRIVATE-key"))
    );
}

#[tokio::test]
async fn a_bad_listing_never_authorizes_a_managed_update() {
    let api = TestServer::spawn().await;
    for (field, bad) in [
        ("key", json!("all")),
        ("key", json!("PRIVATE")),
        ("type", json!("PRIVATE")),
        ("ready", json!(1)),
        ("local", json!("false")),
        ("updating", json!(null)),
        ("updatedAt", json!(-1)),
        ("suspended", json!("true")),
        ("error", json!(false)),
    ] {
        let mut invalid = item(B, "script");
        invalid[field] = bad;
        api.set(
            LIST,
            json!({"defines": [item(A, "profile"), invalid]}).to_string(),
        );
        let out = remote(&api, &["managed-profile", "update"]).await;
        assert_eq!(out.status.code(), Some(1), "{field}");
        assert!(out.stdout.is_empty() && !out.stderr.is_empty());
    }
    api.set(LIST, "PRIVATE");
    api.set_status(LIST, 401);
    let out = remote(&api, &["managed-profile", "update"]).await;
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(api.hits(UPDATE), 0);
}

#[tokio::test]
async fn a_single_update_rejects_missing_or_unexpected_results_and_hides_errors() {
    for (status, body, exit, unknown) in [
        (200, json!({}), 1, true),
        (200, json!({B: "success"}), 1, true),
        (200, json!({A: "success", B: "PRIVATE"}), 1, true),
        (200, json!({A: true}), 1, true),
        (200, json!({A: ""}), 1, true),
        (202, json!({A: "success"}), 1, true),
        (400, json!({"error": "PRIVATE"}), 1, false),
        (403, json!({"error": "PRIVATE"}), 2, false),
        (500, json!({"error": "PRIVATE"}), 1, false),
    ] {
        let api = TestServer::spawn().await;
        api.set(UPDATE, body.to_string());
        api.set_status(UPDATE, status);
        let out = remote(&api, &["external-resource", "update", A, "--json"]).await;
        assert_eq!(out.status.code(), Some(exit), "{out:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.stdout.is_empty() && !err.is_empty());
        assert_eq!(err.contains("unknown"), unknown, "{err}");
        if unknown {
            assert!(err.contains("external-resource list"));
        }
        assert_eq!(api.requests().len(), 1);
    }
}
