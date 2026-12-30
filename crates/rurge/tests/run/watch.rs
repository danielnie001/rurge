use super::{Duration, TestServer, rurge};
use std::process::Output;

const SPEED: &str = "/v1/traffic/speed";
const TRAFFIC: &str = "/v1/traffic";

async fn watch(api: &TestServer, args: &[&str]) -> Output {
    watch_at(api.url("/").port().unwrap(), args).await
}

async fn watch_at(port: u16, args: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = rurge();
    cmd.args(["watch", "speed", "--remote", &format!("127.0.0.1:{port}")])
        .arg("--data-dir")
        .arg(dir.path())
        .env("RURGE_API_KEY", "test-watch-key")
        .args(args)
        .timeout(Duration::from_secs(10));
    tokio::task::spawn_blocking(move || cmd.output().unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn watch_speed_formats_current_bytes_and_authenticates() {
    let api = TestServer::spawn().await;
    api.set(
        SPEED,
        r#"{"in":4096,"out":256,"downloadSpeedHistory":[1,4096],"uploadSpeedHistory":[0,256]}"#,
    );
    let out = watch(&api, &["--count", "1"]).await;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"in 4.0 KiB/s, out 256 B/s\n");
    assert!(out.stderr.is_empty());
    let requests = api.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, SPEED);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].header("x-key"), Some("test-watch-key"));
}

#[tokio::test]
async fn watch_speed_remembers_the_legacy_route_and_streams_only_rates() {
    let api = TestServer::spawn().await;
    api.set(SPEED, "Not found");
    api.set_status(SPEED, 404);
    api.set(
        TRAFFIC,
        r#"{"total":{"in":123456,"out":9911,"inCurrentSpeed":0,"outCurrentSpeed":1024}}"#,
    );
    let out = watch(&api, &["--json", "--count", "2"]).await;
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty());
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<_> = text
        .lines()
        .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap())
        .collect();
    assert_eq!(lines, vec![serde_json::json!({"in":0,"out":1024}); 2]);
    let paths: Vec<_> = api.requests().into_iter().map(|req| req.path).collect();
    assert_eq!(paths, [SPEED, TRAFFIC, TRAFFIC]);
}

#[tokio::test]
async fn watch_speed_uses_the_404_even_when_the_error_body_is_cut_short() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let api = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = api.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        for (path, response) in [
            (
                SPEED,
                "HTTP/1.1 404 Not Found\r\nContent-Length: 128\r\nConnection: close\r\n\r\n{",
            ),
            (
                TRAFFIC,
                "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"total\":{\"inCurrentSpeed\":512,\"outCurrentSpeed\":123}}",
            ),
        ] {
            let (stream, _) = api.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut request).await.unwrap(), 0);
            }
            assert!(request.starts_with(&format!("GET {path} HTTP/1.1\r\n")));
            reader
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    });
    let out = watch_at(port, &["--count", "1"]).await;
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"in 512 B/s, out 123 B/s\n");
    server.await.unwrap();
}

#[tokio::test]
async fn watch_speed_stops_on_errors_without_printing_secrets_or_inventing_zeroes() {
    for (status, body, exit) in [
        (401, r#"{"error":"PRIVATE"}"#, 2),
        (403, "PRIVATE", 2),
        (503, r#"{"error":"PRIVATE"}"#, 1),
        (200, r#"{"in":9,"unexpected":"PRIVATE"}"#, 1),
        (200, r#"{"in":-1,"out":2}"#, 1),
        (200, "PRIVATE", 1),
    ] {
        let api = TestServer::spawn().await;
        api.set(SPEED, body);
        api.set_status(SPEED, status);
        let out = watch(&api, &["--json", "--count", "2"]).await;
        assert_eq!(out.status.code(), Some(exit), "{status}: {out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(
            !err.is_empty() && !err.contains("PRIVATE") && !err.contains("test-watch-key"),
            "{err}"
        );
        if status != 200 {
            assert!(err.contains(&status.to_string()), "{err}");
        }
        assert_eq!(api.requests().len(), 1);
    }
}

#[tokio::test]
async fn watch_speed_rejects_zero_count_before_contacting_the_api() {
    let api = TestServer::spawn().await;
    let out = watch(&api, &["--count", "0"]).await;
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr).unwrap().contains("--count"));
    assert!(api.requests().is_empty());
}

#[tokio::test]
async fn watch_speed_follows_live_traffic_and_exits_when_the_pipe_closes() {
    use super::{
        API_GENERAL, Stdio, api_port, forward_lines, http_get, rurge_process, spawn_daemon,
        write_conf,
    };
    use std::time::Instant;

    let target = TestServer::spawn().await;
    target.set("/download", "x".repeat(4096));
    let url = target.url("/download");
    tokio::task::spawn_blocking(move || {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        let daemon = spawn_daemon(&conf, &data);
        let remote = format!("127.0.0.1:{}", api_port(&daemon));
        let mut child = rurge_process()
            .args([
                "watch",
                "speed",
                "--remote",
                &remote,
                "--key",
                "k",
                "--json",
                "--data-dir",
            ])
            .arg(&data)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = forward_lines(child.stdout.take().unwrap());
        let deadline = Instant::now() + Duration::from_secs(10);
        let sample = || {
            let line = lines
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            serde_json::from_str::<serde_json::Value>(&line).unwrap()
        };
        assert_eq!(sample(), serde_json::json!({"in":0,"out":0}));
        loop {
            assert!(http_get(daemon.http, url.as_str()).starts_with("HTTP/1.1 200"));
            let rates = sample();
            if rates["in"].as_u64().unwrap() >= 4096 && rates["out"].as_u64().unwrap() > 0 {
                break;
            }
            assert!(Instant::now() < deadline, "no download rate: {rates}");
        }
        drop(lines);
        let stop = Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "{status}");
                break;
            }
            if Instant::now() >= stop {
                let _ = child.kill();
                let _ = child.wait();
                panic!("watch speed kept running with a closed pipe");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    })
    .await
    .unwrap();
}
