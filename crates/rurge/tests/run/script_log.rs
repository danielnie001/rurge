use super::{
    API_GENERAL, Duration, TestServer, api_call, api_port, rurge, spawn_daemon, wait_for_exit,
};
use serde_json::{Value, json};
use std::path::Path;

fn log(port: u16, data: &Path) -> assert_cmd::Command {
    let mut cmd = rurge();
    cmd.args([
        "script-log",
        "--remote",
        &format!("127.0.0.1:{port}"),
        "--data-dir",
    ])
    .arg(data)
    .env("RURGE_API_KEY", "k")
    .timeout(Duration::from_secs(10));
    cmd
}

#[test]
fn reads_cron_output_by_name_and_session_without_running_it_again() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let conf = dir.path().join("profile.conf");
    let js = dir.path().join("job.js");
    let name = "夜班 & A+1";
    let base = format!("[General]\n{API_GENERAL}\n[Proxy]\n[Rule]\nFINAL,DIRECT\n");
    std::fs::write(&conf,format!("{base}[Script]\n{name} = type=cron, cronexp=\"0 0 29 2 *\", script-path=job.js, debug=true, argument=PRIVATE\n")).unwrap();
    std::fs::write(&js, r#"console.log("first\nsecond\u001b[2J"); $done();"#).unwrap();
    let mut daemon = spawn_daemon(&conf, &data);
    let port = api_port(&daemon);
    let run = || {
        rurge()
            .args([
                "script",
                "run",
                name,
                "--remote",
                &format!("127.0.0.1:{port}"),
                "--data-dir",
            ])
            .arg(&data)
            .env("RURGE_API_KEY", "k")
            .timeout(Duration::from_secs(10))
            .assert()
            .success()
            .stdout("done\n");
    };
    let read = || log(port, &data);
    run();
    let out = read().args([name, "--json"]).assert().success().stderr("");
    let first: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let session = first["sessionId"].as_str().unwrap();
    assert_eq!(
        first,
        json!({"name":name,"sessionId":session,"text":"first\nsecond\u{1b}[2J\n","truncated":false})
    );
    std::fs::write(&js, "console.log('new run'); $done();").unwrap();
    run();
    let out = read().arg(name).assert().success();
    let latest = String::from_utf8_lossy(&out.get_output().stdout);
    assert!(
        latest.contains("new run") && !latest.contains("first"),
        "{latest}"
    );
    let out = read().args([name, "--session", session]).assert().success();
    let text = String::from_utf8_lossy(&out.get_output().stdout);
    assert!(
        text.contains(session) && text.contains("first\nsecond") && text.contains(name),
        "{text}"
    );
    assert!(!text.contains('\u{1b}') && !text.contains("new run") && !text.contains("PRIVATE"));
    let (status, listing) = api_call(port, "GET", "/v1/scripting", "k", None);
    assert_eq!(status, 200);
    let listing: Value = serde_json::from_str(&listing).unwrap();
    assert_eq!(listing["scripts"][0]["runs"]["done"], 2);
    std::fs::write(&conf, base).unwrap();
    assert_eq!(
        api_call(port, "POST", "/v1/profiles/reload", "k", Some("{}")).0,
        200
    );
    let out = read()
        .args([name, "--session", session])
        .assert()
        .code(1)
        .stdout("");
    assert!(String::from_utf8_lossy(&out.get_output().stderr).contains("404"));
    assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
    assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
}

#[tokio::test]
async fn rejects_unrelated_or_malformed_results_and_hides_remote_errors() {
    let api = TestServer::spawn().await;
    let dir = tempfile::tempdir().unwrap();
    let port = api.url("/").port().unwrap();
    let request = |args: &[&str]| {
        let mut cmd = log(port, dir.path());
        cmd.env("RURGE_API_KEY", "PRIVATE-key").args(args);
        tokio::task::spawn_blocking(move || cmd.output().unwrap())
    };
    for args in [
        &["  "][..],
        &["a", "--session", "123"],
        &["a", "--session", "ABCDEFGH"],
    ] {
        let out = request(args).await.unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
    }
    assert!(api.requests().is_empty());
    const LOG: &str = "/v1/rurge/scripting/log";
    for (status, body, exit) in [
        (401, r#"{"error":"PRIVATE"}"#, 2),
        (403, "PRIVATE", 2),
        (404, r#"{"error":"PRIVATE"}"#, 1),
        (
            200,
            r#"{"name":"b","sessionId":"0123cdef","text":"PRIVATE","truncated":false}"#,
            1,
        ),
        (
            200,
            r#"{"name":"a","sessionId":"99999999","text":"PRIVATE","truncated":false}"#,
            1,
        ),
        (
            200,
            r#"{"name":"a","sessionId":"0123cdef","text":"PRIVATE"}"#,
            1,
        ),
        (200, "PRIVATE", 1),
    ] {
        api.set(LOG, body);
        api.set_status(LOG, status);
        let out = request(&["a", "--session", "0123cdef", "--json"])
            .await
            .unwrap();
        assert_eq!(out.status.code(), Some(exit), "{out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(!err.is_empty() && !err.contains("PRIVATE"), "{err}");
    }
    api.set(
        LOG,
        r#"{"name":"a","sessionId":"0123cdef","text":"note","truncated":true,"secret":"PRIVATE"}"#,
    );
    let out = request(&["a"]).await.unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("note") && text.contains("truncated") && !text.contains("PRIVATE"));
    let requests = api.requests();
    assert_eq!(requests.len(), 8);
    for req in requests {
        assert_eq!((req.method.as_str(), req.path.as_str()), ("GET", LOG));
        assert_eq!(req.header("x-key"), Some("PRIVATE-key"));
    }
}
