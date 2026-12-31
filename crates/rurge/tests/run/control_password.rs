use super::{
    API_GENERAL, Duration, Stdio, TestServer, Write, api_port, forward_lines, rurge, rurge_process,
    spawn_daemon, wait_for_exit, write_conf,
};
use std::path::Path;

fn command(data: &Path, name: &str) -> assert_cmd::Command {
    let mut cmd = rurge();
    cmd.args([name, "--data-dir"])
        .arg(data)
        .timeout(Duration::from_secs(10));
    cmd
}

#[test]
fn status_reuses_the_first_line_and_stop_accepts_the_password_environment() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let conf = write_conf(dir.path(), API_GENERAL);
    let mut daemon = spawn_daemon(&conf, &data);
    let remote = format!("127.0.0.1:{}", api_port(&daemon));
    command(&data, "status")
        .args(["-r", &remote, "--password-stdin"])
        .env("RURGE_CLI_PASSWORD", "PRIVATE-env")
        .env("RURGE_API_KEY", "PRIVATE-legacy")
        .write_stdin("k\r\nPRIVATE-ignored\n")
        .assert()
        .success()
        .stdout(predicates::str::starts_with(format!(
            "rurge at http://{remote}\n"
        )))
        .stderr("");
    command(&data, "stop")
        .args(["--remote", &remote])
        .env("RURGE_CLI_PASSWORD", "k")
        .env("RURGE_API_KEY", "PRIVATE-legacy")
        .assert()
        .success();
    assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
}

#[tokio::test]
async fn selects_one_key_per_request_and_keeps_the_profile_key_local_to_its_target() {
    let api = TestServer::spawn().await;
    api.set("/v1/outbound", r#"{"mode":"rule"}"#);
    let remote = format!("127.0.0.1:{}", api.url("/").port().unwrap());
    tokio::task::spawn_blocking(move || {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), &format!("http-api = saved@{remote}"));
        let mode = || {
            let mut cmd = command(dir.path(), "mode");
            cmd.arg("-c").arg(&conf);
            cmd
        };
        mode().assert().success();
        mode().env("RURGE_API_KEY", "legacy").assert().success();
        mode()
            .env("RURGE_API_KEY", "legacy")
            .env("RURGE_CLI_PASSWORD", "via env")
            .assert()
            .success();
        mode()
            .env("RURGE_CLI_PASSWORD", "via env")
            .args(["--key", "explicit"])
            .assert()
            .success();
        mode()
            .arg("--password-stdin")
            .write_stdin("from pipe")
            .assert()
            .success()
            .stdout("rule\n");
        mode()
            .args(["--remote", &remote])
            .assert()
            .code(2)
            .stderr(predicates::str::contains("--password-stdin"));
    })
    .await
    .unwrap();
    let requests = api.requests();
    assert_eq!(
        requests
            .iter()
            .map(|r| r.header("x-key").unwrap())
            .collect::<Vec<_>>(),
        ["saved", "legacy", "via env", "explicit", "from pipe"]
    );
    assert!(requests.iter().all(|r| r.path == "/v1/outbound"));
}

#[tokio::test]
async fn first_line_allows_the_full_limit_with_or_without_a_terminator() {
    let api = TestServer::spawn().await;
    api.set("/v1/outbound", r#"{"mode":"rule"}"#);
    let remote = format!("127.0.0.1:{}", api.url("/").port().unwrap());
    let key = "k".repeat(8192);
    let input = key.clone();
    tokio::task::spawn_blocking(move || {
        let dir = tempfile::tempdir().unwrap();
        for ending in ["\nignored", "\r\n", ""] {
            command(dir.path(), "mode")
                .args(["--remote", &remote, "--password-stdin"])
                .write_stdin(format!("{input}{ending}"))
                .assert()
                .success()
                .stdout("rule\n");
        }
    })
    .await
    .unwrap();
    let requests = api.requests();
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .all(|r| r.header("x-key") == Some(key.as_str()))
    );
}

#[test]
fn an_overlong_password_is_rejected_while_the_pipe_is_still_open() {
    let dir = tempfile::tempdir().unwrap();
    let api = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let remote = api.local_addr().unwrap().to_string();
    let mut child = rurge_process()
        .args(["mode", "-r", &remote, "--password-stdin", "--data-dir"])
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let errors = forward_lines(child.stderr.take().unwrap());
    let mut input = child.stdin.take().unwrap();
    input.write_all(&[b'x'; 8193]).unwrap();
    let error = errors.recv_timeout(Duration::from_secs(10));
    drop(input);
    assert_eq!(child.wait().unwrap().code(), Some(2));
    assert!(error.unwrap().contains("8192"));
}

#[tokio::test]
async fn invalid_passwords_and_conflicts_never_fall_back_or_send_a_request() {
    let api = TestServer::spawn().await;
    api.set("/v1/outbound", r#"{"mode":"rule"}"#);
    let remote = format!("127.0.0.1:{}", api.url("/").port().unwrap());
    tokio::task::spawn_blocking(move || {
        let dir = tempfile::tempdir().unwrap();
        let mode = || {
            let mut cmd = command(dir.path(), "mode");
            cmd.args(["--remote", &remote])
                .env("RURGE_API_KEY", "PRIVATE-legacy");
            cmd
        };
        let reject = |cmd: &mut assert_cmd::Command, source: &str| {
            let out = cmd.output().unwrap();
            assert_eq!(out.status.code(), Some(2));
            assert!(out.stdout.is_empty());
            let error = String::from_utf8_lossy(&out.stderr);
            assert!(error.contains(source) && !error.contains("PRIVATE"));
        };
        for input in [
            vec![],
            b"\nPRIVATE-next\n".to_vec(),
            b"\r\n".to_vec(),
            b" PRIVATE\n".to_vec(),
            b"PRIVATE \r\n".to_vec(),
            b"PRIVATE\r".to_vec(),
            b"PRIVATE\0\n".to_vec(),
            b"PRIVATE\xff\n".to_vec(),
            vec![b'x'; 8193],
        ] {
            reject(
                mode().arg("--password-stdin").write_stdin(input),
                "--password-stdin",
            );
        }
        for value in ["", "PRIVATE\n", "PRIVATE\tkey", "PRIVATE密码"] {
            reject(
                mode().env("RURGE_CLI_PASSWORD", value),
                "RURGE_CLI_PASSWORD",
            );
        }
        reject(
            mode().args(["--key", "PRIVATE-arg", "--password-stdin"]),
            "--key",
        );
    })
    .await
    .unwrap();
    assert!(api.requests().is_empty());
}
