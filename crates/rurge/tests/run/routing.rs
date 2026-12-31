use super::{
    API_GENERAL, Duration, TestServer, api_call, api_port, http_get, rurge, spawn_daemon,
    wait_for_exit,
};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Output;

fn command(port: u16, data: &Path, args: &[&str]) -> assert_cmd::Command {
    let mut cmd = rurge();
    cmd.args(args)
        .args(["--remote", &format!("127.0.0.1:{port}"), "--data-dir"])
        .arg(data)
        .env("RURGE_API_KEY", "k")
        .timeout(Duration::from_secs(10));
    cmd
}

#[tokio::test]
async fn mode_and_global_policy_change_live_traffic_and_survive_restart() {
    let target = TestServer::spawn().await;
    target.set("/local", "via direct");
    let url = target.url("/local").to_string();
    tokio::task::spawn_blocking(move || {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let conf = dir.path().join("profile.conf");
        let group = "选择 + A&B";
        let profile = format!(
            "[General]\n{API_GENERAL}\n[Proxy]\n[Proxy Group]\n\
             {group} = select, REJECT, DIRECT\nclear = select, DIRECT\n[Rule]\nFINAL,REJECT\n"
        );
        std::fs::write(&conf, &profile).unwrap();
        let mut daemon = spawn_daemon(&conf, &data);
        let port = api_port(&daemon);
        let cli = |args: &[&str]| command(port, &data, args).assert();
        cli(&["mode"]).success().stdout("rule\n");
        cli(&["global-policy"]).success().stdout("(none)\n");
        cli(&["global-policy", "--json"])
            .success()
            .stdout("{\"policy\":null}\n");
        cli(&["mode", "proxy"])
            .code(1)
            .stdout("")
            .stderr(predicates::str::contains("global"));
        cli(&["global-policy", "missing"]).code(1).stdout("");
        assert!(http_get(daemon.http, &url).is_empty());
        cli(&["mode", "direct"]).success().stdout("ok\n");
        assert!(http_get(daemon.http, &url).ends_with("via direct"));
        cli(&["global-policy", "clear"]).success();
        cli(&["global-policy"]).success().stdout("clear\n");
        cli(&["global-policy", group]).success();
        cli(&["mode", "proxy", "--json"])
            .success()
            .stdout("{\"ok\":true}\n");
        cli(&["global-policy", "--clear"])
            .code(1)
            .stdout("")
            .stderr(predicates::str::contains("proxy"));
        cli(&["global-policy"])
            .success()
            .stdout(format!("{group}\n"));
        assert!(http_get(daemon.http, &url).is_empty());
        cli(&["policy-group", "select", group, "DIRECT"]).success();
        assert!(http_get(daemon.http, &url).ends_with("via direct"));
        assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
        assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));

        let mut daemon = spawn_daemon(&conf, &data);
        let port = api_port(&daemon);
        let cli = |args: &[&str]| command(port, &data, args).assert();
        cli(&["mode", "--json"])
            .success()
            .stdout("{\"mode\":\"proxy\"}\n");
        cli(&["global-policy", "--json"])
            .success()
            .stdout(format!("{}\n", json!({"policy":group})));
        cli(&["policy-group", "get", group])
            .success()
            .stdout("DIRECT\n");
        assert!(http_get(daemon.http, &url).ends_with("via direct"));
        cli(&["mode", "rule"]).success();
        cli(&["global-policy", "--clear"]).success();
        cli(&["global-policy"]).success().stdout("(none)\n");
        assert!(http_get(daemon.http, &url).is_empty());
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), profile);
        assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
        assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
    })
    .await
    .unwrap();
    assert_eq!(target.requests().len(), 3);
}

#[test]
fn group_selection_and_override_clearing_have_distinct_behavior() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let conf = dir.path().join("profile.conf");
    let pick = "选择 A+B & C";
    std::fs::write(
        &conf,
        format!(
            "[General]\n{API_GENERAL}\n[Proxy]\n[Proxy Group]\n\
         {pick} = select, DIRECT, REJECT\n\
         Auto = fallback, DIRECT, REJECT\n\
         Net = subnet, TYPE:WIFI = REJECT, default = DIRECT\n[Rule]\nFINAL,DIRECT\n"
        ),
    )
    .unwrap();
    let mut daemon = spawn_daemon(&conf, &data);
    let port = api_port(&daemon);
    let cli = |args: &[&str]| command(port, &data, args).assert();
    let listing = cli(&["policy-group", "list", "--json"]).success();
    let body: Value = serde_json::from_slice(&listing.get_output().stdout).unwrap();
    assert_eq!(
        body,
        json!({"groups":[
            {"name":"Auto","members":["DIRECT","REJECT"]},
            {"name":"Net","members":["REJECT","DIRECT"]},
            {"name":pick,"members":["DIRECT","REJECT"]}
        ]})
    );
    cli(&["policy-group", "get", pick])
        .success()
        .stdout("DIRECT\n");
    cli(&["policy-group", "select", pick, "REJECT", "--json"])
        .success()
        .stdout("{\"ok\":true}\n");
    cli(&["policy-group", "select", pick, "missing"])
        .code(1)
        .stdout("");
    cli(&["policy-group", "clear", pick]).code(1).stdout("");
    cli(&["policy-group", "get", pick, "--json"])
        .success()
        .stdout("{\"policy\":\"REJECT\"}\n");
    cli(&["policy-group", "get", "missing"])
        .code(1)
        .stdout("")
        .stderr(predicates::str::contains("404"));
    for name in ["Auto", "Net"] {
        cli(&["policy-group", "get", name])
            .success()
            .stdout("DIRECT\n");
        cli(&["policy-group", "select", name, "REJECT"])
            .success()
            .stdout("ok\n");
        cli(&["policy-group", "get", name])
            .success()
            .stdout("REJECT\n");
        cli(&["policy-group", "clear", name])
            .success()
            .stdout("ok\n");
        cli(&["policy-group", "get", name])
            .success()
            .stdout("DIRECT\n");
    }
    assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
    assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
}

async fn remote(api: &TestServer, args: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = command(api.url("/").port().unwrap(), dir.path(), args);
    cmd.env("RURGE_API_KEY", "PRIVATE-key");
    tokio::task::spawn_blocking(move || cmd.output().unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn rejects_blank_names_and_conflicting_options_before_connecting() {
    let api = TestServer::spawn().await;
    for args in [
        &["mode", "anything"][..],
        &["global-policy", "  "],
        &["global-policy", "Pick", "--clear"],
        &["policy-group", "get", "  "],
        &["policy-group", "select", "Pick", ""],
        &["policy-group", "select", " ", "DIRECT"],
        &["policy-group", "clear", "  "],
    ] {
        let out = remote(&api, args).await;
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty() && !String::from_utf8_lossy(&out.stderr).contains("PRIVATE"));
    }
    assert!(api.requests().is_empty());
}

#[tokio::test]
async fn lists_only_names_and_escapes_control_characters_in_terminal_output() {
    let api = TestServer::spawn().await;
    let path = "/v1/policy_groups";
    api.set(path, "{}");
    let empty = remote(&api, &["policy-group", "list"]).await;
    assert_eq!(empty.stdout, b"No policy groups.\n");
    let name = "a\tb";
    let member = "x\n\u{1b}[2J";
    api.set(
        path,
        json!({"z":[],(name):[{"name":member,"detail":"PRIVATE"},{"name":"A"}]}).to_string(),
    );
    let out = remote(&api, &["policy-group", "list"]).await;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "a\\tb\tx\\n\\u{1b}[2J\tA\nz\n"
    );
    let out = remote(&api, &["policy-group", "list", "--json"]).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!({"groups":[
            {"name":name,"members":[member,"A"]},{"name":"z","members":[]}
        ]})
    );
    api.set("/v1/policy_groups/select", r#"{"policy":""}"#);
    assert_eq!(
        remote(&api, &["policy-group", "get", "Empty"]).await.stdout,
        b"(none)\n"
    );
    assert!(
        api.requests()
            .iter()
            .all(|r| r.method == "GET" && r.header("x-key") == Some("PRIVATE-key"))
    );
}

#[tokio::test]
async fn rejects_untrusted_replies_without_leaking_details_or_repeating_writes() {
    const MODE: &str = "/v1/outbound";
    const GLOBAL: &str = "/v1/outbound/global";
    const LIST: &str = "/v1/policy_groups";
    const GROUP: &str = "/v1/policy_groups/select";
    const ERROR: &str = r#"{"error":"PRIVATE"}"#;
    let list = &["policy-group", "list", "--json"][..];
    let bad_member = r#"{"a":[{"name":"PRIVATE"}],"b":[{}]}"#;
    for (args, path, status, body, exit, unknown) in [
        (&["mode"][..], MODE, 200, r#"{"mode":"PRIVATE"}"#, 1, false),
        (&["global-policy"], GLOBAL, 200, "{}", 1, false),
        (
            &["policy-group", "get", "x"],
            GROUP,
            200,
            r#"{"policy":null}"#,
            1,
            false,
        ),
        (list, LIST, 200, bad_member, 1, false),
        (list, LIST, 200, r#"{"a":[["PRIVATE"]]}"#, 1, false),
        (list, LIST, 200, r#"{"a":[{"name":"  "}]}"#, 1, false),
        (&["global-policy", "Pick"], GLOBAL, 401, ERROR, 2, false),
        (&["mode"], MODE, 403, "PRIVATE", 2, false),
        (&["policy-group", "clear", "x"], GROUP, 400, ERROR, 1, false),
        (&["mode", "rule"], MODE, 200, "PRIVATE", 1, true),
        (&["global-policy", "Pick"], GLOBAL, 200, ERROR, 1, true),
        (
            &["policy-group", "select", "x", "y"],
            GROUP,
            202,
            "{}",
            1,
            true,
        ),
    ] {
        let api = TestServer::spawn().await;
        api.set(path, body);
        api.set_status(path, status);
        let out = remote(&api, args).await;
        assert_eq!(out.status.code(), Some(exit), "{out:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(
            out.stdout.is_empty() && !err.is_empty() && !err.contains("PRIVATE"),
            "{err}"
        );
        assert_eq!(err.contains("unknown"), unknown, "{err}");
        let requests = api.requests();
        assert_eq!(requests.len(), 1);
        if unknown {
            assert_eq!(requests[0].method, "POST");
        }
    }
}
