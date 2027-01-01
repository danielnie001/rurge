use super::enhanced_mode::run_enhanced;
use super::the_network::{OFFICE, World, wait_for_log, wifi, with_a_system_proxy};
use super::{
    API_GENERAL, Duration, ORIGINAL_PROXY, TestServer, api_call, api_port, read_json, rurge,
    spawn_command, spawn_daemon, wait_for_exit, write_conf,
};
use std::path::Path;
use std::process::Output;

fn command(data: &Path, port: u16, args: &[&str]) -> assert_cmd::Command {
    let mut cmd = rurge();
    cmd.arg("feature")
        .args(args)
        .args(["-r", &format!("127.0.0.1:{port}"), "--data-dir"])
        .arg(data)
        .timeout(Duration::from_secs(10));
    cmd
}

#[test]
fn engine_switches_are_saved_across_restart_without_editing_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write_conf(dir.path(), API_GENERAL);
    let original = std::fs::read(&conf).unwrap();
    let data = dir.path().join("data");
    let switches = [
        ("mitm", "off"),
        ("rewrite", "off"),
        ("scripting", "off"),
        ("capture", "on"),
    ];
    let mut daemon = spawn_daemon(&conf, &data);
    let port = api_port(&daemon);
    for (name, state) in switches {
        command(
            &data,
            port,
            &["set", name, state, "--password-stdin", "--json"],
        )
        .env("RURGE_CLI_PASSWORD", "wrong")
        .write_stdin("k\r\n")
        .assert()
        .success()
        .stdout("{\"ok\":true}\n");
        let path = format!("/v1/features/{name}");
        let expected = format!("{{\"enabled\":{}}}", state == "on");
        assert_eq!(api_call(port, "GET", &path, "k", None), (200, expected));
    }
    assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
    assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));

    let mut daemon = spawn_daemon(&conf, &data);
    let port = api_port(&daemon);
    for (name, state) in switches {
        command(&data, port, &["get", name])
            .env("RURGE_CLI_PASSWORD", "k")
            .assert()
            .success()
            .stdout(format!("{state}\n"));
    }
    assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
    assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
    assert_eq!(std::fs::read(&conf).unwrap(), original);
}

#[test]
fn paused_takeover_accepts_changes_but_get_reports_the_actual_state() {
    let world = World::on(&wifi("Office"));
    let conf = world.profile("", OFFICE);
    let proxy = with_a_system_proxy(&world);
    let data = world.data();
    let adapter = data.join("enhanced.json");
    let mut daemon = spawn_command(run_enhanced(&world, &conf, &adapter, &[]));
    let port = api_port(&daemon);
    wait_for_log(&daemon, "takeover paused on this network");
    let cli = |args: &[&str]| {
        command(&data, port, args)
            .env("RURGE_API_KEY", "k")
            .assert()
            .success()
    };

    for name in ["system-proxy", "enhanced-mode"] {
        cli(&["set", name, "ON"]).stdout("ok\n");
        cli(&["get", name, "--json"]).stdout("{\"enabled\":false}\n");
    }
    assert_eq!(std::fs::read_to_string(&proxy).unwrap(), ORIGINAL_PROXY);
    assert!(!adapter.exists());

    world.move_to(&wifi("Home"));
    wait_for_log(&daemon, "takeover resumed");
    assert_eq!(
        read_json(&proxy)["http"],
        format!("127.0.0.1:{}", daemon.http)
    );
    for name in ["enhanced_mode", "system_proxy"] {
        cli(&["get", name]).stdout("on\n");
        cli(&["set", name, "off"]).stdout("ok\n");
        cli(&["get", name]).stdout("off\n");
    }
    assert_eq!(std::fs::read_to_string(&proxy).unwrap(), ORIGINAL_PROXY);
    assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
    assert_eq!(wait_for_exit(&mut daemon, 10), Some(0));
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
async fn only_known_names_and_explicit_states_reach_the_api() {
    let api = TestServer::spawn().await;
    for args in [
        &["get", "../stop"][..],
        &["get", "packet-capture"],
        &["set", "cellular-mode", "off"],
        &["set", "capture", "toggle"],
        &["set", "mitm", "1"],
        &["set", "scripting"],
        &["get", "rewrite", "off"],
    ] {
        let out = remote(&api, args).await;
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty() && !String::from_utf8_lossy(&out.stderr).contains("PRIVATE"));
    }
    assert!(api.requests().is_empty());
    api.set("/v1/features/mitm", r#"{"enabled":false}"#);
    let valid = remote(&api, &["get", "mitm"]).await;
    assert!(valid.status.success());
    assert_eq!(valid.stdout, b"off\n");
    assert_eq!(api.hits("/v1/features/mitm"), 1);
}

#[tokio::test]
async fn each_read_exposes_only_enabled_and_each_write_posts_once() {
    for (name, wire) in [
        ("MITM", "mitm"),
        ("rewrite", "rewrite"),
        ("scripting", "scripting"),
        ("capture", "capture"),
        ("System-Proxy", "system_proxy"),
        ("Enhanced-Mode", "enhanced_mode"),
    ] {
        let api = TestServer::spawn().await;
        let path = format!("/v1/features/{wire}");
        api.set(&path, r#"{"enabled":true,"details":"PRIVATE"}"#);
        let read = remote(&api, &["get", name, "--json"]).await;
        assert!(read.status.success() && read.stderr.is_empty(), "{read:?}");
        assert_eq!(read.stdout, b"{\"enabled\":true}\n");
        api.set(&path, "{}");
        let write = remote(&api, &["set", name, "oFf"]).await;
        assert!(
            write.status.success() && write.stderr.is_empty(),
            "{write:?}"
        );
        assert_eq!(write.stdout, b"ok\n");
        let requests = api.requests();
        assert_eq!(requests.len(), 2);
        for (req, method) in requests.iter().zip(["GET", "POST"]) {
            assert_eq!(req.method, method);
            assert_eq!(req.path, path);
            assert_eq!(req.header("x-key"), Some("PRIVATE-key"));
        }
    }
}

#[tokio::test]
async fn rejects_bad_replies_without_echoing_the_body_or_retrying_a_write() {
    let get = &["get", "capture"][..];
    let set = &["set", "capture", "on", "--json"][..];
    let error = r#"{"error":"PRIVATE"}"#;
    for (args, status, body, exit, unknown) in [
        (get, 200, "{}", 1, false),
        (get, 200, r#"{"enabled":"false"}"#, 1, false),
        (get, 401, error, 2, false),
        (set, 403, "PRIVATE", 2, false),
        (set, 404, error, 1, false),
        (set, 500, error, 1, false),
        (set, 200, error, 1, true),
        (set, 200, "PRIVATE", 1, true),
        (set, 202, "{}", 1, true),
    ] {
        let api = TestServer::spawn().await;
        let path = "/v1/features/capture";
        api.set(path, body);
        api.set_status(path, status);
        let out = remote(&api, args).await;
        assert_eq!(out.status.code(), Some(exit), "{out:?}");
        let message = String::from_utf8(out.stderr).unwrap();
        assert!(out.stdout.is_empty() && !message.is_empty() && !message.contains("PRIVATE"));
        assert_eq!(message.contains("unknown"), unknown, "{message}");
        if unknown {
            assert!(message.contains("feature get"));
        }
        assert_eq!(api.requests().len(), 1);
    }
}
