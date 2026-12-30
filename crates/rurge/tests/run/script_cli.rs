use super::{
    API_GENERAL, Duration, TestServer, api_call, api_port, rurge, spawn_daemon, wait_for_exit,
};
use rurge_script::store::{Identity, Store};
use serde_json::{Value, json};
use std::process::Output;

const LIST: &str = "/v1/scripting";
const RUN: &str = "/v1/scripting/cron/evaluate";

fn command(port: u16, args: &[&str], data: &std::path::Path) -> assert_cmd::Command {
    let mut cmd = rurge();
    cmd.arg("script")
        .args(args)
        .args(["--remote", &format!("127.0.0.1:{port}"), "--data-dir"])
        .arg(data)
        .env("RURGE_API_KEY", "k")
        .timeout(Duration::from_secs(10));
    cmd
}

#[test]
fn lists_the_live_profile_and_runs_only_the_named_cron() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let conf = dir.path().join("script.conf");
    let profile = |kind: &str| {
        std::fs::write(
            &conf,
            format!(
                "[General]\n{API_GENERAL}\n[Proxy]\n[Rule]\nFINAL,DIRECT\n[Script]\n\
                 夜班 A = type={kind}, script-path=a.js, argument=PRIVATE, timeout=8\n\
                 broken = type=cron, cronexp=\"0 0 29 2 *\", script-path=broken.js\n"
            ),
        )
        .unwrap();
    };
    std::fs::write(
        dir.path().join("a.js"),
        r#"$persistentStore.write($trigger + ":" + $cronexp, "source"); $done({value: $argument});"#,
    ).unwrap();
    std::fs::write(dir.path().join("broken.js"), "throw Error('PRIVATE')").unwrap();
    profile(r#"cron, cronexp="0 0 29 2 *""#);
    let mut daemon = spawn_daemon(&conf, &data);
    let port = api_port(&daemon);
    let script = |args: &[&str]| command(port, args, &data);
    script(&["list"])
        .assert()
        .success()
        .stdout("cron\tavailable\t夜班 A\ncron\tavailable\tbroken\n");
    script(&["run", "夜班 A"])
        .assert()
        .success()
        .stdout("done\n")
        .stderr("");
    let store = Store::open(data.join("scripts").join("store"));
    let id = Identity::key("source").unwrap();
    assert_eq!(store.read(&id).as_deref(), Some("http-api:0 0 29 2 *"));
    let out = script(&["list", "--json"]).assert().success();
    let list: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let first = &list["scripts"][0];
    assert_eq!(first["name"], "夜班 A");
    assert_eq!(first["cronexp"], "0 0 29 2 *");
    assert_eq!(first["timeout"], 8);
    assert_eq!(first["runs"]["done"], 1);
    assert!(!list.to_string().contains("PRIVATE"));
    let failed = |name: &str, status: &str| {
        let out = script(&["run", name, "--json"]).assert().code(1).stdout("");
        let err = String::from_utf8_lossy(&out.get_output().stderr);
        assert!(err.contains(status) && !err.contains("PRIVATE"), "{err}");
    };
    failed("夜班 a", "404");
    failed("broken", "422");
    let post = |path, body| {
        let (status, reply) = api_call(port, "POST", path, "k", Some(body));
        assert_eq!(status, 200, "{reply}");
    };
    post("/v1/features/scripting", r#"{"enabled":false}"#);
    failed("夜班 A", "409");
    post("/v1/features/scripting", r#"{"enabled":true}"#);
    profile("event");
    post("/v1/profiles/reload", "{}");
    script(&["list"])
        .assert()
        .success()
        .stdout("event\tavailable\t夜班 A\ncron\tavailable\tbroken\n");
    failed("夜班 A", "400");
    post("/v1/stop", "{}");
    assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
}

async fn remote(api: &TestServer, args: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = command(api.url("/").port().unwrap(), args, dir.path());
    cmd.env("RURGE_API_KEY", "PRIVATE-key");
    tokio::task::spawn_blocking(move || cmd.output().unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn lists_only_public_fields_and_escapes_terminal_input() {
    let api = TestServer::spawn().await;
    api.set(LIST, r#"{"scripts":[]}"#);
    let empty = remote(&api, &["list"]).await;
    assert!(empty.status.success(), "{empty:?}");
    assert_eq!(empty.stdout, b"No scripts configured.\n");
    let row = json!({"name":"x\t\n\u{1b}[2J","type":"generic","available":false,
        "timeout":5,"runs":{"queuedMs":0,"ranMs":0}});
    let named = json!({"name":"Tom's \"A\\B\"","type":"cron","available":true,
        "timeout":5,"runs":{},"cronexp":"0 0 29 2 *"});
    let mut reply = json!({"scripts":[row, named], "token":"PRIVATE"});
    reply["scripts"][0]["argument"] = json!("PRIVATE");
    api.set(LIST, reply.to_string());
    let out = remote(&api, &["list", "--json"]).await;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!({"scripts":[row, named]})
    );
    let out = remote(&api, &["list"]).await;
    assert!(out.status.success(), "{out:?}");
    let line = String::from_utf8(out.stdout).unwrap();
    assert!(line.starts_with("generic\tunavailable\tx"), "{line:?}");
    assert_eq!(line.lines().count(), 2);
    assert_eq!(line.matches('\t').count(), 4);
    assert!(
        line.ends_with("cron\tavailable\tTom's \"A\\B\"\n"),
        "{line:?}"
    );
    assert!(!line.contains('\u{1b}') && !line.contains("PRIVATE"));
    let requests = api.requests();
    assert_eq!(requests.len(), 3);
    for req in requests {
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, LIST);
        assert_eq!(req.header("x-key"), Some("PRIVATE-key"));
    }
}

#[tokio::test]
async fn run_posts_once_and_prints_only_the_outcome() {
    let api = TestServer::spawn().await;
    api.set(RUN, r#"{"outcome":"done","value":"PRIVATE"}"#);
    let out = remote(
        &api,
        &[
            "run",
            "Night Job",
            "--json",
            "--key",
            "override",
            "--wait-seconds",
            "90",
        ],
    )
    .await;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"{\"outcome\":\"done\"}\n");
    assert!(out.stderr.is_empty());
    let requests = api.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, RUN);
    assert_eq!(requests[0].header("x-key"), Some("override"));
}

#[tokio::test]
async fn rejects_invalid_arguments_before_contacting_the_api() {
    let api = TestServer::spawn().await;
    for (args, expected) in [
        (&["run"][..], "name"),
        (&["run", "   "], "name"),
        (&["run", "a", "--wait-seconds", "0"], "--wait-seconds"),
    ] {
        let out = remote(&api, args).await;
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty());
        let err = String::from_utf8(out.stderr).unwrap().to_ascii_lowercase();
        assert!(err.contains(expected) && !err.contains("private"), "{err}");
    }
    assert!(api.requests().is_empty());
}

#[tokio::test]
async fn rejects_bad_responses_without_partial_output_or_retries() {
    for (path, status, body, code) in [
        (
            LIST,
            200,
            r#"{"scripts":[{"name":"ok","type":"cron","available":true,"timeout":5,"runs":{}},{"name":"PRIVATE"}]}"#,
            1,
        ),
        (LIST, 200, r#"{"scripts":null}"#, 1),
        (
            LIST,
            200,
            r#"{"scripts":[["x","event",true,5,{},null]]}"#,
            1,
        ),
        (
            LIST,
            200,
            r#"{"scripts":[{"name":"x","type":"cron","available":true,"timeout":0,"runs":{}}]}"#,
            1,
        ),
        (LIST, 403, "PRIVATE", 2),
        (RUN, 401, r#"{"error":"PRIVATE"}"#, 2),
        (RUN, 503, r#"{"error":"PRIVATE"}"#, 1),
        (RUN, 200, "PRIVATE", 1),
        (RUN, 200, r#"{"outcome":"PRIVATE"}"#, 1),
        (RUN, 202, r#"{"outcome":"done"}"#, 1),
    ] {
        let api = TestServer::spawn().await;
        api.set(path, body);
        api.set_status(path, status);
        let args = if path == LIST {
            &["list"][..]
        } else {
            &["run", "a", "--json"]
        };
        let out = remote(&api, args).await;
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(!err.is_empty() && !err.contains("PRIVATE"), "{err}");
        if status >= 400 {
            assert!(err.contains(&status.to_string()), "{err}");
        } else if path == RUN {
            assert!(err.contains("unknown"), "{err}");
        }
        assert_eq!(api.requests().len(), 1);
    }
}

#[tokio::test]
async fn run_timeout_leaves_the_result_unknown_and_never_resubmits() {
    let api = TestServer::spawn().await;
    api.set(RUN, r#"{"outcome":"done"}"#);
    api.set_delay(RUN, Duration::from_secs(4));
    let out = remote(&api, &["run", "slow", "--wait-seconds", "1"]).await;
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty());
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        err.contains("unknown") && err.contains("timed out"),
        "{err}"
    );
    assert_eq!(api.hits(RUN), 1);
}
