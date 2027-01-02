use assert_cmd::Command;
use predicates::prelude::*;

/// Where a `rurge` started by these tests finds its default data and
/// configuration directories: under `target/`, not where the machine keeps its
/// own, so that a start which ignores the directory it was given falls back to
/// a scratch one and not to the machine's. `HOME` is left alone (the system's
/// certificate store and other libraries read it), so on macOS, where the
/// defaults come from it, a failing run is not kept away from the machine's own.
/// The two constructors below also remove `RURGE_DATA_DIR` and
/// `RURGE_LOG_FILE` from the child's environment: a developer's shell may
/// export them, and a start that forgot `--data-dir`, or any start's log file,
/// would go where they point; a test that needs one sets it after the constructor.
fn default_directories() -> [(&'static str, std::path::PathBuf); 4] {
    let scratch = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("default-directories");
    [
        ("LOCALAPPDATA", scratch.join("local-app-data")),
        ("APPDATA", scratch.join("app-data")),
        ("XDG_DATA_HOME", scratch.join("xdg-data")),
        ("XDG_CONFIG_HOME", scratch.join("xdg-config")),
    ]
}

/// The network a `rurge` started by these tests is on: a file that is not
/// there, which is a network that is not known, whatever the machine is on.
/// A start that read the machine's own network would choose the members of the
/// subnet groups and the DNS servers of the profile by where the suite runs,
/// and the machine changing networks in the middle of a test would flush the
/// DNS cache and call for new measurements of the groups under it. Every call
/// gets a file of its own; a test that wants a network writes a file and
/// points `RURGE_NETWORK_BACKEND` at it after the constructor.
fn unknown_network() -> (&'static str, String) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("default-directories")
        .join(format!("network-{}-{n}.json", std::process::id()));
    ("RURGE_NETWORK_BACKEND", format!("file:{}", file.display()))
}

/// `rurge` for a test that runs it to the end and looks at what it said.
///
/// A start does not look up the processes of its sessions
/// (`RURGE_PROCESS_BACKEND=off`): without that, every test that starts a
/// daemon would have the machine's own tables read for the sessions it makes,
/// with the blocking threads and the lines of log that come with it, whether
/// the test is about processes or not. A test that wants the real lookup
/// removes the variable after the constructor
/// (`env_remove("RURGE_PROCESS_BACKEND")`).
///
/// The enhanced mode has no backend either (`RURGE_ENHANCED_BACKEND=off`), for
/// the same reason and one more: its platform backend takes over the machine's
/// routes and DNS, and no test that is not about it may get near that. A test
/// that wants the file backend sets the variable after the constructor
/// (`.env("RURGE_ENHANCED_BACKEND", format!("file:{}", path.display()))`).
///
/// A `RURGE_WINTUN_DLL` in the developer's own environment is dropped: where
/// `wintun.dll` is is Windows's business, and off Windows the option ends a
/// start as a usage error (the phase 3 / M4d plan's execution record row 17).
fn rurge_command() -> Command {
    let mut cmd = Command::cargo_bin("rurge").unwrap();
    cmd.envs(default_directories())
        .envs([unknown_network()])
        .env("RURGE_PROCESS_BACKEND", "off")
        .env("RURGE_ENHANCED_BACKEND", "off")
        .env_remove("RURGE_DATA_DIR")
        .env_remove("RURGE_LOG_FILE")
        .env_remove("RURGE_CLI_PASSWORD")
        .env_remove("RURGE_API_KEY")
        .env_remove("RURGE_WINTUN_DLL")
        .env_remove("RURGE_SCRIPT_CONCURRENCY")
        .env_remove("RURGE_SCRIPT_MEMORY_LIMIT");
    cmd
}

/// `rurge` for a test that starts it as a process of its own; it does not
/// look up processes or have an enhanced mode either, as `rurge_command`
/// explains.
fn rurge_process() -> std::process::Command {
    let mut cmd = std::process::Command::new(assert_cmd::cargo::cargo_bin("rurge"));
    cmd.envs(default_directories())
        .envs([unknown_network()])
        .env("RURGE_PROCESS_BACKEND", "off")
        .env("RURGE_ENHANCED_BACKEND", "off")
        .env_remove("RURGE_DATA_DIR")
        .env_remove("RURGE_LOG_FILE")
        .env_remove("RURGE_CLI_PASSWORD")
        .env_remove("RURGE_API_KEY")
        .env_remove("RURGE_WINTUN_DLL")
        .env_remove("RURGE_SCRIPT_CONCURRENCY")
        .env_remove("RURGE_SCRIPT_MEMORY_LIMIT");
    cmd
}

#[test]
fn version_prints_crate_version() {
    rurge_command()
        .arg("version")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("rurge 0.1.0"));
}

/// clap prints `[env: NAME=<value>]` in an option's help unless told not to.
/// The API's key, the two GeoIP links (MaxMind's carry the account's licence
/// key) and the two listen addresses (an HTTP one can carry the proxy's
/// password) have their variable named in the help and the value left out.
#[test]
fn help_names_a_credential_variable_and_leaves_its_value_out() {
    let mut printed = Vec::new();
    for (command, variable, value) in [
        ("status", "RURGE_API_KEY", "S3CR3T-key"),
        ("status", "RURGE_CLI_PASSWORD", "S3CR3T-password"),
        ("run", "RURGE_LISTEN_HTTP", "S3CR3T-http@127.0.0.1:6152"),
        ("run", "RURGE_LISTEN_SOCKS5", "S3CR3T-socks@127.0.0.1:6153"),
        (
            "run",
            "RURGE_GEOIP_URL",
            "https://download.example/geoip?license_key=S3CR3T-geoip",
        ),
        (
            "run",
            "RURGE_GEOIP_ASN_URL",
            "https://download.example/asn?license_key=S3CR3T-asn",
        ),
    ] {
        let out = rurge_command()
            .args([command, "--help"])
            .env(variable, value)
            .output()
            .unwrap();
        assert!(out.status.success(), "{command} --help");
        let help = String::from_utf8_lossy(&out.stdout);
        assert!(help.contains(variable), "{command} --help: {help}");
        if help.contains("S3CR3T") {
            printed.push(variable);
        }
    }
    assert!(printed.is_empty(), "--help prints the value of {printed:?}");
}

/// What an option does to the profile's own listeners is said in its help: it
/// takes the place of every address of its kind, not just the first. And a
/// password given on the command line is there in the process list for anyone
/// to read, which the environment variable avoids.
#[test]
fn help_says_that_a_listen_option_replaces_every_address_of_its_kind() {
    let out = rurge_command().args(["run", "--help"]).output().unwrap();
    assert!(out.status.success());
    // clap wraps the text to the width of the terminal: read it as words
    let help = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for said in [
        "every http-listen address",
        "every socks5-listen address",
        "process list",
    ] {
        assert!(help.contains(said), "`{said}` is not in: {help}");
    }
}

use std::fs;

/// `--wintun-dll` is an option of every platform's `rurge run`, so that a
/// start written for Windows reads the same everywhere; off Windows it is a
/// usage error rather than a value silently dropped (M4 design 9.6). It ends a
/// start before anything is read: the profile is not loaded and the data
/// directory is not made.
///
/// Compiled on Windows as well, but only run elsewhere: there the option is
/// the ordinary one, so a start carrying it succeeds. Nothing would stop it on
/// the way: `rurge_command()` sets `RURGE_ENHANCED_BACKEND=off` and `VALID`
/// does not ask for the enhanced mode, so no platform backend is reached and
/// no device is opened (the M4d plan's P19). The trouble is afterwards — the
/// daemon goes on running, listening on the default local ports, which the
/// test conventions of this repository forbid, and `output()` waits for it
/// forever.
#[cfg_attr(not(windows), test)]
#[cfg_attr(windows, allow(dead_code))]
fn the_wintun_dll_option_is_a_usage_error_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(&dir, "t.conf", VALID);
    let data = dir.path().join("data");
    let out = rurge_command()
        .args(["run", "-c"])
        .arg(&conf)
        .arg("--data-dir")
        .arg(&data)
        .arg("--wintun-dll")
        .arg(dir.path().join("elsewhere/wintun.dll"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("error: --wintun-dll is only for Windows"),
        "{stderr}"
    );
    assert!(
        !data.exists(),
        "the start left a data directory behind: {data:?}"
    );
}

const VALID: &str = "[General]\nloglevel = notify\n[Rule]\nGEOIP,CN,DIRECT\nFINAL,DIRECT\n";
const WARNING: &str = "[General]\nmystery = 1\n[Rule]\nFINAL,DIRECT\n";
const ERROR: &str = "[Rule]\nDOMAIN,a,DIRECT\n";

fn write(dir: &tempfile::TempDir, name: &str, text: &str) -> std::path::PathBuf {
    let p = dir.path().join(name);
    fs::write(&p, text).unwrap();
    p
}

/// Every file below `root`, by the path it has there and its bytes: what a
/// command that only reads has to leave exactly as it found it.
fn tree(root: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.map_while(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let below = path.strip_prefix(root).unwrap().to_path_buf();
                out.push((below, fs::read(&path).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// A state that turns the modules named in `names` on, and no installed ones.
fn modules_on(data: &std::path::Path, names: &[&str]) {
    fs::create_dir_all(data).unwrap();
    let modules: serde_json::Map<String, serde_json::Value> = names
        .iter()
        .map(|name| (name.to_string(), serde_json::json!({ "enabled": true })))
        .collect();
    fs::write(
        data.join("modules.json"),
        serde_json::json!({ "version": 1, "modules": modules }).to_string(),
    )
    .unwrap();
}

#[test]
fn check_exit_codes() {
    let dir = tempfile::tempdir().unwrap();
    let valid = write(&dir, "valid.conf", VALID);
    let warning = write(&dir, "warning.conf", WARNING);
    let error = write(&dir, "error.conf", ERROR);

    rurge_command()
        .args(["check", "-c"])
        .arg(&valid)
        .assert()
        .success()
        .stdout(predicate::str::contains("0 error(s)"));
    rurge_command()
        .args(["check", "-c"])
        .arg(&warning)
        .assert()
        .success()
        .stdout(predicate::str::contains("W0001"));
    rurge_command()
        .args(["check", "--strict", "-c"])
        .arg(&warning)
        .assert()
        .code(1);
    rurge_command()
        .args(["check", "-c"])
        .arg(&error)
        .assert()
        .code(2)
        .stdout(predicate::str::contains("E0010"));
    rurge_command()
        .args(["check", "-c", "/no/such/file.conf"])
        .assert()
        .code(2)
        .stderr(predicate::function(|s: &str| {
            s.matches("cannot read").count() == 1
        }));
}

/// The modules the data directory turns on are laid over the profile `rurge
/// check` reads, as they are for the daemon (`phase 5 M1 design 5`, the phase
/// 5 / M1a plan's P8 ⑦). The module's rule names no policy, so it is not
/// applied; a `W0043` says which module and why, and the exit code stays 0.
#[test]
fn check_reads_the_enabled_modules_beside_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(&dir, "t.conf", "[Rule]\nFINAL,DIRECT\n");
    write(
        &dir,
        "m.sgmodule",
        "#!name=m\n[Rule]\nDOMAIN,a.test,NoSuchPolicy\n",
    );
    let data = dir.path().join("data");
    modules_on(&data, &["m"]);
    rurge_command()
        .args(["check", "-c"])
        .arg(&conf)
        .arg("--data-dir")
        .arg(&data)
        .assert()
        .success()
        .stdout(predicate::str::contains("W0043"))
        .stdout(predicate::str::contains("module `m` is not applied"));
}

/// `rurge check --effective` prints the profile in effect to standard output
/// and keeps the diagnostics and the summary on standard error, so that the
/// output is a profile a load can read again (`phase 5 M1 design 9`, the
/// phase 5 / M1a plan's P8 ⑤).
#[test]
fn check_effective_prints_the_profile_in_effect() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(
        &dir,
        "t.conf",
        "[General]\nloglevel = notify\n[Rule]\nDOMAIN-SUFFIX,example,REJECT\nFINAL,DIRECT\n",
    );
    let data = dir.path().join("data");
    modules_on(&data, &[]);
    let expected = format!(
        "# effective profile of {}\n[General]\nloglevel = notify\n\n[Rule]\nDOMAIN-SUFFIX,example,REJECT\nFINAL,DIRECT\n",
        conf.display()
    );
    let out = rurge_command()
        .args(["check", "--effective", "-c"])
        .arg(&conf)
        .arg("--data-dir")
        .arg(&data)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        expected,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("0 error(s)"), "{stderr}");
    // the code is the one the same file gets without the option
    let plain = rurge_command()
        .args(["check", "-c"])
        .arg(&conf)
        .arg("--data-dir")
        .arg(&data)
        .output()
        .unwrap();
    assert_eq!(plain.status.code(), out.status.code());
}

/// A profile of its own errors has no profile in effect to print: `--effective`
/// writes nothing to standard output, and the errors are on standard error
/// with the code they always have (`phase 5 M1 design 9`).
#[test]
fn check_effective_prints_nothing_when_the_profile_has_errors() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(&dir, "t.conf", ERROR);
    let out = rurge_command()
        .args(["check", "--effective", "-c"])
        .arg(&conf)
        .arg("--data-dir")
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        out.stdout.is_empty(),
        "{:?}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("E0010"));
}

/// The profile in effect is what standard output is for, and the JSON report
/// is all of standard output: the two together are refused by the parser.
#[test]
fn check_effective_and_json_are_not_given_together() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(&dir, "t.conf", VALID);
    rurge_command()
        .args(["check", "--effective", "--json", "-c"])
        .arg(&conf)
        .assert()
        .code(2)
        .stderr(predicate::str::contains("cannot be used with"));
}

/// `rurge check` reads the module state of the data directory and never writes
/// there (`phase 5 M1 design 10.1`): a state it cannot read is named, its
/// contents are not quoted, and a directory it is given and does not find is
/// not made.
#[test]
fn check_reads_modules_json_and_never_writes_the_data_directory() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(&dir, "t.conf", "[Rule]\nFINAL,DIRECT\n");
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    fs::write(
        data.join("modules.json"),
        r#"{"version": 1, "modules": {"S3CR3T": tru}}"#,
    )
    .unwrap();
    let before = tree(&data);
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(&conf)
        .arg("--data-dir")
        .arg(&data)
        .output()
        .unwrap();
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(
        printed.contains("no module is applied: the module state cannot be read: "),
        "{printed}"
    );
    assert!(!printed.contains("S3CR3T"), "{printed}");
    assert_eq!(tree(&data), before, "the data directory was written to");

    // a directory that is not there is not made
    let nothing = dir.path().join("nothing");
    rurge_command()
        .args(["check", "-c"])
        .arg(&conf)
        .arg("--data-dir")
        .arg(&nothing)
        .assert()
        .success();
    assert!(!nothing.exists());
}

/// The API address is found in the profile in effect, so one an enabled module
/// sets is the profile's own (`phase 5 M1 design 12`, the phase 5 / M1a plan's
/// P8 ⑦). Nothing listens at the port the module names, so the command says it
/// cannot reach the daemon rather than that the profile sets no API.
#[test]
fn status_finds_the_api_an_enabled_module_sets() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(&dir, "t.conf", "[Rule]\nFINAL,DIRECT\n");
    let port = rurge_net::testing::closed_tcp_port();
    write(
        &dir,
        "m.sgmodule",
        &format!("#!name=m\n[General]\nhttp-api = k@127.0.0.1:{port}\n"),
    );
    let data = dir.path().join("data");
    modules_on(&data, &["m"]);
    rurge_command()
        .args(["status", "-c"])
        .arg(&conf)
        .arg("--data-dir")
        .arg(&data)
        .assert()
        .code(1)
        .stderr(predicate::str::contains(format!(
            "cannot reach rurge at http://127.0.0.1:{port}"
        )))
        .stderr(predicate::str::contains("http-api is not configured").not());
}

/// An unusable `[MITM]` CA is named where a profile is checked: `W0039`, a
/// warning, so the exit code stays 0, and neither the material nor the
/// passphrase is quoted (`phase 4 M2 design 5.3`).
#[test]
fn check_names_an_unusable_mitm_ca() {
    let dir = tempfile::tempdir().unwrap();
    let mitm = write(
        &dir,
        "mitm.conf",
        "[MITM]\nhostname = a.test\nca-p12 = QUJDRA\nca-passphrase = pw-7d1f\n\
[Rule]\nFINAL,DIRECT\n",
    );
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(&mitm)
        .args(["--data-dir"])
        .arg(dir.path())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let printed = String::from_utf8_lossy(&out);
    assert!(printed.contains("W0039"), "{printed}");
    assert!(printed.contains("MITM is off"), "{printed}");
    // reported at the `ca-p12` line, the third of the file
    assert!(printed.contains("mitm.conf:3:"), "{printed}");
    assert!(
        !printed.contains("QUJDRA") && !printed.contains("pw-7d1f"),
        "{printed}"
    );
}

/// `http-api-tls` is on and the profile has no CA the API could serve HTTPS
/// with: `rurge check` names it (`W0040`) and says what to do about it, and
/// the exit code stays 0 — checking runs nothing (`phase 4 M2 design 14.1`,
/// `the phase 4 / M2c plan's P2`).
#[test]
fn check_says_the_api_does_not_start_without_a_usable_ca() {
    let dir = tempfile::tempdir().unwrap();
    let profile = write(
        &dir,
        "api-tls.conf",
        "[General]\nhttp-api = k@127.0.0.1:0\nhttp-api-tls = true\n[Rule]\nFINAL,DIRECT\n",
    );
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(&profile)
        .args(["--data-dir"])
        .arg(dir.path())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let printed = String::from_utf8_lossy(&out);
    assert!(printed.contains("W0040"), "{printed}");
    assert!(
        printed.contains(
            "http-api-tls is on but there is no usable MITM CA: the API does not start with this profile"
        ),
        "{printed}"
    );
    assert!(
        printed.contains("  hint: configure a usable MITM CA, or turn http-api-tls off"),
        "{printed}"
    );
}

/// The DER a certificate PEM carries: the Base64 between its two marker
/// lines.
fn der_of_pem(pem: &str) -> Vec<u8> {
    use base64::Engine as _;
    let body = pem
        .split_once("-----BEGIN CERTIFICATE-----")
        .expect("a PEM header")
        .1
        .split_once("-----END CERTIFICATE-----")
        .expect("a PEM footer")
        .0;
    base64::engine::general_purpose::STANDARD
        .decode(body.lines().map(str::trim).collect::<String>())
        .expect("the Base64 of a certificate")
}

/// The four files `rurge mitm ca generate` writes (`phase 4 M2 design 13`).
const CA_FILES: [&str; 4] = [
    "rurge-ca.pem",
    "rurge-ca.cer",
    "rurge-ca.p12",
    "rurge-mitm.conf",
];

/// `rurge mitm ca generate` writes four files into a directory that is
/// already there and says how to use and trust the CA; the passphrase and the
/// PKCS#12 — which hold the private key — are in the two files alone
/// (`phase 4 M2 design 13`, `15`).
#[test]
fn mitm_ca_generate_writes_four_files_and_prints_no_secret() {
    let dir = tempfile::tempdir().unwrap();
    let ca = dir.path().join("ca");
    fs::create_dir(&ca).unwrap();

    let out = rurge_command()
        .args(["mitm", "ca", "generate", "--out"])
        .arg(&ca)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success(), "{stderr}");
    let printed = String::from_utf8_lossy(&out.stdout).to_string();

    for name in CA_FILES {
        let path = ca.join(name);
        assert!(path.is_file(), "{name} was not written");
        let named = path.display().to_string();
        assert!(
            printed.contains(&named),
            "{named} is not named in: {printed}"
        );
    }
    for said in [
        "wrote a new MITM CA, \"rurge MITM CA ",
        "certutil -user -addstore Root",
        "security add-trusted-cert",
        "update-ca-certificates",
        "update-ca-trust",
        "trust anchor",
        "sql:$HOME/.pki/nssdb",
        "Firefox",
        "Android",
        "iOS",
        "to use it: copy the lines of rurge-mitm.conf into your profile",
        // who may read the two files that hold the secrets (`M2-D20`)
        if cfg!(unix) {
            "they were made readable by you alone (0600)"
        } else {
            "rurge sets no permissions of its own on Windows"
        },
    ] {
        assert!(printed.contains(said), "`{said}` is not in: {printed}");
    }

    // the passphrase and the PKCS#12 are in rurge-mitm.conf alone
    let conf = fs::read_to_string(ca.join("rurge-mitm.conf")).unwrap();
    let value_of = |key: &str| {
        let prefix = format!("{key} = ");
        let line = conf
            .lines()
            .find(|l| l.starts_with(&prefix))
            .unwrap_or_else(|| panic!("rurge-mitm.conf has no {key}"));
        line[prefix.len()..].to_string()
    };
    let passphrase = value_of("ca-passphrase");
    let p12 = value_of("ca-p12");
    for secret in [passphrase.as_str(), &p12[..40], "PRIVATE KEY"] {
        assert!(
            !printed.contains(secret),
            "the output holds a secret: {secret}"
        );
        assert!(
            !stderr.contains(secret),
            "the error output holds a secret: {secret}"
        );
    }

    // the PEM and the DER are one certificate
    let pem = fs::read_to_string(ca.join("rurge-ca.pem")).unwrap();
    assert_eq!(
        der_of_pem(&pem),
        fs::read(ca.join("rurge-ca.cer")).unwrap(),
        "the PEM and the DER are one certificate"
    );

    // a profile that names the CA loads, and the CA is usable
    let profile = write(
        &dir,
        "ca.conf",
        &format!("{conf}hostname = a.test\n[Rule]\nFINAL,DIRECT\n"),
    );
    let checked = rurge_command()
        .args(["check", "-c"])
        .arg(&profile)
        .arg("--data-dir")
        .arg(dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&checked.stdout).to_string();
    assert!(checked.status.success(), "{said}");
    assert!(!said.contains("W0039"), "{said}");
    assert!(!said.contains("W0040"), "{said}");
}

/// `generate` neither makes the directory it is given nor writes over a file
/// that is already there (`the phase 4 / M2c plan's P6`).
#[test]
fn mitm_ca_generate_does_not_overwrite_or_create_a_directory() {
    let dir = tempfile::tempdir().unwrap();

    let missing = dir.path().join("missing");
    let out = rurge_command()
        .args(["mitm", "ca", "generate", "--out"])
        .arg(&missing)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains(&missing.display().to_string()), "{stderr}");
    assert!(!missing.exists(), "the directory was made");

    let taken = dir.path().join("taken");
    fs::create_dir(&taken).unwrap();
    let kept = taken.join("rurge-ca.p12");
    fs::write(&kept, "keep").unwrap();
    let out = rurge_command()
        .args(["mitm", "ca", "generate", "--out"])
        .arg(&taken)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains(&kept.display().to_string()), "{stderr}");
    for name in ["rurge-ca.pem", "rurge-ca.cer", "rurge-mitm.conf"] {
        assert!(!taken.join(name).exists(), "{name} was made");
    }
    assert_eq!(fs::read_to_string(&kept).unwrap(), "keep");
}

/// On Unix the two files that hold the private key and its passphrase belong
/// to their owner alone; the certificate is public and keeps what the umask
/// gives it (`phase 4 M2 design 13`, `M2-D20`). Compiled and run on Unix only.
#[cfg(unix)]
#[test]
fn mitm_ca_generate_keeps_the_secrets_private() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let ca = dir.path().join("ca");
    fs::create_dir(&ca).unwrap();
    rurge_command()
        .args(["mitm", "ca", "generate", "--out"])
        .arg(&ca)
        .assert()
        .success();

    for name in ["rurge-ca.p12", "rurge-mitm.conf"] {
        let mode = fs::metadata(ca.join(name)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
}

/// `rurge mitm ca export` prints the certificate of the CA a profile names,
/// and writes the very bytes to a file when asked — never over one that is
/// there (`the phase 4 / M2c plan's P7`).
#[test]
fn mitm_ca_export_prints_the_certificate() {
    let dir = tempfile::tempdir().unwrap();
    let ca = dir.path().join("ca");
    fs::create_dir(&ca).unwrap();
    rurge_command()
        .args(["mitm", "ca", "generate", "--out"])
        .arg(&ca)
        .assert()
        .success();
    let conf = fs::read_to_string(ca.join("rurge-mitm.conf")).unwrap();
    let profile = write(
        &dir,
        "ca.conf",
        &format!("{conf}hostname = a.test\n[Rule]\nFINAL,DIRECT\n"),
    );
    let data = dir.path().join("data");
    let export = |extra: &[&std::path::Path]| {
        let mut cmd = rurge_command();
        cmd.args(["mitm", "ca", "export", "-c"])
            .arg(&profile)
            .arg("--data-dir")
            .arg(&data);
        for arg in extra {
            cmd.arg(arg);
        }
        cmd.output().unwrap()
    };
    let der = fs::read(ca.join("rurge-ca.cer")).unwrap();

    let out = export(&[]);
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success(), "{stderr}");
    let pem = String::from_utf8(out.stdout.clone()).expect("the certificate as text");
    assert!(
        pem.starts_with("-----BEGIN CERTIFICATE-----\n"),
        "a PEM is printed: {pem}"
    );
    assert_eq!(der_of_pem(&pem), der, "the certificate of the profile");

    let written = dir.path().join("a.pem");
    let out = export(&[std::path::Path::new("--out"), &written]);
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success(), "{stderr}");
    assert_eq!(fs::read_to_string(&written).unwrap(), pem);

    let cer = dir.path().join("a.cer");
    let out = export(&[
        std::path::Path::new("--out"),
        &cer,
        std::path::Path::new("--der"),
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success(), "{stderr}");
    assert_eq!(fs::read(&cer).unwrap(), der);

    // a file that is there is not written over
    let out = export(&[std::path::Path::new("--out"), &written]);
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains(&written.display().to_string()), "{stderr}");
    assert_eq!(fs::read_to_string(&written).unwrap(), pem);

    // `--der` is about a file: on its own it is a usage error
    let out = export(&[std::path::Path::new("--der")]);
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("--out"), "{stderr}");
}

/// `export` says why there is no certificate to give: no CA named, or one
/// rurge cannot use — and quotes neither the material nor the passphrase
/// (`phase 4 M2 design 5.3`, `13`).
#[test]
fn mitm_ca_export_refuses_a_profile_without_a_usable_ca() {
    let dir = tempfile::tempdir().unwrap();

    let none = write(
        &dir,
        "none.conf",
        "[General]\nloglevel = notify\n[Rule]\nFINAL,DIRECT\n",
    );
    let out = rurge_command()
        .args(["mitm", "ca", "export", "-c"])
        .arg(&none)
        .arg("--data-dir")
        .arg(dir.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("names no CA"), "{stderr}");

    let broken = write(
        &dir,
        "broken.conf",
        "[MITM]\nca-p12 = QUJDRA\nca-passphrase = pw-7d1f\n[Rule]\nFINAL,DIRECT\n",
    );
    let out = rurge_command()
        .args(["mitm", "ca", "export", "-c"])
        .arg(&broken)
        .arg("--data-dir")
        .arg(dir.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("MITM is off"), "{stderr}");
    assert!(
        !stderr.contains("QUJDRA") && !stderr.contains("pw-7d1f"),
        "{stderr}"
    );
}

/// A problem is reported with what to do about it: in the text the hint is
/// the line after its diagnostic, in the JSON it is a field of it, and a
/// code that has no hint has `null`.
#[test]
fn check_says_what_to_do_about_a_problem() {
    let dir = tempfile::tempdir().unwrap();
    let said = |code: &str| format!("  hint: {}", rurge_config::codes::hint(code).unwrap());
    let stdout = |file: &str, extra: &[&str]| {
        let out = rurge_command()
            .args(["check", "-c"])
            .arg(file)
            .args(extra)
            .output()
            .unwrap()
            .stdout;
        String::from_utf8_lossy(&out).into_owned()
    };

    let warning = write(&dir, "warning.conf", WARNING);
    let out = stdout(warning.to_str().unwrap(), &[]);
    let lines: Vec<&str> = out.lines().collect();
    let at = lines
        .iter()
        .position(|line| line.starts_with("warning[W0001]"))
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(lines[at + 1], said("W0001"), "{out}");

    // an error that had its hint before the table of hints
    let error = write(&dir, "error.conf", ERROR);
    let out = stdout(error.to_str().unwrap(), &[]);
    assert!(
        out.contains(
            "the [Rule] section must end with an enabled FINAL rule\n  hint: add `FINAL,DIRECT` as the last rule\n"
        ),
        "{out}"
    );

    let ios = write(
        &dir,
        "ios.conf",
        "[General]\ncompatibility-mode = true\n[Rule]\nFINAL,DIRECT\n",
    );
    let both = write(
        &dir,
        "both.conf",
        "[General]\nmystery = 1\ncompatibility-mode = true\n[Rule]\nFINAL,DIRECT\n",
    );
    let out = stdout(both.to_str().unwrap(), &["--json"]);
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    let diagnostics = report["diagnostics"].as_array().expect("diagnostics");
    let hint_of = |code: &str| {
        diagnostics
            .iter()
            .find(|d| d["code"] == code)
            .unwrap_or_else(|| panic!("{code} is not in {out}"))["hint"]
            .clone()
    };
    assert_eq!(
        hint_of("W0001"),
        rurge_config::codes::hint("W0001").unwrap()
    );
    assert!(hint_of("W0004").is_null(), "{out}");
    // and the text of a code without one has no hint line
    let out = stdout(ios.to_str().unwrap(), &[]);
    assert!(!out.contains("hint:"), "{out}");
}

/// The rules written after the first `FINAL` never run, the ones between two
/// `FINAL`s among them, and a `FINAL` that is not the last ends matching
/// without giving the policy: `check` says both, each with what to do.
#[test]
fn check_says_what_the_first_final_does_to_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(
        &dir,
        "finals.conf",
        "[Rule]\nFINAL,DIRECT\nDOMAIN,a.com,REJECT\nFINAL,REJECT\n",
    );
    let out = rurge_command()
        .args(["check", "--data-dir"])
        .arg(dir.path().join("data"))
        .arg("-c")
        .arg(&conf)
        .output()
        .unwrap();
    assert!(out.status.success());
    let out = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = out.lines().collect();
    for (code, said) in [
        (
            "W0019",
            "finals.conf:3: 1 rule(s) after FINAL never take effect",
        ),
        (
            "W0021",
            "finals.conf:2: this FINAL does not give the policy; the last FINAL rule does",
        ),
    ] {
        let at = lines
            .iter()
            .position(|line| line.starts_with(&format!("warning[{code}]")))
            .unwrap_or_else(|| panic!("{code} is not in {out}"));
        assert!(lines[at].ends_with(said), "{out}");
        assert_eq!(
            lines[at + 1],
            format!("  hint: {}", rurge_config::codes::hint(code).unwrap()),
            "{out}"
        );
    }
    assert!(out.contains("0 error(s), 2 warning(s)"), "{out}");
}

/// `UNKNOWN` is a value of `GEOIP` and of `IP-ASN`, in any case: `check`
/// reads both lines and has nothing to say about them.
#[test]
fn check_accepts_ip_asn_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(
        &dir,
        "unknown.conf",
        "[Rule]\nIP-ASN,unknown,DIRECT\nGEOIP,UNKNOWN,DIRECT\nFINAL,DIRECT\n",
    );
    let out = rurge_command()
        .args(["check", "--data-dir"])
        .arg(dir.path().join("data"))
        .arg("-c")
        .arg(&conf)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    assert!(!out.contains("E0011"), "{out}");
    assert!(out.contains("0 error(s), 0 warning(s), 0 note(s)"), "{out}");
}

/// A `SUBNET` rule is matched against the network the engine is on, so
/// `check` does not say it never matches (`W0013`); a type that is still not
/// matched on this system is said as before.
#[test]
fn check_does_not_say_a_subnet_rule_never_matches() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(
        &dir,
        "subnet.conf",
        "[Rule]\nSUBNET,TYPE:WIFI,DIRECT\nSUBNET,SSID:Home,DIRECT\nDEVICE-NAME,Kids-iPad,DIRECT\nFINAL,DIRECT\n",
    );
    let out = rurge_command()
        .args(["check", "--data-dir"])
        .arg(dir.path().join("data"))
        .arg("-c")
        .arg(&conf)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    assert!(!out.contains("SUBNET"), "{out}");
    assert!(out.contains("`DEVICE-NAME` rules never match"), "{out}");
    assert!(out.contains("0 error(s), 1 warning(s)"), "{out}");
}

/// A `PROCESS-NAME` rule is matched against the process behind the session
/// (phase 3 M2), so `check` does not say it never matches (`W0013`), written
/// as a name or as a path; a type that is still not matched is said as before.
#[test]
fn check_does_not_say_a_process_rule_never_matches() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(
        &dir,
        "process.conf",
        "[Rule]\nPROCESS-NAME,curl,DIRECT\nPROCESS-NAME,C:\\Program Files\\App\\app.exe,DIRECT\nDEVICE-NAME,Kids-iPad,DIRECT\nFINAL,DIRECT\n",
    );
    let out = rurge_command()
        .args(["check", "--data-dir"])
        .arg(dir.path().join("data"))
        .arg("-c")
        .arg(&conf)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    assert!(!out.contains("PROCESS-NAME"), "{out}");
    assert!(out.contains("`DEVICE-NAME` rules never match"), "{out}");
    assert!(out.contains("0 error(s), 1 warning(s)"), "{out}");
}

#[test]
fn bom_prefixed_config_is_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("bom.conf");
    fs::write(
        &p,
        b"\xEF\xBB\xBF[General]\r\nloglevel = notify\r\n[Rule]\r\nFINAL,DIRECT\r\n",
    )
    .unwrap();
    rurge_command()
        .args(["check", "-c"])
        .arg(&p)
        .assert()
        .success()
        .stdout(predicate::str::contains("0 error(s), 0 warning(s)"));
}

#[test]
fn check_json_and_platform() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(
        &dir,
        "p.conf",
        "[Rule]\nDOMAIN,a,REJECT #!MACOS-ONLY\nFINAL,DIRECT\n",
    );
    let out = rurge_command()
        .args(["check", "--json", "--platform", "linux", "-c"])
        .arg(&conf)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["errors"], 0);
    assert!(
        v["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "I0002")
    );
    let out = rurge_command()
        .args(["check", "--json", "--platform", "macos", "-c"])
        .arg(&conf)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert!(
        !v["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "I0002")
    );
}

/// `SYSTEM` is `Windows`, `Linux` or `macOS`, whichever platform the profile is
/// read for: of the lines held to a system by a tag, the one for that system is
/// read and no other, and the two tags for Surge's iOS and tvOS never are.
#[test]
fn check_reads_the_line_tagged_for_the_platform_and_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(
        &dir,
        "tags.conf",
        "[Rule]\nDOMAIN,windows.test,REJECT #!WINDOWS-ONLY\nDOMAIN,linux.test,REJECT #!LINUX-ONLY\nDOMAIN,macos.test,REJECT #!MACOS-ONLY\nDOMAIN,ios.test,REJECT #!IOS-ONLY\nDOMAIN,tvos.test,REJECT #!TVOS-ONLY\nFINAL,DIRECT\n",
    );
    // the tagged lines are lines 2 to 6 of the file
    for (platform, own) in [("windows", 2), ("linux", 3), ("macos", 4)] {
        let out = rurge_command()
            .args(["check", "--json", "--platform", platform, "-c"])
            .arg(&conf)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        let mut disabled: Vec<u64> = v["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["code"] == "I0002")
            .map(|d| d["span"]["line"].as_u64().unwrap())
            .collect();
        disabled.sort();
        let expected: Vec<u64> = (2..=6).filter(|line| *line != own).collect();
        assert_eq!(disabled, expected, "--platform {platform}: {v}");
    }
}

/// rurge reports `CORE_VERSION` 22, the version that brought the `smart`
/// group: a line that asks for 22 is read, one that asks for 23 is not.
#[test]
fn check_reports_core_version_22() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(
        &dir,
        "core-version.conf",
        "[General]\n[Proxy]\nH = http, proxy.test, 8080\n[Proxy Group]\n\
#!REQUIREMENT CORE_VERSION>=22 Smart = smart, H, DIRECT\n\
#!REQUIREMENT CORE_VERSION>=23 Later = smart, H, DIRECT\n[Rule]\nFINAL,Smart\n",
    );
    let out = rurge_command()
        .args(["check", "--json", "-c"])
        .arg(&conf)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let skipped: Vec<&str> = v["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "I0002")
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        skipped,
        ["line disabled: requirement `CORE_VERSION>=23` not met"],
        "{v}"
    );
}

/// The one line that can give the profile its FINAL rule is on only where the
/// system has a version of its own to report, in the words of the manual's
/// example (`System Version 17.4.1 (Build 21E236)`).
const NEEDS_A_SYSTEM_VERSION: &str = "[General]\n[Rule]\n\
#!REQUIREMENT \"SYSTEM_VERSION BEGINSWITH 'System Version '\" FINAL,DIRECT\n";

/// `SYSTEM_VERSION` is read from the operating system on every platform; a
/// version that cannot be read leaves the profile without its FINAL rule.
/// Asking the system adds nothing to what `check` prints. Only on Windows,
/// macOS and Linux: any other Unix is read the way Linux is, and may have no
/// `/proc/sys/kernel/osrelease`.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[test]
fn check_reads_the_system_version_from_the_operating_system() {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(&dir, "system-version.conf", NEEDS_A_SYSTEM_VERSION);
    rurge_command()
        .args(["check", "-c"])
        .arg(&conf)
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "0 error(s), 0 warning(s), 0 note(s)",
        ))
        .stderr(predicate::str::is_empty());
}

/// `--platform` evaluates the profile as if on another system. This machine's
/// version is not that system's, so the line stays off.
#[test]
fn check_does_not_give_this_systems_version_to_another_platform() {
    let other = if cfg!(windows) { "linux" } else { "windows" };
    let dir = tempfile::tempdir().unwrap();
    let conf = write(&dir, "system-version.conf", NEEDS_A_SYSTEM_VERSION);
    rurge_command()
        .args(["check", "--platform", other, "-c"])
        .arg(&conf)
        .assert()
        .code(2)
        .stdout(predicate::str::contains("E0010"));
}

const PROXIES: &str = "[General]\n[Proxy]\nH = http, proxy.test, 8080\nS = socks5-tls, proxy.test, 443\nOld = tailscale, section-name=ts\n[Rule]\nFINAL,DIRECT\n";
const BROKEN_P12: &str = "[General]\n[Proxy]\nUp = https, proxy.test, 443, client-cert=cert1\n[Keystore]\ncert1 = type=p12, base64=QUJD, password=hunter2\n[Rule]\nFINAL,DIRECT\n";

#[test]
fn check_knows_the_m1_protocols_and_runs_the_dry_build() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "proxies.conf", PROXIES))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    // only `tailscale`, which rurge does not implement, is "not supported"
    // (W0007 is deduped per protocol kind and names the kind, not the
    // policy), and the text says what reaches a tailnet instead
    assert_eq!(out.matches("W0007").count(), 1, "{out}");
    assert!(
        out.contains("policy type `tailscale` is not supported")
            && out.contains("tailscaled's SOCKS5 proxy"),
        "{out}"
    );

    rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "broken.conf", BROKEN_P12))
        .assert()
        .code(2)
        .stdout(predicate::str::contains("E0022"))
        .stdout(predicate::str::contains("broken.conf:3"))
        .stdout(predicate::str::contains("hunter2").not());
}

const GROUPS: &str = "[General]\n[Proxy]\n\
H = http, proxy.test, 8080, test-url=http://127.0.0.1:9/, test-timeout=3\n[Proxy Group]\n\
U = url-test, H, DIRECT, tolerance=50\nF = fallback, H, DIRECT, evaluate-before-use=true\n\
L = load-balance, H, DIRECT, persistent=true\nS = smart, H, DIRECT, policy-priority=\"H:0.8\"\n\
N = subnet, default=H\n[Rule]\nFINAL,U\n";

#[test]
fn check_knows_the_automatic_groups() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "groups.conf", GROUPS))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    // no kind of group is left that this version does not know — `subnet`,
    // which was the last, picks by the network now (phase 3 M1) — and the
    // testing options are in effect (no W0029)
    assert!(!out.contains("W0008"), "{out}");
    assert!(!out.contains("`subnet`"), "{out}");
    assert!(!out.contains("`smart`"), "{out}");
    assert!(!out.contains("W0029"), "{out}");
}

const TROJAN: &str = "[General]\n[Proxy]\nT = trojan, proxy.test, 443, password=s3same, ws=true, ws-path=/w\nOld = tailscale, section-name=ts\n[Rule]\nFINAL,DIRECT\n";
const TROJAN_BAD_PATH: &str = "[General]\n[Proxy]\nT = trojan, proxy.test, 443, password=s3same, ws=true, ws-path=s3cretpath\n[Rule]\nFINAL,DIRECT\n";

#[test]
fn check_knows_trojan() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "trojan.conf", TROJAN))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    // `tailscale` is not supported; `trojan` is
    assert_eq!(out.matches("W0007").count(), 1, "{out}");
    assert!(
        out.contains("`tailscale`") && !out.contains("`trojan`"),
        "{out}"
    );

    rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "bad.conf", TROJAN_BAD_PATH))
        .assert()
        .code(2)
        .stdout(predicate::str::contains("E0018"))
        .stdout(predicate::str::contains("bad.conf:3"))
        .stdout(predicate::str::contains("s3cretpath").not())
        .stdout(predicate::str::contains("s3same").not());
}

const VMESS_ANYTLS: &str = "[General]\n[Proxy]\n\
V = vmess, proxy.test, 443, username=0233d11c-15a4-47d3-ade3-48ffca0ce119, vmess-aead=true, tls=true, ws=true, ws-path=/w\n\
A = anytls, proxy.test, 443, password=s3same\n\
Legacy1 = vmess, proxy.test, 80, username=0233d11c-15a4-47d3-ade3-48ffca0ce119\n\
Legacy2 = vmess, proxy.test, 80, username=0233d11c-15a4-47d3-ade3-48ffca0ce119\n\
[Rule]\nFINAL,DIRECT\n";
const VMESS_BAD_ID: &str = "[General]\n[Proxy]\nV = vmess, proxy.test, 443, username=s3cretnotauuid, vmess-aead=true\n[Rule]\nFINAL,DIRECT\n";

#[test]
fn check_knows_vmess_and_anytls() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "m2b.conf", VMESS_ANYTLS))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    // a line without `vmess-aead=true` gets the AEAD handshake all the same:
    // nothing is "not supported", and one W0029 says so — once, not per line
    assert_eq!(out.matches("W0007").count(), 0, "{out}");
    assert_eq!(out.matches("W0029").count(), 1, "{out}");
    assert!(
        out.contains(
            "m2b.conf:5: `vmess` without `vmess-aead=true` uses the AEAD handshake all the same: rurge has no other, and every server since V2Ray 4.28.1 accepts it\n"
        ),
        "{out}"
    );
    assert!(out.contains("0 error(s), 1 warning(s)"), "{out}");
    assert!(
        !out.contains("`anytls`") && !out.contains("0233d11c"),
        "{out}"
    );

    rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "bad.conf", VMESS_BAD_ID))
        .assert()
        .code(2)
        .stdout(predicate::str::contains("E0018"))
        .stdout(predicate::str::contains("bad.conf:3"))
        .stdout(predicate::str::contains("s3cretnotauuid").not());
}

const SSH: &str = "[General]\n[Proxy]\n\
S = ssh, proxy.test, 22, username=u, password=s3same, idle-timeout=60\n\
Old = tailscale, section-name=ts\n[Rule]\nFINAL,DIRECT\n";
const SSH_BAD_KEY: &str = "[General]\n[Proxy]\nS = ssh, proxy.test, 22, username=u, private-key=key1\n\
[Keystore]\nkey1 = type=openssh-private-key, base64=c2VjcmV0IGtleSBtYXRlcmlhbA==\n[Rule]\nFINAL,DIRECT\n";

/// `rurge check` builds `ssh` policies: a key rurge cannot use is an error,
/// named and not quoted (M4 design 4.5).
#[test]
fn check_knows_ssh() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "ssh.conf", SSH))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    // `tailscale` is not supported; `ssh` is
    assert_eq!(out.matches("W0007").count(), 1, "{out}");
    assert!(
        out.contains("`tailscale`") && !out.contains("`ssh`"),
        "{out}"
    );
    assert!(!out.contains("s3same"), "{out}");

    rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "bad.conf", SSH_BAD_KEY))
        .assert()
        .code(2)
        .stdout(predicate::str::contains("E0022"))
        .stdout(predicate::str::contains("bad.conf:3"))
        .stdout(predicate::str::contains(
            "keystore item `key1` is not an OpenSSH private key",
        ))
        .stdout(predicate::str::contains("c2VjcmV0").not());
}

const WIREGUARD: &str = "[General]\n[Proxy]\nW = wireguard, section-name=home\n\
Old = tailscale, section-name=ts\n[Rule]\nFINAL,DIRECT\n\
[WireGuard home]\nprivate-key = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=\nself-ip = 10.9.0.2\n\
peer = (public-key = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=, allowed-ips = 0.0.0.0/0, endpoint = vpn.test:51820)\n";
const WIREGUARD_BAD_KEY: &str = "[General]\n[Proxy]\nW = wireguard, section-name=home\n[Rule]\nFINAL,DIRECT\n\
[WireGuard home]\nprivate-key = c2VjcmV0IGtleSBtYXRlcmlhbA==\nself-ip = 10.9.0.2\n\
peer = (public-key = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=, allowed-ips = 0.0.0.0/0, endpoint = vpn.test:51820)\n";

/// `rurge check` knows `wireguard` policies and their sections: a key that
/// is no key is an error at its line, named and not quoted (M4 design 4.1).
#[test]
fn check_knows_wireguard() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "wg.conf", WIREGUARD))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    // `tailscale` is not supported; `wireguard` is
    assert_eq!(out.matches("W0007").count(), 1, "{out}");
    assert!(
        out.contains("`tailscale`") && !out.contains("`wireguard`"),
        "{out}"
    );
    assert!(!out.contains("yAnz5TF"), "{out}");

    rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "bad.conf", WIREGUARD_BAD_KEY))
        .assert()
        .code(2)
        .stdout(predicate::str::contains("E0023"))
        .stdout(predicate::str::contains(
            "bad.conf:7: [WireGuard home]: `private-key` is not a 32-byte key in Base64 or hex",
        ))
        // and the policy that names it
        .stdout(predicate::str::contains(
            "bad.conf:3: policy `W`: `section-name` names `[WireGuard home]`, which does not exist or has errors",
        ))
        .stdout(predicate::str::contains("c2VjcmV0").not());
}

const EXTERNAL: &str = "[General]\n[Proxy]\n\
X = external, exec = \"/usr/bin/sshpass\", args = -p, args = hunter2, args = ssh, local-port = 1080\n\
Old = tailscale, section-name=ts\n[Rule]\nFINAL,DIRECT\n";
const EXTERNAL_SAME_PORT: &str = "[General]\n[Proxy]\n\
X = external, exec = /bin/x, local-port = 1080\nY = external, exec = /bin/y, local-port = 1080\n\
[Rule]\nFINAL,DIRECT\n";

/// `rurge check` knows `external` policies and starts nothing; two on one
/// `local-port` are an error at the second (M4 design 4.4, 7.5).
#[test]
fn check_knows_external() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "x.conf", EXTERNAL))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    // `tailscale` is not supported (its text names `external` as a way to
    // a tailnet); `external` is
    assert_eq!(out.matches("W0007").count(), 1, "{out}");
    assert!(
        out.contains("policy type `tailscale`") && !out.contains("policy type `external`"),
        "{out}"
    );
    assert!(!out.contains("hunter2"), "{out}");

    rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "same.conf", EXTERNAL_SAME_PORT))
        .assert()
        .code(2)
        .stdout(predicate::str::contains(
            "same.conf:4: policy `Y`: `local-port` 1080 is also the `local-port` of policy `X`",
        ));
}

const SS: &str = "[General]\n[Proxy]\n\
A = ss, proxy.test, 8388, encrypt-method=chacha20-ietf-poly1305, password=s3same, obfs=http\n\
K = ss, proxy.test, 8388, encrypt-method=2022-blake3-aes-128-gcm, password=MDEyMzQ1Njc4OWFiY2RlZg==, udp-relay=true\n\
Cfb1 = ss, proxy.test, 8388, encrypt-method=aes-256-cfb, password=s3same\n\
Cfb2 = ss, proxy.test, 8388, encrypt-method=AES-256-CFB, password=s3same, udp-relay=true\n\
Rc = ss, proxy.test, 8388, encrypt-method=rc4, password=s3same\n[Rule]\nFINAL,DIRECT\n";
const SS_NOT_SUPPORTED: &str = "[General]\n[Proxy]\n\
Bf1 = ss, proxy.test, 8388, encrypt-method=bf-cfb, password=s3same\n\
Bf2 = ss, proxy.test, 8388, encrypt-method=bf-cfb, password=s3same\n[Rule]\nFINAL,DIRECT\n";
const SS_BAD_KEY: &str = "[General]\n[Proxy]\n\
K = ss, proxy.test, 8388, encrypt-method=2022-blake3-aes-128-gcm, password=c2VjcmV0IGtleSBtYXRlcmlhbA==\n\
[Rule]\nFINAL,DIRECT\n";

/// `rurge check` knows `ss` (phase 2 M6 design 6) with the stream ciphers
/// of the manual (phase 2 M8 design 4.1): each is a warning of its own
/// code, once however many lines use it, and `rc4` is told what else is
/// wrong with it. A cipher Surge no longer lists is "not supported", once
/// too. An SS 2022 key of the wrong length is an error, named and not
/// quoted (M6 design 3.1).
#[test]
fn check_knows_ss() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "ss.conf", SS))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    assert_eq!(out.matches("W0007").count(), 0, "{out}");
    assert_eq!(out.matches("W0031").count(), 2, "{out}");
    assert!(
        out.contains(
            "ss.conf:5: `ss` cipher `aes-256-cfb` is a stream cipher: it gives no integrity protection and is deprecated; use an AEAD cipher\n"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "ss.conf:7: `ss` cipher `rc4` is a stream cipher: it gives no integrity protection and is deprecated; use an AEAD cipher; `rc4` also repeats its keystream on every connection\n"
        ),
        "{out}"
    );
    assert!(out.contains("0 error(s), 2 warning(s)"), "{out}");
    assert!(!out.contains("policy type `ss`"), "{out}");
    assert!(!out.contains("s3same") && !out.contains("MDEyMz"), "{out}");

    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "gone.conf", SS_NOT_SUPPORTED))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    assert_eq!(out.matches("W0007").count(), 1, "{out}");
    assert_eq!(out.matches("W0031").count(), 0, "{out}");
    assert!(
        out.contains(
            "gone.conf:3: `ss` cipher `bf-cfb` is not supported (Surge no longer lists it); such policies behave as REJECT\n"
        ),
        "{out}"
    );
    assert!(!out.contains("s3same"), "{out}");

    rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "bad.conf", SS_BAD_KEY))
        .assert()
        .code(2)
        .stdout(predicate::str::contains("E0018"))
        .stdout(predicate::str::contains(
            "bad.conf:3: policy `K`: key #1 of `password` is not a Base64 key of 16 bytes, as `2022-blake3-aes-128-gcm` requires",
        ))
        .stdout(predicate::str::contains("c2VjcmV0").not());
}

const SS_CUSTOM: &str = "[General]\n[Proxy]\n\
Old = custom, proxy.test, 8388, aes-256-gcm, s3same, https://module.test/SSEncrypt.module\n\
[Rule]\nFINAL,DIRECT\n";

/// Surge's old `custom` line is read as `ss`: `rurge check` loads it without
/// an error, says that it read it so, and prints neither the password nor
/// the link of the module.
#[test]
fn check_reads_a_legacy_custom_policy_as_ss() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "--data-dir"])
        .arg(dir.path().join("data"))
        .arg("-c")
        .arg(write(&dir, "custom.conf", SS_CUSTOM))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    assert!(out.contains("I0001"), "{out}");
    assert!(
        out.contains(
            "custom.conf:3: policy `Old`: legacy type `custom` read as `ss`; the module URL is ignored"
        ),
        "{out}"
    );
    assert!(!out.contains("E0004"), "{out}");
    assert!(out.contains("0 error(s)"), "{out}");
    assert!(
        !out.contains("s3same") && !out.contains("module.test"),
        "{out}"
    );
}

const SNELL: &str = "[General]\n[Proxy]\n\
N = snell, proxy.test, 443, psk=s3cretPsk, version=4, reuse=true, obfs=http\n\
Old1 = snell, proxy.test, 443, psk=s3cretPsk\n\
Old2 = snell, proxy.test, 443, psk=s3cretPsk, version=1, obfs=tls\n\
Old3 = snell, proxy.test, 443, psk=s3cretPsk, version=2\n\
Old4 = snell, proxy.test, 443, psk=s3cretPsk, version=3\n[Rule]\nFINAL,DIRECT\n";
const SNELL_V6: &str = "[General]\n[Proxy]\n\
New1 = snell, proxy.test, 443, psk=s3cretPsk, version=6\n\
New2 = snell, proxy.test, 443, psk=s3cretPsk, version=6, mode=unshaped\n[Rule]\nFINAL,DIRECT\n";
const SNELL_BAD_VERSION: &str = "[General]\n[Proxy]\n\
N = snell, proxy.test, 443, psk=s3cretPsk, version=7\n[Rule]\nFINAL,DIRECT\n";

/// `rurge check` knows `snell` versions 1 to 5 (phase 2 M6 design 4.2, M8
/// design 4.3): a line that does not say its version is version 1, and is
/// no longer "not implemented". Version 6 is "not supported", once however
/// many lines ask for it; a version out of range is an error; the PSK is
/// never printed.
#[test]
fn check_knows_snell() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "snell.conf", SNELL))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    assert_eq!(out.matches("W0007").count(), 0, "{out}");
    assert!(out.contains("0 error(s), 0 warning(s)"), "{out}");
    assert!(!out.contains("s3cretPsk"), "{out}");

    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "v6.conf", SNELL_V6))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    assert_eq!(out.matches("W0007").count(), 1, "{out}");
    assert!(
        out.contains(
            "v6.conf:3: `snell` version 6 is not supported: it is a beta protocol without a public specification; such policies behave as REJECT\n"
        ),
        "{out}"
    );
    assert!(!out.contains("policy type `snell`"), "{out}");
    assert!(!out.contains("s3cretPsk"), "{out}");

    rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "bad.conf", SNELL_BAD_VERSION))
        .assert()
        .code(2)
        .stdout(predicate::str::contains("E0018"))
        .stdout(predicate::str::contains(
            "bad.conf:3: policy `N`: invalid value `7` for `version` (expected an integer from 1 to 6)",
        ))
        .stdout(predicate::str::contains("s3cretPsk").not());
}

const HTTP2: &str = "[General]\n[Proxy]\n\
H = h2-connect, proxy.test, 443, alice, s3cretPw, headers=X-Token:t0kenValue, max-streams=5, udp-relay=true\n\
T1 = trust-tunnel, proxy.test, 443, username=bob, password=s3cretPw, h3=true\n\
T2 = trust-tunnel, proxy.test, 443, username=bob, password=s3cretPw, h3=true\n\
Old = tailscale, section-name=ts\n[Rule]\nFINAL,DIRECT\n";
const HTTP2_NO_PASSWORD: &str = "[General]\n[Proxy]\n\
T = trust-tunnel, proxy.test, 443, username=bob\n[Rule]\nFINAL,DIRECT\n";

/// `rurge check` knows `h2-connect` and `trust-tunnel` (phase 2 M6 design
/// 5.1): neither is "not implemented"; nothing is said of `h3=true`, which
/// takes effect (phase 2 M7 design 7.2); a `trust-tunnel` without a
/// password is an error; credentials and headers are never printed.
#[test]
fn check_knows_http2() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "http2.conf", HTTP2))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    // `tailscale` is not supported; the HTTP/2 family is
    assert_eq!(out.matches("W0007").count(), 1, "{out}");
    assert!(
        out.contains("`tailscale`")
            && !out.contains("`h2-connect`")
            && !out.contains("`trust-tunnel`"),
        "{out}"
    );
    assert!(!out.contains("W0029"), "{out}");
    assert!(
        !out.contains("s3cretPw") && !out.contains("alice") && !out.contains("t0kenValue"),
        "{out}"
    );

    rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "bad.conf", HTTP2_NO_PASSWORD))
        .assert()
        .code(2)
        .stdout(predicate::str::contains("E0018"))
        .stdout(predicate::str::contains(
            "bad.conf:3: policy `T`: `password` is required",
        ))
        .stdout(predicate::str::contains("bob").not());
}

const HYSTERIA2: &str = "[General]\n[Proxy]\n\
H = hysteria2, proxy.test, 443, password=s3cretPw, download-bandwidth=100, salamander-password=0bfsPw, port-hopping=5000-6000, port-hopping-interval=2, ecn=off\n\
Old = tailscale, section-name=ts\nE = socks5, proxy.test, 1080\n\
[Proxy Group]\nG = select, H, underlying-proxy=E\n[Rule]\nFINAL,DIRECT\n";
const HYSTERIA2_CHAINED: &str = "[General]\n[Proxy]\n\
H = hysteria2, proxy.test, 443, password=s3cretPw, port-hopping=5000-6000, underlying-proxy=E\n\
E = socks5, proxy.test, 1080\n[Rule]\nFINAL,DIRECT\n";

/// `rurge check` knows `hysteria2` (phase 2 M7 design 5.1): it is not "not
/// implemented"; `ecn` has an effect on it; a hop interval under 5 seconds
/// is raised to 5, saying so; a group that relays a member with
/// `port-hopping` says it leaves that member out; `port-hopping` over an
/// `underlying-proxy` is an error; the passwords are never printed.
#[test]
fn check_knows_hysteria2() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "hy2.conf", HYSTERIA2))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    // `tailscale` is not supported; `hysteria2` is
    assert_eq!(out.matches("W0007").count(), 1, "{out}");
    assert!(
        out.contains("`tailscale`") && !out.contains("`hysteria2`"),
        "{out}"
    );
    assert!(!out.contains("W0029"), "{out}");
    assert!(
        out.contains("W0012")
            && out.contains(
                "hy2.conf:3: policy `H`: `port-hopping-interval` is below the minimum of 5 seconds; using 5"
            ),
        "{out}"
    );
    assert!(
        out.contains("W0023")
            && out.contains(
                "hy2.conf:7: policy group `G` relays its members through `underlying-proxy`: `H` uses `port-hopping`, which cannot go through it; `H (via E)` is left out"
            ),
        "{out}"
    );
    assert!(
        !out.contains("s3cretPw") && !out.contains("0bfsPw"),
        "{out}"
    );

    rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "bad.conf", HYSTERIA2_CHAINED))
        .assert()
        .code(2)
        .stdout(predicate::str::contains("E0018"))
        .stdout(predicate::str::contains(
            "bad.conf:3: policy `H`: `port-hopping` cannot be combined with `underlying-proxy`",
        ))
        .stdout(predicate::str::contains("s3cretPw").not());
}

const TUIC: &str = "[General]\n[Proxy]\n\
T5 = tuic-v5, proxy.test, 443, uuid=0233d11c-15a4-47d3-ade3-48ffca0ce119, password=s3cretPw, port-hopping=5000-6000, port-hopping-interval=2, ecn=off, udp-relay=true\n\
T4 = tuic, proxy.test, 443, token=t0kenValue, tfo=true\n\
Old = tailscale, section-name=ts\nE = socks5, proxy.test, 1080\n\
[Proxy Group]\nG = select, T5, T4, underlying-proxy=E\n[Rule]\nFINAL,DIRECT\n";
const TUIC_BROKEN: &str = "[General]\n[Proxy]\n\
A = tuic-v5, proxy.test, 443, uuid=0233d11c-15a4, password=s3cretPw\n\
B = tuic, proxy.test, 443, token=t0kenValue, port-hopping=5000-6000, underlying-proxy=E\n\
C = tuic, proxy.test, 443, token=t0kenValue, shadow-tls-password=st, shadow-tls-version=3, shadow-tls-sni=site.test\n\
E = socks5, proxy.test, 1080\n[Rule]\nFINAL,DIRECT\n";

/// `rurge check` knows `tuic` and `tuic-v5` (phase 2 M7 design 6.1):
/// neither is "not implemented"; `ecn` has an effect on them, `tfo` and
/// `udp-relay` do not apply; a hop interval under 5 seconds is raised to 5,
/// saying so; a group that relays a member with `port-hopping` says it
/// leaves that member out; a UUID that is not one, `port-hopping` over an
/// `underlying-proxy` and Shadow TLS are errors; the credentials are never
/// printed.
#[test]
fn check_knows_tuic() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "tuic.conf", TUIC))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    // `tailscale` is not supported; TUIC is
    assert_eq!(out.matches("W0007").count(), 1, "{out}");
    assert!(
        out.contains("policy type `tailscale`") && !out.contains("policy type `tuic"),
        "{out}"
    );
    assert!(!out.contains("W0029"), "{out}");
    for (code, said) in [
        (
            "W0012",
            "tuic.conf:3: policy `T5`: `port-hopping-interval` is below the minimum of 5 seconds; using 5",
        ),
        (
            "W0028",
            "tuic.conf:3: policy `T5`: `udp-relay` does not apply to `tuic-v5` policies (UDP is always relayed); ignored",
        ),
        (
            "W0028",
            "tuic.conf:4: policy `T4`: `tfo` does not apply to `tuic` policies; ignored",
        ),
        (
            "W0023",
            "tuic.conf:8: policy group `G` relays its members through `underlying-proxy`: `T5` uses `port-hopping`, which cannot go through it; `T5 (via E)` is left out",
        ),
    ] {
        let warning = format!("warning[{code}]");
        assert!(
            out.lines()
                .any(|line| line.starts_with(&warning) && line.ends_with(said)),
            "{code} {said}\n{out}"
        );
    }
    assert!(
        !out.contains("s3cretPw") && !out.contains("t0kenValue") && !out.contains("0233d11c"),
        "{out}"
    );

    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "bad.conf", TUIC_BROKEN))
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    for said in [
        "bad.conf:3: policy `A`: `uuid` is not a valid UUID",
        "bad.conf:4: policy `B`: `port-hopping` cannot be combined with `underlying-proxy`",
        "bad.conf:5: policy `C`: Shadow TLS cannot be combined with a `tuic` policy",
    ] {
        assert!(
            out.lines()
                .any(|line| line.starts_with("error[E0018]") && line.ends_with(said)),
            "{said}\n{out}"
        );
    }
    assert!(
        !out.contains("s3cretPw") && !out.contains("t0kenValue") && !out.contains("0233d11c"),
        "{out}"
    );
}

const MASQUE: &str = "[General]\n[Proxy]\n\
M = masque, proxy.test, 443, username=us3rName, password=s3cretPw, port-hopping=5000-6000, port-hopping-interval=2, ecn=off, udp-relay=true\n\
N = masque, proxy.test, 443, tfo=true\n\
Old = tailscale, section-name=ts\nE = socks5, proxy.test, 1080\n\
[Proxy Group]\nG = select, M, N, underlying-proxy=E\n[Rule]\nFINAL,DIRECT\n";
const MASQUE_BROKEN: &str = "[General]\n[Proxy]\n\
A = masque, proxy.test, 443, username=us3rName\n\
B = masque, proxy.test, 443, port-hopping=5000-6000, underlying-proxy=E\n\
C = masque, proxy.test, 443, username=us3rName, password=s3cretPw, shadow-tls-password=st, shadow-tls-version=3, shadow-tls-sni=site.test\n\
E = socks5, proxy.test, 1080\n[Rule]\nFINAL,DIRECT\n";

/// `rurge check` knows `masque` (phase 2 M7 design 7.1): it is not "not
/// implemented"; `ecn` has an effect on it, `tfo` and `udp-relay` do not
/// apply; a hop interval under 5 seconds is raised to 5, saying so; a group
/// that relays a member with `port-hopping` says it leaves that member out;
/// one credential without the other, `port-hopping` over an
/// `underlying-proxy` and Shadow TLS are errors; the credentials are never
/// printed.
#[test]
fn check_knows_masque() {
    let dir = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "masque.conf", MASQUE))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    // `tailscale` is not supported; `masque` is
    assert_eq!(out.matches("W0007").count(), 1, "{out}");
    assert!(
        out.contains("policy type `tailscale`") && !out.contains("policy type `masque`"),
        "{out}"
    );
    assert!(!out.contains("W0029"), "{out}");
    for (code, said) in [
        (
            "W0012",
            "masque.conf:3: policy `M`: `port-hopping-interval` is below the minimum of 5 seconds; using 5",
        ),
        (
            "W0028",
            "masque.conf:3: policy `M`: `udp-relay` does not apply to `masque` policies (UDP is always relayed); ignored",
        ),
        (
            "W0028",
            "masque.conf:4: policy `N`: `tfo` does not apply to `masque` policies; ignored",
        ),
        (
            "W0023",
            "masque.conf:8: policy group `G` relays its members through `underlying-proxy`: `M` uses `port-hopping`, which cannot go through it; `M (via E)` is left out",
        ),
    ] {
        let warning = format!("warning[{code}]");
        assert!(
            out.lines()
                .any(|line| line.starts_with(&warning) && line.ends_with(said)),
            "{code} {said}\n{out}"
        );
    }
    assert!(
        !out.contains("s3cretPw") && !out.contains("us3rName"),
        "{out}"
    );

    let out = rurge_command()
        .args(["check", "-c"])
        .arg(write(&dir, "bad.conf", MASQUE_BROKEN))
        .assert()
        .code(2)
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    for said in [
        "bad.conf:3: policy `A`: `password` is required with `username`",
        "bad.conf:4: policy `B`: `port-hopping` cannot be combined with `underlying-proxy`",
        "bad.conf:5: policy `C`: Shadow TLS cannot be combined with a `masque` policy",
    ] {
        assert!(
            out.lines()
                .any(|line| line.starts_with("error[E0018]") && line.ends_with(said)),
            "{said}\n{out}"
        );
    }
    assert!(
        !out.contains("s3cretPw") && !out.contains("us3rName"),
        "{out}"
    );
}

const SUBSCRIBED: &str = "[General]\n[Proxy Group]\nLocal = select, DIRECT, policy-path=nodes.txt\n\
Remote = select, DIRECT, policy-path=https://sub.test/nodes?token=t0k3n\n[Rule]\nFINAL,Local\n";

/// Offline: the local file is read and the URL looked for in the data
/// directory's cache — and the URL is never printed (M3 design 5.9, M3-D7).
#[test]
fn check_assembles_the_subscriptions_it_has() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir, "nodes.txt", "N1 = http, n1.test, 80\nnot a policy\n");
    let data = tempfile::tempdir().unwrap();
    let out = rurge_command()
        .args(["check", "--data-dir"])
        .arg(data.path())
        .arg("-c")
        .arg(write(&dir, "sub.conf", SUBSCRIBED))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8_lossy(&out);
    assert!(
        out.contains("W0023") && out.contains("policy group `Local`: `policy-path` line 2 skipped"),
        "{out}"
    );
    assert!(
        out.contains("W0022")
            && out.contains("policy group `Remote`: `policy-path` has no content yet"),
        "{out}"
    );
    assert!(!out.contains("t0k3n"), "{out}");
}

/// One resource used as both a `RULE-SET` and a `DOMAIN-SET` is an error of
/// the profile — the one thing `check` has to say about it, quoting nothing
/// of the reference (a URL can carry a password).
#[test]
fn check_refuses_one_resource_as_two_kinds_of_set() {
    let dir = tempfile::tempdir().unwrap();
    let url = "https://al1ce:S3CR3T@sets.example/u.list";
    let conf = write(
        &dir,
        "kinds.conf",
        &format!("[Rule]\nRULE-SET,{url},DIRECT\nDOMAIN-SET,{url},REJECT\nFINAL,DIRECT\n"),
    );
    rurge_command()
        .args(["check", "-c"])
        .arg(&conf)
        .assert()
        .code(2)
        .stdout(predicate::str::contains("error[E0024] "))
        .stdout(predicate::str::contains(
            "kinds.conf:3: the same resource cannot be both a RULE-SET and a DOMAIN-SET",
        ))
        .stdout(predicate::str::contains("kinds.conf:2)"))
        .stdout(predicate::str::contains("1 error(s)"))
        .stdout(predicate::str::contains("W0032").not())
        .stdout(predicate::str::contains("S3CR3T").not())
        .stdout(predicate::str::contains("sets.example").not());
    // the same resource in one role twice is fine
    rurge_command()
        .args(["check", "-c"])
        .arg(write(
            &dir,
            "once.conf",
            &format!("[Rule]\nRULE-SET,{url},DIRECT\nRULE-SET,{url},REJECT\nFINAL,DIRECT\n"),
        ))
        .assert()
        .success()
        .stdout(predicate::str::contains("E0024").not());
}

/// A profile that is only the line that names its managed profile is checked
/// as the daemon reads it: through the copy in the data directory. `check`
/// reads that directory, and neither writes to it nor makes it.
#[test]
fn check_reads_the_downloaded_copy_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let link = url::Url::parse("https://sources.example/profile.conf").unwrap();
    let data = dir.path().join("data");
    rurge_net::testing::seed_cache(
        &data,
        &link,
        b"[Rule]\nFINAL,DIRECT\n",
        std::time::SystemTime::now() - std::time::Duration::from_secs(3600),
    );
    let pointer = write(&dir, "managed.conf", &format!("#!MANAGED-CONFIG {link}\n"));
    let tree = |root: &std::path::Path| {
        let mut found = Vec::new();
        let mut todo = vec![root.to_path_buf()];
        while let Some(dir) = todo.pop() {
            for entry in fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    todo.push(path);
                } else {
                    found.push((path.clone(), fs::read(path).unwrap()));
                }
            }
        }
        found.sort();
        found
    };
    let before = tree(&data);
    rurge_command()
        .args(["check", "-c"])
        .arg(&pointer)
        .arg("--data-dir")
        .arg(&data)
        .assert()
        .success()
        .stdout(predicate::str::contains("I0004"));
    assert_eq!(tree(&data), before);
    // a directory that is not there is not made, and the pointer has nothing
    // to point at
    let nothing = dir.path().join("nothing");
    rurge_command()
        .args(["check", "-c"])
        .arg(&pointer)
        .arg("--data-dir")
        .arg(&nothing)
        .assert()
        .code(2)
        .stdout(predicate::str::contains("W0022"));
    assert!(!nothing.exists());
}

/// A profile with what the line-splitting design made loadable: names with an
/// apostrophe or a parenthesis that pairs with nothing, in the definitions,
/// the group, the rules and an `#!include`; `password` stands where `PwEq`'s
/// password does.
fn line_splitting_profile(password: &str) -> String {
    format!(
        r"[Proxy]
Tom's HK = direct
Tom's US = direct
Proxy (US = direct
PwEq = http, 127.0.0.1, 8080, alice, {password}

[Proxy Group]
G = select, Tom's HK, Tom's US

[Rule]
#!include Tom's rules.dconf, more.dconf
USER-AGENT,Bob's App*,G
URL-REGEX,^http://a\.example/[^(]*$,REJECT
DOMAIN,b.example,Proxy (US,extended-matching
FINAL,DIRECT
"
    )
}

/// Runs `rurge check` offline on the profile above with `password`, the data
/// directory in the test's own temporary one.
fn check_line_splitting(password: &str) -> std::process::Output {
    let dir = tempfile::tempdir().unwrap();
    let conf = write(&dir, "a.conf", &line_splitting_profile(password));
    write(
        &dir,
        "Tom's rules.dconf",
        "[Rule]\nDOMAIN,a.example,DIRECT\n",
    );
    write(&dir, "more.dconf", "[Rule]\nDOMAIN,c.example,DIRECT\n");
    rurge_command()
        .args(["check", "--data-dir"])
        .arg(dir.path().join("data"))
        .arg("-c")
        .arg(&conf)
        .output()
        .unwrap()
}

/// Names with an apostrophe or a parenthesis that pairs with nothing load,
/// and so does a positional password with an `=` in it when it is wholly in
/// quotes (line-splitting design, section 7).
#[test]
fn line_splitting_reads_apostrophes_parentheses_and_quoted_credentials() {
    let out = check_line_splitting("\"k3y=v4lue\"");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains("0 error(s), 0 warning(s), 0 note(s)"),
        "{stdout}"
    );
}

/// The same password without its quotes is read as a parameter: one `W0001`
/// that does not name it, with the hint that says how to write it, and no
/// part of it anywhere in the output (line-splitting design LS-D8).
#[test]
fn line_splitting_names_no_part_of_an_unquoted_credential() {
    let out = check_line_splitting("k3y=v4lue");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    let warnings: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with("warning["))
        .map(|(at, _)| at)
        .collect();
    assert_eq!(warnings.len(), 1, "{stdout}");
    let at = warnings[0];
    assert!(lines[at].starts_with("warning[W0001]"), "{stdout}");
    assert!(
        lines[at].ends_with("policy `PwEq`: unknown parameter ignored"),
        "{stdout}"
    );
    assert_eq!(
        lines[at + 1],
        "  hint: if this is a user name or a password that contains `=`, put it wholly in quotes",
        "{stdout}"
    );
    // the path of the profile holds a random name, which could hold `k3y`
    // but not these
    for part in ["`k3y`", "k3y=", "v4lue"] {
        assert!(!stdout.contains(part), "{part}: {stdout}");
    }
    assert!(stdout.contains("0 error(s)"), "{stdout}");
    assert!(out.status.success(), "{stdout}");
}

mod rule_match {
    use super::rurge_command;
    use assert_cmd::Command;
    use predicates::prelude::*;
    use std::path::Path;

    const CONF: &str = "\
[Proxy]
P = direct
[Rule]
RULE-SET,sets/a.list,P
IP-CIDR,10.0.0.0/8,P
DOMAIN-SUFFIX,ext.com,P,extended-matching
FINAL,DIRECT,dns-failed
";

    fn workspace() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sets")).unwrap();
        std::fs::write(
            dir.path().join("sets").join("a.list"),
            "DOMAIN,listed.com\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("t.conf"), CONF).unwrap();
        dir
    }

    fn rule_match(dir: &Path, extra: &[&str]) -> Command {
        let mut cmd = rurge_command();
        cmd.arg("rule")
            .arg("match")
            .arg("-c")
            .arg(dir.join("t.conf"))
            .arg("--no-network")
            .arg("--data-dir")
            .arg(dir.join("data"))
            .args(extra);
        cmd
    }

    fn json(dir: &Path, extra: &[&str]) -> (serde_json::Value, i32) {
        let out = rule_match(dir, extra).arg("--json").output().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("bad json: {e}\n{}", String::from_utf8_lossy(&out.stdout)));
        (v, out.status.code().unwrap())
    }

    /// A switch's environment variable takes the usual spellings of yes
    /// (and of no: `run::an_empty_group_goes_direct_unless_told_to_reject`);
    /// anything else is an error that names the switch.
    #[test]
    fn a_switchs_environment_variable_takes_the_usual_spellings() {
        let dir = workspace();
        let with = |value: &str| {
            let mut cmd = rurge_command();
            cmd.arg("rule")
                .arg("match")
                .arg("-c")
                .arg(dir.path().join("t.conf"))
                .arg("--data-dir")
                .arg(dir.path().join("data"))
                .arg("listed.com")
                .env("RURGE_NO_NETWORK", value);
            cmd
        };
        for value in ["1", "true", "yes", "on", "TRUE", "y"] {
            with(value)
                .assert()
                .success()
                .stdout(predicate::str::contains("P"));
        }
        with("maybe")
            .assert()
            .failure()
            .stderr(predicate::str::contains("--no-network"));
    }

    /// The rules an enabled module adds are the profile's, and they come
    /// before the profile's own (`phase 5 M1 design 6`, the phase 5 / M1a
    /// plan's P8 ⑦).
    #[test]
    fn rule_match_sees_the_rules_of_an_enabled_module() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("t.conf"),
            "[Proxy]\nP = direct\n[Rule]\nDOMAIN,a.test,DIRECT\nFINAL,REJECT\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("m.sgmodule"),
            "#!name=m\n[Rule]\nDOMAIN,a.test,P\n",
        )
        .unwrap();
        super::modules_on(&dir.path().join("data"), &["m"]);
        let out = rule_match(dir.path(), &["a.test", "--json"])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["policy"], "P", "{v}");
    }

    #[test]
    fn local_rule_set_matches_without_network() {
        let dir = workspace();
        let (v, code) = json(dir.path(), &["listed.com"]);
        assert_eq!(code, 0);
        assert_eq!(v["policy"], "P");
        assert_eq!(v["reason"], "rule");
        assert_eq!(v["matched"]["index"], 0);
        assert_eq!(v["sub_rule"]["entry"], "DOMAIN,listed.com");
    }

    /// `SUBNET` rules are matched against the network the machine is on when
    /// the command is run, which the file backend says; with none (a file that
    /// is not there) nothing is known of it and they do not match.
    #[test]
    fn rule_match_reads_the_network() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("t.conf"),
            "[Proxy]\nP = direct\n[Rule]\nSUBNET,SSID:Home,P\nFINAL,DIRECT\n",
        )
        .unwrap();
        let network = dir.path().join("network.json");
        let policy_on = |joined: Option<&str>| {
            let mut cmd = rule_match(dir.path(), &["example.com", "--json"]);
            if let Some(ssid) = joined {
                std::fs::write(
                    &network,
                    serde_json::json!({
                        "primary": { "interface": "wlan0", "kind": "wifi" },
                        "wifi": { "interface": "wlan0", "ssid": ssid },
                    })
                    .to_string(),
                )
                .unwrap();
                cmd.env(
                    "RURGE_NETWORK_BACKEND",
                    format!("file:{}", network.display()),
                );
            }
            let out = cmd.output().unwrap();
            assert_eq!(out.status.code(), Some(0));
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            (
                v["policy"].as_str().unwrap().to_string(),
                v["matched"].clone(),
            )
        };
        assert_eq!(policy_on(None).0, "DIRECT");
        let (policy, matched) = policy_on(Some("Home"));
        assert_eq!(policy, "P");
        assert_eq!(matched["index"], 0);
        assert_eq!(policy_on(Some("Cafe")).0, "DIRECT");

        // named by the option, which takes the place of the variable: the file
        // the variable names still says Cafe
        let home = dir.path().join("home.json");
        std::fs::write(
            &home,
            serde_json::json!({
                "primary": { "interface": "wlan0", "kind": "wifi" },
                "wifi": { "interface": "wlan0", "ssid": "Home" },
            })
            .to_string(),
        )
        .unwrap();
        let out = rule_match(dir.path(), &["example.com", "--json"])
            .args(["--network-backend", &format!("file:{}", home.display())])
            .env(
                "RURGE_NETWORK_BACKEND",
                format!("file:{}", network.display()),
            )
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["policy"], "P");
    }

    /// A profile that is only the line that names its managed profile is
    /// matched by the copy in the data directory, which the command reads
    /// and never downloads.
    #[test]
    fn a_managed_profile_is_matched_by_its_downloaded_copy() {
        let dir = tempfile::tempdir().unwrap();
        let link = url::Url::parse("https://sources.example/profile.conf").unwrap();
        let data = dir.path().join("data");
        rurge_net::testing::seed_cache(
            &data,
            &link,
            format!(
                "#!MANAGED-CONFIG {link}\n[Proxy]\nP = direct\n[Rule]\nDOMAIN,copy.test,P\nFINAL,DIRECT\n"
            )
            .as_bytes(),
            std::time::SystemTime::now() - std::time::Duration::from_secs(3600),
        );
        let pointer = dir.path().join("managed.conf");
        std::fs::write(&pointer, format!("#!MANAGED-CONFIG {link}\n")).unwrap();
        let out = rurge_command()
            .arg("rule")
            .arg("match")
            .arg("-c")
            .arg(&pointer)
            .arg("--no-network")
            .arg("--data-dir")
            .arg(&data)
            .args(["copy.test", "--json"])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["policy"], "P");
        assert_eq!(v["matched"]["raw"], "DOMAIN,copy.test,P");
    }

    #[test]
    fn no_dns_falls_back_to_final_with_dns_failed() {
        let dir = workspace();
        let (v, code) = json(dir.path(), &["other.org", "--no-dns"]);
        assert_eq!(code, 0);
        assert_eq!(v["reason"], "dns-failed-fallback");
        assert_eq!(v["policy"], "DIRECT");
    }

    #[test]
    fn no_dns_without_dns_failed_exits_one() {
        let dir = workspace();
        std::fs::write(
            dir.path().join("t.conf"),
            CONF.replace("FINAL,DIRECT,dns-failed", "FINAL,DIRECT"),
        )
        .unwrap();
        let (v, code) = json(dir.path(), &["other.org", "--no-dns"]);
        assert_eq!(code, 1);
        assert!(v["policy"].is_null());
        assert_eq!(v["reason"], "dns-failed");
    }

    #[test]
    fn resolve_override_hits_ip_rules() {
        let dir = workspace();
        let (v, code) = json(dir.path(), &["other.org", "--resolve", "10.1.2.3"]);
        assert_eq!(code, 0);
        assert_eq!(v["matched"]["index"], 1);
        assert_eq!(v["resolved"]["v4"][0], "10.1.2.3");
    }

    #[test]
    fn explain_prints_a_trace_and_extended_matching_uses_sni() {
        let dir = workspace();
        rule_match(
            dir.path(),
            &["1.2.3.4", "--sni", "API.ext.com", "--explain"],
        )
        .assert()
        .success()
        .stdout(predicate::str::contains("policy: P"))
        .stdout(predicate::str::contains("rule #2:"))
        .stdout(predicate::str::contains("trace:"))
        .stdout(predicate::str::contains("#0 no-match"));
    }

    /// The manual: "In the [Rule] section, a FINAL rule immediately terminates
    /// rule matching", and "If several enabled FINAL rules are present, the
    /// last one is the effective one." The rule between the two is not in the
    /// trace, and the policy is the last `FINAL`'s.
    #[test]
    fn matching_ends_at_the_first_final_and_the_last_one_gives_the_policy() {
        let dir = workspace();
        std::fs::write(
            dir.path().join("t.conf"),
            "[Proxy]\nX = direct\nY = direct\nA = direct\n[Rule]\nFINAL,X\nDOMAIN,a.com,A\nFINAL,Y\n",
        )
        .unwrap();
        rule_match(dir.path(), &["a.com", "--explain"])
            .assert()
            .success()
            .stdout(predicate::str::contains("policy: Y"))
            .stdout(predicate::str::contains("reason: final"))
            .stdout(predicate::str::contains("rule #2: FINAL,Y"))
            .stdout(predicate::str::contains("#2 match"))
            .stdout(predicate::str::contains("DOMAIN,a.com,A").not())
            .stdout(predicate::str::contains("#1 ").not())
            .stderr(predicate::str::contains("W0019"))
            .stderr(predicate::str::contains("W0021"));
        let (v, code) = json(dir.path(), &["a.com"]);
        assert_eq!(code, 0);
        assert_eq!(v["policy"], "Y");
        assert_eq!(v["reason"], "final");
        assert_eq!(v["matched"]["index"], 2);
    }

    /// The rule that lets `both.example` through is written first; the
    /// flagged ones go before it, and a flagged IP rule still gets its turn
    /// where it is written.
    const PRE_CONF: &str = "\
[Proxy]
P = direct
[Rule]
DOMAIN,both.example,P
DOMAIN,both.example,REJECT,pre-matching
IP-CIDR,10.0.0.0/8,REJECT,pre-matching
FINAL,DIRECT
";

    #[test]
    fn a_pre_matching_rule_decides_before_the_written_order() {
        let dir = workspace();
        std::fs::write(dir.path().join("t.conf"), PRE_CONF).unwrap();
        let (v, code) = json(dir.path(), &["both.example"]);
        assert_eq!(code, 0);
        assert_eq!(v["reason"], "pre-matching");
        assert_eq!(v["policy"], "REJECT");
        assert_eq!(v["matched"]["index"], 1);
        rule_match(dir.path(), &["both.example", "--explain"])
            .assert()
            .success()
            .stdout(predicate::str::contains("reason: pre-matching"))
            .stdout(predicate::str::contains(
                "rule #1: DOMAIN,both.example,REJECT,pre-matching",
            ))
            // one step, and the rule written first is never evaluated
            .stdout(predicate::str::contains("#1 pre-match "))
            .stdout(predicate::str::contains("#0 ").not());
        // direct and global modes do not look at the flagged rules
        let (v, _) = json(dir.path(), &["both.example", "--mode", "direct"]);
        assert_eq!(v["reason"], "outbound-mode-direct");
    }

    #[test]
    fn a_pre_matching_ip_rule_that_misses_is_evaluated_once_in_its_place() {
        let dir = workspace();
        std::fs::write(dir.path().join("t.conf"), PRE_CONF).unwrap();
        let args = ["other.example", "--resolve", "10.1.2.3"];
        let (v, _) = json(dir.path(), &args);
        assert_eq!(v["reason"], "rule");
        assert_eq!(v["matched"]["index"], 2);
        assert_eq!(v["resolved"]["v4"][0], "10.1.2.3");
        let out = rule_match(dir.path(), &[args[0], args[1], args[2], "--explain"])
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            out.lines()
                .filter(|l| l.trim_start().starts_with("#2 "))
                .count(),
            1,
            "{out}"
        );
        assert!(!out.contains("pre-match "), "{out}");
    }

    #[test]
    fn outbound_mode_bypasses_rules() {
        let dir = workspace();
        let (v, _) = json(dir.path(), &["listed.com", "--mode", "direct"]);
        assert_eq!(v["reason"], "outbound-mode-direct");
        let (v, _) = json(dir.path(), &["listed.com", "--mode", "proxy=P"]);
        assert_eq!(v["reason"], "outbound-mode-proxy");
        assert_eq!(v["policy"], "P");
    }

    #[test]
    fn missing_profile_exits_two() {
        let dir = workspace();
        rule_match(dir.path(), &["a.com"])
            .arg("-c")
            .arg(dir.path().join("nope.conf"))
            .assert()
            .code(2);
    }

    /// F8 regression: config-load warnings (no errors, so `load` did not
    /// exit early) used to be dropped silently — only `stack.diagnostics`
    /// was ever printed or included in `--json`.
    #[test]
    fn config_load_warnings_are_surfaced_in_text_and_json() {
        let dir = workspace();
        std::fs::write(
            dir.path().join("t.conf"),
            format!("[General]\nsome-made-up-key = 1\n{CONF}"),
        )
        .unwrap();
        let out = rule_match(dir.path(), &["listed.com"])
            .assert()
            .success()
            .stderr(predicate::str::contains("W0001"))
            .get_output()
            .stderr
            .clone();
        // printed for a person: the hint is the line after its diagnostic
        let stderr = String::from_utf8_lossy(&out);
        let lines: Vec<&str> = stderr.lines().collect();
        let at = lines
            .iter()
            .position(|line| line.starts_with("warning[W0001]"))
            .unwrap_or_else(|| panic!("{stderr}"));
        assert_eq!(
            lines[at + 1],
            format!(
                "  hint: {}",
                rurge_config::codes::hint("W0001").expect("W0001 has a hint")
            ),
            "{stderr}"
        );
        let (v, code) = json(dir.path(), &["listed.com"]);
        assert_eq!(code, 0);
        let warnings = v["warnings"].as_array().expect("warnings array");
        let unknown_key = warnings
            .iter()
            .find(|w| w["code"] == "W0001")
            .unwrap_or_else(|| panic!("{warnings:?}"));
        // the hint is there as in `check --json`
        assert_eq!(
            unknown_key["hint"],
            rurge_config::codes::hint("W0001").expect("W0001 has a hint")
        );
    }

    /// MaxMind's own download link carries the account's licence key, so a
    /// link that cannot be read (here: its scheme is missing) is said to be
    /// ignored without being quoted.
    #[test]
    fn an_unreadable_geoip_link_is_ignored_without_being_quoted() {
        let dir = workspace();
        std::fs::write(
            dir.path().join("t.conf"),
            format!(
                "[General]\ngeoip-maxmind-url = download.example/geoip?license_key=S3CR3T-geoip\n{CONF}"
            ),
        )
        .unwrap();
        rule_match(dir.path(), &["listed.com"])
            .assert()
            .success()
            .stderr(predicate::str::contains("ignoring geoip-maxmind-url"))
            .stderr(predicate::str::contains("S3CR3T").not());
    }
}

mod dns {
    use super::rurge_command;
    use assert_cmd::Command;
    use rurge_dns::message::Qtype;
    use rurge_dns::testing::MockDns;
    use std::path::Path;

    const CONF: &str = "[General]\nipv6 = false\n[Proxy]\n[Host]\nfixed.test = 1.2.3.4\ndual.test = 1.2.3.4, fd00::9\n[Rule]\nFINAL,DIRECT\n";

    fn workspace() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t.conf"), CONF).unwrap();
        dir
    }

    fn dns_cmd(dir: &Path, sub: &str, server: &str, extra: &[&str]) -> Command {
        let mut cmd = rurge_command();
        cmd.arg("dns")
            .arg(sub)
            .arg("-c")
            .arg(dir.join("t.conf"))
            .arg("--server")
            .arg(server)
            .arg("--no-network")
            .arg("--data-dir")
            .arg(dir.join("data"))
            .args(extra);
        cmd
    }

    /// Runs the binary off the runtime thread so the mock upstream keeps serving.
    async fn output(mut cmd: Command) -> std::process::Output {
        tokio::task::spawn_blocking(move || cmd.output().unwrap())
            .await
            .unwrap()
    }

    fn json_of(out: &std::process::Output) -> serde_json::Value {
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("bad json: {e}\n{}", String::from_utf8_lossy(&out.stdout)))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lookup_over_udp_prints_addresses_source_and_ttl() {
        let mock = MockDns::spawn().await;
        mock.set("a.test", &["10.0.0.1", "10.0.0.2"], &[], 120);
        let dir = workspace();
        let server = mock.addr().to_string();
        let out = output(dns_cmd(
            dir.path(),
            "lookup",
            &server,
            &["a.test", "--json"],
        ))
        .await;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v = json_of(&out);
        assert_eq!(v["addresses"], serde_json::json!(["10.0.0.1", "10.0.0.2"]));
        assert_eq!(v["source"], format!("upstream(udp://{server})"));
        assert_eq!(v["ttl_secs"], 120);
        assert!(v["error"].is_null());
        assert_eq!(v["upstreams"][0], format!("udp://{server}"));
        let text = output(dns_cmd(dir.path(), "lookup", &server, &["a.test"])).await;
        let stdout = String::from_utf8_lossy(&text.stdout);
        assert!(stdout.contains("addresses: 10.0.0.1, 10.0.0.2"), "{stdout}");
        assert!(stdout.contains("ttl: 120s"), "{stdout}");
        assert_eq!(
            mock.query_count("a.test", Qtype::Aaaa),
            0,
            "ipv6 = false asks A only"
        );
    }

    /// The servers `[SSID Setting]` lists for the network the machine is on
    /// are the ones a lookup asks, in place of the profile's.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lookup_asks_the_servers_the_network_gives() {
        let global = MockDns::spawn().await;
        global.set("a.test", &["10.0.0.1"], &[], 60);
        let home = MockDns::spawn().await;
        home.set("a.test", &["10.0.0.2"], &[], 60);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("t.conf"),
            format!(
                "[General]\nipv6 = false\ndns-server = {}\n[Rule]\nFINAL,DIRECT\n[SSID Setting]\nSSID:Home dns-server = {}\n",
                global.addr(),
                home.addr()
            ),
        )
        .unwrap();
        let network = dir.path().join("network.json");
        std::fs::write(
            &network,
            serde_json::json!({
                "primary": { "interface": "wlan0", "kind": "wifi" },
                "wifi": { "interface": "wlan0", "ssid": "Home" },
            })
            .to_string(),
        )
        .unwrap();
        let lookup = |on_the_network: bool| {
            let mut cmd = rurge_command();
            cmd.args(["dns", "lookup", "-c"])
                .arg(dir.path().join("t.conf"))
                .args(["a.test", "--json", "--no-network", "--data-dir"])
                .arg(dir.path().join("data"));
            if on_the_network {
                cmd.env(
                    "RURGE_NETWORK_BACKEND",
                    format!("file:{}", network.display()),
                );
            }
            cmd
        };

        // nothing is known of the network: the servers of the profile
        let v = json_of(&output(lookup(false)).await);
        assert_eq!(v["addresses"], serde_json::json!(["10.0.0.1"]));
        assert_eq!(
            v["upstreams"],
            serde_json::json!([format!("udp://{}", global.addr())])
        );
        // on the network the line is for: the servers of the line
        let v = json_of(&output(lookup(true)).await);
        assert_eq!(v["addresses"], serde_json::json!(["10.0.0.2"]));
        assert_eq!(
            v["upstreams"],
            serde_json::json!([format!("udp://{}", home.addr())])
        );
        assert_eq!(global.query_count("a.test", Qtype::A), 1);
        assert_eq!(home.query_count("a.test", Qtype::A), 1);

        // the same network named by the option, which takes the place of the
        // variable: the variable is a file that is not there
        let mut by_option = lookup(false);
        by_option
            .arg("--network-backend")
            .arg(format!("file:{}", network.display()));
        let v = json_of(&output(by_option).await);
        assert_eq!(v["addresses"], serde_json::json!(["10.0.0.2"]));
        assert_eq!(
            v["upstreams"],
            serde_json::json!([format!("udp://{}", home.addr())])
        );
        assert_eq!(home.query_count("a.test", Qtype::A), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn empty_answer_exits_one() {
        let mock = MockDns::spawn().await;
        mock.set_empty("nx.test");
        let dir = workspace();
        let server = mock.addr().to_string();
        let out = output(dns_cmd(
            dir.path(),
            "lookup",
            &server,
            &["nx.test", "--json"],
        ))
        .await;
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(json_of(&out)["error"], "empty answer");
        let text = output(dns_cmd(dir.path(), "lookup", &server, &["nx.test"])).await;
        assert_eq!(text.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&text.stdout).contains("error: empty answer"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn host_entries_short_circuit_the_upstream() {
        let mock = MockDns::spawn().await;
        let dir = workspace();
        let out = output(dns_cmd(
            dir.path(),
            "lookup",
            &mock.addr().to_string(),
            &["fixed.test", "--json"],
        ))
        .await;
        let v = json_of(&out);
        assert_eq!(v["addresses"], serde_json::json!(["1.2.3.4"]));
        assert_eq!(v["source"], "host(ip)");
        assert!(mock.queries().is_empty());
    }

    /// A `[Host]` entry an enabled module adds answers a lookup as the
    /// profile's own does (`phase 5 M1 design 6`, the phase 5 / M1a plan's
    /// P8 ⑦). The address is on the loopback, so no query leaves it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lookup_answers_from_the_host_section_of_an_enabled_module() {
        let mock = MockDns::spawn().await;
        let dir = workspace();
        std::fs::write(
            dir.path().join("m.sgmodule"),
            "#!name=m\n[Host]\nmod.test = 127.0.0.2\n",
        )
        .unwrap();
        super::modules_on(&dir.path().join("data"), &["m"]);
        let out = output(dns_cmd(
            dir.path(),
            "lookup",
            &mock.addr().to_string(),
            &["mod.test", "--json"],
        ))
        .await;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v = json_of(&out);
        assert_eq!(v["addresses"], serde_json::json!(["127.0.0.2"]));
        assert_eq!(v["source"], "host(ip)");
        assert!(mock.queries().is_empty());
    }

    /// A profile that is only the line that names its managed profile gets
    /// the `[Host]` entries of the copy in the data directory.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_host_entry_of_a_managed_profiles_copy_answers_a_lookup() {
        let mock = MockDns::spawn().await;
        let dir = workspace();
        let link = url::Url::parse("https://sources.example/profile.conf").unwrap();
        rurge_net::testing::seed_cache(
            &dir.path().join("data"),
            &link,
            format!(
                "#!MANAGED-CONFIG {link}\n[Host]\nfixed.test = 1.2.3.4\n[Rule]\nFINAL,DIRECT\n"
            )
            .as_bytes(),
            std::time::SystemTime::now() - std::time::Duration::from_secs(3600),
        );
        std::fs::write(
            dir.path().join("t.conf"),
            format!("#!MANAGED-CONFIG {link}\n"),
        )
        .unwrap();
        let out = output(dns_cmd(
            dir.path(),
            "lookup",
            &mock.addr().to_string(),
            &["fixed.test", "--json"],
        ))
        .await;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v = json_of(&out);
        assert_eq!(v["addresses"], serde_json::json!(["1.2.3.4"]));
        assert_eq!(v["source"], "host(ip)");
        assert!(mock.queries().is_empty());
    }

    /// The warnings of a profile are in `--json` the way `check --json` has
    /// them: with the hint of their code, and `null` where the code has none.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_json_warnings_of_a_lookup_carry_the_hint_of_their_code() {
        let mock = MockDns::spawn().await;
        let dir = workspace();
        std::fs::write(
            dir.path().join("t.conf"),
            CONF.replace(
                "ipv6 = false",
                "ipv6 = false\nsome-made-up-key = 1\ncompatibility-mode = true",
            ),
        )
        .unwrap();
        let out = output(dns_cmd(
            dir.path(),
            "lookup",
            &mock.addr().to_string(),
            &["fixed.test", "--json"],
        ))
        .await;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v = json_of(&out);
        let warnings = v["warnings"].as_array().expect("warnings array");
        let warning = |code: &str| {
            warnings
                .iter()
                .find(|w| w["code"] == code)
                .unwrap_or_else(|| panic!("{code} is not in {warnings:?}"))
        };
        assert_eq!(
            warning("W0001")["hint"],
            rurge_config::codes::hint("W0001").expect("W0001 has a hint")
        );
        // `W0004` is a code without a hint: the key is there all the same
        assert_eq!(warning("W0004").get("hint"), Some(&serde_json::Value::Null));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tcp_upstream_with_trace_shows_attempts() {
        let mock = MockDns::spawn().await;
        mock.set("t.test", &["10.0.0.7"], &[], 60);
        let dir = workspace();
        let server = format!("tcp://{}", mock.addr());
        let out = output(dns_cmd(
            dir.path(),
            "lookup",
            &server,
            &["t.test", "--type", "a", "--trace"],
        ))
        .await;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(&format!("source: upstream({server})")),
            "{stdout}"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("rurge_dns::fanout")
                && stderr.contains("send")
                && stderr.contains("answer"),
            "{stderr}"
        );
        assert_eq!(mock.queries()[0].1, "tcp");

        // A `[Host]` entry answers with both families whatever `--type` says,
        // so `--type a` has to drop the v6 address the same way `--type aaaa`
        // drops the v4 one.
        let both = output(dns_cmd(
            dir.path(),
            "lookup",
            &server,
            &["dual.test", "--json"],
        ))
        .await;
        assert_eq!(
            json_of(&both)["addresses"],
            serde_json::json!(["1.2.3.4", "fd00::9"])
        );
        let v4_only = output(dns_cmd(
            dir.path(),
            "lookup",
            &server,
            &["dual.test", "--type", "a", "--json"],
        ))
        .await;
        assert_eq!(v4_only.status.code(), Some(0));
        assert_eq!(
            json_of(&v4_only)["addresses"],
            serde_json::json!(["1.2.3.4"]),
            "--type a must not print a v6 address"
        );
        let v6_only = output(dns_cmd(
            dir.path(),
            "lookup",
            &server,
            &["dual.test", "--type", "aaaa", "--json"],
        ))
        .await;
        assert_eq!(
            json_of(&v6_only)["addresses"],
            serde_json::json!(["fd00::9"])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dot_and_doh_upstreams_via_server_override() {
        use rurge_dns::message::{Question, Rcode, build_response};
        use rurge_net::testing::TestServer;
        let dir = workspace();
        std::fs::write(
            dir.path().join("t.conf"),
            CONF.replace(
                "ipv6 = false",
                "ipv6 = false
encrypted-dns-skip-cert-verification = true",
            ),
        )
        .unwrap();
        let dot = MockDns::spawn_tls().await;
        dot.set("s.test", &["10.0.0.5"], &[], 60);
        let out = output(dns_cmd(
            dir.path(),
            "lookup",
            &format!("tls://{}", dot.addr()),
            &["s.test", "--json"],
        ))
        .await;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(json_of(&out)["addresses"][0], "10.0.0.5");
        let doh = TestServer::spawn_tls().await;
        let q = Question {
            name: "s.test".to_string(),
            qtype: Qtype::A,
        };
        doh.set(
            "/dns-query",
            build_response(
                0,
                &q,
                Rcode::NoError,
                &[("10.0.0.6".parse().unwrap(), 60)],
                false,
            )
            .unwrap(),
        );
        doh.set_header("/dns-query", "content-type", "application/dns-message");
        let out = output(dns_cmd(
            dir.path(),
            "lookup",
            doh.url("/dns-query").as_str(),
            &["s.test", "--json"],
        ))
        .await;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v = json_of(&out);
        assert_eq!(v["addresses"][0], "10.0.0.6");
        assert_eq!(v["source"], format!("upstream({})", doh.url("/dns-query")));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dns_cache_lists_warmed_entries() {
        let mock = MockDns::spawn().await;
        mock.set("c.test", &["10.0.0.3"], &[], 60);
        mock.set_empty("nx.test");
        let dir = workspace();
        let server = mock.addr().to_string();
        let out = output(dns_cmd(
            dir.path(),
            "cache",
            &server,
            &["c.test", "nx.test", "--json"],
        ))
        .await;
        assert_eq!(out.status.code(), Some(0));
        let v = json_of(&out);
        let entries = v["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        let c = entries.iter().find(|e| e["name"] == "c.test").unwrap();
        assert_eq!(c["v4"][0], "10.0.0.3");
        assert_eq!(c["negative"], false);
        let nx = entries.iter().find(|e| e["name"] == "nx.test").unwrap();
        assert_eq!(nx["negative"], true);
        let text = output(dns_cmd(dir.path(), "cache", &server, &["c.test"])).await;
        let stdout = String::from_utf8_lossy(&text.stdout);
        assert!(
            stdout.contains("entries: 1") && stdout.contains("c.test"),
            "{stdout}"
        );
    }

    /// `--dns-cache-size` says how many names the cache holds: with room for
    /// two, the third name asked for pushes the one asked for first out.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_cache_holds_as_many_names_as_dns_cache_size_says() {
        let mock = MockDns::spawn().await;
        for name in ["a.test", "b.test", "c.test"] {
            mock.set(name, &["10.0.0.3"], &[], 60);
        }
        let dir = workspace();
        let server = mock.addr().to_string();
        let kept = |extra: &'static [&'static str]| {
            let (dir, server) = (dir.path().to_path_buf(), server.clone());
            async move {
                let mut args = vec!["a.test", "b.test", "c.test", "--json"];
                args.extend_from_slice(extra);
                let out = output(dns_cmd(&dir, "cache", &server, &args)).await;
                assert_eq!(out.status.code(), Some(0));
                let mut names: Vec<String> = json_of(&out)["entries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|e| e["name"].as_str().unwrap().to_string())
                    .collect();
                names.sort();
                names
            }
        };
        assert_eq!(kept(&["--dns-cache-size", "2"]).await, ["b.test", "c.test"]);
        assert_eq!(kept(&[]).await, ["a.test", "b.test", "c.test"]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn invalid_server_spec_exits_two() {
        let dir = workspace();
        let out = output(dns_cmd(dir.path(), "lookup", "nonsense", &["a.test"])).await;
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("invalid --server"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rule_match_resolves_through_the_profile_resolver() {
        let mock = MockDns::spawn().await;
        mock.set("ip-rule.test", &["10.1.2.3"], &[], 60);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("t.conf"),
            format!(
                "[General]\ndns-server = {}\nipv6 = false\n[Proxy]\nP = direct\n[Rule]\nIP-CIDR,10.0.0.0/8,P\nFINAL,DIRECT\n",
                mock.addr()
            ),
        )
        .unwrap();
        let mut cmd = rurge_command();
        cmd.arg("rule")
            .arg("match")
            .arg("-c")
            .arg(dir.path().join("t.conf"))
            .arg("--no-network")
            .arg("--data-dir")
            .arg(dir.path().join("data"))
            .arg("ip-rule.test")
            .arg("--json");
        let out = output(cmd).await;
        let v = json_of(&out);
        assert_eq!(v["policy"], "P");
        assert_eq!(v["resolved"]["v4"][0], "10.1.2.3");
        assert_eq!(mock.query_count("ip-rule.test", Qtype::A), 1);
    }
}

mod run {
    use super::rurge_command as rurge;
    use super::{rurge_command, rurge_process};
    use predicates::prelude::*;
    use rurge_net::testing::TestServer;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    mod control_password;
    mod diagnostics;
    /// The enhanced mode's start-up and recovery, end to end (M4a task 7):
    /// everything there is to see of it before it can be turned on.
    mod enhanced_mode;
    mod feature;
    /// `http-api-tls` end to end (M2c): the API over HTTPS, and what a start
    /// with no usable CA does.
    mod mitm;
    mod routing;
    mod script_cli;
    mod script_log;
    mod watch;

    struct Daemon {
        child: Child,
        http: u16,
        socks: u16,
        lines: mpsc::Receiver<String>,
    }

    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// A profile that rejects `ads.test` and sends the rest direct. `ads.test`
    /// is also given the loopback's address, so that a session which escapes
    /// the rule (the bug a test of the rule is there to catch) ends on the
    /// loopback and not in a question to the machine's DNS servers.
    fn write_conf(dir: &Path, general: &str) -> std::path::PathBuf {
        let conf = dir.join("t.conf");
        std::fs::write(
            &conf,
            format!(
                "[General]\n{general}\n[Proxy]\n[Rule]\nDOMAIN,ads.test,REJECT\nFINAL,DIRECT\n[Host]\nads.test = 127.0.0.1\n"
            ),
        )
        .unwrap();
        conf
    }

    /// What every start of `rurge run` in these tests has in common. P5: no
    /// test may reach the real system proxy, so the file backend is wired in
    /// here instead of being remembered at every call site. `network` is what
    /// goes between the profile and the data directory: whether the start
    /// goes to the network at all, and where it would fetch GeoIP databases.
    fn rurge_run_with(conf: &Path, data: &Path, network: &[&str]) -> Command {
        let mut cmd = rurge_process();
        cmd.arg("run")
            .arg("-c")
            .arg(conf)
            .args(network)
            .arg("--data-dir")
            .arg(data)
            .env(
                "RURGE_SYSTEM_PROXY_BACKEND",
                format!("file:{}", sysproxy_file(data).display()),
            )
            .env_remove("RURGE_SYSTEM_PROXY")
            .env_remove("RURGE_ENHANCED_MODE")
            .env_remove("RURGE_EMPTY_GROUP_REJECT")
            .env_remove("RURGE_LISTEN_HTTP")
            .env_remove("RURGE_LISTEN_SOCKS5")
            .env_remove("RURGE_WINTUN_DLL");
        cmd
    }

    /// Where on the server the two GeoIP databases of `rurge_run_online` are.
    const COUNTRY_DATABASE: &str = "/GeoLite2-Country.mmdb";
    const ASN_DATABASE: &str = "/GeoLite2-ASN.mmdb";

    /// The way a CLI test starts `rurge run` when it has nothing to do with
    /// the network.
    fn rurge_run(conf: &Path, data: &Path) -> Command {
        rurge_run_with(conf, data, &["--no-network"])
    }

    /// `rurge run` that may go to the network, and so downloads the sources
    /// of the profile. The two GeoIP databases it would fetch from the
    /// public internet are asked of `geo`, a server on the loopback that
    /// answers 404 to both.
    fn rurge_run_online(conf: &Path, data: &Path, geo: &TestServer) -> Command {
        let country = geo.url(COUNTRY_DATABASE).to_string();
        let asn = geo.url(ASN_DATABASE).to_string();
        let mut cmd = rurge_run_with(
            conf,
            data,
            &["--geoip-url", &country, "--geoip-asn-url", &asn],
        );
        cmd.env_remove("RURGE_NO_NETWORK");
        cmd
    }

    /// Spawns `rurge run` and waits for both `listening on` lines.
    fn spawn_daemon(conf: &Path, data: &Path) -> Daemon {
        spawn_daemon_with(conf, data, false, None)
    }

    /// `spawn_daemon` with `--watch`, so edits to `conf` are reloaded.
    fn spawn_daemon_watching(conf: &Path, data: &Path) -> Daemon {
        spawn_daemon_with(conf, data, true, None)
    }

    /// `spawn_daemon` with `--log-file <log>`.
    fn spawn_daemon_with_log(conf: &Path, data: &Path, log: &Path) -> Daemon {
        spawn_daemon_with(conf, data, false, Some(log))
    }

    fn spawn_daemon_with(conf: &Path, data: &Path, watch: bool, log_file: Option<&Path>) -> Daemon {
        spawn_daemon_full(conf, data, watch, log_file, &[])
    }

    fn spawn_daemon_full(
        conf: &Path,
        data: &Path,
        watch: bool,
        log_file: Option<&Path>,
        extra: &[&str],
    ) -> Daemon {
        let mut cmd = rurge_run(conf, data);
        if watch {
            cmd.arg("--watch");
        }
        if let Some(log) = log_file {
            cmd.arg("--log-file").arg(log);
        }
        cmd.args(extra);
        spawn_command(cmd)
    }

    /// Spawns a prepared `rurge_run` command and waits for both `listening
    /// on` lines.
    fn spawn_command(cmd: Command) -> Daemon {
        spawn_command_with(cmd, Stdio::inherit()).0
    }

    /// `spawn_command`, with the daemon's standard error read as well: the
    /// receiver has its lines.
    fn spawn_command_reading_stderr(cmd: Command) -> (Daemon, mpsc::Receiver<String>) {
        let (daemon, errors) = spawn_command_with(cmd, Stdio::piped());
        (daemon, errors.expect("standard error was piped"))
    }

    /// The lines `reader` yields, on a channel. A thread of its own reads
    /// them, so that a pipe nobody is reading from does not fill up and stop
    /// the daemon.
    fn forward_lines(reader: impl Read + Send + 'static) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        rx
    }

    /// What the daemon wrote to standard error, for the end of a panic message:
    /// all of it once the daemon has ended and closed it, what came in the
    /// first two seconds if it has not.
    fn standard_error_so_far(errors: Option<&mpsc::Receiver<String>>) -> String {
        let Some(errors) = errors else {
            return String::new();
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut text = String::new();
        while let Ok(line) =
            errors.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
        {
            text.push('\n');
            text.push_str(&line);
        }
        if text.is_empty() {
            return "\nit wrote nothing to standard error".to_string();
        }
        format!("\nwhat it wrote to standard error:{text}")
    }

    fn spawn_command_with(
        mut cmd: Command,
        stderr: Stdio,
    ) -> (Daemon, Option<mpsc::Receiver<String>>) {
        let mut child = cmd.stdout(Stdio::piped()).stderr(stderr).spawn().unwrap();
        let lines = forward_lines(child.stdout.take().unwrap());
        let errors = child.stderr.take().map(forward_lines);
        // Own the child before anything can panic, so no path leaks the process.
        let mut daemon = Daemon {
            child,
            http: 0,
            socks: 0,
            lines,
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while daemon.http == 0 || daemon.socks == 0 {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let line = match daemon.lines.recv_timeout(remaining) {
                Ok(line) => line,
                Err(e) => panic!(
                    "rurge run did not print its listening lines: {e:?}{}",
                    standard_error_so_far(errors.as_ref())
                ),
            };
            if let Some(rest) = line.strip_prefix("listening on http://") {
                daemon.http = rest
                    .rsplit(':')
                    .next()
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(0);
            } else if let Some(rest) = line.strip_prefix("listening on socks5://") {
                daemon.socks = rest
                    .rsplit(':')
                    .next()
                    .and_then(|p| p.parse().ok())
                    .unwrap_or(0);
            }
        }
        (daemon, errors)
    }

    fn http_get(port: u16, url: &str) -> String {
        http_get_with(port, url, "")
    }

    /// `http_get` with more header lines, each ending in `\r\n`.
    fn http_get_with(port: u16, url: &str, headers: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let host = url.trim_start_matches("http://").split('/').next().unwrap();
        // one write, as in `api_call`
        let request =
            format!("GET {url} HTTP/1.1\r\nHost: {host}\r\n{headers}Connection: close\r\n\r\n");
        s.write_all(request.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    /// The `Proxy-Authorization` line for `user:password` (RFC 7617).
    fn basic_credentials(user_and_password: &str) -> String {
        const DIGITS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut encoded = String::new();
        for chunk in user_and_password.as_bytes().chunks(3) {
            let bits = chunk.iter().enumerate().fold(0u32, |bits, (i, byte)| {
                bits | (u32::from(*byte) << (16 - 8 * i))
            });
            for i in 0..4 {
                encoded.push(if i <= chunk.len() {
                    DIGITS[((bits >> (18 - 6 * i)) & 63) as usize] as char
                } else {
                    '='
                });
            }
        }
        format!("Proxy-Authorization: Basic {encoded}\r\n")
    }

    /// Next stdout line starting with `prefix`, without the prefix.
    fn wait_for_line(daemon: &Daemon, prefix: &str) -> String {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let line = daemon
                .lines
                .recv_timeout(remaining)
                .unwrap_or_else(|_| panic!("rurge run never printed a `{prefix}` line"));
            if let Some(rest) = line.strip_prefix(prefix) {
                return rest.to_string();
            }
        }
    }

    fn api_port(daemon: &Daemon) -> u16 {
        wait_for_line(daemon, "api on http://")
            .rsplit(':')
            .next()
            .and_then(|p| p.parse().ok())
            .expect("api port")
    }

    /// Minimal HTTP/1.1 call against the API: (status, body). The answer may
    /// take five seconds.
    fn api_call(
        port: u16,
        method: &str,
        path: &str,
        key: &str,
        body: Option<&str>,
    ) -> (u16, String) {
        api_call_within(port, method, path, key, body, Duration::from_secs(5))
    }

    /// `api_call` for a call whose answer may take `wait` to come, such as the
    /// update of a resource, which is as long as a download.
    ///
    /// The request leaves in one write, which is the simplest form of it. The
    /// API answers a request whose body comes after its head as well:
    /// `api_call_with_a_late_body` sends one.
    fn api_call_within(
        port: u16,
        method: &str,
        path: &str,
        key: &str,
        body: Option<&str>,
        wait: Duration,
    ) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(wait)).unwrap();
        let body = body.unwrap_or("");
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Key: {key}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(request.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        let status = out
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body = out
            .split_once("\r\n\r\n")
            .map(|(_, b)| b.to_string())
            .unwrap_or_default();
        (status, body)
    }

    fn wait_for_exit(daemon: &mut Daemon, secs: u64) -> Option<i32> {
        let deadline = std::time::Instant::now() + Duration::from_secs(secs);
        loop {
            if let Ok(Some(status)) = daemon.child.try_wait() {
                return status.code();
            }
            if std::time::Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// What a daemon that has exited printed and nobody has taken yet, to the
    /// end of its output: the lines that were on their way when it exited are
    /// among them.
    fn printed_to_the_end(daemon: &Daemon) -> Vec<String> {
        let mut lines = Vec::new();
        loop {
            match daemon.lines.recv_timeout(Duration::from_secs(5)) {
                Ok(line) => lines.push(line),
                Err(mpsc::RecvTimeoutError::Disconnected) => return lines,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("the output of the daemon did not end within 5 s: {lines:?}")
                }
            }
        }
    }

    /// Where the test backend keeps the "system proxy" of a daemon.
    fn sysproxy_file(data: &Path) -> std::path::PathBuf {
        data.join("sysproxy.json")
    }

    fn read_json(path: &Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// Makes `file`, which a daemon is given as its network
    /// (`file:<path>`), say `network`. It is made beside the one the daemon
    /// looks at and put in its place: the daemon never finds half of one,
    /// which is a network that is not known.
    fn put_network(file: &Path, network: &serde_json::Value) {
        let beside = file.with_extension("new");
        std::fs::write(&beside, network.to_string()).unwrap();
        // a rename onto a file somebody has open is refused now and then
        let mut tries = 0;
        while let Err(e) = std::fs::rename(&beside, file) {
            tries += 1;
            assert!(tries < 100, "cannot put the network in place: {e}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Polls until `check` passes or 10 s elapse.
    fn wait_until(what: &str, mut check: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !check() {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {what}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// A daemon that ends before it says where it listens fails the test that
    /// started it with what the daemon wrote to standard error, not with a
    /// bare `Disconnected`.
    #[test]
    #[should_panic(expected = "error: cannot read")]
    fn a_daemon_that_cannot_start_fails_its_test_with_its_own_words() {
        let dir = tempfile::tempdir().unwrap();
        let [_, (unreadable, _)] = profiles_that_do_not_load(dir.path());
        spawn_command_reading_stderr(rurge_run(&unreadable, &dir.path().join("data")));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_proxies_http_and_rejects_by_rule() {
        let target = TestServer::spawn().await;
        target.set("/hello", "hi from target");
        let port = target.url("/").port().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(
            dir.path(),
            "http-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = warning",
        );
        let daemon = tokio::task::spawn_blocking({
            let conf = conf.clone();
            let data = dir.path().join("data");
            move || spawn_daemon(&conf, &data)
        })
        .await
        .unwrap();
        let http_port = daemon.http;
        assert!(daemon.socks > 0);
        let ok = tokio::task::spawn_blocking(move || {
            http_get(http_port, &format!("http://127.0.0.1:{port}/hello"))
        })
        .await
        .unwrap();
        assert!(
            ok.starts_with("HTTP/1.1 200") && ok.ends_with("hi from target"),
            "{ok}"
        );
        let rejected = tokio::task::spawn_blocking(move || http_get(http_port, "http://ads.test/"))
            .await
            .unwrap();
        assert!(
            rejected.is_empty(),
            "REJECT closes the connection: {rejected}"
        );
        assert_eq!(target.requests().len(), 1);
        // The daemon prints this line after it has written `state.json`, which
        // is after the listeners answer: it may still be on its way here.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut read = Vec::new();
        let summary = loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            match daemon.lines.recv_timeout(remaining) {
                Ok(line) if line.contains("running:") => break line,
                Ok(line) => read.push(line),
                Err(e) => panic!("no `running:` line within 10 s ({e:?}); read: {read:?}"),
            }
        };
        assert!(summary.contains("outbound mode rule"), "{summary:?}");
    }

    /// A group without members goes DIRECT, as in Surge; the switch, and its
    /// environment variable, make it reject instead (M3-D3).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_empty_group_goes_direct_unless_told_to_reject() {
        let target = TestServer::spawn().await;
        target.set("/hello", "hi from target");
        let url = format!("http://127.0.0.1:{}/hello", target.url("/").port().unwrap());
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("t.conf");
        std::fs::write(
            &conf,
            "[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = warning\n\
[Proxy Group]\nSub = select, policy-path=missing.txt\n[Rule]\nFINAL,Sub\n",
        )
        .unwrap();
        for (case, (switch, env, rejects)) in [
            (None, None, false),
            (Some("--empty-group-reject"), None, true),
            (None, Some("true"), true),
            (None, Some("1"), true),
            (None, Some("0"), false),
            (None, Some("off"), false),
        ]
        .into_iter()
        .enumerate()
        {
            let (conf, url) = (conf.clone(), url.clone());
            let data = dir.path().join(format!("data-{case}"));
            let answer = tokio::task::spawn_blocking(move || {
                let mut cmd = rurge_run(&conf, &data);
                cmd.args(switch);
                if let Some(value) = env {
                    cmd.env("RURGE_EMPTY_GROUP_REJECT", value);
                }
                let daemon = spawn_command(cmd);
                http_get(daemon.http, &url)
            })
            .await
            .unwrap();
            if rejects {
                assert!(answer.is_empty(), "REJECT closes the connection: {answer}");
            } else {
                assert!(
                    answer.starts_with("HTTP/1.1 200") && answer.ends_with("hi from target"),
                    "{answer}"
                );
            }
        }
        assert_eq!(target.requests().len(), 3);
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_shuts_down_gracefully_on_sigint() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(
            dir.path(),
            "http-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = warning",
        );
        let daemon = tokio::task::spawn_blocking({
            let conf = conf.clone();
            let data = dir.path().join("data");
            move || {
                let daemon = spawn_daemon(&conf, &data);
                // the handlers for the signals are in place once this line is printed
                wait_for_line(&daemon, "rurge ");
                daemon
            }
        })
        .await
        .unwrap();
        let pid = daemon.child.id().to_string();
        let sent = std::process::Command::new("kill")
            .args(["-INT", &pid])
            .status()
            .unwrap();
        assert!(sent.success(), "kill -INT");
        // exit 0 within 10 s, and the shutdown line was printed
        let finished = tokio::task::spawn_blocking(move || {
            let mut daemon = daemon;
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                if let Ok(Some(status)) = daemon.child.try_wait() {
                    // the lines that were still on their way when it exited too
                    let lines = printed_to_the_end(&daemon);
                    return Some((status, lines));
                }
                if std::time::Instant::now() > deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
        .await
        .unwrap();
        let (status, lines) = finished.expect("daemon exited within 10 s of SIGINT");
        assert!(status.success(), "exit code 0: {status:?}");
        assert!(
            lines.iter().any(|l| l.contains("shutting down")),
            "{lines:?}"
        );
    }

    /// Both profiles listen on `127.0.0.1:0`, so the listen addresses do not
    /// change and the ports read at startup stay valid across the reload.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn watch_reloads_rules_on_change() {
        let target = TestServer::spawn().await;
        target.set("/hello", "reloaded");
        let tport = target.url("/").port().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("t.conf");
        std::fs::write(
            &conf,
            "[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = warning\n[Rule]\nIP-CIDR,127.0.0.0/8,REJECT\nFINAL,DIRECT\n",
        )
        .unwrap();
        let daemon = tokio::task::spawn_blocking({
            let conf = conf.clone();
            let data = dir.path().join("data");
            move || spawn_daemon_watching(&conf, &data)
        })
        .await
        .unwrap();
        // `rurge run` arms the watch after it says where it listens and
        // before it says it is running: a profile written in between is a
        // change that nothing ever sees.
        wait_for_line(&daemon, "rurge ");
        let http = daemon.http;
        let before = tokio::task::spawn_blocking(move || {
            http_get(http, &format!("http://127.0.0.1:{tport}/hello"))
        })
        .await
        .unwrap();
        assert!(
            !before.contains("reloaded"),
            "rejected before reload: {before}"
        );
        // allow everything; same listen addresses, so no rebind and the same port
        std::fs::write(
            &conf,
            "[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = warning\n[Rule]\nFINAL,DIRECT\n",
        )
        .unwrap();
        // What is waited for is the reload, after a quiet half second and a
        // load of the profile; a slow machine takes as long as it takes.
        let ok = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            loop {
                if http_get(http, &format!("http://127.0.0.1:{tport}/hello")).contains("reloaded") {
                    return true;
                }
                if std::time::Instant::now() > deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        })
        .await
        .unwrap();
        drop(daemon);
        assert!(ok, "reload did not take effect");
    }

    /// A local module is a file beside the profile, and editing it is worth a
    /// reload: the watch covers the profile's own directory, and the reload
    /// lists that directory again (`phase 5 M1 design 15`, the phase 5 / M1a
    /// plan's P8 ⑥).
    ///
    /// Both versions listen on `127.0.0.1:0`, so the listen addresses do not
    /// change and the ports read at startup stay valid across the reload.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn watch_reloads_when_a_local_module_changes() {
        let target = TestServer::spawn().await;
        target.set("/hello", "reloaded");
        let tport = target.url("/").port().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("t.conf");
        std::fs::write(
            &conf,
            "[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = warning\n[Rule]\nFINAL,DIRECT\n",
        )
        .unwrap();
        let module = dir.path().join("m.sgmodule");
        std::fs::write(&module, "#!name=m\n[Rule]\nIP-CIDR,127.0.0.0/8,REJECT\n").unwrap();
        let data = dir.path().join("data");
        super::modules_on(&data, &["m"]);
        let daemon = tokio::task::spawn_blocking({
            let conf = conf.clone();
            let data = data.clone();
            move || spawn_daemon_watching(&conf, &data)
        })
        .await
        .unwrap();
        // `rurge run` arms the watch after it says where it listens and
        // before it says it is running: a module written in between is a
        // change that nothing ever sees.
        wait_for_line(&daemon, "rurge ");
        let http = daemon.http;
        let before = tokio::task::spawn_blocking(move || {
            http_get(http, &format!("http://127.0.0.1:{tport}/hello"))
        })
        .await
        .unwrap();
        assert!(
            !before.contains("reloaded"),
            "rejected before reload: {before}"
        );
        // the module rejects nothing that reaches this server
        std::fs::write(&module, "#!name=m\n[Rule]\nDOMAIN,never.test,REJECT\n").unwrap();
        let ok = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            loop {
                if http_get(http, &format!("http://127.0.0.1:{tport}/hello")).contains("reloaded") {
                    return true;
                }
                if std::time::Instant::now() > deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        })
        .await
        .unwrap();
        drop(daemon);
        assert!(ok, "reload did not take effect");
    }

    /// A local module put beside the profile while rurge runs is picked up
    /// too: the watch is on the directory of the profile, not on a list of
    /// files, and the reload lists that directory again (`phase 5 M1 design
    /// 15`, corrected by item 21 of its section 22).
    ///
    /// Both versions listen on `127.0.0.1:0`, so the listen addresses do not
    /// change and the ports read at startup stay valid across the reload.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn watch_reloads_when_a_local_module_is_added() {
        let target = TestServer::spawn().await;
        target.set("/hello", "reloaded");
        let tport = target.url("/").port().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("t.conf");
        std::fs::write(
            &conf,
            "[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = warning\n[Rule]\nIP-CIDR,127.0.0.0/8,REJECT\nFINAL,DIRECT\n",
        )
        .unwrap();
        let data = dir.path().join("data");
        // the module is turned on before it is there: the state holds only
        // its name
        super::modules_on(&data, &["m"]);
        let daemon = tokio::task::spawn_blocking({
            let conf = conf.clone();
            let data = data.clone();
            move || spawn_daemon_watching(&conf, &data)
        })
        .await
        .unwrap();
        // `rurge run` arms the watch after it says where it listens and
        // before it says it is running: a module written in between is a
        // change that nothing ever sees.
        wait_for_line(&daemon, "rurge ");
        let http = daemon.http;
        let before = tokio::task::spawn_blocking(move || {
            http_get(http, &format!("http://127.0.0.1:{tport}/hello"))
        })
        .await
        .unwrap();
        assert!(
            !before.contains("reloaded"),
            "rejected before the module is there: {before}"
        );
        // A module's lines go before the profile's in `[Rule]`: this one lets
        // through what the profile rejects.
        std::fs::write(
            dir.path().join("m.sgmodule"),
            "#!name=m\n[Rule]\nIP-CIDR,127.0.0.0/8,DIRECT\n",
        )
        .unwrap();
        let ok = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            loop {
                if http_get(http, &format!("http://127.0.0.1:{tport}/hello")).contains("reloaded") {
                    return true;
                }
                if std::time::Instant::now() > deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        })
        .await
        .unwrap();
        drop(daemon);
        assert!(ok, "the module put beside the profile was not picked up");
    }

    /// SIGHUP makes the daemon load its profile again: with no `--watch` and
    /// no call to the API, a rule added to the file shows among the rules the
    /// daemon serves.
    #[cfg(unix)]
    #[test]
    fn sighup_reloads_the_profile() {
        use nix::sys::signal::{Signal, kill};
        use nix::unistd::Pid;

        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let daemon = spawn_daemon(&conf, &dir.path().join("data"));
        let port = api_port(&daemon);
        // The summary line comes after the daemon has taken SIGHUP over; one
        // that arrived earlier would end the process.
        wait_for_line(&daemon, "rurge ");
        let rules = || api_call(port, "GET", "/v1/rules", "k", None).1;
        assert!(!rules().contains("DOMAIN,added.test,REJECT"));
        std::fs::write(
            &conf,
            format!(
                "[General]\n{API_GENERAL}\n[Proxy]\n[Rule]\nDOMAIN,ads.test,REJECT\nDOMAIN,added.test,REJECT\nFINAL,DIRECT\n"
            ),
        )
        .unwrap();
        let pid = Pid::from_raw(i32::try_from(daemon.child.id()).expect("a process id"));
        kill(pid, Signal::SIGHUP).expect("SIGHUP reaches the daemon");
        wait_until(
            "the rule added to the profile among the rules served",
            || rules().contains("DOMAIN,added.test,REJECT"),
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn log_file_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(
            dir.path(),
            "http-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = notify",
        );
        let logdir = dir.path().join("logs");
        std::fs::create_dir_all(&logdir).unwrap();
        let log = logdir.join("rurge.log");
        let daemon = tokio::task::spawn_blocking({
            let conf = conf.clone();
            let data = dir.path().join("data");
            let log = log.clone();
            move || spawn_daemon_with_log(&conf, &data, &log)
        })
        .await
        .unwrap();
        // Poll the rotated file for the one INFO line the daemon writes at
        // startup: `loglevel = notify` maps to INFO, and the per-listener
        // "listening" records are DEBUG, so this is what proves the file layer
        // is wired up rather than merely created.
        // Windows note: `DirEntry::metadata()` reuses the `FindNextFileW`
        // snapshot taken when the directory was enumerated, so its cached size
        // never grows while `rurge run` still holds the file open for writing;
        // reading by path does see the live content.
        let ok = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                if let Ok(rd) = std::fs::read_dir(&logdir)
                    && rd.filter_map(|e| e.ok()).any(|e| {
                        e.file_name().to_string_lossy().starts_with("rurge.log")
                            && std::fs::read_to_string(e.path())
                                .map(|t| t.contains("rurge running"))
                                .unwrap_or(false)
                    })
                {
                    return true;
                }
                if std::time::Instant::now() > deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        })
        .await
        .unwrap();
        drop(daemon);
        assert!(ok, "no rurge.log* file carried the startup INFO line");
    }

    /// What `cmd` (a prepared `rurge run`) wrote to its standard output up to
    /// its summary line: the lines its log writes before that, and the lines it
    /// prints. The daemon is killed on the way out.
    fn output_until_it_is_running(mut cmd: Command) -> Vec<String> {
        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let lines = forward_lines(child.stdout.take().unwrap());
        let daemon = Daemon {
            child,
            http: 0,
            socks: 0,
            lines,
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut seen = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let line = daemon.lines.recv_timeout(remaining).unwrap_or_else(|e| {
                panic!("rurge run never said it was running: {e:?}\n{seen:#?}")
            });
            let summary = line.starts_with("rurge ") && line.contains(" running:");
            seen.push(line);
            if summary {
                return seen;
            }
        }
    }

    /// `loglevel` decides which of the daemon's own lines are written, and
    /// `--log-level` decides over it: at `warning` neither the INFO line the
    /// daemon writes when it is running nor the DEBUG lines of its listeners
    /// are there, at `notify` the first is, at `info` and `verbose` both are.
    #[test]
    fn loglevel_decides_which_lines_of_its_own_the_daemon_writes() {
        let dir = tempfile::tempdir().unwrap();
        // (the profile's `loglevel`, what the command line adds, whether the
        // INFO line is written, whether the DEBUG lines are)
        let cases: [(&str, &[&str], bool, bool); 6] = [
            ("warning", &[], false, false),
            ("notify", &[], true, false),
            ("info", &[], true, true),
            ("verbose", &[], true, true),
            ("notify", &["--log-level", "warning"], false, false),
            ("warning", &["--log-level", "info"], true, true),
        ];
        for (i, (loglevel, extra, info, debug)) in cases.into_iter().enumerate() {
            let case = dir.path().join(format!("case{i}"));
            std::fs::create_dir_all(&case).unwrap();
            let conf = write_conf(
                &case,
                &format!(
                    "http-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = {loglevel}"
                ),
            );
            let mut cmd = rurge_run(&conf, &case.join("data"));
            cmd.env_remove("RURGE_LOG_LEVEL").args(extra);
            let said = output_until_it_is_running(cmd);
            let wrote = |level: &str, what: &str| {
                said.iter()
                    .any(|line| line.contains(level) && line.contains(what))
            };
            assert_eq!(
                wrote(" INFO ", "rurge running"),
                info,
                "{loglevel} {extra:?}: {said:#?}"
            );
            assert_eq!(
                wrote(" DEBUG ", "listening"),
                debug,
                "{loglevel} {extra:?}: {said:#?}"
            );
        }
    }

    /// The API is served where the profile configures it and nowhere else: the
    /// daemon of a profile without `http-api` starts none, and does not say
    /// `api on …` as the one of a profile with it does.
    #[test]
    fn the_api_is_served_only_where_the_profile_configures_it() {
        let dir = tempfile::tempdir().unwrap();
        let without = "http-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = warning";
        for (i, (general, served)) in [(without, false), (API_GENERAL, true)]
            .into_iter()
            .enumerate()
        {
            let case = dir.path().join(format!("case{i}"));
            std::fs::create_dir_all(&case).unwrap();
            let conf = write_conf(&case, general);
            let said = output_until_it_is_running(rurge_run(&conf, &case.join("data")));
            let api = said.iter().find(|line| line.starts_with("api on "));
            assert_eq!(api.is_some(), served, "{said:#?}");
            if let Some(line) = api {
                assert!(line.starts_with("api on http://127.0.0.1:"), "{line}");
            }
        }
    }

    /// The log file is rolled daily and seven files are kept: the file the
    /// daemon writes is named for the day (`rurge.log.2026-10-13`), and the
    /// files that were there already go, oldest first, until with the new one
    /// seven are left.
    #[test]
    fn the_log_file_is_rolled_daily_and_seven_files_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(
            dir.path(),
            "http-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = notify",
        );
        let logs = dir.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        // nine files of earlier days, made in the order of their days
        for day in 1..=9 {
            std::fs::write(logs.join(format!("rurge.log.2020-01-0{day}")), "a day\n").unwrap();
        }
        let mut cmd = rurge_run(&conf, &dir.path().join("data"));
        cmd.arg("--log-file").arg(logs.join("rurge.log"));
        let daemon = spawn_command(cmd);
        let names = || -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&logs)
                .unwrap()
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with("rurge.log"))
                .collect();
            names.sort();
            names
        };
        wait_until("the startup line in the file of the day", || {
            names()
                .iter()
                .filter(|name| !name.starts_with("rurge.log.2020-"))
                .any(|name| {
                    std::fs::read_to_string(logs.join(name))
                        .map(|text| text.contains("rurge running"))
                        .unwrap_or(false)
                })
        });
        let names = names();
        let today = names
            .iter()
            .find(|name| !name.starts_with("rurge.log.2020-"))
            .expect("the file of the day");
        let date = today.strip_prefix("rurge.log.").expect("a dated name");
        assert!(
            date.len() == 10
                && date.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }),
            "{today}"
        );
        // which of the old ones go is the appender's to say (it goes by when
        // the files were made); that seven are left is ours
        let old: Vec<String> = (1..=9)
            .map(|day| format!("rurge.log.2020-01-0{day}"))
            .collect();
        assert_eq!(names.len(), 7, "{names:?}");
        assert!(
            names
                .iter()
                .filter(|name| *name != today)
                .all(|name| old.contains(name)),
            "{names:?}"
        );
        drop(daemon);
    }

    /// Everything the lines of `lines` come to once the sender is gone: the
    /// daemon has ended, and its pipe is read to the end.
    fn drained(lines: &mpsc::Receiver<String>) -> Vec<String> {
        let mut all = Vec::new();
        while let Ok(line) = lines.recv_timeout(Duration::from_secs(2)) {
            all.push(line);
        }
        all
    }

    /// No credential of the profile reaches what the daemon writes, at the
    /// most talkative level: its standard output, its standard error and its
    /// log file hold nothing of the password of `http-listen`, the key of
    /// `http-api` and the credentials of an upstream proxy, through a start,
    /// a request that is let in and one that is turned away, API calls with
    /// the right key and a wrong one, a reload and a stop.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn no_credential_of_the_profile_reaches_the_daemons_output_or_log_file() {
        use rurge_proto::testing::{FakeHttpProxy, HttpProxyScript};
        const MARKER: &str = "S3CR3T";
        let upstream = FakeHttpProxy::spawn(HttpProxyScript::default()).await;
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let conf = dir.path().join("t.conf");
        std::fs::write(
            &conf,
            format!(
                "[General]\nhttp-listen = {MARKER}-listen@127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nhttp-api = {MARKER}-key@127.0.0.1:0\nloglevel = verbose\n\
[Proxy]\nUp = http, 127.0.0.1, {}, {MARKER}-user, {MARKER}-pass\n[Rule]\nDOMAIN,via.test,Up\nFINAL,DIRECT\n[Host]\nvia.test = 127.0.0.1\n",
                upstream.addr().port()
            ),
        )
        .unwrap();
        let mut cmd = rurge_run(&conf, &dir.path().join("data"));
        cmd.arg("--log-file").arg(logs.join("rurge.log"));
        let (mut daemon, errors) =
            tokio::task::spawn_blocking(move || spawn_command_reading_stderr(cmd))
                .await
                .unwrap();
        let (http, api) = (daemon.http, api_port(&daemon));
        let (served, turned_away) = tokio::task::spawn_blocking(move || {
            let key = format!("{MARKER}-key");
            let url = "http://via.test/hello";
            let served = http_get_with(
                http,
                url,
                &basic_credentials(&format!("anyone:{MARKER}-listen")),
            );
            let turned_away = http_get_with(
                http,
                url,
                &basic_credentials(&format!("anyone:{MARKER}-wrong")),
            );
            let _ = api_call(api, "GET", "/v1/requests/recent", &key, None);
            let _ = api_call(
                api,
                "GET",
                "/v1/requests/recent",
                &format!("{MARKER}-wrongkey"),
                None,
            );
            let _ = api_call(api, "POST", "/v1/profiles/reload", &key, Some("{}"));
            let _ = api_call(api, "GET", "/v1/profiles/current", &key, None);
            let _ = api_call(api, "POST", "/v1/stop", &key, Some("{}"));
            (served, turned_away)
        })
        .await
        .unwrap();
        assert!(
            served.starts_with("HTTP/1.1 200") && served.ends_with("forwarded"),
            "{served}"
        );
        assert!(turned_away.starts_with("HTTP/1.1 407"), "{turned_away}");
        assert_eq!(wait_for_exit(&mut daemon, 10), Some(0));
        let mut written = drained(&daemon.lines);
        written.extend(drained(&errors));
        for entry in std::fs::read_dir(&logs).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            written.extend(text.lines().map(str::to_string));
        }
        // the level is the most talkative one, and the traffic is in it
        assert!(
            written
                .iter()
                .any(|line| line.contains("session completed")),
            "{written:#?}"
        );
        let leaked: Vec<&String> = written
            .iter()
            .filter(|line| line.contains(MARKER))
            .collect();
        assert!(leaked.is_empty(), "a credential was written: {leaked:#?}");
    }

    /// How many finished requests the log keeps is what `--request-log-size`
    /// or `RURGE_REQUEST_LOG_SIZE` says; without either it keeps more than the
    /// three of this test.
    #[test]
    fn the_request_log_holds_as_many_requests_as_request_log_size_says() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        for (i, how) in ["the option", "the variable", "neither"]
            .into_iter()
            .enumerate()
        {
            let mut cmd = rurge_run(&conf, &dir.path().join(format!("data{i}")));
            cmd.env_remove("RURGE_REQUEST_LOG_SIZE");
            let kept = match how {
                "the option" => {
                    cmd.args(["--request-log-size", "2"]);
                    2
                }
                "the variable" => {
                    cmd.env("RURGE_REQUEST_LOG_SIZE", "2");
                    2
                }
                _ => 3,
            };
            let daemon = spawn_command(cmd);
            let api = api_port(&daemon);
            for _ in 0..3 {
                let rejected = http_get(daemon.http, "http://ads.test/");
                assert!(rejected.is_empty(), "{how}: {rejected}");
            }
            let (status, body) = api_call(api, "GET", "/v1/requests/recent", "k", None);
            assert_eq!(status, 200, "{how}: {body}");
            let listed: serde_json::Value = serde_json::from_str(&body).unwrap();
            let ids: Vec<u64> = listed["requests"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["id"].as_u64().unwrap())
                .collect();
            assert_eq!(ids.len(), kept, "{how}: {body}");
            assert!(ids.windows(2).all(|w| w[0] > w[1]), "newest first: {ids:?}");
        }
    }

    /// `spawn_command`, for a daemon whose first lines matter: every line up to
    /// the one `api on http://` begins is handed back, with the port of that
    /// line. `spawn_command` cannot do this: it reads while it waits for the
    /// two `listening on` lines and drops what came before them, and the
    /// warning about a lowered body size is written before the API starts.
    /// The `Daemon` it hands back has no listener ports (`http` and `socks`
    /// are 0): the two `listening on` lines are among the lines handed back,
    /// and the tests that use it talk to the API only.
    fn lines_until_the_api(mut cmd: Command) -> (Daemon, Vec<String>, u16) {
        let mut child = cmd
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let lines = forward_lines(child.stdout.take().unwrap());
        // Owned before anything can panic, as in `spawn_command_with`.
        let daemon = Daemon {
            child,
            http: 0,
            socks: 0,
            lines,
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut read = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let line = match daemon.lines.recv_timeout(remaining) {
                Ok(line) => line,
                Err(e) => {
                    panic!("rurge run did not reach its API within 20 s: {e:?}; read: {read:?}")
                }
            };
            if let Some(rest) = line.strip_prefix("api on http://") {
                let port = rest
                    .rsplit(':')
                    .next()
                    .and_then(|p| p.parse().ok())
                    .expect("api port");
                return (daemon, read, port);
            }
            read.push(line);
        }
    }

    /// The limits the store keeps are what `--capture-size` and
    /// `--capture-body-size`, or the two variables of those names, say;
    /// without either they are the defaults.
    #[test]
    fn the_capture_limits_come_from_the_options_or_the_variables() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let given = serde_json::json!({ "total": 2097152, "body": 3072 });
        let defaults = serde_json::json!({ "total": 104857600, "body": 5242880 });
        for (i, how) in ["the options", "the variables", "neither"]
            .into_iter()
            .enumerate()
        {
            let mut cmd = rurge_run(&conf, &dir.path().join(format!("data{i}")));
            cmd.env_remove("RURGE_CAPTURE_SIZE");
            cmd.env_remove("RURGE_CAPTURE_BODY_SIZE");
            let expected = match how {
                "the options" => {
                    cmd.args(["--capture-size", "2m", "--capture-body-size", "3k"]);
                    given.clone()
                }
                "the variables" => {
                    cmd.env("RURGE_CAPTURE_SIZE", "2M");
                    cmd.env("RURGE_CAPTURE_BODY_SIZE", "3K");
                    given.clone()
                }
                _ => defaults.clone(),
            };
            let daemon = spawn_command(cmd);
            let api = api_port(&daemon);
            let (status, body) = api_call(api, "GET", "/v1/rurge/capture", "k", None);
            assert_eq!(status, 200, "{how}: {body}");
            let read: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(read["limits"], expected, "{how}: {body}");
        }
    }

    /// A body size over the total is lowered to it, and the start says so
    /// once, before the API is up; a body size nobody gave is lowered to the
    /// total without a word.
    #[test]
    fn a_body_size_over_the_capture_size_is_lowered_with_a_warning() {
        let warned = "the capture body size (2048 bytes) is larger than the capture size; lowered to 1024 bytes";
        let lowered = serde_json::json!({ "total": 1024, "body": 1024 });
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let mut cmd = rurge_run(&conf, &dir.path().join("data0"));
        cmd.env_remove("RURGE_CAPTURE_SIZE");
        cmd.env_remove("RURGE_CAPTURE_BODY_SIZE");
        cmd.args(["--capture-size", "1k", "--capture-body-size", "2k"]);
        let (daemon, before, api) = lines_until_the_api(cmd);
        let said: Vec<&String> = before.iter().filter(|line| line.contains(warned)).collect();
        assert_eq!(said.len(), 1, "before the API: {before:?}");
        let (status, body) = api_call(api, "GET", "/v1/rurge/capture", "k", None);
        assert_eq!(status, 200, "{body}");
        let read: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(read["limits"], lowered, "{body}");
        drop(daemon);
        let mut cmd = rurge_run(&conf, &dir.path().join("data1"));
        cmd.env_remove("RURGE_CAPTURE_SIZE");
        cmd.env_remove("RURGE_CAPTURE_BODY_SIZE");
        cmd.args(["--capture-size", "1k"]);
        let (_daemon, before, api) = lines_until_the_api(cmd);
        assert!(
            before
                .iter()
                .all(|line| !line.contains("capture body size")),
            "nothing to warn about: {before:?}"
        );
        let (status, body) = api_call(api, "GET", "/v1/rurge/capture", "k", None);
        assert_eq!(status, 200, "{body}");
        let read: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(read["limits"], lowered, "{body}");
    }

    /// A size the option cannot read is the usage error clap makes of it, and
    /// the text says which way it could not be read.
    #[test]
    fn bad_capture_sizes_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        for (option, written, why) in [
            (
                "--capture-size",
                "12x",
                "invalid size `12x`: expected a number of bytes, optionally followed by k, m or g",
            ),
            (
                "--capture-body-size",
                "17179869184g",
                "size `17179869184g` is too large",
            ),
        ] {
            let mut cmd = rurge_run(&conf, &data);
            cmd.env_remove("RURGE_CAPTURE_SIZE");
            cmd.env_remove("RURGE_CAPTURE_BODY_SIZE");
            let mut child = cmd
                .arg(option)
                .arg(written)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let status = loop {
                if let Ok(Some(status)) = child.try_wait() {
                    break status;
                }
                if std::time::Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("rurge run took `{written}` and went on running");
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            let mut stderr = String::new();
            child
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut stderr)
                .unwrap();
            assert_eq!(status.code(), Some(2), "{written}: {stderr}");
            assert!(stderr.contains(why), "{written}: {stderr}");
        }
    }

    /// The text an answer that came in `Transfer-Encoding: chunked` carries.
    /// The HAR document is a stream, so hyper frames it that way; `api_call`
    /// hands back what came after the head as it is.
    fn dechunked(body: &str) -> String {
        let mut out = String::new();
        let mut rest = body;
        while let Some((size, tail)) = rest.split_once("\r\n") {
            let size = match usize::from_str_radix(size.trim(), 16) {
                Ok(size) => size,
                Err(_) => break,
            };
            if size == 0 {
                break;
            }
            if tail.len() < size {
                out.push_str(tail);
                break;
            }
            out.push_str(&tail[..size]);
            rest = tail[size..].trim_start_matches("\r\n");
        }
        out
    }

    /// A capture switched on over the API takes in what goes through the HTTP
    /// listener, and the session it lands in is exported as HAR 1.2.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_capture_switched_on_over_the_api_is_exported_as_har() {
        let target = TestServer::spawn().await;
        target.set("/hello", "hi from target");
        let port = target.url("/").port().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        let (daemon, api) = tokio::task::spawn_blocking(move || {
            let mut cmd = rurge_run(&conf, &data);
            cmd.env_remove("RURGE_CAPTURE_SIZE");
            cmd.env_remove("RURGE_CAPTURE_BODY_SIZE");
            cmd.args(["--capture-size", "1m"]);
            let daemon = spawn_command(cmd);
            let api = api_port(&daemon);
            (daemon, api)
        })
        .await
        .unwrap();
        let switched = tokio::task::spawn_blocking(move || {
            api_call(
                api,
                "POST",
                "/v1/features/capture",
                "k",
                Some(r#"{"enabled":true}"#),
            )
        })
        .await
        .unwrap();
        assert_eq!(switched.0, 200, "{}", switched.1);
        let http_port = daemon.http;
        let asked = tokio::task::spawn_blocking(move || {
            http_get(http_port, &format!("http://127.0.0.1:{port}/hello"))
        })
        .await
        .unwrap();
        assert!(asked.starts_with("HTTP/1.1 200"), "{asked}");
        // The entry is stored when the request's HTTP part ends, which is
        // after the answer has been written to the client.
        let (status, har) = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                let (status, body) = api_call(api, "GET", "/v1/rurge/capture/sessions", "k", None);
                assert_eq!(status, 200, "{body}");
                let read: serde_json::Value = serde_json::from_str(&body).unwrap();
                let known = read
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|s| s["name"] == "default" && s["entries"].as_u64() == Some(1));
                if known {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "no `default` entry within 5 s: {body}"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            api_call(
                api,
                "GET",
                "/v1/rurge/capture/sessions/default/har",
                "k",
                None,
            )
        })
        .await
        .unwrap();
        assert_eq!(status, 200, "{har}");
        let har: serde_json::Value = serde_json::from_str(&dechunked(&har)).unwrap();
        assert_eq!(har["log"]["version"], "1.2", "{har}");
        let entries = har["log"]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{har}");
        let entry = &entries[0];
        assert!(
            entry["request"]["url"]
                .as_str()
                .unwrap()
                .ends_with("/hello"),
            "{har}"
        );
        assert_eq!(entry["response"]["status"], 200, "{har}");
        assert_eq!(
            entry["response"]["content"]["text"], "hi from target",
            "{har}"
        );
    }

    /// The data directory and the log file are named by the environment as
    /// well as by the command line: with nothing but `RURGE_DATA_DIR` and
    /// `RURGE_LOG_FILE` set, `state.json` is made in the one and the startup
    /// line is written to the other.
    #[test]
    fn the_data_directory_and_the_log_file_can_come_from_the_environment() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(
            dir.path(),
            "http-listen = 127.0.0.1:0
socks5-listen = 127.0.0.1:0
loglevel = notify",
        );
        let data = dir.path().join("data");
        let logs = dir.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let mut cmd = rurge_process();
        cmd.arg("run")
            .arg("-c")
            .arg(&conf)
            .env("RURGE_DATA_DIR", &data)
            .env("RURGE_LOG_FILE", logs.join("rurge.log"))
            .env("RURGE_NO_NETWORK", "true")
            .env(
                "RURGE_SYSTEM_PROXY_BACKEND",
                format!("file:{}", sysproxy_file(&data).display()),
            )
            .env_remove("RURGE_SYSTEM_PROXY")
            .env_remove("RURGE_EMPTY_GROUP_REJECT")
            .env_remove("RURGE_LISTEN_HTTP")
            .env_remove("RURGE_LISTEN_SOCKS5")
            .env_remove("RURGE_WINTUN_DLL");
        let daemon = spawn_command(cmd);
        wait_until(
            "state.json in the data directory the environment names",
            || data.join("state.json").exists(),
        );
        wait_until(
            "the startup line in the log file the environment names",
            || {
                std::fs::read_dir(&logs)
                    .into_iter()
                    .flatten()
                    .filter_map(|entry| entry.ok())
                    .any(|entry| {
                        entry.file_name().to_string_lossy().starts_with("rurge.log")
                            && std::fs::read_to_string(entry.path())
                                .map(|text| text.contains("rurge running"))
                                .unwrap_or(false)
                    })
            },
        );
        drop(daemon);
    }

    #[test]
    fn run_exits_2_on_a_broken_profile() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("t.conf"),
            "[General]\n[Proxy]\n[Rule]\nDOMAIN,a.test,DIRECT\n",
        )
        .unwrap(); // no FINAL
        let data = dir.path().join("data");
        let status = rurge_run(&dir.path().join("t.conf"), &data)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(2));
    }

    #[test]
    fn run_refuses_a_policy_that_cannot_be_built() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t.conf"), super::BROKEN_P12).unwrap();
        let output = rurge_run(&dir.path().join("t.conf"), &dir.path().join("data"))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(text.contains("E0022"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
    }

    /// A profile edited into one that does not load: the reload says no and
    /// why, on standard error and in its answer, and the rules the daemon
    /// serves are the ones it had; the profile repaired is taken at the next
    /// reload.
    #[test]
    fn a_reload_of_a_profile_with_errors_keeps_the_rules_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let (daemon, errors) =
            spawn_command_reading_stderr(rurge_run(&conf, &dir.path().join("data")));
        let port = api_port(&daemon);
        let rules = || api_call(port, "GET", "/v1/rules", "k", None).1;
        assert!(rules().contains("DOMAIN,ads.test,REJECT"));
        let good = std::fs::read_to_string(&conf).unwrap();
        let broken = good.replace("DOMAIN,ads.test,REJECT", "DOMAIN,new.test,NoSuchPolicy");
        assert_ne!(good, broken);
        std::fs::write(&conf, &broken).unwrap();
        let (status, body) = api_call(port, "POST", "/v1/profiles/reload", "k", Some("{}"));
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("\"ok\":false"), "{body}");
        assert!(!body.contains("\"errors\":0"), "{body}");
        wait_for_stderr_line(&errors, "reload failed, keeping current config:");
        wait_for_stderr_line(&errors, "error[E0007]");
        let served = rules();
        assert!(
            served.contains("DOMAIN,ads.test,REJECT") && !served.contains("new.test"),
            "{served}"
        );
        let repaired = good.replace("DOMAIN,ads.test,REJECT", "DOMAIN,new.test,REJECT");
        std::fs::write(&conf, repaired).unwrap();
        let (_, body) = api_call(port, "POST", "/v1/profiles/reload", "k", Some("{}"));
        assert!(body.contains("\"ok\":true"), "{body}");
        assert!(rules().contains("DOMAIN,new.test,REJECT"));
    }

    /// M1 design 6.4: a reload whose profile holds a policy that cannot be
    /// built keeps the running generation.
    #[test]
    fn a_reload_with_an_unbuildable_policy_keeps_the_current_config() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let daemon = spawn_daemon(&conf, &dir.path().join("data"));
        let port = api_port(&daemon);
        let good = std::fs::read_to_string(&conf).unwrap();
        let broken = good.replace(
            "[Proxy]\n",
            "[Proxy]\nUp = https, proxy.test, 443, client-cert=cert1\n[Keystore]\ncert1 = type=p12, base64=QUJD, password=hunter2\n",
        );
        assert_ne!(good, broken);
        std::fs::write(&conf, broken).unwrap();
        let (status, body) = api_call(port, "POST", "/v1/profiles/reload", "k", Some("{}"));
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("\"ok\":false"), "{body}");
        assert!(!body.contains("hunter2"), "{body}");
        // the daemon is still up and takes the repaired profile
        std::fs::write(&conf, good).unwrap();
        let (_, body) = api_call(port, "POST", "/v1/profiles/reload", "k", Some("{}"));
        assert!(body.contains("\"ok\":true"), "{body}");
    }

    /// The whole way: `rurge run` → HTTP listener → a real `http` policy in
    /// forward mode → a scripted loopback upstream.
    #[tokio::test]
    async fn run_routes_through_an_http_upstream() {
        use rurge_proto::testing::{FakeHttpProxy, HttpProxyScript};
        let upstream = FakeHttpProxy::spawn(HttpProxyScript::default()).await;
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("t.conf");
        std::fs::write(
            &conf,
            format!(
                "[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = warning\n\
[Proxy]\nUp = http, 127.0.0.1, {}\n[Rule]\nDOMAIN,via.test,Up\nFINAL,DIRECT\n[Host]\nvia.test = 127.0.0.1\n",
                upstream.addr().port()
            ),
        )
        .unwrap();
        let daemon = tokio::task::spawn_blocking({
            let (conf, data) = (conf.clone(), dir.path().join("data"));
            move || spawn_daemon(&conf, &data)
        })
        .await
        .unwrap();
        let port = daemon.http;
        let answer = tokio::task::spawn_blocking(move || http_get(port, "http://via.test/hello"))
            .await
            .unwrap();
        assert!(
            answer.starts_with("HTTP/1.1 200") && answer.ends_with("forwarded"),
            "{answer}"
        );
        assert_eq!(
            upstream.heads()[0].request_line,
            "GET http://via.test/hello HTTP/1.1"
        );
    }

    #[test]
    fn run_exits_1_when_the_port_is_taken() {
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(
            dir.path(),
            &format!("http-listen = 127.0.0.1:{port}\nsocks5-listen = 127.0.0.1:0"),
        );
        let data = dir.path().join("data");
        let output = rurge_run(&conf, &data)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("cannot bind listener"));
        drop(taken);
    }

    const API_GENERAL: &str = "http-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nhttp-api = k@127.0.0.1:0\nloglevel = warning";

    #[test]
    fn run_serves_the_api_and_persists_the_outbound_mode() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        // 1. fresh start: rule mode; change it through the API
        let d1 = spawn_daemon(&conf, &data);
        let port = api_port(&d1);
        let (status, body) = api_call(port, "GET", "/v1/outbound", "k", None);
        assert_eq!((status, body.as_str()), (200, r#"{"mode":"rule"}"#));
        assert_eq!(api_call(port, "GET", "/v1/outbound", "wrong", None).0, 401);
        assert_eq!(
            api_call(
                port,
                "POST",
                "/v1/outbound/global",
                "k",
                Some(r#"{"policy":"DIRECT"}"#)
            )
            .0,
            200
        );
        assert_eq!(
            api_call(
                port,
                "POST",
                "/v1/outbound",
                "k",
                Some(r#"{"mode":"direct"}"#)
            )
            .0,
            200
        );
        drop(d1);
        let state = std::fs::read_to_string(data.join("state.json")).unwrap();
        assert!(
            state.contains("\"outbound_mode\": \"direct\"")
                && state.contains("\"global_policy\": \"DIRECT\""),
            "{state}"
        );
        // 2. restart without flags: state.json wins over the default
        let d2 = spawn_daemon(&conf, &data);
        let port = api_port(&d2);
        assert_eq!(
            api_call(port, "GET", "/v1/outbound", "k", None).1,
            r#"{"mode":"direct"}"#
        );
        assert_eq!(
            api_call(port, "GET", "/v1/outbound/global", "k", None).1,
            r#"{"policy":"DIRECT"}"#
        );
        let summary = wait_for_line(&d2, "rurge ");
        assert!(summary.contains("outbound mode direct"), "{summary}");
        drop(d2);
        // 3. an explicit flag wins over state.json and is written back
        let d3 = spawn_daemon_full(&conf, &data, false, None, &["--outbound-mode", "rule"]);
        let port = api_port(&d3);
        assert_eq!(
            api_call(port, "GET", "/v1/outbound", "k", None).1,
            r#"{"mode":"rule"}"#
        );
        drop(d3);
        let state = std::fs::read_to_string(data.join("state.json")).unwrap();
        assert!(state.contains("\"outbound_mode\": \"rule\""), "{state}");
    }

    /// A start takes the `mitm` switch from `state.json` (phase 4 M2 design
    /// 11.2): a second-version file that turned it off leaves it off. The
    /// start does not write the file back; `a_start_with_the_recorded_profile_leaves_state_json_as_it_is`
    /// holds that.
    #[test]
    fn a_daemon_restores_the_mitm_switch_from_state_json() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(
            data.join("state.json"),
            r#"{"version":2,"features":{"mitm":false}}"#,
        )
        .unwrap();
        let mut daemon = spawn_daemon(&conf, &data);
        let port = api_port(&daemon);
        assert_eq!(
            api_call(port, "GET", "/v1/features/mitm", "k", None),
            (200, r#"{"enabled":false}"#.to_string())
        );
        assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
        assert_eq!(wait_for_exit(&mut daemon, 10), Some(0));
    }

    #[test]
    fn a_daemon_restores_the_rewrite_switch_from_state_json() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(
            data.join("state.json"),
            r#"{"version":2,"features":{"rewrite":false}}"#,
        )
        .unwrap();
        let mut daemon = spawn_daemon(&conf, &data);
        let port = api_port(&daemon);
        assert_eq!(
            api_call(port, "GET", "/v1/features/rewrite", "k", None),
            (200, r#"{"enabled":false}"#.to_string())
        );
        assert_eq!(
            api_call(
                port,
                "POST",
                "/v1/features/rewrite",
                "k",
                Some(r#"{"enabled":true}"#)
            ),
            (200, "{}".to_string())
        );
        assert_eq!(
            api_call(port, "GET", "/v1/features/rewrite", "k", None),
            (200, r#"{"enabled":true}"#.to_string())
        );
        assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
        assert_eq!(wait_for_exit(&mut daemon, 10), Some(0));
    }

    #[test]
    fn run_reloads_and_stops_via_the_api() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let mut daemon = spawn_daemon(&conf, &dir.path().join("data"));
        let port = api_port(&daemon);
        let (status, body) = api_call(port, "POST", "/v1/profiles/reload", "k", Some("{}"));
        assert_eq!(status, 200, "{body}");
        assert!(
            body.contains("\"ok\":true") && body.contains("\"listenersRebound\":false"),
            "{body}"
        );
        assert_eq!(
            api_call(
                port,
                "POST",
                "/v1/log/level",
                "k",
                Some(r#"{"level":"verbose"}"#)
            )
            .0,
            200
        );
        assert_eq!(
            api_call(port, "POST", "/v1/stop", "k", Some("{}")),
            (200, "{}".to_string())
        );
        // 3 s, not 10: `POST /v1/stop` cancels the API token and drains at
        // once, so a `stop` that fell back on the shutdown grace period would
        // take much longer — and would print the line asserted against below.
        assert_eq!(wait_for_exit(&mut daemon, 3), Some(0), "stop exits 0");
        // all of it, so that the absence below is of every line it printed
        let lines = printed_to_the_end(&daemon);
        assert!(
            !lines.iter().any(|l| l.contains("grace period elapsed")),
            "stop must not wait out the grace period: {lines:?}"
        );
    }

    /// A call whose body comes after the answer, as it does from a client that
    /// writes the head and the body apart (CPython's `http.client` does): the
    /// head at once, the body once the first byte of the answer is in this
    /// side's receive buffer, unread, and some time has passed. The status and
    /// the body of the answer; the connection must end with its end of stream.
    fn api_call_with_a_late_body(
        port: u16,
        method: &str,
        path: &str,
        key: &str,
        body: &str,
    ) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Key: {key}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes()).unwrap();
        let mut first = [0u8; 1];
        match s.peek(&mut first) {
            Ok(0) => panic!("{method} {path}: the connection ended before any answer"),
            Ok(_) => {}
            Err(e) => panic!("{method} {path}: no answer began to arrive within 5 s ({e})"),
        }
        // These 200 ms are not what makes the test right: whenever the body
        // comes, the answer must be whole and the connection must end with its
        // end of stream, and a daemon that reads the body away makes it so.
        // They are what lets a daemon that does not do that tear the
        // connection down first, so that this test fails on it.
        std::thread::sleep(Duration::from_millis(200));
        let wrote = s.write_all(body.as_bytes());
        let mut raw = Vec::new();
        let ended = s.read_to_end(&mut raw);
        let out = String::from_utf8_lossy(&raw).into_owned();
        let status = out
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let answer = out
            .split_once("\r\n\r\n")
            .map(|(_, b)| b.to_string())
            .unwrap_or_default();
        assert!(
            ended.is_ok(),
            "{} bytes were read, then {:?}; writing the body returned {wrote:?}",
            raw.len(),
            ended
        );
        (status, answer)
    }

    /// Reads one answer off a connection that stays open: the head, and then
    /// as many bytes of body as its `Content-Length` says.
    fn read_one_answer(s: &mut TcpStream) -> String {
        let mut raw = Vec::new();
        let mut chunk = [0u8; 512];
        loop {
            let n = s.read(&mut chunk).expect("an answer within the timeout");
            assert_ne!(n, 0, "the connection ended inside an answer: {raw:?}");
            raw.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&raw).into_owned();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                    .expect("an answer with a Content-Length");
                if body.len() >= length {
                    return text;
                }
            }
        }
    }

    /// A client that writes the head of `POST /v1/stop` and its body apart
    /// still gets the answer, and the daemon stops.
    #[test]
    fn run_stops_for_a_client_whose_body_comes_late() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let mut daemon = spawn_daemon(&conf, &dir.path().join("data"));
        let port = api_port(&daemon);
        let (status, body) = api_call_with_a_late_body(port, "POST", "/v1/stop", "k", "{}");
        assert_eq!((status, body.as_str()), (200, "{}"));
        assert_eq!(wait_for_exit(&mut daemon, 10), Some(0), "stop exits 0");
    }

    /// A client that has had its answer and keeps its connection open does not
    /// hold up a stop: the daemon closes the connection, waits a moment for the
    /// client to do the same, and goes. It goes because the API is done, not
    /// because the grace period of the shutdown ran out, which also ends in an
    /// exit with 0 and within these 10 s.
    #[test]
    fn run_stops_though_a_client_keeps_its_connection_open() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let mut daemon = spawn_daemon(&conf, &dir.path().join("data"));
        let port = api_port(&daemon);
        let mut idle = TcpStream::connect(("127.0.0.1", port)).unwrap();
        idle.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        idle.write_all(b"GET /v1/outbound HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Key: k\r\n\r\n")
            .unwrap();
        let answer = read_one_answer(&mut idle);
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
        assert_eq!(wait_for_exit(&mut daemon, 10), Some(0), "stop exits 0");
        let lines = printed_to_the_end(&daemon);
        assert!(
            !lines.iter().any(|l| l.contains("grace period elapsed")),
            "the stop waited out the grace period: {lines:?}"
        );
        drop(idle);
    }

    /// `rurge stop` finds the daemon through a profile that names its API,
    /// prints that the stop was requested, and the daemon stops.
    #[test]
    fn rurge_stop_stops_the_daemon_a_profile_names() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        let mut daemon = spawn_daemon(&conf, &data);
        let port = api_port(&daemon);
        // the profile the daemon runs asks for port 0, which no one can call:
        // this one names the port it got
        let pointing = dir.path().join("pointing.conf");
        std::fs::write(
            &pointing,
            format!("[General]\nhttp-api = k@127.0.0.1:{port}\n[Rule]\nFINAL,DIRECT\n"),
        )
        .unwrap();
        rurge()
            .args(["stop", "-c"])
            .arg(&pointing)
            .arg("--data-dir")
            .arg(&data)
            .assert()
            .success()
            .stdout("stop requested\n");
        assert_eq!(wait_for_exit(&mut daemon, 10), Some(0), "stop exits 0");
    }

    /// rurge does not rewrite the profile, nor a file the profile includes: a
    /// reload, a change of a group's selection (which `state.json` keeps) and
    /// a stop leave both as they were. They are written the way nothing would
    /// write them back (CRLF, comments, spaces around a value, no newline at
    /// the end), so a rewrite could not leave them as they are. Their
    /// modification times stay too: writing the bytes that are there is still
    /// a write to the user's file, which can fail halfway and which `--watch`
    /// takes for a change.
    #[test]
    fn run_leaves_the_profile_and_the_files_it_includes_as_they_are() {
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("t.conf");
        let included = dir.path().join("rules.dconf");
        let profile = [
            "# a profile as it was written",
            "[General]",
            "http-listen =  127.0.0.1:0",
            "socks5-listen = 127.0.0.1:0 ",
            "http-api = k@127.0.0.1:0",
            "loglevel = warning",
            "",
            "[Proxy Group]",
            "Pick = select, DIRECT, REJECT",
            "",
            "[Rule]",
            "#!include rules.dconf",
            "FINAL,Pick",
        ]
        .join("\r\n");
        let rules = [
            "[Rule]",
            "// kept as written",
            "DOMAIN,ads.test,REJECT  ",
            "",
            "DOMAIN-SUFFIX,tracker.test,REJECT",
        ]
        .join("\r\n");
        std::fs::write(&conf, &profile).unwrap();
        std::fs::write(&included, &rules).unwrap();
        let modified = |path: &Path| std::fs::metadata(path).unwrap().modified().unwrap();
        let (conf_modified, included_modified) = (modified(&conf), modified(&included));
        let as_written = |when: &str| {
            assert_eq!(
                std::fs::read_to_string(&conf).unwrap(),
                profile,
                "the profile was rewritten {when}"
            );
            assert_eq!(
                std::fs::read_to_string(&included).unwrap(),
                rules,
                "the included file was rewritten {when}"
            );
            assert_eq!(
                modified(&conf),
                conf_modified,
                "the profile was written to {when}"
            );
            assert_eq!(
                modified(&included),
                included_modified,
                "the included file was written to {when}"
            );
        };
        let data = dir.path().join("data");
        let mut daemon = spawn_daemon(&conf, &data);
        let port = api_port(&daemon);
        // what the daemon runs on has the included file in it
        let (_, served) = api_call(port, "GET", "/v1/rules", "k", None);
        assert!(
            served.contains("DOMAIN-SUFFIX,tracker.test,REJECT"),
            "{served}"
        );
        as_written("by the start");
        let (status, body) = api_call(port, "POST", "/v1/profiles/reload", "k", Some("{}"));
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("\"ok\":true"), "{body}");
        as_written("by the reload");
        let (status, body) = api_call(
            port,
            "POST",
            "/v1/policy_groups/select",
            "k",
            Some(r#"{"group_name":"Pick","policy":"REJECT"}"#),
        );
        assert_eq!(status, 200, "{body}");
        wait_until("state.json to hold the selection", || {
            std::fs::read_to_string(data.join("state.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .is_some_and(|state| state["group_selections"]["t.conf"]["Pick"] == "REJECT")
        });
        as_written("by the selection");
        assert_eq!(
            api_call(port, "POST", "/v1/stop", "k", Some("{}")).0,
            200,
            "stop"
        );
        assert_eq!(wait_for_exit(&mut daemon, 10), Some(0), "stop exits 0");
        as_written("by the stop");
    }

    /// `rurge run` starts an `external` policy's program on first use and
    /// stops it on the way out (phase 2 M4 design 7.3, 8.2). The program is
    /// a second rurge: a SOCKS5 proxy on the policy's `local-port`. The outer
    /// rurge is started with a setting of its own in the environment, which
    /// the program does not get: no variable of the `RURGE_` kind reaches an
    /// external program. So the network of the program, which the variable of
    /// the constructors would have named, is named on its command line, as a
    /// file that is not there until the test makes it. That the program reads
    /// that file and not the machine is seen in its log: it says `network
    /// changed` when the test makes the file.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_starts_an_external_program_and_stops_it_on_exit() {
        let target = TestServer::spawn().await;
        target.set("/hello", "hi from target");
        let port = target.url("/").port().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let inner_port = free_tcp_port();
        let inner = dir.path().join("inner.conf");
        std::fs::write(
            &inner,
            format!("[General]\nsocks5-listen = 127.0.0.1:{inner_port}\nloglevel = notify\n[Rule]\nFINAL,DIRECT\n"),
        )
        .unwrap();
        let inner_network = dir.path().join("inner-network.json");
        let quoted = |p: &Path| format!("\"{}\"", p.to_string_lossy().replace('\\', "\\\\"));
        let conf = dir.path().join("t.conf");
        std::fs::write(
            &conf,
            format!(
                "[General]\n{API_GENERAL}\n[Proxy]\n\
Inner = external, exec = {}, args = run, args = -c, args = {}, args = --no-network, args = --data-dir, args = {}, args = --network-backend, args = {}, local-port = {inner_port}\n\
[Rule]\nFINAL,Inner\n",
                quoted(Path::new(rurge_process().get_program())),
                quoted(&inner),
                quoted(&dir.path().join("inner-data")),
                quoted(Path::new(&format!("file:{}", inner_network.display()))),
            ),
        )
        .unwrap();
        let data = dir.path().join("data");
        let mut daemon = tokio::task::spawn_blocking({
            let (conf, data) = (conf.clone(), data.clone());
            move || {
                let mut cmd = rurge_run(&conf, &data);
                // The program is a second rurge: handed this setting of the
                // first, it would listen where the variable says and not on
                // the `local-port` its profile names.
                cmd.env("RURGE_LISTEN_SOCKS5", "127.0.0.1:0");
                spawn_command(cmd)
            }
        })
        .await
        .unwrap();
        let api = api_port(&daemon);
        let http_port = daemon.http;
        let ok = tokio::task::spawn_blocking(move || {
            http_get(http_port, &format!("http://127.0.0.1:{port}/hello"))
        })
        .await
        .unwrap();
        assert!(
            ok.starts_with("HTTP/1.1 200") && ok.ends_with("hi from target"),
            "{ok}"
        );
        let program_log = data.join("external").join("Inner.log");
        let log = std::fs::read_to_string(&program_log).unwrap();
        assert!(
            log.contains(&format!("listening on socks5://127.0.0.1:{inner_port}")),
            "{log}"
        );
        // the network of the program is the file its option names
        put_network(
            &inner_network,
            &serde_json::json!({ "primary": { "interface": "eth0", "kind": "wired" } }),
        );
        wait_until("the program to tell of its network", || {
            std::fs::read_to_string(&program_log).is_ok_and(|log| log.contains("network changed"))
        });
        assert_eq!(api_call(api, "POST", "/v1/stop", "k", Some("{}")).0, 200);
        assert_eq!(wait_for_exit(&mut daemon, 10), Some(0), "stop exits 0");
        // the program is gone with rurge: its port no longer answers
        wait_until("the inner rurge to end", || {
            TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], inner_port)),
                Duration::from_millis(500),
            )
            .is_err()
        });
    }

    #[test]
    fn run_exits_1_when_the_api_port_is_taken() {
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(
            dir.path(),
            &format!(
                "http-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nhttp-api = k@127.0.0.1:{port}\nloglevel = warning"
            ),
        );
        let mut daemon = spawn_daemon(&conf, &dir.path().join("data"));
        assert_eq!(wait_for_exit(&mut daemon, 10), Some(1));
    }

    #[test]
    fn control_commands_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let mut daemon = spawn_daemon(&conf, &dir.path().join("data"));
        let port = api_port(&daemon);
        let remote = format!("127.0.0.1:{port}");
        // status via flags
        let out = rurge()
            .args(["status", "--remote", &remote, "--key", "k"])
            .assert()
            .success();
        let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
        assert!(
            text.starts_with(&format!(
                "rurge at http://{remote}\nmode: rule (global policy: none)\n"
            )),
            "{text}"
        );
        assert!(
            text.contains("policies: 5   rules: 2   active requests: 0"),
            "{text}"
        );
        assert!(
            text.contains("traffic: in 0 B, out 0 B (in 0 B/s, out 0 B/s)"),
            "{text}"
        );
        // --json and the env var
        let out = rurge()
            .args(["status", "--remote", &remote, "--json"])
            .env("RURGE_API_KEY", "k")
            .assert()
            .success();
        let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        assert_eq!(v["outbound"]["mode"], "rule");
        assert_eq!(v["policies"]["policy-groups"], serde_json::json!([]));
        // wrong key → 2, missing --key → 2, not configured → 2
        rurge()
            .args(["status", "--remote", &remote, "--key", "nope"])
            .assert()
            .code(2)
            .stderr(predicate::str::contains("unauthorized"));
        rurge()
            .args(["reload", "--remote", &remote])
            .assert()
            .code(2)
            .stderr(predicate::str::contains("--key"));
        let plain_dir = dir.path().join("plain");
        std::fs::create_dir_all(&plain_dir).unwrap();
        let plain = write_conf(&plain_dir, "http-listen = 127.0.0.1:0");
        rurge()
            .args(["reload", "-c"])
            .arg(&plain)
            .arg("--data-dir")
            .arg(dir.path().join("data"))
            .assert()
            .code(2)
            .stderr(predicate::str::contains("http-api is not configured"));
        // resolution through a profile that names the live port
        let pointing = dir.path().join("pointing.conf");
        std::fs::write(
            &pointing,
            format!("[General]\nhttp-api = k@0.0.0.0:{port}\n[Rule]\nFINAL,DIRECT\n"),
        )
        .unwrap();
        rurge()
            .args(["reload", "-c"])
            .arg(&pointing)
            .arg("--data-dir")
            .arg(dir.path().join("data"))
            .assert()
            .success()
            .stdout(predicate::str::starts_with("reloaded: 0 error(s), "));
        // stop: the daemon exits 0
        rurge()
            .args(["stop", "--remote", &remote, "--key", "k"])
            .assert()
            .success()
            .stdout("stop requested\n");
        assert_eq!(wait_for_exit(&mut daemon, 10), Some(0));
        // gone → 1
        rurge()
            .args(["status", "--remote", &remote, "--key", "k"])
            .assert()
            .code(1)
            .stderr(predicate::str::contains("cannot reach rurge"));
    }

    const ORIGINAL_PROXY: &str = "the user's own proxy settings";

    #[test]
    fn run_system_proxy_is_applied_switched_and_restored() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let file = sysproxy_file(&data);
        std::fs::write(&file, ORIGINAL_PROXY).unwrap();
        let mut daemon = spawn_daemon_full(&conf, &data, false, None, &["--system-proxy"]);
        let port = api_port(&daemon);
        let enabled = wait_for_line(&daemon, "system proxy enabled: ");
        assert_eq!(
            enabled,
            format!(
                "http 127.0.0.1:{}, socks 127.0.0.1:{}",
                daemon.http, daemon.socks
            )
        );
        let applied = read_json(&file);
        assert_eq!(applied["http"], format!("127.0.0.1:{}", daemon.http));
        assert_eq!(applied["https"], applied["http"]);
        assert_eq!(applied["socks"], format!("127.0.0.1:{}", daemon.socks));
        let state = read_json(&data.join("state.json"));
        assert_eq!(state["system_proxy_backup"]["previous"], ORIGINAL_PROXY);
        assert_eq!(state["features"]["system_proxy"], true);
        assert_eq!(
            api_call(port, "GET", "/v1/features/system_proxy", "k", None).1,
            r#"{"enabled":true}"#
        );
        // off and on again through the API
        assert_eq!(
            api_call(
                port,
                "POST",
                "/v1/features/system_proxy",
                "k",
                Some(r#"{"enabled":false}"#)
            ),
            (200, "{}".to_string())
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
        assert!(read_json(&data.join("state.json"))["system_proxy_backup"].is_null());
        assert_eq!(
            api_call(port, "GET", "/v1/features/system_proxy", "k", None).1,
            r#"{"enabled":false}"#
        );
        assert_eq!(
            api_call(
                port,
                "POST",
                "/v1/features/system_proxy",
                "k",
                Some(r#"{"enabled":true}"#)
            )
            .0,
            200
        );
        assert_eq!(
            read_json(&file)["http"],
            format!("127.0.0.1:{}", daemon.http)
        );
        // a graceful stop puts the original back
        assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
        wait_for_line(&daemon, "system proxy restored");
        assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
        let state = read_json(&data.join("state.json"));
        assert!(state["system_proxy_backup"].is_null());
        assert_eq!(state["features"]["system_proxy"], false);
    }

    #[test]
    fn run_restores_the_system_proxy_a_crashed_run_left_behind() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let file = sysproxy_file(&data);
        std::fs::write(&file, ORIGINAL_PROXY).unwrap();
        let crashed = spawn_daemon_full(&conf, &data, false, None, &["--system-proxy"]);
        wait_for_line(&crashed, "system proxy enabled: ");
        drop(crashed); // `Daemon::drop` kills the process: no cleanup runs
        assert_ne!(
            std::fs::read_to_string(&file).unwrap(),
            ORIGINAL_PROXY,
            "still pointing at the dead daemon"
        );
        assert!(!read_json(&data.join("state.json"))["system_proxy_backup"].is_null());
        // the next start, without --system-proxy, cleans up
        let next = spawn_daemon(&conf, &data);
        wait_for_line(&next, "rurge ");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
        let state = read_json(&data.join("state.json"));
        assert!(state["system_proxy_backup"].is_null());
        assert_eq!(state["features"]["system_proxy"], false);
    }

    /// The port a crashed run held may well be why the restart cannot bind:
    /// recovery must not wait behind anything that can exit.
    #[test]
    fn run_restores_a_crashed_system_proxy_even_when_it_cannot_start() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let file = sysproxy_file(&data);
        std::fs::write(&file, ORIGINAL_PROXY).unwrap();
        let crashed = spawn_daemon_full(&conf, &data, false, None, &["--system-proxy"]);
        wait_for_line(&crashed, "system proxy enabled: ");
        drop(crashed); // `Daemon::drop` kills the process: no cleanup runs
        assert!(!read_json(&data.join("state.json"))["system_proxy_backup"].is_null());
        // the restart cannot get its listener: something else holds the port
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let conf = write_conf(
            dir.path(),
            &format!("http-listen = 127.0.0.1:{port}\nsocks5-listen = 127.0.0.1:0"),
        );
        let mut child = rurge_run(&conf, &data)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Ok(Some(status)) = child.try_wait() {
                break status;
            }
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("rurge run did not exit within 20 s of failing to bind");
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let mut stderr = String::new();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        assert_eq!(status.code(), Some(1));
        assert!(stderr.contains("cannot bind listener"), "{stderr}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            ORIGINAL_PROXY,
            "the crashed run's settings are undone even though this run cannot start"
        );
        assert!(read_json(&data.join("state.json"))["system_proxy_backup"].is_null());
        drop(taken);
    }

    /// The other side of recovery: a LIVE first instance is not a crashed one.
    /// Without the data-directory lock the second start restored the first
    /// one's backup and cleared it, so the first run went on reporting the
    /// system proxy as enabled while the operating system no longer pointed at
    /// it.
    #[test]
    fn run_refuses_a_second_instance_on_the_same_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let file = sysproxy_file(&data);
        std::fs::write(&file, ORIGINAL_PROXY).unwrap();
        let mut first = spawn_daemon_full(&conf, &data, false, None, &["--system-proxy"]);
        let port = api_port(&first);
        wait_for_line(&first, "system proxy enabled: ");
        let applied = std::fs::read_to_string(&file).unwrap();
        assert_ne!(applied, ORIGINAL_PROXY, "the first run owns the settings");
        // a second start on the same data directory, while the first one runs
        let mut second = rurge_run(&conf, &data)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Ok(Some(status)) = second.try_wait() {
                break status;
            }
            if std::time::Instant::now() > deadline {
                let _ = second.kill();
                let _ = second.wait();
                panic!("the second rurge run did not exit within 20 s");
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let mut stderr = String::new();
        second
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        assert_eq!(status.code(), Some(1));
        assert!(stderr.contains("another rurge instance"), "{stderr}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            applied,
            "the second instance left the first one's system proxy alone"
        );
        assert!(
            !read_json(&data.join("state.json"))["system_proxy_backup"].is_null(),
            "the first run's backup is still there to restore"
        );
        // the first instance still owns the settings and puts them back
        assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
        wait_for_line(&first, "system proxy restored");
        assert_eq!(wait_for_exit(&mut first, 5), Some(0));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
    }

    #[test]
    fn run_reapplies_the_system_proxy_after_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        let daemon = spawn_daemon_full(&conf, &data, false, None, &["--system-proxy"]);
        let port = api_port(&daemon);
        wait_for_line(&daemon, "system proxy enabled: ");
        let file = sysproxy_file(&data);
        assert_eq!(read_json(&file)["bypass"], serde_json::json!([]));
        write_conf(
            dir.path(),
            &format!("{API_GENERAL}\nskip-proxy = localhost, example.internal"),
        );
        let (status, body) = api_call(port, "POST", "/v1/profiles/reload", "k", Some("{}"));
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("\"ok\":true"), "{body}");
        // tolerant read: the daemon may be rewriting the file at this instant
        wait_until("the bypass list to follow the reload", || {
            std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .is_some_and(|v| {
                    v["bypass"] == serde_json::json!(["localhost", "example.internal"])
                })
        });
        assert_eq!(
            read_json(&file)["http"],
            format!("127.0.0.1:{}", daemon.http)
        );
    }

    #[test]
    fn run_exits_1_when_the_system_proxy_cannot_be_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        // The backend's parent directory does not exist: `snapshot` (nothing
        // to read yet) and the rollback `restore` (nothing to remove) both
        // succeed, but `apply` fails trying to create the file.
        let backend = dir.path().join("no-such-dir").join("sysproxy.json");
        let mut cmd = rurge_run(&conf, &data);
        // the guard's own backend path, replaced by one that cannot be written
        cmd.arg("--system-proxy")
            .env(
                "RURGE_SYSTEM_PROXY_BACKEND",
                format!("file:{}", backend.display()),
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Ok(Some(status)) = child.try_wait() {
                break status;
            }
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("rurge run did not exit within 20 s of a system-proxy apply failure");
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let mut stdout = String::new();
        let mut stderr = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut stdout)
            .unwrap();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        assert_eq!(status.code(), Some(1));
        assert!(
            stderr.contains("cannot enable the system proxy"),
            "{stderr}"
        );
        assert!(!stdout.contains("rurge "), "{stdout}");
        let state = read_json(&data.join("state.json"));
        assert!(state["system_proxy_backup"].is_null());
        assert_eq!(state["features"]["system_proxy"], false);
    }

    const RESTORED: &str = "warning: a previous run left the system proxy pointing at rurge; the saved settings were restored\n";

    /// The two ways `rurge run` gives up before it has a profile — the text
    /// has an error, the file cannot be read — each with what its exit says
    /// on standard error. Both exit 2.
    fn profiles_that_do_not_load(dir: &Path) -> [(std::path::PathBuf, &'static str); 2] {
        let broken = dir.join("broken.conf");
        std::fs::write(
            &broken,
            "[General]\n[Proxy]\n[Rule]\nDOMAIN,a.test,DIRECT\n",
        )
        .unwrap(); // no FINAL
        [
            (broken, "error[E0010]"),
            (dir.join("no-such.conf"), "error: cannot read"),
        ]
    }

    /// Runs a `rurge run` that is expected to give up at once: its exit code
    /// and standard error. A start that does not end in time says which start
    /// it was and what it had printed, and whether waiting for it failed.
    fn give_up(mut cmd: Command) -> (Option<i32>, String) {
        let start = describe_start(&cmd);
        let mut child = cmd
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut wait_error = None;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(e) => wait_error = Some(e),
            }
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                let mut printed = String::new();
                let read = child.stderr.take().unwrap().read_to_string(&mut printed);
                panic!(
                    "rurge run did not give up within 20 s\n  the start: {start}\n  what it wrote to standard error: {printed:?}{}{}",
                    read.err()
                        .map(|e| format!(" (reading it failed: {e})"))
                        .unwrap_or_default(),
                    wait_error
                        .map(|e| format!(
                            "\n  waiting for it failed at least once, the last time with: {e}"
                        ))
                        .unwrap_or_default(),
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let mut stderr = String::new();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        (status.code(), stderr)
    }

    /// A start as it was made: the environment it sets, the program and its
    /// arguments.
    fn describe_start(cmd: &Command) -> String {
        let environment: String = cmd
            .get_envs()
            .filter_map(|(name, value)| {
                value.map(|value| format!("{}={value:?} ", name.to_string_lossy()))
            })
            .collect();
        let arguments: String = cmd.get_args().map(|arg| format!(" {arg:?}")).collect();
        format!("{environment}{:?}{arguments}", cmd.get_program())
    }

    /// A data directory as a crashed `rurge run --system-proxy` leaves it: the
    /// "system proxy" points at the dead daemon and `state.json` holds what
    /// was there before.
    fn crashed_with_the_system_proxy_on(dir: &Path) -> std::path::PathBuf {
        let conf = write_conf(dir, API_GENERAL);
        let data = dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let file = sysproxy_file(&data);
        std::fs::write(&file, ORIGINAL_PROXY).unwrap();
        let crashed = spawn_daemon_full(&conf, &data, false, None, &["--system-proxy"]);
        wait_for_line(&crashed, "system proxy enabled: ");
        // once it is up: a start writes `state.json` once more on its way to
        // saying so, and a kill in the middle of that write leaves a
        // half-written `state.json.tmp` behind
        wait_for_line(&crashed, "rurge ");
        drop(crashed); // `Daemon::drop` kills the process: no cleanup runs
        assert_ne!(
            std::fs::read_to_string(&file).unwrap(),
            ORIGINAL_PROXY,
            "still pointing at the dead daemon"
        );
        assert!(!read_json(&data.join("state.json"))["system_proxy_backup"].is_null());
        data
    }

    fn assert_restored(data: &Path, stderr: &str) {
        assert_eq!(stderr.matches(RESTORED).count(), 1, "{stderr}");
        assert_eq!(
            std::fs::read_to_string(sysproxy_file(data)).unwrap(),
            ORIGINAL_PROXY
        );
        let state = read_json(&data.join("state.json"));
        assert!(state["system_proxy_backup"].is_null(), "{state}");
        assert_eq!(state["features"]["system_proxy"], false);
    }

    /// A crashed run left the operating system pointing at a dead port, and
    /// by the next start the profile is broken: the load error ends the start
    /// as it always did, but the saved settings go back first. Otherwise they
    /// would wait for a profile that loads, with the machine offline until
    /// then.
    #[test]
    fn run_restores_a_crashed_system_proxy_when_the_profile_has_errors() {
        let dir = tempfile::tempdir().unwrap();
        let data = crashed_with_the_system_proxy_on(dir.path());
        let [(broken, says), _] = profiles_that_do_not_load(dir.path());
        let (code, stderr) = give_up(rurge_run(&broken, &data));
        assert_eq!(code, Some(2), "{stderr}");
        assert!(stderr.contains(says), "{stderr}");
        assert_restored(&data, &stderr);
        // once: the backup is gone, so the next attempt has nothing to say
        let (code, stderr) = give_up(rurge_run(&broken, &data));
        assert_eq!(code, Some(2), "{stderr}");
        assert!(!stderr.contains("system proxy"), "{stderr}");
        assert_eq!(
            std::fs::read_to_string(sysproxy_file(&data)).unwrap(),
            ORIGINAL_PROXY
        );
    }

    #[test]
    fn run_restores_a_crashed_system_proxy_when_the_profile_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let data = crashed_with_the_system_proxy_on(dir.path());
        let [_, (missing, says)] = profiles_that_do_not_load(dir.path());
        let (code, stderr) = give_up(rurge_run(&missing, &data));
        assert_eq!(code, Some(2), "{stderr}");
        assert!(stderr.contains(says), "{stderr}");
        assert_restored(&data, &stderr);
    }

    /// A directory rurge keeps no state in gains nothing: not even the lock
    /// file a start would create.
    #[test]
    fn a_profile_that_does_not_load_adds_nothing_to_a_data_dir_without_state() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        for (profile, says) in profiles_that_do_not_load(dir.path()) {
            let (code, stderr) = give_up(rurge_run(&profile, &data));
            assert_eq!(code, Some(2), "{stderr}");
            assert!(stderr.contains(says), "{stderr}");
            assert!(!stderr.contains("system proxy"), "{stderr}");
            let left: Vec<_> = std::fs::read_dir(&data)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert!(left.is_empty(), "{left:?}");
        }
    }

    /// What `rurge run` prints of a profile that does not load is what
    /// `rurge check` prints: the hint is the line after its error.
    #[test]
    fn a_profile_that_does_not_load_is_printed_with_its_hint() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let [(broken, _), _] = profiles_that_do_not_load(dir.path());
        let (code, stderr) = give_up(rurge_run(&broken, &data));
        assert_eq!(code, Some(2), "{stderr}");
        assert!(
            stderr.contains(
                "error[E0010]: the [Rule] section must end with an enabled FINAL rule\n  hint: add `FINAL,DIRECT` as the last rule\n"
            ),
            "{stderr}"
        );
    }

    #[test]
    fn a_profile_that_does_not_load_does_not_create_the_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        for (profile, says) in profiles_that_do_not_load(dir.path()) {
            let (code, stderr) = give_up(rurge_run(&profile, &data));
            assert_eq!(code, Some(2), "{stderr}");
            assert!(stderr.contains(says), "{stderr}");
            assert!(!stderr.contains("system proxy"), "{stderr}");
            assert!(!data.exists());
        }
    }

    /// A backup under the lock of a live instance is that instance's own:
    /// giving up on a profile beside it restores nothing and says nothing.
    #[test]
    fn a_profile_that_does_not_load_leaves_a_live_instances_system_proxy_alone() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let file = sysproxy_file(&data);
        std::fs::write(&file, ORIGINAL_PROXY).unwrap();
        let mut first = spawn_daemon_full(&conf, &data, false, None, &["--system-proxy"]);
        let port = api_port(&first);
        wait_for_line(&first, "system proxy enabled: ");
        let applied = std::fs::read_to_string(&file).unwrap();
        assert_ne!(applied, ORIGINAL_PROXY, "the first run owns the settings");
        // up: a start writes `state.json` once more on its way to saying so
        wait_for_line(&first, "rurge ");
        let state = std::fs::read_to_string(data.join("state.json")).unwrap();
        assert!(!read_json(&data.join("state.json"))["system_proxy_backup"].is_null());
        for (profile, says) in profiles_that_do_not_load(dir.path()) {
            let (code, stderr) = give_up(rurge_run(&profile, &data));
            assert_eq!(code, Some(2), "{stderr}");
            assert!(stderr.contains(says), "{stderr}");
            assert!(!stderr.contains("system proxy"), "{stderr}");
            assert_eq!(
                std::fs::read_to_string(&file).unwrap(),
                applied,
                "the first instance's system proxy is left alone"
            );
            assert_eq!(
                std::fs::read_to_string(data.join("state.json")).unwrap(),
                state,
                "the first run's backup is still there to restore"
            );
        }
        // the first instance still owns the settings and puts them back
        assert_eq!(api_call(port, "POST", "/v1/stop", "k", Some("{}")).0, 200);
        wait_for_line(&first, "system proxy restored");
        assert_eq!(wait_for_exit(&mut first, 5), Some(0));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
    }

    /// A `RURGE_SYSTEM_PROXY_BACKEND` rurge does not know never becomes the
    /// operating system's backend: nothing is restored, the backup stays, and
    /// the exit code is still the profile's.
    #[test]
    fn run_says_so_when_an_unknown_backend_keeps_it_from_restoring() {
        let dir = tempfile::tempdir().unwrap();
        let data = crashed_with_the_system_proxy_on(dir.path());
        let applied = std::fs::read_to_string(sysproxy_file(&data)).unwrap();
        let state = std::fs::read_to_string(data.join("state.json")).unwrap();
        let [(broken, says), _] = profiles_that_do_not_load(dir.path());
        let mut cmd = rurge_run(&broken, &data);
        // the guard's own backend, replaced by a value that names none
        cmd.env("RURGE_SYSTEM_PROXY_BACKEND", "bogus");
        let (code, stderr) = give_up(cmd);
        assert_eq!(code, Some(2), "{stderr}");
        assert!(stderr.contains(says), "{stderr}");
        assert!(
            stderr.contains(
                "warning: unknown RURGE_SYSTEM_PROXY_BACKEND value `bogus` (expected file:<path>); the system proxy was not restored\n"
            ),
            "{stderr}"
        );
        assert_eq!(
            std::fs::read_to_string(sysproxy_file(&data)).unwrap(),
            applied
        );
        assert_eq!(
            std::fs::read_to_string(data.join("state.json")).unwrap(),
            state
        );
        // the backup stayed, so an attempt with a backend that works restores
        let (code, stderr) = give_up(rurge_run(&broken, &data));
        assert_eq!(code, Some(2), "{stderr}");
        assert_restored(&data, &stderr);
    }

    /// A restore that fails is reported and keeps the backup for the next
    /// start; the exit code is still the profile's.
    #[test]
    fn run_keeps_the_backup_when_it_cannot_restore_it() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        // not taken by the file backend, whose `restore` therefore refuses it
        let state = r#"{"version":1,"features":{"system_proxy":true},"system_proxy_backup":{"platform":"elsewhere"}}"#;
        std::fs::write(data.join("state.json"), state).unwrap();
        for (profile, says) in profiles_that_do_not_load(dir.path()) {
            let (code, stderr) = give_up(rurge_run(&profile, &data));
            assert_eq!(code, Some(2), "{stderr}");
            assert!(stderr.contains(says), "{stderr}");
            assert!(
                stderr.contains(
                    "warning: cannot restore the system proxy: the system proxy backup was not taken by the file backend; the saved settings stay in state.json and are restored on the next start\n"
                ),
                "{stderr}"
            );
            assert_eq!(
                std::fs::read_to_string(data.join("state.json")).unwrap(),
                state
            );
            assert!(!sysproxy_file(&data).exists());
        }
    }

    /// `state.json` without a backup: nothing to put back and nothing to say.
    /// The backend is not even looked at, so a value that names none goes
    /// unreported here.
    #[test]
    fn a_profile_that_does_not_load_says_nothing_without_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let state = r#"{"version":1,"outbound_mode":"direct","system_proxy_backup":null}"#;
        std::fs::write(data.join("state.json"), state).unwrap();
        for (profile, says) in profiles_that_do_not_load(dir.path()) {
            for backend in [None, Some("bogus")] {
                let mut cmd = rurge_run(&profile, &data);
                if let Some(backend) = backend {
                    cmd.env("RURGE_SYSTEM_PROXY_BACKEND", backend);
                }
                let (code, stderr) = give_up(cmd);
                assert_eq!(code, Some(2), "{stderr}");
                assert!(stderr.contains(says), "{stderr}");
                assert!(!stderr.contains("system proxy"), "{stderr}");
                assert_eq!(
                    std::fs::read_to_string(data.join("state.json")).unwrap(),
                    state
                );
                assert!(!sysproxy_file(&data).exists());
            }
        }
    }

    /// A `state.json` that does not parse holds no backup rurge could use. A
    /// start moves such a file aside and says so in its log; a start that
    /// ends at the profile has no log yet, and leaves the file to one that
    /// has.
    #[test]
    fn a_profile_that_does_not_load_leaves_a_state_file_it_cannot_parse_alone() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("state.json"), "{ not json").unwrap();
        for (profile, says) in profiles_that_do_not_load(dir.path()) {
            let (code, stderr) = give_up(rurge_run(&profile, &data));
            assert_eq!(code, Some(2), "{stderr}");
            assert!(stderr.contains(says), "{stderr}");
            assert!(!stderr.contains("system proxy"), "{stderr}");
            assert!(
                !data.join("state.json.broken").exists(),
                "the file was moved aside"
            );
            assert_eq!(
                std::fs::read_to_string(data.join("state.json")).unwrap(),
                "{ not json"
            );
        }
    }

    /// A data directory that cannot be locked: nothing shows that the backup
    /// is a dead run's and not a live instance's. A start runs there without
    /// the lock rather than not at all; a start that is about to end anyway
    /// leaves the backup to one that gets further.
    #[test]
    fn a_profile_that_does_not_load_restores_nothing_in_a_data_dir_it_cannot_lock() {
        let dir = tempfile::tempdir().unwrap();
        let data = crashed_with_the_system_proxy_on(dir.path());
        let file = sysproxy_file(&data);
        let applied = std::fs::read_to_string(&file).unwrap();
        let state = std::fs::read_to_string(data.join("state.json")).unwrap();
        // a directory where the lock file belongs: it cannot be opened as one
        let lock = data.join("rurge.lock");
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        for (profile, says) in profiles_that_do_not_load(dir.path()) {
            let (code, stderr) = give_up(rurge_run(&profile, &data));
            assert_eq!(code, Some(2), "{stderr}");
            assert!(stderr.contains(says), "{stderr}");
            assert!(!stderr.contains("system proxy"), "{stderr}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), applied);
            assert_eq!(
                std::fs::read_to_string(data.join("state.json")).unwrap(),
                state
            );
        }
        // left, not lost: with a lock to take, the next attempt restores
        std::fs::remove_dir(&lock).unwrap();
        let [(broken, _), _] = profiles_that_do_not_load(dir.path());
        let (code, stderr) = give_up(rurge_run(&broken, &data));
        assert_eq!(code, Some(2), "{stderr}");
        assert_restored(&data, &stderr);
    }

    /// The settings went back, but `state.json` could not be rewritten: the
    /// backup is still in it, and the next start restores it once more, over
    /// whatever has been set since. That is what is said, not "restored".
    #[test]
    fn run_says_so_when_it_restored_but_cannot_update_the_state() {
        const NOT_UPDATED: &str = "warning: a previous run left the system proxy pointing at rurge; the saved settings were restored, but state.json could not be updated: the next start restores them again\n";
        let dir = tempfile::tempdir().unwrap();
        let data = crashed_with_the_system_proxy_on(dir.path());
        let file = sysproxy_file(&data);
        let state = std::fs::read_to_string(data.join("state.json")).unwrap();
        // the store writes `state.json.tmp` and renames it: a directory of
        // that name is in the way of every rewrite
        let in_the_way = data.join("state.json.tmp");
        std::fs::create_dir(&in_the_way).unwrap();
        for (profile, says) in profiles_that_do_not_load(dir.path()) {
            let (code, stderr) = give_up(rurge_run(&profile, &data));
            assert_eq!(code, Some(2), "{stderr}");
            assert!(stderr.contains(says), "{stderr}");
            assert_eq!(stderr.matches(NOT_UPDATED).count(), 1, "{stderr}");
            assert!(!stderr.contains(RESTORED), "{stderr}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
            assert_eq!(
                std::fs::read_to_string(data.join("state.json")).unwrap(),
                state
            );
            // what the next start, true to its word, puts the backup over
            std::fs::write(&file, "set since").unwrap();
        }
        std::fs::remove_dir(&in_the_way).unwrap();
        let [(broken, _), _] = profiles_that_do_not_load(dir.path());
        let (code, stderr) = give_up(rurge_run(&broken, &data));
        assert_eq!(code, Some(2), "{stderr}");
        assert_restored(&data, &stderr);
    }

    /// A log file `rurge run` cannot open: where its directory would be there
    /// is a regular file.
    fn log_file_that_cannot_be_opened(dir: &Path) -> std::path::PathBuf {
        let in_the_way = dir.join("logs");
        std::fs::write(&in_the_way, "").unwrap();
        in_the_way.join("rurge.log")
    }

    /// The profile loads, but the log file cannot be opened: this start, too,
    /// ends before its own recovery, and for a reason that goes well with a
    /// crash (a full disk, a log directory on a mount that is gone).
    #[test]
    fn run_restores_a_crashed_system_proxy_when_the_log_file_cannot_be_opened() {
        let dir = tempfile::tempdir().unwrap();
        let data = crashed_with_the_system_proxy_on(dir.path());
        // the profile of the crashed run: it loads
        let mut cmd = rurge_run(&dir.path().join("t.conf"), &data);
        cmd.arg("--log-file")
            .arg(log_file_that_cannot_be_opened(dir.path()));
        let (code, stderr) = give_up(cmd);
        assert_eq!(code, Some(2), "{stderr}");
        assert!(stderr.contains("error: cannot open log file"), "{stderr}");
        assert_restored(&data, &stderr);
    }

    #[test]
    fn a_log_file_that_cannot_be_opened_says_nothing_about_the_system_proxy_without_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let state = r#"{"version":1,"outbound_mode":"direct","system_proxy_backup":null}"#;
        std::fs::write(data.join("state.json"), state).unwrap();
        let log = log_file_that_cannot_be_opened(dir.path());
        for backend in [None, Some("bogus")] {
            let mut cmd = rurge_run(&conf, &data);
            cmd.arg("--log-file").arg(&log);
            if let Some(backend) = backend {
                cmd.env("RURGE_SYSTEM_PROXY_BACKEND", backend);
            }
            let (code, stderr) = give_up(cmd);
            assert_eq!(code, Some(2), "{stderr}");
            assert!(stderr.contains("error: cannot open log file"), "{stderr}");
            assert!(!stderr.contains("system proxy"), "{stderr}");
            assert_eq!(
                std::fs::read_to_string(data.join("state.json")).unwrap(),
                state
            );
            assert!(!sysproxy_file(&data).exists());
        }
    }

    /// `http_get_with` on a thread of its own: the target server it reaches
    /// runs on the test's runtime.
    async fn http_get_off_the_runtime(port: u16, url: &str, headers: &str) -> String {
        let (url, headers) = (url.to_string(), headers.to_string());
        tokio::task::spawn_blocking(move || http_get_with(port, &url, &headers))
            .await
            .unwrap()
    }

    /// `--listen-http` takes the place of everything the profile says in
    /// `http-listen`, a password included, and keeps it across reloads. The
    /// profile's own addresses are ports somebody else holds: were one of them
    /// tried, the start would fail, and so would the reload after an edit.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn listen_http_replaces_the_profiles_http_listeners_for_good() {
        let target = TestServer::spawn().await;
        target.set("/hello", "hi from target");
        let url = format!("http://127.0.0.1:{}/hello", target.url("/").port().unwrap());
        let held: Vec<std::net::TcpListener> = (0..3)
            .map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap())
            .collect();
        let at = |i: usize| held[i].local_addr().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let profile = |http_listen: String| {
            write_conf(
                dir.path(),
                &format!(
                    "http-listen = {http_listen}\nsocks5-listen = 127.0.0.1:0\nhttp-api = k@127.0.0.1:0\nloglevel = warning"
                ),
            )
        };
        let conf = profile(format!("{}, {}", at(0), at(1)));
        let daemon = tokio::task::spawn_blocking({
            let data = dir.path().join("data");
            move || {
                spawn_daemon_full(
                    &conf,
                    &data,
                    false,
                    None,
                    &["--listen-http", "S3CR3T@127.0.0.1:0"],
                )
            }
        })
        .await
        .unwrap();
        let (proxy, api) = (daemon.http, api_port(&daemon));
        // the profile's SOCKS5 listener is where the profile put it
        assert!(daemon.socks > 0);
        let credentials = basic_credentials("anyone:S3CR3T");
        let check = |when: &'static str| {
            let denied = http_get(proxy, &url);
            assert!(denied.starts_with("HTTP/1.1 407"), "{when}: {denied}");
            let wrong = http_get_with(proxy, &url, &basic_credentials("anyone:wrong"));
            assert!(wrong.starts_with("HTTP/1.1 407"), "{when}: {wrong}");
        };
        check("at the start");
        let served = http_get_off_the_runtime(proxy, &url, &credentials).await;
        assert!(
            served.starts_with("HTTP/1.1 200") && served.ends_with("hi from target"),
            "{served}"
        );
        let reload = |when: &'static str| {
            let (status, body) = api_call(api, "POST", "/v1/profiles/reload", "k", Some("{}"));
            assert_eq!(status, 200, "{when}: {body}");
            assert!(
                body.contains("\"ok\":true") && body.contains("\"listenersRebound\":false"),
                "{when}: {body}"
            );
        };
        reload("the profile as it was");
        check("after a reload");
        // the profile's `http-listen` is edited to another address: the
        // listeners stay, with the port that answered before
        profile(at(2).to_string());
        reload("the profile edited");
        check("after the profile's http-listen was edited");
        let served = http_get_off_the_runtime(proxy, &url, &credentials).await;
        assert!(
            served.starts_with("HTTP/1.1 200") && served.ends_with("hi from target"),
            "{served}"
        );
    }

    /// The environment does what the option does, for the other kind of
    /// listener and for an address of the other family: the SOCKS5 listener is
    /// on `::1`, and the profile's own address is not tried.
    #[test]
    fn listen_socks5_in_the_environment_replaces_the_profiles_socks5_listeners() {
        if std::net::TcpListener::bind("[::1]:0").is_err() {
            eprintln!("skipped: this machine has no IPv6 loopback");
            return;
        }
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(
            dir.path(),
            &format!(
                "http-listen = 127.0.0.1:0\nsocks5-listen = {}\nloglevel = warning",
                held.local_addr().unwrap()
            ),
        );
        let mut cmd = rurge_run(&conf, &dir.path().join("data"));
        cmd.env("RURGE_LISTEN_SOCKS5", "[::1]:0");
        let daemon = spawn_command(cmd);
        let mut socks = TcpStream::connect(("::1", daemon.socks)).unwrap();
        socks
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socks.write_all(&[5, 1, 0]).unwrap();
        let mut reply = [0u8; 2];
        socks.read_exact(&mut reply).unwrap();
        assert_eq!(reply, [5, 0], "SOCKS5 without authentication");
        drop(held);
    }

    /// An option replaces the listeners of its own kind only. The profile's
    /// listeners of the other kind are still bound: at a port somebody else
    /// holds, the start fails.
    #[test]
    fn a_listen_option_leaves_the_other_kind_of_listener_to_the_profile() {
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let taken = held.local_addr().unwrap();
        let dir = tempfile::tempdir().unwrap();
        for (general, option) in [
            (
                format!("http-listen = 127.0.0.1:0\nsocks5-listen = {taken}"),
                "--listen-http",
            ),
            (
                format!("http-listen = {taken}\nsocks5-listen = 127.0.0.1:0"),
                "--listen-socks5",
            ),
        ] {
            let conf = write_conf(dir.path(), &general);
            let mut cmd = rurge_run(&conf, &dir.path().join("data"));
            cmd.args([option, "127.0.0.1:0"]);
            let (code, stderr) = give_up(cmd);
            assert_eq!(code, Some(1), "{option}: {stderr}");
            assert!(
                stderr.contains("cannot bind listener"),
                "{option}: {stderr}"
            );
        }
        drop(held);
    }

    /// Where rurge listens is not guessed. A value it cannot use ends the
    /// start, and the message names the option and the reason, never the
    /// value: it can hold the proxy's password. An empty value counts, from the
    /// environment too.
    #[test]
    fn a_listen_value_that_cannot_be_used_ends_the_start_without_quoting_it() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        let by_argument = [
            (["--listen-http", "S3CR3T@not-an-address"], "--listen-http"),
            (["--listen-http", ",S3CR3T@nowhere"], "--listen-http"),
            (["--listen-http", ""], "--listen-http"),
            (["--listen-http", ","], "--listen-http"),
            (
                ["--listen-socks5", "S3CR3T@127.0.0.1:1080"],
                "--listen-socks5",
            ),
            (["--listen-socks5", "nowhere:1080"], "--listen-socks5"),
        ];
        let by_variable = [
            (
                "RURGE_LISTEN_HTTP",
                "S3CR3T@not-an-address",
                "--listen-http",
            ),
            ("RURGE_LISTEN_HTTP", "", "--listen-http"),
            (
                "RURGE_LISTEN_SOCKS5",
                "S3CR3T@127.0.0.1:1080",
                "--listen-socks5",
            ),
        ];
        let mut starts = Vec::new();
        for (args, option) in by_argument {
            let mut cmd = rurge_run(&conf, &data);
            cmd.args(args);
            starts.push((cmd, option, format!("{args:?}")));
        }
        for (variable, value, option) in by_variable {
            let mut cmd = rurge_run(&conf, &data);
            cmd.env(variable, value);
            starts.push((cmd, option, format!("{variable}={value:?}")));
        }
        for (cmd, option, how) in starts {
            let (code, stderr) = give_up(cmd);
            assert_eq!(code, Some(2), "{how}: {stderr}");
            assert!(
                stderr.starts_with(&format!("error: {option}: ")),
                "{how}: {stderr}"
            );
            for value in ["S3CR3T", "not-an-address", "nowhere"] {
                assert!(!stderr.contains(value), "{how}: {stderr}");
            }
            assert!(
                !data.exists(),
                "{how}: the start left a data directory behind"
            );
        }
    }

    /// The start that ends on a listen value is one of those that end before
    /// the log is open, and puts back what a crashed run left behind as they do.
    #[test]
    fn a_listen_value_that_cannot_be_used_still_restores_the_system_proxy() {
        let dir = tempfile::tempdir().unwrap();
        let data = crashed_with_the_system_proxy_on(dir.path());
        let mut cmd = rurge_run(&dir.path().join("t.conf"), &data);
        cmd.args(["--listen-http", "S3CR3T@not-an-address"]);
        let (code, stderr) = give_up(cmd);
        assert_eq!(code, Some(2), "{stderr}");
        assert!(stderr.contains("error: --listen-http: "), "{stderr}");
        assert!(!stderr.contains("S3CR3T"), "{stderr}");
        assert_restored(&data, &stderr);
    }

    /// The profile `state.json` in `data` names as the current one.
    fn recorded_profile(data: &Path) -> Option<String> {
        let text = std::fs::read_to_string(data.join("state.json")).ok()?;
        let state: serde_json::Value = serde_json::from_str(&text).unwrap();
        state["current_profile"].as_str().map(str::to_string)
    }

    /// Waits for the daemon to say it is running, and gives the profile
    /// `state.json` names by then: the record is written before that line is
    /// printed.
    fn wait_until_recorded(daemon: &Daemon, data: &Path) -> String {
        wait_for_line(daemon, "rurge ");
        recorded_profile(data).expect("state.json names the profile of a daemon that runs")
    }

    /// What `rurge run` was started with is the profile that is running, and
    /// `state.json` says so: the path as an absolute one, however `-c` gave it.
    #[test]
    fn a_running_daemon_records_its_profile_as_the_current_one() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        assert_eq!(recorded_profile(&data), None);
        let daemon = spawn_daemon(&conf, &data);
        assert_eq!(
            wait_until_recorded(&daemon, &data),
            conf.to_str().unwrap(),
            "the path as given, when that is an absolute one"
        );
        drop(daemon);

        // the same profile by a relative path, in a data directory of its own
        let fresh = dir.path().join("fresh");
        let mut cmd = rurge_run(Path::new("t.conf"), &fresh);
        cmd.current_dir(dir.path());
        let daemon = spawn_command(cmd);
        let recorded = wait_until_recorded(&daemon, &fresh);
        assert!(Path::new(&recorded).is_absolute(), "{recorded}");
        assert!(!recorded.starts_with(r"\\?\"), "{recorded}");
        assert_eq!(
            std::fs::canonicalize(&recorded).unwrap(),
            std::fs::canonicalize(&conf).unwrap()
        );
    }

    /// Starting the profile that is recorded already writes nothing: the file
    /// is whatever an earlier run, or somebody, left, down to its spaces.
    #[test]
    fn a_start_with_the_recorded_profile_leaves_state_json_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        // not the form the daemon writes, so that a rewrite shows
        let written = serde_json::json!({"version": 1, "current_profile": conf.to_str().unwrap()})
            .to_string();
        std::fs::write(data.join("state.json"), &written).unwrap();
        let mut daemon = spawn_daemon(&conf, &data);
        let api = api_port(&daemon);
        wait_for_line(&daemon, "rurge ");
        // gone, so that nothing it was going to write is still to come
        assert_eq!(api_call(api, "POST", "/v1/stop", "k", Some("{}")).0, 200);
        assert_eq!(wait_for_exit(&mut daemon, 10), Some(0), "stop exits 0");
        assert_eq!(
            std::fs::read_to_string(data.join("state.json")).unwrap(),
            written
        );
    }

    /// Another profile started in the same data directory is the current one
    /// from then on.
    #[test]
    fn another_profile_becomes_the_recorded_one() {
        let dir = tempfile::tempdir().unwrap();
        let first = write_conf(dir.path(), API_GENERAL);
        let second = dir.path().join("other.conf");
        std::fs::copy(&first, &second).unwrap();
        let data = dir.path().join("data");
        let daemon = spawn_daemon(&first, &data);
        assert_eq!(wait_until_recorded(&daemon, &data), first.to_str().unwrap());
        drop(daemon);
        let daemon = spawn_daemon(&second, &data);
        wait_for_line(&daemon, "rurge ");
        assert_eq!(recorded_profile(&data).as_deref(), second.to_str());
    }

    /// A start that does not get to the point of saying it is running did not
    /// run its profile: not when a listener or the API cannot be bound, not
    /// when the system proxy cannot be set, and whatever was recorded before
    /// stays.
    #[test]
    fn a_start_that_fails_does_not_record_its_profile() {
        let dir = tempfile::tempdir().unwrap();
        let earlier = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        let daemon = spawn_daemon(&earlier, &data);
        wait_until_recorded(&daemon, &data);
        drop(daemon);
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let taken = held.local_addr().unwrap();
        let broken_backend = dir.path().join("no-such-dir").join("sysproxy.json");
        let fresh = dir.path().join("fresh");
        let other = dir.path().join("other.conf");
        for (what, general, system_proxy) in [
            (
                "a listener's port is taken",
                format!("http-listen = {taken}\nsocks5-listen = 127.0.0.1:0"),
                false,
            ),
            (
                "the API's port is taken",
                format!(
                    "http-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nhttp-api = k@{taken}"
                ),
                false,
            ),
            (
                "the system proxy cannot be set",
                API_GENERAL.to_string(),
                true,
            ),
        ] {
            std::fs::write(
                &other,
                format!("[General]\n{general}\n[Proxy]\n[Rule]\nFINAL,DIRECT\n"),
            )
            .unwrap();
            for state_dir in [&data, &fresh] {
                let mut cmd = rurge_run(&other, state_dir);
                if system_proxy {
                    cmd.arg("--system-proxy").env(
                        "RURGE_SYSTEM_PROXY_BACKEND",
                        format!("file:{}", broken_backend.display()),
                    );
                }
                let (code, stderr) = give_up(cmd);
                assert_eq!(code, Some(1), "{what}: {stderr}");
            }
            assert_eq!(
                recorded_profile(&data).as_deref(),
                earlier.to_str(),
                "{what}: the earlier one stays"
            );
            assert_eq!(recorded_profile(&fresh), None, "{what}");
        }
        drop(held);
    }

    /// The record of the profile is written on the way to saying the daemon
    /// runs, and a record that cannot be written is a line in the log and
    /// no more, as it is for every other write of `state.json`: the start goes
    /// on and the daemon serves. The obstacle is the one that stops every
    /// rewrite of the file: a directory where its temporary file goes.
    #[test]
    fn a_start_that_cannot_write_state_json_still_runs_and_serves() {
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let data = dir.path().join("data");
        std::fs::create_dir_all(data.join("state.json.tmp")).unwrap();
        let daemon = spawn_daemon(&conf, &data);
        let api = api_port(&daemon);
        // the lines up to the one that says it runs
        let mut said = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let line = daemon
                .lines
                .recv_timeout(remaining)
                .expect("rurge run said it runs");
            let runs = line.starts_with("rurge ");
            said.push(line);
            if runs {
                break;
            }
        }
        assert!(
            said.iter()
                .any(|line| line.contains("cannot write state.json")),
            "{said:?}"
        );
        assert_eq!(
            api_call(api, "GET", "/v1/outbound", "k", None),
            (200, r#"{"mode":"rule"}"#.to_string())
        );
        assert!(!data.join("state.json").exists());
    }

    /// `t.conf` with an `external` policy whose program is to listen on `port`.
    /// The program does not exist and is never started: nothing is sent
    /// through the policy.
    fn write_conf_with_external(dir: &Path, port: u16) -> std::path::PathBuf {
        let conf = dir.join("t.conf");
        std::fs::write(
            &conf,
            format!(
                "[General]\n{API_GENERAL}\n[Proxy]\nX = external, exec = /no/such/program, local-port = {port}\n\
[Rule]\nFINAL,DIRECT\n"
            ),
        )
        .unwrap();
        conf
    }

    /// The load keeps an `external` policy's `local-port` off the listeners
    /// the profile writes. An override is put over the profile after the load,
    /// and rurge on that port would dial itself: the start ends, and says the
    /// option and the port, not the value.
    #[test]
    fn a_listen_override_on_the_port_of_an_external_policy_ends_the_start() {
        // the port only has to be a number: nothing binds it
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf_with_external(dir.path(), port);
        let data = dir.path().join("data");
        for (option, value) in [
            ("--listen-socks5", format!("127.0.0.1:{port}")),
            ("--listen-http", format!("S3CR3T@127.0.0.1:{port}")),
        ] {
            let mut cmd = rurge_run(&conf, &data);
            cmd.args([option, &value]);
            let (code, stderr) = give_up(cmd);
            assert_eq!(code, Some(2), "{option}: {stderr}");
            assert_eq!(
                stderr,
                format!(
                    "error: {option}: port {port} is the `local-port` of an `external` policy\n"
                ),
                "{option}"
            );
            assert!(!data.exists(), "{option}: the start left a data directory");
        }
        drop(held);
    }

    /// This start, too, ends before the log is open, and puts back what a
    /// crashed run left behind.
    #[test]
    fn a_listen_override_on_the_port_of_an_external_policy_still_restores_the_system_proxy() {
        let dir = tempfile::tempdir().unwrap();
        let data = crashed_with_the_system_proxy_on(dir.path());
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        let conf = write_conf_with_external(dir.path(), port);
        let mut cmd = rurge_run(&conf, &data);
        cmd.args(["--listen-socks5", &format!("127.0.0.1:{port}")]);
        let (code, stderr) = give_up(cmd);
        assert_eq!(code, Some(2), "{stderr}");
        assert!(
            stderr.contains(&format!(
                "error: --listen-socks5: port {port} is the `local-port` of an `external` policy\n"
            )),
            "{stderr}"
        );
        assert_restored(&data, &stderr);
        drop(held);
    }

    /// A port for a profile to name before rurge binds it, which rurge itself
    /// does: one that was free a moment ago, in a range the system does not
    /// hand out by itself (the dynamic ports of Windows by default, Linux and
    /// macOS are all above it), tried just before it is returned. Not one
    /// the test gave back after the system had chosen it.
    fn free_tcp_port() -> u16 {
        const PORTS: std::ops::Range<u64> = 20_000..30_000;
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        // this process starts somewhere else in the range than the one before it
        let start = u64::from(std::process::id()).wrapping_mul(7919);
        for _ in 0..100 {
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let port = PORTS.start + start.wrapping_add(n) % (PORTS.end - PORTS.start);
            let port = u16::try_from(port).unwrap();
            if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
                return port;
            }
        }
        panic!("no port of {PORTS:?} is free");
    }

    /// The next line of the daemon's standard error that has `needle` in it.
    fn wait_for_stderr_line(lines: &mpsc::Receiver<String>, needle: &str) -> String {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let line = lines
                .recv_timeout(remaining)
                .unwrap_or_else(|_| panic!("rurge run never wrote a line with `{needle}`"));
            if line.contains(needle) {
                return line;
            }
        }
    }

    /// A reload puts the overrides over the profile it reads, and the profile
    /// may have gained an `external` policy on the port an override listens
    /// on: the reload fails, as one that cannot read the profile does, and the
    /// daemon goes on as it was. Here rurge itself binds the port.
    #[test]
    fn a_reload_that_puts_an_external_policy_on_an_overridden_listener_is_refused() {
        let port = free_tcp_port();
        let dir = tempfile::tempdir().unwrap();
        let conf = write_conf(dir.path(), API_GENERAL);
        let mut cmd = rurge_run(&conf, &dir.path().join("data"));
        cmd.args(["--listen-socks5", &format!("127.0.0.1:{port}")]);
        let (daemon, errors) = spawn_command_reading_stderr(cmd);
        assert_eq!(daemon.socks, port);
        let api = api_port(&daemon);
        write_conf_with_external(dir.path(), port);
        let (status, body) = api_call(api, "POST", "/v1/profiles/reload", "k", Some("{}"));
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("\"ok\":false"), "{body}");
        wait_for_stderr_line(
            &errors,
            &format!(
                "reload failed, keeping current config: --listen-socks5: port {port} is the `local-port` of an `external` policy"
            ),
        );
        // it goes on as it was: the SOCKS5 listener answers
        let mut socks = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socks
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socks.write_all(&[5, 1, 0]).unwrap();
        let mut reply = [0u8; 2];
        socks.read_exact(&mut reply).unwrap();
        assert_eq!(reply, [5, 0], "SOCKS5 without authentication");
    }

    /// The sources of the profile that are downloaded: the managed profile
    /// (`#!MANAGED-CONFIG`) and the files a `#!include` names by a URL. Every
    /// start here may go to the network, and everything it reaches is on the
    /// loopback.
    mod remote_sources {
        mod resources;

        use super::*;
        use std::collections::BTreeSet;
        use std::path::PathBuf;
        use std::sync::Arc;
        use std::time::{Instant, SystemTime};
        use url::Url;

        /// What a start that has sources to wait for says first.
        const WAITING: &str = "waiting for the profile's remote sources (at most 60 s)";
        const TWO_HOURS: Duration = Duration::from_secs(2 * 3600);
        /// The log line of a refusal that begins, without its `error` field,
        /// and the one of a refusal that ends.
        const REFUSING: &str = "the update that strict requires has not succeeded";
        const ACCEPTING: &str = "managed profile: new sessions are accepted again";
        const PROXIES: &str = "[Proxy]\nRemoteP = http, 127.0.0.1, 1\n";
        const RULES: &str = "[Rule]\nDOMAIN,included.test,REJECT\n";

        /// One test's world: a data directory, the server the sources of the
        /// profile are served from and the one the GeoIP databases would be.
        struct Sources {
            dir: tempfile::TempDir,
            served: Arc<TestServer>,
            geo: TestServer,
        }

        impl Sources {
            async fn new() -> Sources {
                Sources {
                    dir: tempfile::tempdir().unwrap(),
                    served: Arc::new(TestServer::spawn().await),
                    geo: TestServer::spawn().await,
                }
            }

            fn data(&self) -> PathBuf {
                self.dir.path().join("data")
            }

            fn conf(&self) -> PathBuf {
                self.dir.path().join("t.conf")
            }

            fn url(&self, path: &str) -> Url {
                self.served.url(path)
            }

            /// The profile `rurge run` is given.
            fn write(&self, text: &str) -> PathBuf {
                std::fs::write(self.conf(), text).unwrap();
                self.conf()
            }

            /// A profile that is nothing but the line that names the managed
            /// profile at `path`.
            fn point_at(&self, path: &str) -> PathBuf {
                self.write(&format!("#!MANAGED-CONFIG {}\n", self.url(path)))
            }

            /// `body` is what the cache holds of `path`, checked `ago` ago.
            fn seed(&self, path: &str, body: &str, ago: Duration) {
                rurge_net::testing::seed_cache(
                    &self.data(),
                    &self.url(path),
                    body.as_bytes(),
                    SystemTime::now() - ago,
                );
            }

            /// The start of `rurge run` for this world.
            fn start(&self) -> Command {
                rurge_run_online(&self.conf(), &self.data(), &self.geo)
            }

            /// A profile with the remote include `/rules` in its `[Rule]`.
            fn include_rules(&self) -> PathBuf {
                self.write(&format!(
                    "[General]\n{API_GENERAL}\n[Proxy]\n[Rule]\n#!include {}\nFINAL,DIRECT\n",
                    self.url("/rules")
                ))
            }
        }

        /// A managed profile as a server gives it: it names itself as the
        /// place it is updated from, listens on ports of the system's
        /// choosing and serves the API at `api`, where the test finds it.
        fn managed_text(url: &Url, line: &str, api: u16, rules: &str) -> String {
            format!(
                "#!MANAGED-CONFIG {url} {line}\n[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nhttp-api = k@127.0.0.1:{api}\nloglevel = warning\n[Proxy]\n[Rule]\n{rules}FINAL,DIRECT\n"
            )
        }

        /// A file as it is: its bytes and when it was last written.
        fn as_it_is(path: &Path) -> (Vec<u8>, SystemTime) {
            (
                std::fs::read(path).unwrap(),
                std::fs::metadata(path).unwrap().modified().unwrap(),
            )
        }

        /// The lines of the daemon's standard error up to and with the first
        /// one that has `needle` in it.
        fn stderr_up_to(lines: &mpsc::Receiver<String>, needle: &str) -> Vec<String> {
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut seen = Vec::new();
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let line = lines.recv_timeout(remaining).unwrap_or_else(|_| {
                    panic!("rurge run never wrote a line with `{needle}`; it wrote {seen:?}")
                });
                let found = line.contains(needle);
                seen.push(line);
                if found {
                    return seen;
                }
            }
        }

        /// What is left of a stream of a process that has ended, to its last
        /// line: the pipe closed with the process, and the thread that reads
        /// it is at its end or will be in a moment.
        fn the_rest(lines: &mpsc::Receiver<String>) -> String {
            let mut text = String::new();
            while let Ok(line) = lines.recv_timeout(Duration::from_secs(2)) {
                text += &line;
                text.push('\n');
            }
            text
        }

        /// A place for a session to go: a server, and the address of a page
        /// it has.
        async fn a_target() -> (TestServer, String) {
            let target = TestServer::spawn().await;
            target.set("/hello", "hi from target");
            let hello = format!("http://127.0.0.1:{}/hello", target.url("/").port().unwrap());
            (target, hello)
        }

        /// A start that ends at once, with all it said.
        struct Gave {
            code: Option<i32>,
            stdout: String,
            stderr: String,
        }

        /// `give_up`, with standard output as well.
        fn gives_up(mut cmd: Command) -> Gave {
            let start = describe_start(&cmd);
            let mut child = cmd
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let stdout = forward_lines(child.stdout.take().unwrap());
            let stderr = forward_lines(child.stderr.take().unwrap());
            let deadline = Instant::now() + Duration::from_secs(20);
            let status = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break status;
                }
                if Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("rurge run did not give up within 20 s\n  the start: {start}");
                }
                std::thread::sleep(Duration::from_millis(50));
            };
            Gave {
                code: status.code(),
                stdout: the_rest(&stdout),
                stderr: the_rest(&stderr),
            }
        }

        /// Waits until the daemon says it is running, which is when its API
        /// is up and the loop that handles what the API asks for has begun.
        fn up(daemon: &Daemon) {
            wait_for_line(daemon, "api on http://");
            wait_for_line(daemon, "rurge ");
        }

        /// `up`, and where the API is.
        fn api_up(daemon: &Daemon) -> u16 {
            let api = api_port(daemon);
            wait_for_line(daemon, "rurge ");
            api
        }

        /// Stops the daemon through its API and waits for it to end.
        fn stop(daemon: &mut Daemon, api: u16) {
            assert_eq!(api_call(api, "POST", "/v1/stop", "k", Some("{}")).0, 200);
            assert_eq!(wait_for_exit(daemon, 10), Some(0), "stop exits 0");
        }

        /// Polls until `check` passes, for `secs` at the most.
        fn wait_for(what: &str, secs: u64, mut check: impl FnMut() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(secs);
            while !check() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        /// Has the daemon write a log file in `logs`.
        fn log_to_file(cmd: &mut Command, logs: &Path) {
            std::fs::create_dir_all(logs).unwrap();
            cmd.arg("--log-file").arg(logs.join("rurge.log"));
        }

        /// `log_to_file`, at a level that shows what the sources ask of the
        /// engine as it happens (`notify` is INFO).
        fn log_to(cmd: &mut Command, logs: &Path) {
            cmd.args(["--log-level", "notify"]);
            log_to_file(cmd, logs);
        }

        /// Everything the daemon has written to its log file so far.
        fn log_text(logs: &Path) -> String {
            let mut text = String::new();
            for entry in std::fs::read_dir(logs).into_iter().flatten().flatten() {
                if entry.file_name().to_string_lossy().starts_with("rurge.log") {
                    text += &std::fs::read_to_string(entry.path()).unwrap_or_default();
                }
            }
            text
        }

        fn lines_with(text: &str, needle: &str) -> Vec<String> {
            text.lines()
                .filter(|line| line.contains(needle))
                .map(str::to_string)
                .collect()
        }

        /// The paths a server was asked for.
        fn asked_for(server: &TestServer) -> BTreeSet<String> {
            server.requests().into_iter().map(|r| r.path).collect()
        }

        fn current(api: u16) -> String {
            api_call(api, "GET", "/v1/profiles/current?sensitive=1", "k", None).1
        }

        fn rules(api: u16) -> String {
            api_call(api, "GET", "/v1/rules", "k", None).1
        }

        // ---------------------------------------------------------------
        // the start waits for what the profile lacks

        /// A cache that lacks two remote includes: the start asks for both
        /// before it builds anything, says so, and runs with what they
        /// bring. The profile is not written to.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_start_downloads_the_remote_includes_the_cache_lacks() {
            let w = Sources::new().await;
            w.served.set("/proxies", PROXIES);
            w.served.set("/rules", RULES);
            let conf = w.write(&format!(
                "[General]\n{API_GENERAL}\n[Proxy]\n#!include {}\n[Rule]\n#!include {}\nFINAL,DIRECT\n",
                w.url("/proxies"),
                w.url("/rules")
            ));
            let before = as_it_is(&conf);
            let (mut daemon, errors) = spawn_command_reading_stderr(w.start());
            // The load that found the sources missing says nothing: what the
            // start says of the profile it says of the one it goes on with.
            let said = stderr_up_to(&errors, WAITING);
            assert_eq!(said, [WAITING], "{said:?}");
            let api = api_up(&daemon);
            let (_, policies) = api_call(api, "GET", "/v1/policies", "k", None);
            assert!(policies.contains("RemoteP"), "{policies}");
            assert!(rules(api).contains("DOMAIN,included.test,REJECT"));
            for (path, body) in [("/proxies", PROXIES), ("/rules", RULES)] {
                let copy = rurge_net::resource::cached_copy(&w.data(), &w.url(path))
                    .unwrap_or_else(|| panic!("the cache has no copy of {path}"));
                assert_eq!(&copy.data[..], body.as_bytes(), "{path}");
            }
            stop(&mut daemon, api);
            assert_eq!(as_it_is(&conf), before, "the profile was written to");
            // all that an online start reaches: the two sources, and the two
            // GeoIP databases, which it asks the loopback for
            let sources: BTreeSet<String> = ["/proxies", "/rules"]
                .into_iter()
                .map(String::from)
                .collect();
            let databases: BTreeSet<String> = [COUNTRY_DATABASE, ASN_DATABASE]
                .into_iter()
                .map(String::from)
                .collect();
            assert!(asked_for(&w.served).is_subset(&sources));
            assert!(asked_for(&w.geo).is_subset(&databases));
        }

        /// A profile that is nothing but the line that names the managed
        /// profile runs on the copy it downloads. What the daemon runs on is
        /// what the commands that read the profile see, through the data
        /// directory; the file is not written to.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_profile_that_is_only_a_pointer_runs_on_the_downloaded_copy() {
            let w = Sources::new().await;
            let api = free_tcp_port();
            let copy = managed_text(
                &w.url("/managed"),
                "interval=3600",
                api,
                "DOMAIN,copy.test,REJECT\n",
            );
            w.served.set("/managed", copy.clone());
            let conf = w.point_at("/managed");
            let before = as_it_is(&conf);
            let (mut daemon, errors) = spawn_command_reading_stderr(w.start());
            stderr_up_to(&errors, WAITING);
            up(&daemon);
            let (status, text) =
                api_call(api, "GET", "/v1/profiles/current?sensitive=1", "k", None);
            assert_eq!((status, text.as_str()), (200, copy.as_str()));
            assert!(rules(api).contains("DOMAIN,copy.test,REJECT"));
            // checked as a reload would check it
            let (status, body) = api_call(api, "POST", "/v1/profiles/check", "k", Some("{}"));
            assert_eq!(status, 200, "{body}");
            assert!(
                body.contains("\"ok\":true") && !body.contains("E0010"),
                "{body}"
            );
            // the commands that read the profile find the copy in the data directory
            rurge()
                .arg("check")
                .arg("-c")
                .arg(&conf)
                .arg("--data-dir")
                .arg(w.data())
                .assert()
                .success()
                .stdout(predicate::str::contains("I0004"));
            rurge()
                .args(["status", "-c"])
                .arg(&conf)
                .arg("--data-dir")
                .arg(w.data())
                .assert()
                .success()
                .stdout(predicate::str::contains(format!(
                    "rurge at http://127.0.0.1:{api}"
                )));
            stop(&mut daemon, api);
            assert_eq!(as_it_is(&conf), before, "the profile was written to");
        }

        /// What a power cut can leave of the copy is not the copy. The next
        /// start does not read it and asks the server for the whole of it:
        /// with the validators of the copy that was downloaded, the answer
        /// would be that nothing has changed, and the start would end on a
        /// profile that does not load for as long as the server keeps its
        /// version.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_copy_that_is_not_what_was_downloaded_is_downloaded_again() {
            let w = Sources::new().await;
            let api = free_tcp_port();
            let copy = managed_text(
                &w.url("/managed"),
                "interval=3600",
                api,
                "DOMAIN,copy.test,REJECT\n",
            );
            w.served.set("/managed", copy.clone());
            w.point_at("/managed");
            let (mut daemon, errors) = spawn_command_reading_stderr(w.start());
            stderr_up_to(&errors, WAITING);
            up(&daemon);
            stop(&mut daemon, api);
            let file = rurge_net::resource::cache_file(&w.data(), &w.url("/managed"));
            assert_eq!(std::fs::read(&file).unwrap(), copy.as_bytes());
            // beside it, the validator the server gave with it
            let meta = std::fs::read_to_string(file.with_file_name("meta.json")).unwrap();
            assert!(!meta.contains("\"etag\": null"), "{meta}");
            let asked = w.served.requests().len();

            // the first half of the body where the body was
            std::fs::write(&file, &copy.as_bytes()[..copy.len() / 2]).unwrap();
            let (mut daemon, errors) = spawn_command_reading_stderr(w.start());
            stderr_up_to(&errors, WAITING);
            up(&daemon);
            assert_eq!(current(api), copy);
            assert!(rules(api).contains("DOMAIN,copy.test,REJECT"));
            let again = &w.served.requests()[asked..];
            assert!(!again.is_empty(), "the server was not asked");
            assert!(again[0].header("if-none-match").is_none(), "{again:?}");
            assert_eq!(std::fs::read(&file).unwrap(), copy.as_bytes());
            stop(&mut daemon, api);
        }

        /// The managed profile cannot be had and there is nothing to run
        /// on: the start ends with the profile's own diagnostics, which say
        /// why. The link is a credential as a whole; only where it goes is
        /// shown.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_profile_that_is_only_a_pointer_does_not_start_when_its_source_fails() {
            let w = Sources::new().await;
            let port = w.url("/").port().unwrap();
            let link = Url::parse(&format!(
                "http://USERMARK:PASSMARK@127.0.0.1:{port}/PATHMARK/managed.conf?token=QUERYMARK"
            ))
            .unwrap();
            w.served
                .set("/PATHMARK/managed.conf", "[Rule]\nFINAL,DIRECT\n");
            w.served.set_status("/PATHMARK/managed.conf", 500);
            w.write(&format!("#!MANAGED-CONFIG {link}\n"));
            let gave = gives_up(w.start());
            assert_eq!(gave.code, Some(2), "{}", gave.stderr);
            assert!(gave.stderr.contains(WAITING), "{}", gave.stderr);
            // said once, by the load the start ends with
            assert_eq!(gave.stderr.matches("W0022").count(), 1, "{}", gave.stderr);
            assert!(gave.stderr.contains("http status 500"), "{}", gave.stderr);
            assert!(w.served.hits("/PATHMARK/managed.conf") >= 1);
            for marker in ["USERMARK", "PASSMARK", "PATHMARK", "QUERYMARK"] {
                assert!(!gave.stdout.contains(marker), "{marker}: {}", gave.stdout);
                assert!(!gave.stderr.contains(marker), "{marker}: {}", gave.stderr);
            }
        }

        /// One run of the daemon over the sources of `w`, at the most detailed
        /// log level: all it says and all it gives, and what the commands that
        /// read the profile say of it. The run is stopped when `until` holds of
        /// its log.
        fn everything_a_run_shows(
            w: &Sources,
            conf: &Path,
            api: u16,
            run: u32,
            until: impl Fn(&str) -> bool,
        ) -> String {
            let logs = w.dir.path().join(format!("logs-{run}"));
            let mut cmd = w.start();
            cmd.args(["--log-level", "verbose"]);
            log_to_file(&mut cmd, &logs);
            let (mut daemon, errors) = spawn_command_reading_stderr(cmd);
            up(&daemon);
            // what the run waits for, or a panic that carries all the run has
            // said: the log and the two streams go with it, before the
            // temporary directory that holds the log is removed
            let deadline = Instant::now() + Duration::from_secs(30);
            while !until(&log_text(&logs)) {
                if Instant::now() >= deadline {
                    let _ = daemon.child.kill();
                    let _ = daemon.child.wait();
                    panic!(
                        "timed out waiting for the log to say what run {run} waits for\n  the log:\n{}\n  standard error:\n{}\n  standard output after the start:\n{}",
                        log_text(&logs),
                        the_rest(&errors),
                        the_rest(&daemon.lines),
                    );
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let mut shown = String::new();
            for (method, path, body) in [
                ("GET", "/v1/profiles/current", None),
                ("GET", "/v1/rules", None),
                ("POST", "/v1/profiles/check", Some("{}")),
            ] {
                shown += &api_call(api, method, path, "k", body).1;
            }
            for command in [
                vec!["check", "-c"],
                vec!["status", "-c"],
                vec!["rule", "match", "first.test", "--no-network", "-c"],
            ] {
                let mut cmd = rurge();
                cmd.args(&command).arg(conf).arg("--data-dir").arg(w.data());
                let out = cmd.output().unwrap();
                shown += &String::from_utf8_lossy(&out.stdout);
                shown += &String::from_utf8_lossy(&out.stderr);
            }
            stop(&mut daemon, api);
            shown += &the_rest(&errors);
            shown += &the_rest(&daemon.lines);
            shown + &log_text(&logs)
        }

        /// When the link works, it is still shown as where it goes and
        /// nothing more: not in the daemon's log at its most detailed, not in
        /// what it prints, not in what its API gives, not in the commands
        /// that read the profile. The first run downloads the profile before
        /// it has a log, the second finds the copy old and downloads a new
        /// version while it runs.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_link_to_the_managed_profile_is_shown_as_where_it_goes_and_nothing_more() {
            let w = Sources::new().await;
            let api = free_tcp_port();
            let port = w.url("/").port().unwrap();
            let link = Url::parse(&format!(
                "http://USERMARK:PASSMARK@127.0.0.1:{port}/PATHMARK/managed.conf?token=QUERYMARK"
            ))
            .unwrap();
            let text = |rules: &str| managed_text(&link, "interval=3600", api, rules);
            let conf = w.write(&format!("#!MANAGED-CONFIG {link}\n"));
            w.served
                .set("/PATHMARK/managed.conf", text("DOMAIN,first.test,REJECT\n"));
            let mut shown = everything_a_run_shows(&w, &conf, api, 1, |_| true);
            rurge_net::testing::seed_cache(
                &w.data(),
                &link,
                text("DOMAIN,old.test,REJECT\n").as_bytes(),
                SystemTime::now() - TWO_HOURS,
            );
            w.served.set(
                "/PATHMARK/managed.conf",
                text("DOMAIN,second.test,REJECT\n"),
            );
            shown += &everything_a_run_shows(&w, &conf, api, 2, |log| {
                log.contains("resource updated") && log.contains("profile reloaded")
            });
            // the second run says what it did with the link, and where it goes
            assert!(
                shown.contains(&format!("managed profile (http://127.0.0.1:{port}/…)")),
                "{shown}"
            );
            for marker in ["USERMARK", "PASSMARK", "PATHMARK", "QUERYMARK"] {
                assert!(!shown.contains(marker), "{marker}: {shown}");
            }
        }

        /// A profile that is whole in itself runs on its own text when its
        /// managed profile cannot be had; the reason is a warning.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_whole_profile_runs_on_its_own_text_when_its_source_fails() {
            let w = Sources::new().await;
            let api = free_tcp_port();
            let local = format!(
                "#!MANAGED-CONFIG {} interval=3600\n[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nhttp-api = k@127.0.0.1:{api}\nloglevel = warning\n[Proxy]\n[Rule]\nDOMAIN,local.test,REJECT\nFINAL,DIRECT\n",
                w.url("/managed")
            );
            w.served.set("/managed", "[Rule]\nFINAL,DIRECT\n");
            w.served.set_status("/managed", 500);
            w.write(&local);
            let (mut daemon, errors) = spawn_command_reading_stderr(w.start());
            let said = stderr_up_to(&errors, "W0022");
            assert!(said.iter().any(|line| line == WAITING), "{said:?}");
            assert!(
                said.last()
                    .is_some_and(|line| line.contains("http status 500")),
                "{said:?}"
            );
            up(&daemon);
            assert_eq!(current(api), local);
            assert!(rules(api).contains("DOMAIN,local.test,REJECT"));
            stop(&mut daemon, api);
        }

        /// What a running daemon reads the profile through knows why a source
        /// could not be had: a check through the API, which reads as a reload
        /// would, says it. The disk alone only knows that there is no copy.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_check_through_the_api_says_why_a_source_cannot_be_had() {
            let w = Sources::new().await;
            w.served.set("/rules", RULES);
            w.served.set_status("/rules", 500);
            w.include_rules();
            let (mut daemon, errors) = spawn_command_reading_stderr(w.start());
            stderr_up_to(&errors, "W0022");
            let api = api_up(&daemon);
            // The attempt the start waited for was made before the daemon's
            // own sources existed; it makes its own once it follows them.
            let mut said = String::new();
            wait_for("the daemon's own attempt to fail", 20, || {
                let (status, body) = api_call(api, "POST", "/v1/profiles/check", "k", Some("{}"));
                assert_eq!(status, 200, "{body}");
                said = body;
                said.contains("http status 500")
            });
            assert!(said.contains("W0022"), "{said}");
            stop(&mut daemon, api);
        }

        /// Without the network nothing is waited for or asked: what the cache
        /// lacks is a warning, as ever.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn offline_a_remote_include_the_cache_lacks_is_a_warning_and_nothing_is_waited_for() {
            let w = Sources::new().await;
            w.served.set("/rules", RULES);
            w.include_rules();
            let (mut daemon, errors) =
                spawn_command_reading_stderr(rurge_run(&w.conf(), &w.data()));
            let said = stderr_up_to(&errors, "W0022");
            assert!(
                said.iter().all(|line| !line.contains("waiting for")),
                "{said:?}"
            );
            assert!(
                said.last()
                    .is_some_and(|line| line.contains("remote include not downloaded yet")),
                "{said:?}"
            );
            let api = api_up(&daemon);
            assert!(!rules(api).contains("included.test"));
            stop(&mut daemon, api);
            assert_eq!(w.served.requests().len(), 0, "offline asks nobody");
        }

        /// An include that is slow to answer is waited for: the start does not
        /// come up with a warning that it is not downloaded yet.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_start_waits_for_an_include_that_is_slow_to_answer() {
            let w = Sources::new().await;
            w.served.set("/rules", RULES);
            w.served.set_delay("/rules", Duration::from_secs(3));
            w.include_rules();
            let begun = Instant::now();
            let (mut daemon, _errors) = spawn_command_reading_stderr(w.start());
            assert!(
                begun.elapsed() >= Duration::from_millis(2900),
                "it came up after {:?}",
                begun.elapsed()
            );
            let api = api_up(&daemon);
            assert!(rules(api).contains("DOMAIN,included.test,REJECT"));
            stop(&mut daemon, api);
        }

        /// The lock is tried before there is a log. When none can be had the
        /// start goes on without one, as it does when it has nothing to wait
        /// for, and says so once the log exists.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_start_that_cannot_lock_the_data_directory_says_so_once_it_has_a_log() {
            let w = Sources::new().await;
            // where the lock file would be there is a directory, which cannot be opened as one
            std::fs::create_dir_all(w.data().join("rurge.lock")).unwrap();
            w.served.set("/rules", RULES);
            w.include_rules();
            let logs = w.dir.path().join("logs");
            let mut cmd = w.start();
            log_to(&mut cmd, &logs);
            let (mut daemon, errors) = spawn_command_reading_stderr(cmd);
            stderr_up_to(&errors, WAITING);
            let api = api_up(&daemon);
            assert!(rules(api).contains("DOMAIN,included.test,REJECT"));
            stop(&mut daemon, api);
            let log = log_text(&logs);
            let said = lines_with(&log, "the data directory is not locked");
            assert_eq!(said.len(), 1, "{log}");
            assert!(said[0].contains(" WARN "), "{said:?}");
        }

        // ---------------------------------------------------------------
        // a start that ends before it has a log

        /// A profile that still does not load once the sources have been
        /// tried ends the start as ever, and puts back what a crashed run
        /// left behind, with the lock that was taken for the downloads.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_profile_that_does_not_load_after_the_wait_restores_a_crashed_system_proxy() {
            let w = Sources::new().await;
            let data = crashed_with_the_system_proxy_on(w.dir.path());
            w.served.set("/managed", "[Rule]\nFINAL,DIRECT\n");
            w.served.set_status("/managed", 500);
            w.point_at("/managed");
            let gave = gives_up(w.start());
            assert_eq!(gave.code, Some(2), "{}", gave.stderr);
            assert!(gave.stderr.contains(WAITING), "{}", gave.stderr);
            assert!(gave.stderr.contains("http status 500"), "{}", gave.stderr);
            assert_restored(&data, &gave.stderr);
        }

        /// The downloads write to the cache, which one instance at a time
        /// may: the data directory is locked before anything is asked for.
        /// The instance that holds it has the system proxy, and the backup
        /// in the directory is its own: the start that is refused leaves
        /// both as they are.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_start_that_must_wait_refuses_a_data_directory_another_instance_holds() {
            let w = Sources::new().await;
            let first = w.dir.path().join("first.conf");
            std::fs::write(
                &first,
                "[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nloglevel = warning\n[Rule]\nFINAL,DIRECT\n",
            )
            .unwrap();
            std::fs::create_dir_all(w.data()).unwrap();
            let proxy = sysproxy_file(&w.data());
            std::fs::write(&proxy, ORIGINAL_PROXY).unwrap();
            let holder = spawn_daemon_full(&first, &w.data(), false, None, &["--system-proxy"]);
            wait_for_line(&holder, "system proxy enabled: ");
            // up: a start writes `state.json` once more on its way to saying so
            wait_for_line(&holder, "rurge ");
            let applied = std::fs::read_to_string(&proxy).unwrap();
            assert_ne!(applied, ORIGINAL_PROXY, "the holder owns the settings");
            let state = std::fs::read_to_string(w.data().join("state.json")).unwrap();
            w.served.set("/managed", "[Rule]\nFINAL,DIRECT\n");
            w.point_at("/managed");
            let gave = gives_up(w.start());
            assert_eq!(gave.code, Some(1), "{}", gave.stderr);
            assert!(
                gave.stderr.contains("another rurge instance"),
                "{}",
                gave.stderr
            );
            assert!(!gave.stderr.contains(WAITING), "{}", gave.stderr);
            assert_eq!(
                w.served.requests().len(),
                0,
                "nothing is asked for before the lock is had"
            );
            assert!(!gave.stderr.contains("system proxy"), "{}", gave.stderr);
            assert_eq!(std::fs::read_to_string(&proxy).unwrap(), applied);
            assert_eq!(
                std::fs::read_to_string(w.data().join("state.json")).unwrap(),
                state,
                "the holder's backup is still there for it to restore"
            );
        }

        /// An override that cannot be applied ends the start as ever, once the
        /// sources have been waited for: it is applied to the profile the
        /// start goes on with and to no other, so the wait is made. What a
        /// crashed run left behind is put back.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn an_override_that_cannot_be_applied_after_the_wait_restores_a_crashed_system_proxy()
        {
            let w = Sources::new().await;
            let data = crashed_with_the_system_proxy_on(w.dir.path());
            let port = free_tcp_port();
            w.served.set("/rules", RULES);
            w.write(&format!(
                "[General]\n{API_GENERAL}\n[Proxy]\nX = external, exec = /no/such/program, local-port = {port}\n[Rule]\n#!include {}\nFINAL,DIRECT\n",
                w.url("/rules")
            ));
            let mut cmd = w.start();
            cmd.args(["--listen-socks5", &format!("127.0.0.1:{port}")]);
            let gave = gives_up(cmd);
            assert_eq!(gave.code, Some(2), "{}", gave.stderr);
            assert!(gave.stderr.contains(WAITING), "{}", gave.stderr);
            assert!(
                gave.stderr.contains(&format!(
                    "error: --listen-socks5: port {port} is the `local-port` of an `external` policy\n"
                )),
                "{}",
                gave.stderr
            );
            assert!(w.served.hits("/rules") >= 1, "the include was downloaded");
            assert_restored(&data, &gave.stderr);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_log_file_that_cannot_be_opened_after_the_wait_restores_a_crashed_system_proxy() {
            let w = Sources::new().await;
            let data = crashed_with_the_system_proxy_on(w.dir.path());
            w.served.set("/rules", RULES);
            w.include_rules();
            let mut cmd = w.start();
            cmd.arg("--log-file")
                .arg(log_file_that_cannot_be_opened(w.dir.path()));
            let gave = gives_up(cmd);
            assert_eq!(gave.code, Some(2), "{}", gave.stderr);
            assert!(gave.stderr.contains(WAITING), "{}", gave.stderr);
            assert!(
                gave.stderr.contains("error: cannot open log file"),
                "{}",
                gave.stderr
            );
            assert!(w.served.hits("/rules") >= 1, "the include was downloaded");
            assert_restored(&data, &gave.stderr);
        }

        /// The commands that talk to the daemon find it where the profile says,
        /// and a managed profile says so in its copy, which is in the data
        /// directory. No daemon is there to answer: the address they tried is
        /// the copy's.
        #[test]
        fn the_commands_that_talk_to_the_daemon_read_its_address_from_the_copy() {
            let dir = tempfile::tempdir().unwrap();
            let link = Url::parse("https://sources.example/profile.conf").unwrap();
            let data = dir.path().join("data");
            let api = free_tcp_port();
            rurge_net::testing::seed_cache(
                &data,
                &link,
                managed_text(&link, "interval=3600", api, "").as_bytes(),
                SystemTime::now() - TWO_HOURS,
            );
            let pointer = dir.path().join("managed.conf");
            std::fs::write(&pointer, format!("#!MANAGED-CONFIG {link}\n")).unwrap();
            for command in ["status", "reload", "stop"] {
                rurge()
                    .args([command, "-c"])
                    .arg(&pointer)
                    .arg("--data-dir")
                    .arg(&data)
                    .assert()
                    .code(1)
                    .stderr(predicate::str::contains(format!(
                        "cannot reach rurge at http://127.0.0.1:{api}"
                    )));
            }
            // without the copy there is no address to find, and no directory is made
            let nothing = dir.path().join("nothing");
            rurge()
                .args(["status", "-c"])
                .arg(&pointer)
                .arg("--data-dir")
                .arg(&nothing)
                .assert()
                .code(2)
                .stderr(predicate::str::contains("http-api is not configured"));
            assert!(!nothing.exists());
        }

        /// A mistake in the user's own file is the user's to mend: no update
        /// is fetched to cover it, and the start says which text is in
        /// effect.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_users_own_mistake_ends_the_start_without_an_update_to_cover_it() {
            let w = Sources::new().await;
            let copy = managed_text(&w.url("/managed"), "interval=3600", free_tcp_port(), "");
            w.seed("/managed", &copy, TWO_HOURS);
            w.served.set("/managed", copy);
            // written after the copy was checked, and with a rule for a policy
            // that nothing defines
            w.write(&format!(
                "#!MANAGED-CONFIG {} interval=3600\n[General]\n[Rule]\nDOMAIN,a.test,NoSuchPolicy\nFINAL,DIRECT\n",
                w.url("/managed")
            ));
            let gave = gives_up(w.start());
            assert_eq!(gave.code, Some(2), "{}", gave.stderr);
            assert!(gave.stderr.contains("E0007"), "{}", gave.stderr);
            assert!(gave.stderr.contains("I0004"), "{}", gave.stderr);
            assert!(!gave.stderr.contains(WAITING), "{}", gave.stderr);
            assert_eq!(w.served.requests().len(), 0, "no update was asked for");
        }

        // ---------------------------------------------------------------
        // strict

        /// The update `strict` requires is not made by the time the daemon
        /// comes up (the server takes three seconds to say no): it refuses
        /// sessions from the first one, with the reason the wait ended with,
        /// and says so once. The API goes on as ever. The update the daemon
        /// makes on its own fails as well, and that is no news.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_start_that_could_not_make_a_strict_update_refuses_sessions_from_the_first_one() {
            let w = Sources::new().await;
            let (target, hello) = a_target().await;
            let api = free_tcp_port();
            let copy = managed_text(&w.url("/managed"), "interval=60 strict=true", api, "");
            w.seed("/managed", &copy, TWO_HOURS);
            w.served.set("/managed", copy);
            w.served.set_status("/managed", 500);
            w.served.set_delay("/managed", Duration::from_secs(3));
            w.point_at("/managed");
            let logs = w.dir.path().join("logs");
            let mut cmd = w.start();
            log_to(&mut cmd, &logs);
            let (daemon, _errors) = spawn_command_reading_stderr(cmd);
            // the first session, right after the listening lines
            let refused = http_get(daemon.http, &hello);
            assert!(refused.starts_with("HTTP/1.1 502"), "{refused}");
            assert!(refused.contains(rurge_engine::REFUSED_STRICT), "{refused}");
            up(&daemon);
            assert_eq!(
                api_call(api, "GET", "/v1/outbound", "k", None),
                (200, r#"{"mode":"rule"}"#.to_string())
            );
            // the daemon's own attempt fails three seconds after it began
            wait_for("the daemon's own attempt to fail", 20, || {
                lines_with(&log_text(&logs), "resource fetch failed")
                    .iter()
                    .any(|line| line.contains("managed profile"))
            });
            // The sources are looked at once a second. Two seconds and a half
            // are two looks and a half, at which a second line would have
            // been written.
            std::thread::sleep(Duration::from_millis(2500));
            let log = log_text(&logs);
            let refusals = lines_with(&log, REFUSING);
            assert_eq!(refusals.len(), 1, "{log}");
            assert!(refusals[0].contains("http status 500"), "{refusals:?}");
            assert!(lines_with(&log, ACCEPTING).is_empty(), "{log}");
            assert!(
                target.requests().is_empty(),
                "no session reached the target"
            );
        }

        /// Offline a strict update that is due cannot be made: sessions are
        /// refused from the first one, and nobody is asked.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn offline_a_strict_update_that_is_due_refuses_sessions_from_the_first_one() {
            let w = Sources::new().await;
            let (target, hello) = a_target().await;
            let api = free_tcp_port();
            let copy = managed_text(&w.url("/managed"), "interval=60 strict=true", api, "");
            w.seed("/managed", &copy, TWO_HOURS);
            w.served.set("/managed", copy);
            w.point_at("/managed");
            let logs = w.dir.path().join("logs");
            let mut cmd = rurge_run(&w.conf(), &w.data());
            log_to(&mut cmd, &logs);
            let (mut daemon, _errors) = spawn_command_reading_stderr(cmd);
            let refused = http_get(daemon.http, &hello);
            assert!(refused.starts_with("HTTP/1.1 502"), "{refused}");
            assert!(refused.contains(rurge_engine::REFUSED_STRICT), "{refused}");
            up(&daemon);
            assert_eq!(
                api_call(api, "GET", "/v1/outbound", "k", None),
                (200, r#"{"mode":"rule"}"#.to_string())
            );
            // The listing says why, although no update has failed: offline
            // none is made.
            let item = managed_item(api);
            assert_eq!(item["suspended"], true, "{item}");
            assert_eq!(
                item["error"],
                "offline mode: the update cannot be attempted"
            );
            wait_for("the refusal to be logged", 10, || {
                !lines_with(&log_text(&logs), REFUSING).is_empty()
            });
            // The sources are looked at as the loop begins and once a second
            // after: a second and a half is one look more, at which a second
            // line would have been written.
            std::thread::sleep(Duration::from_millis(1500));
            let refusals = lines_with(&log_text(&logs), REFUSING);
            assert_eq!(refusals.len(), 1, "{refusals:?}");
            assert!(refusals[0].contains("offline mode"), "{refusals:?}");
            stop(&mut daemon, api);
            assert!(target.requests().is_empty());
            assert_eq!(w.served.requests().len(), 0, "offline asks nobody");
        }

        /// The way out the user has: the update that `strict` requires is the
        /// one the line of the local file asks for while that file is in
        /// effect, and removing `strict` from it ends the refusal at the
        /// reload, which an edit that keeps it does not. Putting it back
        /// begins one, in a daemon that was accepting sessions: the update
        /// is as overdue as it was.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn strict_in_the_local_file_ends_a_refusal_and_begins_one_at_the_reload() {
            let w = Sources::new().await;
            let (_target, hello) = a_target().await;
            let api = free_tcp_port();
            let copy = managed_text(&w.url("/managed"), "interval=60 strict=true", api, "");
            w.seed("/managed", &copy, TWO_HOURS);
            w.served.set("/managed", copy);
            w.served.set_status("/managed", 500);
            let local = |line: &str| {
                format!(
                    "#!MANAGED-CONFIG {} {line}\n[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nhttp-api = k@127.0.0.1:{api}\nloglevel = warning\n[Proxy]\n[Rule]\nFINAL,DIRECT\n",
                    w.url("/managed")
                )
            };
            // a whole profile written after the copy was checked, whose update
            // is overdue and fails
            w.write(&local("interval=60 strict=true"));
            let logs = w.dir.path().join("logs");
            let mut cmd = w.start();
            log_to(&mut cmd, &logs);
            let (mut daemon, _errors) = spawn_command_reading_stderr(cmd);
            up(&daemon);
            let refused = http_get(daemon.http, &hello);
            assert!(refused.contains(rurge_engine::REFUSED_STRICT), "{refused}");
            let reload = || {
                let (status, body) = api_call(api, "POST", "/v1/profiles/reload", "k", Some("{}"));
                assert!(status == 200 && body.contains("\"ok\":true"), "{body}");
            };
            // an edit that keeps `strict` leaves the refusal: a look is made
            // every second, and two of them are the margin
            w.write(&local("interval=60 strict=true"));
            reload();
            std::thread::sleep(Duration::from_millis(2100));
            let refused = http_get(daemon.http, &hello);
            assert!(refused.contains(rurge_engine::REFUSED_STRICT), "{refused}");
            // and the one that removes it ends it
            w.write(&local("interval=60"));
            reload();
            wait_for("sessions to be accepted again", 10, || {
                http_get(daemon.http, &hello).ends_with("hi from target")
            });
            wait_for("the line that says so", 10, || {
                lines_with(&log_text(&logs), ACCEPTING).len() == 1
            });
            let log = log_text(&logs);
            assert_eq!(lines_with(&log, REFUSING).len(), 1, "{log}");
            // and the one that puts it back begins a refusal, which is said again
            w.write(&local("interval=60 strict=true"));
            reload();
            wait_for("sessions to be refused again", 10, || {
                http_get(daemon.http, &hello).contains(rurge_engine::REFUSED_STRICT)
            });
            wait_for("the line that says so", 10, || {
                lines_with(&log_text(&logs), REFUSING).len() == 2
            });
            let log = log_text(&logs);
            let refusals = lines_with(&log, REFUSING);
            assert!(
                refusals.iter().all(|line| line.contains("http status 500")),
                "{refusals:?}"
            );
            assert_eq!(lines_with(&log, ACCEPTING).len(), 1, "{log}");
            stop(&mut daemon, api);
        }

        /// The update falls due while the daemon runs, and fails: from then
        /// on sessions are refused, which the log says once. Until then they
        /// were accepted: the copy was not an interval old when the daemon
        /// came up.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_refusal_begins_when_the_update_falls_due_and_fails_while_the_daemon_runs() {
            let w = Sources::new().await;
            let (_target, hello) = a_target().await;
            let api = free_tcp_port();
            let copy = managed_text(&w.url("/managed"), "interval=60 strict=true", api, "");
            // Checked half a minute ago and due at a minute: the daemon has
            // half a minute to come up and serve a session before the update
            // is owed, which is wide for a machine that starts every daemon
            // of this module at once. The update is made later than that by
            // up to a tenth of the time that was left: three seconds.
            w.seed("/managed", &copy, Duration::from_secs(30));
            w.served.set("/managed", copy);
            w.served.set_status("/managed", 500);
            w.point_at("/managed");
            let logs = w.dir.path().join("logs");
            let mut cmd = w.start();
            log_to(&mut cmd, &logs);
            let (mut daemon, _errors) = spawn_command_reading_stderr(cmd);
            let first = http_get(daemon.http, &hello);
            assert!(
                first.ends_with("hi from target"),
                "the first session did not pass: {first}"
            );
            up(&daemon);
            wait_for("sessions to be refused", 60, || {
                http_get(daemon.http, &hello).contains(rurge_engine::REFUSED_STRICT)
            });
            wait_for("the line that says so", 10, || {
                !lines_with(&log_text(&logs), REFUSING).is_empty()
            });
            let log = log_text(&logs);
            let refusals = lines_with(&log, REFUSING);
            assert_eq!(refusals.len(), 1, "{log}");
            assert!(refusals[0].contains("http status 500"), "{refusals:?}");
            assert!(lines_with(&log, ACCEPTING).is_empty(), "{log}");
            stop(&mut daemon, api);
        }

        /// A refusal that began because the update did not finish ends with
        /// the next update that works, without a restart, and says so once.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_refusal_ends_when_the_next_update_works() {
            let w = Sources::new().await;
            let (_target, hello) = a_target().await;
            let api = free_tcp_port();
            let line = "interval=60 strict=true";
            let old = managed_text(&w.url("/managed"), line, api, "");
            let new = managed_text(&w.url("/managed"), line, api, "DOMAIN,new.test,REJECT\n");
            w.seed("/managed", &old, TWO_HOURS);
            w.served.set("/managed", old);
            w.served.set_status("/managed", 500);
            w.served.set_delay("/managed", Duration::from_secs(3));
            w.point_at("/managed");
            // The first request, the one the start makes, is on its way with
            // the answer it was given. Those after it are told that the
            // update works, three seconds later.
            let served = w.served.clone();
            let flip = tokio::spawn(async move {
                let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
                while served.hits("/managed") == 0 && tokio::time::Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                served.set("/managed", new);
                served.set_status("/managed", 200);
            });
            let logs = w.dir.path().join("logs");
            let mut cmd = w.start();
            log_to(&mut cmd, &logs);
            let (mut daemon, _errors) = spawn_command_reading_stderr(cmd);
            flip.await.unwrap();
            // That it came up refusing is what its log says: a session sent
            // now would race the update that is on its way.
            wait_for("sessions to be accepted again", 30, || {
                http_get(daemon.http, &hello).ends_with("hi from target")
            });
            wait_for("the line that says so", 10, || {
                lines_with(&log_text(&logs), ACCEPTING).len() == 1
            });
            let log = log_text(&logs);
            assert_eq!(lines_with(&log, REFUSING).len(), 1, "{log}");
            wait_for("the new version", 30, || {
                rules(api).contains("DOMAIN,new.test,REJECT")
            });
            stop(&mut daemon, api);
        }

        // ---------------------------------------------------------------
        // the running daemon follows its sources

        /// A new version of the managed profile that arrives while the daemon
        /// runs is taken without a signal, a request to the API or `--watch`.
        /// The daemon comes up on the copy it has, waiting for nothing, and
        /// the update that is due at once brings the new version, which a
        /// reload puts in effect.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_new_version_of_the_managed_profile_is_taken_without_being_asked() {
            let w = Sources::new().await;
            let api = free_tcp_port();
            let line = "interval=60";
            let old = managed_text(&w.url("/managed"), line, api, "DOMAIN,old.test,REJECT\n");
            let new = managed_text(&w.url("/managed"), line, api, "DOMAIN,new.test,REJECT\n");
            w.seed("/managed", &old, TWO_HOURS);
            w.served.set("/managed", new.clone());
            w.point_at("/managed");
            let logs = w.dir.path().join("logs");
            let mut cmd = w.start();
            log_to(&mut cmd, &logs);
            let (mut daemon, errors) = spawn_command_reading_stderr(cmd);
            up(&daemon);
            // The profile the API shows is the file, which is the new version
            // as soon as it is downloaded; the rules are the generation in
            // use, which is the new one when the daemon has reloaded.
            wait_for("the new version to be in effect", 30, || {
                rules(api).contains("DOMAIN,new.test,REJECT")
            });
            assert_eq!(current(api), new);
            assert!(!rules(api).contains("DOMAIN,old.test,REJECT"));
            stop(&mut daemon, api);
            // It came up on the copy it had: the start waited for nothing, and
            // what put the new version in effect was a reload.
            let said = the_rest(&errors);
            assert!(!said.contains(WAITING), "{said}");
            let log = log_text(&logs);
            assert!(!lines_with(&log, "profile reloaded").is_empty(), "{log}");
        }

        /// The local file was changed after the last update and is in effect
        /// until the next check finds the server well: from then on the copy
        /// is, which the daemon takes without being asked.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_copy_takes_over_from_a_local_file_once_a_check_has_succeeded() {
            let w = Sources::new().await;
            let api = free_tcp_port();
            let line = "interval=60";
            let copy = managed_text(&w.url("/managed"), line, api, "DOMAIN,copy.test,REJECT\n");
            let local = managed_text(&w.url("/managed"), line, api, "DOMAIN,local.test,REJECT\n");
            w.seed("/managed", &copy, TWO_HOURS);
            // the server gives the text the copy has: the check finds nothing new
            w.served.set("/managed", copy.clone());
            // written after the copy was checked
            w.write(&local);
            let logs = w.dir.path().join("logs");
            let mut cmd = w.start();
            log_to(&mut cmd, &logs);
            let (mut daemon, errors) = spawn_command_reading_stderr(cmd);
            up(&daemon);
            wait_for("the copy to take over", 30, || current(api) == copy);
            assert!(rules(api).contains("DOMAIN,copy.test,REJECT"));
            stop(&mut daemon, api);
            // It came up on the local file, waiting for nothing: the copy
            // took over at a reload, which nothing but the check asked for.
            let said = the_rest(&errors);
            assert!(!said.contains(WAITING), "{said}");
            let log = log_text(&logs);
            assert!(!lines_with(&log, "profile reloaded").is_empty(), "{log}");
        }

        // ---------------------------------------------------------------
        // the sources asked for an update through the API

        /// What the links of these tests hold in every place a link can hold a
        /// token. No answer of the two endpoints holds it.
        const TOKEN: &str = "S3CR3T";
        /// Where the managed profile and the included file are on the
        /// server: the token is in the path too.
        const MANAGED_AT: &str = "/S3CR3T/managed";
        const INCLUDED_AT: &str = "/S3CR3T/rules";
        /// Where the managed profile is after its link was rotated.
        const ROTATED_AT: &str = "/S3CR3T/rotated";
        /// What the log says of the sources a failed reload names, which were
        /// never downloaded.
        const NEVER_DOWNLOADED: &str = "sources that were never downloaded";
        /// What a page answered in place of a profile looks like.
        const PAGE: &str =
            "<html><head><title>Sign in</title></head><body>Welcome to the Wi-Fi</body></html>";
        /// What the update of a version that waits for a file says.
        const HELD_BACK: &str = "waiting for the sources this version refers to";

        /// A link to `path` that holds the token in its query.
        fn token_link(w: &Sources, path: &str) -> Url {
            w.url(&format!("{path}?token={TOKEN}"))
        }

        /// The link of the managed profile: its user name and its password hold
        /// the token as well.
        fn managed_link(w: &Sources) -> Url {
            let mut link = token_link(w, MANAGED_AT);
            link.set_username(TOKEN).unwrap();
            link.set_password(Some(TOKEN)).unwrap();
            link
        }

        /// A daemon over the world `w` that logs to `logs`, up.
        fn start_logging(w: &Sources, logs: &Path) -> (Daemon, mpsc::Receiver<String>) {
            let mut cmd = w.start();
            log_to(&mut cmd, logs);
            let (daemon, errors) = spawn_command_reading_stderr(cmd);
            up(&daemon);
            (daemon, errors)
        }

        /// `GET /v1/external_resources`: the items of its list.
        fn listing(api: u16) -> Vec<serde_json::Value> {
            let (status, body) = api_call(api, "GET", "/v1/external_resources", "k", None);
            assert_eq!(status, 200, "{body}");
            assert!(!body.contains(TOKEN), "{body}");
            let list: serde_json::Value = serde_json::from_str(&body).unwrap();
            list["defines"].as_array().expect("a list").clone()
        }

        /// The item of the managed profile, as a user finds the key to update.
        fn managed_item(api: u16) -> serde_json::Value {
            listing(api)
                .into_iter()
                .find(|item| item["type"] == "profile")
                .expect("the listing has the managed profile")
        }

        /// `POST /v1/external_resources/update` for `key`: what the answer maps
        /// each key to.
        fn updated(api: u16, key: &str) -> serde_json::Value {
            let body = serde_json::json!({ "key": key }).to_string();
            let (status, answer) = api_call_within(
                api,
                "POST",
                "/v1/external_resources/update",
                "k",
                Some(&body),
                Duration::from_secs(30),
            );
            assert_eq!(status, 200, "{answer}");
            assert!(!answer.contains(TOKEN), "{answer}");
            serde_json::from_str(&answer).unwrap()
        }

        /// How many times the daemon has said it reloaded the profile.
        fn reloads(logs: &Path) -> usize {
            lines_with(&log_text(logs), "profile reloaded").len()
        }

        /// A new version of the managed profile that is asked for through the
        /// API is taken, and the daemon reloads by itself: the rule is in the
        /// running profile, and the local file is as it was. The copy was
        /// checked a minute ago, so nobody is asked for it before the request.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn an_update_asked_for_through_the_api_is_taken_and_reloaded() {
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
            w.served.set(MANAGED_AT, old);
            let conf = w.write(&format!("#!MANAGED-CONFIG {link}\n"));
            let before = as_it_is(&conf);
            let logs = w.dir.path().join("logs");
            let (mut daemon, _errors) = start_logging(&w, &logs);
            assert!(rules(api).contains("DOMAIN,old.test,REJECT"));
            assert_eq!(
                w.served.requests().len(),
                0,
                "nobody was asked for the copy"
            );

            let item = managed_item(api);
            assert_eq!(item["ready"], true);
            assert!(item.get("error").is_none(), "{item}");
            let key = item["key"].as_str().unwrap().to_string();

            w.served.set(
                MANAGED_AT,
                text("DOMAIN,old.test,REJECT\nDOMAIN,new.test,REJECT\n"),
            );
            assert_eq!(
                updated(api, &key),
                serde_json::json!({ key.as_str(): "success" })
            );
            wait_for("the new version to be in effect", 30, || {
                rules(api).contains("DOMAIN,new.test,REJECT")
            });
            wait_for("the line that says the profile was reloaded", 10, || {
                reloads(&logs) >= 1
            });
            assert_eq!(as_it_is(&conf), before, "the local file was written to");
            stop(&mut daemon, api);
            // all that this online start reached: the profile it was asked to
            // update, and the two GeoIP databases, which it asks the loopback for
            let managed: BTreeSet<String> = [MANAGED_AT.to_string()].into();
            let databases: BTreeSet<String> = [COUNTRY_DATABASE, ASN_DATABASE]
                .into_iter()
                .map(String::from)
                .collect();
            assert!(asked_for(&w.served).is_subset(&managed));
            assert!(asked_for(&w.geo).is_subset(&databases));
        }

        /// The link of the managed profile is rotated while the daemon runs, and
        /// the reload that is asked for fails: the file names a copy nobody has
        /// downloaded. The daemon downloads that copy, and loads the profile
        /// again when it is here, without a restart and without an interval
        /// running out. The log says so once, and shows nothing of either link
        /// beyond where it goes.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_link_rotated_while_the_daemon_runs_is_downloaded_and_taken() {
            let w = Sources::new().await;
            let api = free_tcp_port();
            let first = managed_link(&w);
            let second = token_link(&w, ROTATED_AT);
            let text = |link: &Url, rules: &str| managed_text(link, "interval=3600", api, rules);
            // the first copy was checked a minute ago, so nobody is asked for it
            rurge_net::testing::seed_cache(
                &w.data(),
                &first,
                text(&first, "DOMAIN,old.test,REJECT\n").as_bytes(),
                SystemTime::now() - Duration::from_secs(60),
            );
            w.served
                .set(ROTATED_AT, text(&second, "DOMAIN,new.test,REJECT\n"));
            w.write(&format!("#!MANAGED-CONFIG {first}\n"));
            let logs = w.dir.path().join("logs");
            let (mut daemon, _errors) = start_logging(&w, &logs);
            assert!(rules(api).contains("DOMAIN,old.test,REJECT"));
            assert_eq!(
                w.served.requests().len(),
                0,
                "nobody was asked for the copy"
            );

            // the link is rotated; the copy it names has never been downloaded
            let conf = w.write(&format!("#!MANAGED-CONFIG {second}\n"));
            let rotated = as_it_is(&conf);
            let (status, body) = api_call(api, "POST", "/v1/profiles/reload", "k", Some("{}"));
            assert_eq!(status, 200, "{body}");
            assert!(body.contains("\"ok\":false"), "{body}");

            wait_for("the copy of the new link to be asked for", 20, || {
                asked_for(&w.served).contains(ROTATED_AT)
            });
            wait_for("the new profile to be in effect", 30, || {
                rules(api).contains("DOMAIN,new.test,REJECT")
            });
            wait_for("the line that says the profile was reloaded", 10, || {
                reloads(&logs) >= 1
            });
            assert!(!rules(api).contains("DOMAIN,old.test,REJECT"));
            assert_eq!(as_it_is(&conf), rotated, "the local file was written to");
            let log = log_text(&logs);
            assert_eq!(lines_with(&log, NEVER_DOWNLOADED).len(), 1, "{log}");
            assert!(!log.contains(TOKEN), "{log}");
            assert!(!log.contains("rotated"), "{log}");
            stop(&mut daemon, api);
            // all that this online start reached: the copy of the new link, and
            // the two GeoIP databases, which it asks the loopback for
            let copies: BTreeSet<String> = [ROTATED_AT.to_string()].into();
            let databases: BTreeSet<String> = [COUNTRY_DATABASE, ASN_DATABASE]
                .into_iter()
                .map(String::from)
                .collect();
            assert_eq!(asked_for(&w.served), copies);
            assert!(asked_for(&w.geo).is_subset(&databases));
        }

        /// The server answers 200 with a page where the profile is meant to be:
        /// it is no profile and is not taken. The answer for the key says why,
        /// the daemon goes on with the rules it has, and the listing keeps the
        /// reason beside the copy that is still there.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_page_where_the_profile_is_meant_to_be_is_refused_and_the_listing_says_why() {
            let w = Sources::new().await;
            let api = free_tcp_port();
            let link = managed_link(&w);
            let old = managed_text(&link, "interval=3600", api, "DOMAIN,old.test,REJECT\n");
            rurge_net::testing::seed_cache(
                &w.data(),
                &link,
                old.as_bytes(),
                SystemTime::now() - Duration::from_secs(60),
            );
            w.served.set(MANAGED_AT, old.clone());
            w.write(&format!("#!MANAGED-CONFIG {link}\n"));
            let logs = w.dir.path().join("logs");
            let (mut daemon, _errors) = start_logging(&w, &logs);
            let key = managed_item(api)["key"].as_str().unwrap().to_string();

            w.served.set(MANAGED_AT, PAGE);
            let answer = updated(api, &key);
            let said = answer[key.as_str()]
                .as_str()
                .expect("the key is answered")
                .to_string();
            assert!(said.starts_with("does not load: "), "{said}");
            assert!(!said.contains("Welcome"), "the page is quoted: {said}");
            // the rules are the old ones, and so is the profile the file holds
            assert!(rules(api).contains("DOMAIN,old.test,REJECT"));
            assert_eq!(current(api), old);
            let item = managed_item(api);
            assert_eq!(item["error"], said.as_str());
            assert_eq!(item["ready"], true, "the copy it had stays");
            assert!(item.get("suspended").is_none(), "{item}");
            stop(&mut daemon, api);
        }

        /// The new version names a file that was never downloaded: the update
        /// says it waits for it, and when the file is here the version is taken
        /// with it, by one reload. The version is not taken with the file
        /// missing and the file filled in a few seconds later.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_version_that_names_a_file_never_downloaded_waits_for_it_and_is_taken_with_it() {
            let w = Sources::new().await;
            let api = free_tcp_port();
            let link = managed_link(&w);
            let included = token_link(&w, INCLUDED_AT);
            let text = |rules: &str| managed_text(&link, "interval=3600", api, rules);
            let old = text("DOMAIN,old.test,REJECT\n");
            rurge_net::testing::seed_cache(
                &w.data(),
                &link,
                old.as_bytes(),
                SystemTime::now() - Duration::from_secs(60),
            );
            w.served.set(MANAGED_AT, old);
            w.served.set(INCLUDED_AT, RULES);
            // Slower than the quiet second the daemon waits after a source has
            // moved: a version taken without its file would be in the rules
            // for a while, and the file would come as a reload of its own.
            w.served.set_delay(INCLUDED_AT, Duration::from_millis(2500));
            w.write(&format!("#!MANAGED-CONFIG {link}\n"));
            let logs = w.dir.path().join("logs");
            let (mut daemon, _errors) = start_logging(&w, &logs);
            let key = managed_item(api)["key"].as_str().unwrap().to_string();

            w.served.set(
                MANAGED_AT,
                text(&format!("#!include {included}\nDOMAIN,new.test,REJECT\n")),
            );
            assert_eq!(
                updated(api, &key),
                serde_json::json!({ key.as_str(): HELD_BACK })
            );
            wait_for("the rules of the version and of the file", 30, || {
                let now = rules(api);
                let version = now.contains("DOMAIN,new.test,REJECT");
                let file = now.contains("DOMAIN,included.test,REJECT");
                assert!(!version || file, "the version without its file: {now}");
                version && file
            });
            wait_for("the first reload to be logged", 10, || reloads(&logs) >= 1);
            // The one fixed wait of these tests: that a second reload does not
            // come. It would come a quiet second (the time the sources wait for
            // another move) after a version that was reported by itself, and
            // the daemon looks at them once a second; three quiet seconds are
            // three chances for the file and the profile to have been taken
            // apart, and half a second more is the margin.
            std::thread::sleep(Duration::from_millis(3500));
            assert_eq!(reloads(&logs), 1, "{}", log_text(&logs));
            stop(&mut daemon, api);
        }

        /// The way out of a refusal that needs no editing: the update that
        /// `strict` requires fails and sessions are refused; once the server is
        /// well, the update asked for through the API is the one that works, and
        /// sessions pass again within seconds. The daemon's own next attempt is a
        /// minute away, so nothing but the request can have done it.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_way_out_of_a_refusal_is_an_update_asked_for_through_the_api() {
            let w = Sources::new().await;
            let (_target, hello) = a_target().await;
            let api = free_tcp_port();
            let link = managed_link(&w);
            let copy = managed_text(&link, "interval=60 strict=true", api, "");
            rurge_net::testing::seed_cache(
                &w.data(),
                &link,
                copy.as_bytes(),
                SystemTime::now() - TWO_HOURS,
            );
            w.served.set(MANAGED_AT, copy);
            w.served.set_status(MANAGED_AT, 500);
            w.write(&format!("#!MANAGED-CONFIG {link}\n"));
            let logs = w.dir.path().join("logs");
            let (mut daemon, _errors) = start_logging(&w, &logs);
            let refused = http_get(daemon.http, &hello);
            assert!(refused.contains(rurge_engine::REFUSED_STRICT), "{refused}");
            // The daemon's own attempt has failed too, and its next is a
            // minute away: from here on nothing but a request ends the
            // refusal. The listing says why sessions are refused.
            wait_for("the daemon's own attempt to fail", 20, || {
                lines_with(&log_text(&logs), "resource fetch failed")
                    .iter()
                    .any(|line| line.contains("managed profile"))
            });
            let item = managed_item(api);
            assert_eq!(item["suspended"], true, "{item}");
            assert_eq!(item["error"], "http status 500");
            assert_eq!(item["ready"], true);

            w.served.set_status(MANAGED_AT, 200);
            let key = item["key"].as_str().unwrap().to_string();
            assert_eq!(
                updated(api, &key),
                serde_json::json!({ key.as_str(): "success" })
            );
            wait_for("sessions to be accepted again", 10, || {
                http_get(daemon.http, &hello).ends_with("hi from target")
            });
            wait_for("the line that says so", 10, || {
                lines_with(&log_text(&logs), ACCEPTING).len() == 1
            });
            let log = log_text(&logs);
            assert_eq!(lines_with(&log, REFUSING).len(), 1, "{log}");
            let item = managed_item(api);
            assert!(item.get("suspended").is_none(), "{item}");
            assert!(item.get("error").is_none(), "{item}");
            stop(&mut daemon, api);
        }

        /// The local file was edited after the last update and is in effect
        /// from the reload on; a check that finds the server well, even one that
        /// answers "not modified", ends that, and the daemon reloads by itself.
        /// The start downloads the copy itself, so it has the validators a
        /// seeded cache would not have.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_local_file_edited_after_the_last_update_gives_way_to_the_next_check() {
            let w = Sources::new().await;
            let api = free_tcp_port();
            let link = managed_link(&w);
            // no `interval=` in the line: nothing is due for a day, so after
            // the start the server is asked only by the request
            let profile = |rules: &str| {
                format!(
                    "#!MANAGED-CONFIG {link}\n[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nhttp-api = k@127.0.0.1:{api}\nloglevel = warning\n[Proxy]\n[Rule]\n{rules}FINAL,DIRECT\n"
                )
            };
            w.served
                .set(MANAGED_AT, profile("DOMAIN,copy.test,REJECT\n"));
            w.write(&profile("DOMAIN,local.test,REJECT\n"));
            let logs = w.dir.path().join("logs");
            let mut cmd = w.start();
            log_to(&mut cmd, &logs);
            let (mut daemon, errors) = spawn_command_reading_stderr(cmd);
            stderr_up_to(&errors, WAITING);
            up(&daemon);
            // the copy was checked after the file was written: it is the profile
            let now = rules(api);
            assert!(now.contains("DOMAIN,copy.test,REJECT"), "{now}");
            assert!(!now.contains("DOMAIN,local.test,REJECT"), "{now}");

            // an edit is in effect from the reload on: the file is newer
            w.write(&profile(
                "DOMAIN,local.test,REJECT\nDOMAIN,edited.test,REJECT\n",
            ));
            let (status, body) = api_call(api, "POST", "/v1/profiles/reload", "k", Some("{}"));
            assert!(status == 200 && body.contains("\"ok\":true"), "{body}");
            let now = rules(api);
            assert!(now.contains("DOMAIN,edited.test,REJECT"), "{now}");
            assert!(!now.contains("DOMAIN,copy.test,REJECT"), "{now}");

            // the server answers "not modified" to the request: the check
            // succeeded, and that ends the file's precedence
            let key = managed_item(api)["key"].as_str().unwrap().to_string();
            let asked_before = w.served.hits(MANAGED_AT);
            assert_eq!(
                updated(api, &key),
                serde_json::json!({ key.as_str(): "success" })
            );
            let asked_since: Vec<_> = w
                .served
                .requests()
                .into_iter()
                .filter(|request| request.path == MANAGED_AT)
                .skip(asked_before)
                .collect();
            assert!(!asked_since.is_empty());
            assert!(
                asked_since
                    .iter()
                    .all(|request| request.header("if-none-match").is_some()),
                "{asked_since:?}"
            );
            wait_for("the copy to take over again", 30, || {
                let now = rules(api);
                now.contains("DOMAIN,copy.test,REJECT")
                    && !now.contains("DOMAIN,edited.test,REJECT")
            });
            wait_for("a further reload to be logged", 10, || reloads(&logs) >= 2);
            stop(&mut daemon, api);
        }

        /// A daemon that does not go to the network lists what its cache has of
        /// the sources of the profile, with no GeoIP database to list, and
        /// every update it is asked for says that nothing is downloaded. The
        /// server is not asked at all.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn offline_the_endpoints_list_the_cache_and_update_nothing() {
            let w = Sources::new().await;
            let api = free_tcp_port();
            let link = managed_link(&w);
            let included = token_link(&w, INCLUDED_AT);
            let copy = managed_text(
                &link,
                "interval=3600",
                api,
                &format!("#!include {included}\n"),
            );
            let checked = SystemTime::now() - Duration::from_secs(60);
            rurge_net::testing::seed_cache(&w.data(), &link, copy.as_bytes(), checked);
            rurge_net::testing::seed_cache(&w.data(), &included, RULES.as_bytes(), checked);
            w.served.set(MANAGED_AT, copy);
            w.served.set(INCLUDED_AT, RULES);
            w.write(&format!("#!MANAGED-CONFIG {link}\n"));
            let (mut daemon, _errors) =
                spawn_command_reading_stderr(rurge_run(&w.conf(), &w.data()));
            up(&daemon);

            let items = listing(api);
            let kinds: Vec<&str> = items
                .iter()
                .map(|item| item["type"].as_str().unwrap())
                .collect();
            assert_eq!(kinds, ["profile", "include"], "{items:?}");
            assert!(items.iter().all(|item| item["ready"] == true), "{items:?}");
            assert!(
                items.iter().all(|item| item.get("error").is_none()),
                "{items:?}"
            );
            let keys: Vec<String> = items
                .iter()
                .map(|item| item["key"].as_str().unwrap().to_string())
                .collect();
            let offline = "offline mode: nothing is downloaded";
            assert_eq!(
                updated(api, "all"),
                serde_json::json!({ keys[0].as_str(): offline, keys[1].as_str(): offline })
            );
            assert_eq!(
                updated(api, &keys[0]),
                serde_json::json!({ keys[0].as_str(): offline })
            );
            stop(&mut daemon, api);
            assert_eq!(w.served.requests().len(), 0, "offline asks nobody");
            assert_eq!(w.geo.requests().len(), 0, "offline asks nobody");
        }
    }

    /// The daemon and the network the machine is on (phase 3 M1). The network
    /// is a file the test rewrites (`RURGE_NETWORK_BACKEND=file:<path>`), the
    /// system proxy another (`RURGE_SYSTEM_PROXY_BACKEND`, set by `rurge_run`);
    /// nothing here reads or sets what the machine has. What a test waits for
    /// is something the daemon says (a line of its log) or something it shows
    /// (its API, the "system proxy"), never a length of time.
    mod the_network {
        use super::*;
        use serde_json::{Value, json};
        use std::path::PathBuf;

        const LISTENERS: &str =
            "http-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\nhttp-api = k@127.0.0.1:0";

        /// The machine on a Wi-Fi network it has joined. `run::enhanced_mode`
        /// starts daemons on these networks as well, so the helpers there see
        /// them (`pub(super)`).
        pub(super) fn wifi(ssid: &str) -> Value {
            json!({
                "primary": { "interface": "wlan0", "kind": "wifi", "routers": ["192.0.2.1"] },
                "wifi": { "interface": "wlan0", "ssid": ssid },
                "dns": ["192.0.2.53"],
                "addresses": ["192.0.2.10"],
            })
        }

        /// The machine on a cable.
        pub(super) fn cable() -> Value {
            json!({
                "primary": { "interface": "eth0", "kind": "wired", "routers": ["198.51.100.1"] },
                "dns": ["198.51.100.53"],
                "addresses": ["198.51.100.10"],
            })
        }

        /// One test's world: a directory with the profile, the data directory
        /// and the file that says which network the machine is on.
        pub(super) struct World {
            dir: tempfile::TempDir,
        }

        impl World {
            pub(super) fn on(network: &Value) -> World {
                let world = World {
                    dir: tempfile::tempdir().unwrap(),
                };
                world.move_to(network);
                world
            }

            fn network(&self) -> PathBuf {
                self.dir.path().join("network.json")
            }

            pub(super) fn data(&self) -> PathBuf {
                self.dir.path().join("data")
            }

            /// Writes the profile: `[General]` with `general` after the
            /// listeners and the API, then `rest`. The daemon says what it
            /// does (`notify`: INFO).
            pub(super) fn profile(&self, general: &str, rest: &str) -> PathBuf {
                self.profile_logging("notify", general, rest)
            }

            /// `profile` with the `loglevel` given.
            fn profile_logging(&self, loglevel: &str, general: &str, rest: &str) -> PathBuf {
                let conf = self.dir.path().join("t.conf");
                std::fs::write(
                    &conf,
                    format!("[General]\n{LISTENERS}\nloglevel = {loglevel}\n{general}\n{rest}"),
                )
                .unwrap();
                conf
            }

            /// `rurge run` on this world's network.
            pub(super) fn run(&self, conf: &Path, extra: &[&str]) -> Command {
                let mut cmd = rurge_run(conf, &self.data());
                cmd.args(extra).env(
                    "RURGE_NETWORK_BACKEND",
                    format!("file:{}", self.network().display()),
                );
                cmd
            }

            /// The machine is on `network` from now on.
            pub(super) fn move_to(&self, network: &Value) {
                put_network(&self.network(), network);
            }
        }

        /// The lines of the daemon's log, up to the next one with `needle` in
        /// it; they are all returned, that one last.
        pub(super) fn wait_for_log(daemon: &Daemon, needle: &str) -> Vec<String> {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let mut seen = Vec::new();
            loop {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                let line = daemon.lines.recv_timeout(remaining).unwrap_or_else(|e| {
                    panic!("rurge run never logged `{needle}` ({e:?}); it said {seen:#?}")
                });
                let found = line.contains(needle);
                seen.push(line);
                if found {
                    return seen;
                }
            }
        }

        fn json_of(body: &str) -> Value {
            serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {body}"))
        }

        /// The member a `subnet` group picks now.
        fn chosen(api: u16, group: &str) -> String {
            let path = format!("/v1/policy_groups/select?group_name={group}");
            let (status, body) = api_call(api, "GET", &path, "k", None);
            assert_eq!(status, 200, "{body}");
            json_of(&body)["policy"].as_str().unwrap().to_string()
        }

        /// The servers the resolver asks, as the API lists them.
        fn upstreams(api: u16) -> Vec<String> {
            let (status, body) = api_call(api, "GET", "/v1/dns", "k", None);
            assert_eq!(status, 200, "{body}");
            json_of(&body)["upstreams"]
                .as_array()
                .unwrap()
                .iter()
                .map(|upstream| upstream.as_str().unwrap().to_string())
                .collect()
        }

        /// Whether the daemon says that it has pointed the system proxy at
        /// itself.
        fn system_proxy_is_on(api: u16) -> bool {
            let (status, body) = api_call(api, "GET", "/v1/features/system_proxy", "k", None);
            assert_eq!(status, 200, "{body}");
            json_of(&body)["enabled"].as_bool().unwrap()
        }

        fn ask_for_the_system_proxy(api: u16, on: bool) -> (u16, String) {
            let body = json!({ "enabled": on }).to_string();
            api_call(api, "POST", "/v1/features/system_proxy", "k", Some(&body))
        }

        #[test]
        fn a_network_change_moves_the_subnet_group_of_a_running_daemon() {
            let world = World::on(&wifi("Home"));
            let conf = world.profile(
                "",
                "[Proxy]\nAtHome = http, 127.0.0.1, 1\nAtCafe = http, 127.0.0.1, 2\nElsewhere = http, 127.0.0.1, 3\n\
                 [Proxy Group]\nNet = subnet, SSID:Home = AtHome, SSID:Cafe = AtCafe, default = Elsewhere\n\
                 [Rule]\nFINAL,Net\n",
            );
            let daemon = spawn_command(world.run(&conf, &[]));
            let api = api_port(&daemon);
            // the first generation is built on the network the daemon begins on
            assert_eq!(chosen(api, "Net"), "AtHome");
            world.move_to(&wifi("Cafe"));
            wait_until(
                "the group to follow the machine to the other network",
                || chosen(api, "Net") == "AtCafe",
            );
            world.move_to(&cable());
            wait_until("the group to fall back to its default", || {
                chosen(api, "Net") == "Elsewhere"
            });
            world.move_to(&wifi("Home"));
            wait_until("the group to follow the machine back", || {
                chosen(api, "Net") == "AtHome"
            });
        }

        #[test]
        fn the_ssid_setting_dns_servers_follow_the_network() {
            // two places nobody answers at: only the list of servers is looked at
            let global_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let cafe_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let global = global_socket.local_addr().unwrap();
            let cafe = cafe_socket.local_addr().unwrap();
            let world = World::on(&wifi("Cafe"));
            let conf = world.profile(
                &format!("dns-server = {global}\nipv6 = false"),
                &format!("[Rule]\nFINAL,DIRECT\n[SSID Setting]\nSSID:Cafe dns-server = {cafe}\n"),
            );
            let daemon = spawn_command(world.run(&conf, &[]));
            let api = api_port(&daemon);
            // the first generation is built on the network the daemon begins on
            assert_eq!(upstreams(api), [format!("udp://{cafe}")]);
            world.move_to(&wifi("Home"));
            wait_until("the servers of the profile to come back", || {
                upstreams(api) == [format!("udp://{global}")]
            });
            world.move_to(&wifi("Cafe"));
            wait_until("the servers of the network to be asked again", || {
                upstreams(api) == [format!("udp://{cafe}")]
            });
            drop((global_socket, cafe_socket));
        }

        /// A generation built again for the DNS of a network is the one in use
        /// with that DNS: what the user chose stays, and the profile on the
        /// disk is not read (a reload is the user's to ask for).
        #[test]
        fn a_rebuild_for_the_dns_of_a_network_neither_reads_the_profile_nor_forgets_a_choice() {
            let global_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let cafe_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let global = global_socket.local_addr().unwrap();
            let cafe = cafe_socket.local_addr().unwrap();
            let world = World::on(&wifi("Home"));
            let general = format!("dns-server = {global}\nipv6 = false");
            let body = |rules: &str| {
                format!(
                    "[Proxy]\nA = http, 127.0.0.1, 1\nB = http, 127.0.0.1, 2\n\
                     [Proxy Group]\nPick = select, A, B\n\
                     [Rule]\n{rules}FINAL,Pick\n\
                     [SSID Setting]\nSSID:Cafe dns-server = {cafe}\n"
                )
            };
            let conf = world.profile(&general, &body(""));
            let daemon = spawn_command(world.run(&conf, &[]));
            let api = api_port(&daemon);
            let rules = || -> usize {
                let (status, text) = api_call(api, "GET", "/v1/rules", "k", None);
                assert_eq!(status, 200, "{text}");
                json_of(&text)["rules"].as_array().unwrap().len()
            };
            assert_eq!(upstreams(api), [format!("udp://{global}")]);
            assert_eq!(rules(), 1);
            let (status, text) = api_call(
                api,
                "POST",
                "/v1/policy_groups/select",
                "k",
                Some(r#"{"group_name":"Pick","policy":"B"}"#),
            );
            assert_eq!(status, 200, "{text}");

            // the profile is edited, and not reloaded; the machine moves
            world.profile(&general, &body("DOMAIN,extra.test,REJECT\n"));
            world.move_to(&wifi("Cafe"));
            wait_until("the servers of the network to be asked", || {
                upstreams(api) == [format!("udp://{cafe}")]
            });
            assert_eq!(rules(), 1, "the profile on the disk was read");
            assert_eq!(chosen(api, "Pick"), "B", "the choice was forgotten");

            // a reload is what reads it
            let (status, text) = api_call(api, "POST", "/v1/profiles/reload", "k", Some("{}"));
            assert_eq!(
                (status, text.contains("\"ok\":true")),
                (200, true),
                "{text}"
            );
            assert_eq!(rules(), 2);
            assert_eq!(upstreams(api), [format!("udp://{cafe}")]);
            assert_eq!(chosen(api, "Pick"), "B");
            drop((global_socket, cafe_socket));
        }

        /// The interface is said at INFO. The name of the network, its access
        /// point, its gateways and the machine's addresses say where the user
        /// is: the name and the access point are said at DEBUG and no more, and
        /// the addresses are not said at all.
        #[test]
        fn the_log_says_where_the_machine_is_only_at_debug() {
            let secret_network = json!({
                "primary": { "interface": "wlan0", "kind": "wifi", "routers": ["192.0.2.77"] },
                "wifi": { "interface": "wlan0", "ssid": "Secret-Net", "bssid": "00:00:5e:00:53:af" },
                "dns": ["192.0.2.88"],
                "addresses": ["192.0.2.99"],
            });
            for (loglevel, debug) in [("notify", false), ("info", true)] {
                let world = World::on(&cable());
                let conf = world.profile_logging(loglevel, "", "[Rule]\nFINAL,DIRECT\n");
                let mut daemon = spawn_command(world.run(&conf, &[]));
                let api = api_port(&daemon);
                world.move_to(&secret_network);
                let mut all = wait_for_log(&daemon, "network changed");
                let says = all.last().unwrap().clone();
                assert!(says.contains("wlan0") && says.contains("wifi"), "{says}");
                assert_eq!(api_call(api, "POST", "/v1/stop", "k", Some("{}")).0, 200);
                assert_eq!(wait_for_exit(&mut daemon, 10), Some(0));
                all.extend(printed_to_the_end(&daemon));
                let said = |what: &str| all.iter().any(|line| line.contains(what));
                // what says where the machine is: at DEBUG, and never on the line that tells of the change
                for secret in ["Secret-Net", "00:00:5e:00:53:af", "192.0.2.77"] {
                    assert_eq!(said(secret), debug, "{loglevel}: {secret}: {all:#?}");
                    assert!(!says.contains(secret), "{says}");
                }
                // what the daemon does not need to say
                for secret in ["192.0.2.88", "192.0.2.99"] {
                    assert!(!said(secret), "{loglevel}: {secret}: {all:#?}");
                }
            }
        }

        pub(super) const OFFICE: &str =
            "[Rule]\nFINAL,DIRECT\n[SSID Setting]\nSSID:Office suspend=true\n";

        /// A world whose "system proxy" holds `ORIGINAL_PROXY`.
        pub(super) fn with_a_system_proxy(world: &World) -> PathBuf {
            std::fs::create_dir_all(world.data()).unwrap();
            let file = sysproxy_file(&world.data());
            std::fs::write(&file, ORIGINAL_PROXY).unwrap();
            file
        }

        #[test]
        fn the_system_proxy_pauses_on_a_suspend_network() {
            let world = World::on(&wifi("Home"));
            let conf = world.profile("", OFFICE);
            let file = with_a_system_proxy(&world);
            let daemon = spawn_command(world.run(&conf, &["--system-proxy"]));
            let api = api_port(&daemon);
            wait_for_line(&daemon, "system proxy enabled: ");
            let ours = std::fs::read_to_string(&file).unwrap();
            assert_ne!(ours, ORIGINAL_PROXY);
            assert!(system_proxy_is_on(api));

            // the machine goes to a network that says to leave the system alone
            world.move_to(&wifi("Office"));
            wait_for_log(&daemon, "takeover paused on this network");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
            assert!(!system_proxy_is_on(api), "the real state is told");
            // the pause is in memory only
            let state = read_json(&world.data().join("state.json"));
            assert!(state["system_proxy_backup"].is_null(), "{state}");
            assert_eq!(state["features"]["system_proxy"], false);
            let keys = |value: &Value| -> Vec<String> {
                value.as_object().unwrap().keys().cloned().collect()
            };
            let named_so = |key: &String| key.contains("paus") || key.contains("suspend");
            assert!(!keys(&state).iter().any(named_so), "{state}");
            assert!(!keys(&state["features"]).iter().any(named_so), "{state}");

            // asked for while it lasts: answered, and left for when it ends
            assert_eq!(ask_for_the_system_proxy(api, true), (200, "{}".to_string()));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
            assert!(!system_proxy_is_on(api));

            world.move_to(&wifi("Home"));
            wait_for_log(&daemon, "takeover resumed");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ours);
            assert!(system_proxy_is_on(api));
        }

        /// A start on a network that says to suspend: nothing is set, and
        /// what is asked for from then on is what stands when the pause ends.
        #[test]
        fn the_last_state_asked_for_during_a_pause_is_the_one_that_stands_after_it() {
            let world = World::on(&wifi("Office"));
            let conf = world.profile("", OFFICE);
            let file = with_a_system_proxy(&world);
            let daemon = spawn_command(world.run(&conf, &["--system-proxy"]));
            let api = api_port(&daemon);
            let said = wait_for_log(&daemon, "takeover paused on this network");
            assert!(
                !said
                    .iter()
                    .any(|line| line.contains("system proxy enabled")),
                "{said:#?}"
            );
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
            assert!(!system_proxy_is_on(api));

            // `--system-proxy` was only noted: the pause ends with it set
            world.move_to(&wifi("Home"));
            wait_for_log(&daemon, "takeover resumed");
            let ours = std::fs::read_to_string(&file).unwrap();
            assert_ne!(ours, ORIGINAL_PROXY);
            assert_eq!(
                read_json(&file)["http"],
                format!("127.0.0.1:{}", daemon.http)
            );
            assert!(system_proxy_is_on(api));

            // asked to be off during a pause, it is off when the pause ends
            world.move_to(&wifi("Office"));
            wait_for_log(&daemon, "takeover paused on this network");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
            assert_eq!(
                ask_for_the_system_proxy(api, false),
                (200, "{}".to_string())
            );
            world.move_to(&wifi("Home"));
            wait_for_log(&daemon, "takeover resumed");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
            assert!(!system_proxy_is_on(api));

            // and a pause that follows asks for nothing: it was off before it
            world.move_to(&wifi("Office"));
            wait_for_log(&daemon, "takeover paused on this network");
            world.move_to(&wifi("Home"));
            wait_for_log(&daemon, "takeover resumed");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
            assert!(!system_proxy_is_on(api));
        }

        /// The pause ends with the system proxy as the user last asked for it,
        /// whichever way that differs from what it is: a user who asked for it
        /// off during the pause was answered with success, and it is off when
        /// the pause ends — though the pause could not give the system proxy
        /// back when it began (the system would not take the user's settings),
        /// and it is still pointed at rurge.
        #[test]
        fn a_pause_that_ends_switches_the_system_proxy_off_if_it_is_still_on_and_was_asked_off() {
            let world = World::on(&wifi("Home"));
            let conf = world.profile("", OFFICE);
            let file = with_a_system_proxy(&world);
            let daemon = spawn_command(world.run(&conf, &["--system-proxy"]));
            let api = api_port(&daemon);
            wait_for_line(&daemon, "system proxy enabled: ");

            // The system will not take the user's settings back: where the
            // file is there is a directory, which cannot be written to.
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
            world.move_to(&wifi("Office"));
            let said = wait_for_log(&daemon, "takeover paused on this network");
            assert!(
                said.iter()
                    .any(|line| line.contains("cannot give the system proxy back")),
                "{said:#?}"
            );
            assert!(system_proxy_is_on(api), "it is still pointed at rurge");

            // asked to be off: answered, and left for when the pause ends
            assert_eq!(
                ask_for_the_system_proxy(api, false),
                (200, "{}".to_string())
            );
            assert!(system_proxy_is_on(api));

            // the system takes the settings again, and the machine leaves
            std::fs::remove_dir(&file).unwrap();
            world.move_to(&wifi("Home"));
            wait_for_log(&daemon, "takeover resumed");
            assert_eq!(
                std::fs::read_to_string(&file).ok().as_deref(),
                Some(ORIGINAL_PROXY)
            );
            assert!(!system_proxy_is_on(api));
        }

        /// A generation built again for the DNS of a network says what a
        /// generation says when it is built: a server the resolver cannot use
        /// is a warning on standard error, as it is at the start and in a
        /// reload. Nobody else would say it: the lists of a line of
        /// `[SSID Setting]` are given to a resolver only when that network is
        /// the one the machine is on.
        #[test]
        fn a_rebuild_for_the_dns_of_a_network_prints_what_the_new_generation_says() {
            let global_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let global = global_socket.local_addr().unwrap();
            let world = World::on(&wifi("Home"));
            let conf = world.profile(
                &format!("dns-server = {global}\nipv6 = false"),
                "[Rule]\nFINAL,DIRECT\n[SSID Setting]\nSSID:Cafe encrypted-dns-server = tcp://dns.example/path\n",
            );
            let (daemon, errors) = spawn_command_reading_stderr(world.run(&conf, &[]));
            wait_for_line(&daemon, "rurge ");
            // what the start said is not what is waited for
            while errors.try_recv().is_ok() {}

            world.move_to(&wifi("Cafe"));
            wait_for_log(&daemon, "building it again");
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let warned = loop {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                let line = errors
                    .recv_timeout(left)
                    .expect("the rebuild never printed the warning of its resolver");
                if line.contains("W0026") {
                    break line;
                }
            };
            assert!(warned.starts_with("warning[W0026]: "), "{warned}");
            drop(global_socket);
        }

        /// The lines of `[SSID Setting]` are the profile's, so a reload that
        /// takes one away ends the pause it made, and one that adds it begins
        /// one: the pause follows the profile as well as the network.
        #[test]
        fn a_reload_that_changes_the_ssid_setting_ends_or_begins_the_pause() {
            let world = World::on(&wifi("Office"));
            let conf = world.profile("", OFFICE);
            let file = with_a_system_proxy(&world);
            let daemon = spawn_command(world.run(&conf, &["--system-proxy"]));
            let api = api_port(&daemon);
            wait_for_log(&daemon, "takeover paused on this network");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);

            // a reload of the same profile is no end to it
            let (status, body) = api_call(api, "POST", "/v1/profiles/reload", "k", Some("{}"));
            assert_eq!(
                (status, body.contains("\"ok\":true")),
                (200, true),
                "{body}"
            );
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
            assert!(!system_proxy_is_on(api));

            // the profile does not say to suspend any more
            world.profile("", "[Rule]\nFINAL,DIRECT\n");
            let (status, body) = api_call(api, "POST", "/v1/profiles/reload", "k", Some("{}"));
            assert_eq!(
                (status, body.contains("\"ok\":true")),
                (200, true),
                "{body}"
            );
            wait_for_log(&daemon, "takeover resumed");
            assert_eq!(
                read_json(&file)["http"],
                format!("127.0.0.1:{}", daemon.http)
            );
            assert!(system_proxy_is_on(api));

            // and says it again
            world.profile("", OFFICE);
            let (status, body) = api_call(api, "POST", "/v1/profiles/reload", "k", Some("{}"));
            assert_eq!(
                (status, body.contains("\"ok\":true")),
                (200, true),
                "{body}"
            );
            wait_for_log(&daemon, "takeover paused on this network");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
            assert!(!system_proxy_is_on(api));
        }

        /// A machine that loses its network (it has woken up and not joined
        /// one, the cable is out) is not on another: the network it had
        /// stands. Here that network pauses the takeover: the system proxy
        /// stays the user's, the group stays on the member of that network,
        /// and the same network back is no change.
        #[test]
        fn a_network_that_is_lost_is_not_a_new_network() {
            let world = World::on(&wifi("Office"));
            let conf = world.profile_logging(
                "info",
                "",
                "[Proxy]\nAtOffice = http, 127.0.0.1, 1\nElsewhere = http, 127.0.0.1, 2\n\
                 [Proxy Group]\nNet = subnet, SSID:Office = AtOffice, default = Elsewhere\n\
                 [Rule]\nFINAL,Net\n[SSID Setting]\nSSID:Office suspend=true\n",
            );
            let file = with_a_system_proxy(&world);
            let daemon = spawn_command(world.run(&conf, &["--system-proxy"]));
            let api = api_port(&daemon);
            wait_for_log(&daemon, "takeover paused on this network");
            assert_eq!(chosen(api, "Net"), "AtOffice");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);

            // the network is gone: nothing at all is known of it
            world.move_to(&json!({}));
            let said = wait_for_log(&daemon, "network unknown; the last known network stands");
            let acted = |lines: &[String]| {
                lines
                    .iter()
                    .any(|line| line.contains("network changed") || line.contains("takeover"))
            };
            assert!(!acted(&said), "{said:#?}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
            assert!(!system_proxy_is_on(api));
            assert_eq!(chosen(api, "Net"), "AtOffice", "the group left the network");

            // The same network is back, and nothing happens. What is waited
            // for is the daemon not doing anything: it looks at the file ten
            // times a second and reads the network once a second at most, so
            // the wait leaves a margin of a second and a half; a daemon that
            // is slower than that is not seen to be wrong, and is not wrongly
            // failed either.
            world.move_to(&wifi("Office"));
            std::thread::sleep(Duration::from_millis(2500));
            let said: Vec<String> = daemon.lines.try_iter().collect();
            assert!(!acted(&said), "{said:#?}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL_PROXY);
            assert!(!system_proxy_is_on(api));

            // another network is a change, and ends the pause
            world.move_to(&wifi("Home"));
            let said = wait_for_log(&daemon, "takeover resumed");
            let changes = said
                .iter()
                .filter(|line| line.contains("network changed"))
                .count();
            assert_eq!(changes, 1, "{said:#?}");
            assert_eq!(chosen(api, "Net"), "Elsewhere");
            assert!(system_proxy_is_on(api));
        }

        /// A `RURGE_NETWORK_BACKEND` rurge does not know never becomes the
        /// machine: falling back to it would let a typo in a test read the
        /// real network. The commands that read the network once refuse it
        /// alike.
        #[test]
        fn an_unknown_network_backend_is_refused() {
            let dir = tempfile::tempdir().unwrap();
            let conf = write_conf(dir.path(), API_GENERAL);
            let data = dir.path().join("data");
            let mut cmd = rurge_run(&conf, &data);
            cmd.env("RURGE_NETWORK_BACKEND", "bogus");
            let (code, stderr) = give_up(cmd);
            assert_eq!(code, Some(2), "{stderr}");
            assert!(
                stderr.contains("RURGE_NETWORK_BACKEND") && stderr.contains("file:<path>"),
                "{stderr}"
            );

            for command in [["rule", "match"], ["dns", "lookup"]] {
                let out = rurge_command()
                    .args(command)
                    .arg("-c")
                    .arg(&conf)
                    .arg("example.com")
                    .arg("--no-network")
                    .arg("--data-dir")
                    .arg(&data)
                    .env("RURGE_NETWORK_BACKEND", "bogus")
                    .output()
                    .unwrap();
                let stderr = String::from_utf8_lossy(&out.stderr);
                assert_eq!(out.status.code(), Some(2), "{command:?}: {stderr}");
                assert!(
                    stderr.contains("RURGE_NETWORK_BACKEND") && stderr.contains("file:<path>"),
                    "{command:?}: {stderr}"
                );
            }
        }

        /// The backend can be named by an option as well as by the variable
        /// (the option is hidden; the variable is what it is backed by), and
        /// a value that names nothing is refused in the same way, the same
        /// sentence and the same exit code, by the three commands that read
        /// the network. The option takes the place of the variable: the
        /// one the constructors set names a file, and does not save it.
        #[test]
        fn an_unknown_network_backend_named_by_the_option_is_refused_like_the_variable() {
            let dir = tempfile::tempdir().unwrap();
            let conf = write_conf(dir.path(), API_GENERAL);
            let data = dir.path().join("data");
            let said = "error: unknown RURGE_NETWORK_BACKEND value `bogus` (expected file:<path>)";
            // the line that says why a command ended, and no other
            let sentence = |stderr: &str| {
                stderr
                    .lines()
                    .find(|line| line.starts_with("error: "))
                    .unwrap_or("(no line says error)")
                    .to_string()
            };

            let mut by_variable = rurge_run(&conf, &data);
            by_variable.env("RURGE_NETWORK_BACKEND", "bogus");
            let mut by_option = rurge_run(&conf, &data);
            by_option.args(["--network-backend", "bogus"]);
            for (how, cmd) in [("the variable", by_variable), ("the option", by_option)] {
                let (code, stderr) = give_up(cmd);
                assert_eq!(code, Some(2), "run, {how}: {stderr}");
                assert_eq!(sentence(&stderr), said, "run, {how}: {stderr}");
            }

            for command in [["rule", "match"], ["dns", "lookup"]] {
                for by_option in [false, true] {
                    let mut cmd = rurge_command();
                    cmd.args(command)
                        .arg("-c")
                        .arg(&conf)
                        .arg("example.com")
                        .arg("--no-network")
                        .arg("--data-dir")
                        .arg(&data);
                    if by_option {
                        cmd.args(["--network-backend", "bogus"]);
                    } else {
                        cmd.env("RURGE_NETWORK_BACKEND", "bogus");
                    }
                    let out = cmd.output().unwrap();
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let how = if by_option {
                        "the option"
                    } else {
                        "the variable"
                    };
                    assert_eq!(out.status.code(), Some(2), "{command:?}, {how}: {stderr}");
                    assert_eq!(sentence(&stderr), said, "{command:?}, {how}: {stderr}");
                }
            }
        }

        /// The option names the file the daemon reads the network from, at the
        /// start and for what follows, whatever the variable says. This is how
        /// a `rurge` that an `external` policy starts is given its network: an
        /// external program is started without any variable of the `RURGE_`
        /// kind.
        #[test]
        fn the_network_backend_option_names_the_file_and_beats_the_variable() {
            // the variable's file says Home, the option's says Cafe
            let world = World::on(&wifi("Home"));
            let by_option = world.dir.path().join("by-option.json");
            put_network(&by_option, &wifi("Cafe"));
            let conf = world.profile(
                "",
                "[Proxy]\nAtHome = http, 127.0.0.1, 1\nAtCafe = http, 127.0.0.1, 2\nElsewhere = http, 127.0.0.1, 3\n\
                 [Proxy Group]\nNet = subnet, SSID:Home = AtHome, SSID:Cafe = AtCafe, default = Elsewhere\n\
                 [Rule]\nFINAL,Net\n",
            );
            let option = format!("file:{}", by_option.display());
            let daemon = spawn_command(world.run(&conf, &["--network-backend", &option]));
            let api = api_port(&daemon);
            // the first generation is built on the network of the option ...
            assert_eq!(chosen(api, "Net"), "AtCafe");
            // ... and that file is the one that is followed: the variable's
            // file says Home, which the cable below is not
            put_network(&by_option, &cable());
            wait_until("the group to follow the file of the option", || {
                chosen(api, "Net") == "Elsewhere"
            });
        }

        /// The option is for tests: no `--help` shows it, nor the variable it
        /// is backed by.
        #[test]
        fn the_network_backend_option_is_not_shown_in_the_help() {
            let commands: [&[&str]; 4] = [
                &["run"],
                &["rule", "match"],
                &["dns", "lookup"],
                &["dns", "cache"],
            ];
            for command in commands {
                let out = rurge_command()
                    .args(command)
                    .arg("--help")
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{command:?}");
                let help = String::from_utf8_lossy(&out.stdout);
                // the options beside it are shown
                assert!(help.contains("--data-dir"), "{command:?}: {help}");
                assert!(
                    !help.contains("network-backend") && !help.contains("NETWORK_BACKEND"),
                    "{command:?}: {help}"
                );
            }
        }
    }

    /// The daemon and the processes behind its sessions (phase 3 M2). The
    /// constructors start a daemon that looks no process up, and the one test
    /// here that is about the lookup takes that away. The client whose
    /// process is found is then this very test: it connects to the proxy port
    /// over the loopback, and the daemon finds the socket in the machine's
    /// own table, which it only reads. Every host the profile names is pinned
    /// to the loopback and every port is that of a server of the test, so a
    /// request that no rule turns back stays on the loopback.
    mod processes {
        use super::*;
        use rurge_engine::owner::NOT_IN_TIME;
        use serde_json::Value;
        use std::path::PathBuf;

        /// This test binary, as the daemon finds it. On Windows the path as
        /// the system gives it: a `canonicalize` adds a `\\?\` prefix, which
        /// a rule reads as a UNC path, so it would no longer be this path.
        /// Elsewhere both sides are the canonical path.
        fn this_executable() -> PathBuf {
            let exe = std::env::current_exe().unwrap();
            if cfg!(windows) {
                exe
            } else {
                exe.canonicalize().unwrap()
            }
        }

        /// Whether two paths are the same: without regard to the case of an
        /// ASCII letter on Windows, which is how the rules compare them
        /// there, byte for byte elsewhere.
        fn same_path(a: &str, b: &str) -> bool {
            if cfg!(windows) {
                a.eq_ignore_ascii_case(b)
            } else {
                a == b
            }
        }

        /// The finished requests of the daemon, the newest first.
        fn recent(api: u16) -> Vec<Value> {
            let (status, body) = api_call(api, "GET", "/v1/requests/recent", "k", None);
            assert_eq!(status, 200, "{body}");
            let listed: Value =
                serde_json::from_str(&body).unwrap_or_else(|e| panic!("not JSON ({e}): {body}"));
            listed["requests"].as_array().unwrap().clone()
        }

        /// The finished requests that were made to `host`, the newest first.
        fn records_for(api: u16, host: &str) -> Vec<Value> {
            let prefix = format!("{host}:");
            recent(api)
                .into_iter()
                .filter(|record| {
                    record["dst"]
                        .as_str()
                        .is_some_and(|dst| dst.starts_with(&prefix))
                })
                .collect()
        }

        /// A `RURGE_PROCESS_BACKEND` that rurge does not know never becomes
        /// the machine's lookup: a typo in a test would read the real
        /// processes. The start ends before it binds a port, with the
        /// sentence and 2.
        #[test]
        fn an_unknown_process_backend_is_refused() {
            let dir = tempfile::tempdir().unwrap();
            let conf = write_conf(dir.path(), API_GENERAL);
            let mut cmd = rurge_run(&conf, &dir.path().join("data"));
            cmd.env("RURGE_PROCESS_BACKEND", "bogus")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn().unwrap();
            let lines = forward_lines(child.stdout.take().unwrap());
            let errors = forward_lines(child.stderr.take().unwrap());
            // owned from here on, so that a start which does not end is killed
            let mut daemon = Daemon {
                child,
                http: 0,
                socks: 0,
                lines,
            };
            assert_eq!(
                wait_for_exit(&mut daemon, 20),
                Some(2),
                "the start should have ended with 2 (a start that went on is stopped)"
            );
            let said = drained(&errors);
            let printed = drained(&daemon.lines);
            assert!(
                said.iter().any(|line| line
                    == "error: unknown RURGE_PROCESS_BACKEND value `bogus` (expected off)"),
                "{said:#?}"
            );
            assert!(
                !said
                    .iter()
                    .chain(&printed)
                    .any(|line| line.contains("listening on")),
                "it listened: {printed:#?} {said:#?}"
            );
        }

        /// With the lookup off, which is what the constructors set, no
        /// session has a process: a rule that names the client does not
        /// match it, and the record shows none. The client is this test,
        /// whose file name is in the rule.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_process_backend_off_looks_nothing_up() {
            let target = TestServer::spawn().await;
            target.set("/hello", "hi from target");
            let port = target.url("/").port().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let conf = dir.path().join("t.conf");
            let name = this_executable()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_string();
            std::fs::write(
                &conf,
                format!(
                    "[General]\n{API_GENERAL}\n[Proxy]\n[Rule]\nPROCESS-NAME,{name},REJECT\nFINAL,DIRECT\n"
                ),
            )
            .unwrap();
            let data = dir.path().join("data");
            let daemon = tokio::task::spawn_blocking(move || spawn_daemon(&conf, &data))
                .await
                .unwrap();
            let (http, api) = (daemon.http, api_port(&daemon));
            let (answer, recorded) = tokio::task::spawn_blocking(move || {
                let answer = http_get(http, &format!("http://127.0.0.1:{port}/hello"));
                wait_until("the request to be recorded", || !recent(api).is_empty());
                (answer, recent(api))
            })
            .await
            .unwrap();
            assert!(
                answer.starts_with("HTTP/1.1 200") && answer.ends_with("hi from target"),
                "{answer}"
            );
            assert_eq!(recorded.len(), 1, "{recorded:#?}");
            assert_eq!(recorded[0]["rule"], "FINAL,DIRECT", "{:#}", recorded[0]);
            assert_eq!(recorded[0]["pid"], Value::Null, "{:#}", recorded[0]);
            assert_eq!(recorded[0]["processPath"], Value::Null, "{:#}", recorded[0]);
            // no lookup was started: one that is on and late leaves its note
            // on the record, and with none the process is settled at once
            assert_eq!(
                recorded[0]["notes"],
                serde_json::json!([]),
                "{:#}",
                recorded[0]
            );
        }

        /// The client is this test, and the daemon finds it: a `PROCESS-NAME`
        /// rule written as the file name of this binary, as its full path and
        /// as its directory turns back the request to the host that goes with
        /// it, and the record of each names this process and its path. This is
        /// the one test that has the daemon look at the machine's own socket
        /// tables, which it only reads.
        ///
        /// A lookup that takes longer than the 200 ms the rules wait for is
        /// not a failure of what is tested but of a machine that is busy, as
        /// it can be under the whole suite. The record says so in a note, and
        /// that request alone is made again, three times at most; a request
        /// that was not turned back for any other reason fails at once.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_process_rule_matches_the_test_process() {
            let target = TestServer::spawn().await;
            target.set("/hello", "hi from target");
            let port = target.url("/").port().unwrap();
            let exe = this_executable();
            let name = exe.file_name().unwrap().to_str().unwrap().to_string();
            let path = exe.to_str().unwrap().to_string();
            let directory = format!(
                "{}{}",
                exe.parent().unwrap().to_str().unwrap(),
                std::path::MAIN_SEPARATOR
            );
            for text in [&name, &path, &directory] {
                assert!(
                    !text.contains([',', '(', ')', '#', '"', '\'']),
                    "a rule cannot carry this binary's path: {text}"
                );
            }
            let rules = [
                (
                    "a.test",
                    format!("AND,((PROCESS-NAME,{name}),(DOMAIN,a.test)),REJECT"),
                ),
                (
                    "b.test",
                    format!("AND,((PROCESS-NAME,{path}),(DOMAIN,b.test)),REJECT"),
                ),
                (
                    "c.test",
                    format!("AND,((PROCESS-NAME,{directory}),(DOMAIN,c.test)),REJECT"),
                ),
            ];
            let dir = tempfile::tempdir().unwrap();
            let conf = dir.path().join("t.conf");
            let mut profile = format!("[General]\n{API_GENERAL}\n[Proxy]\n[Rule]\n");
            for (_, rule) in &rules {
                profile.push_str(&format!("{rule}\n"));
            }
            profile.push_str("FINAL,DIRECT\n[Host]\nwarm.test = 127.0.0.1\n");
            for (host, _) in &rules {
                profile.push_str(&format!("{host} = 127.0.0.1\n"));
            }
            std::fs::write(&conf, profile).unwrap();
            let data = dir.path().join("data");
            let daemon = tokio::task::spawn_blocking(move || {
                let mut cmd = rurge_run(&conf, &data);
                // the lookup is what is tried here
                cmd.env_remove("RURGE_PROCESS_BACKEND");
                spawn_command(cmd)
            })
            .await
            .unwrap();
            let (http, api) = (daemon.http, api_port(&daemon));
            let again = tokio::task::spawn_blocking(move || {
                let ask = |host: &str| http_get(http, &format!("http://{host}:{port}/hello"));
                // the first lookup of a daemon is the first read of the tables
                // of the machine, and the slowest: a request to a host that no
                // rule is about pays for it
                let warm = ask("warm.test");
                assert!(
                    warm.starts_with("HTTP/1.1 200") && warm.ends_with("hi from target"),
                    "{warm}"
                );
                let mut again = 0;
                for (host, rule) in &rules {
                    let mut retries = 0;
                    loop {
                        let before = records_for(api, host).len();
                        let answer = ask(host);
                        wait_until("the request to be recorded", || {
                            records_for(api, host).len() > before
                        });
                        let record = records_for(api, host).remove(0);
                        if record["status"] == "rejected" && record["rule"] == rule.as_str() {
                            assert_eq!(
                                record["pid"].as_u64(),
                                Some(u64::from(std::process::id())),
                                "{host}: {record:#}"
                            );
                            let recorded = record["processPath"].as_str().unwrap_or_default();
                            assert!(
                                same_path(recorded, &path),
                                "{host}: the record names {recorded:?}, this binary is {path:?}"
                            );
                            break;
                        }
                        let late = record["notes"]
                            .as_array()
                            .is_some_and(|notes| notes.iter().any(|note| note == NOT_IN_TIME));
                        if late && retries < 3 {
                            retries += 1;
                            again += 1;
                            continue;
                        }
                        panic!(
                            "the request to {host} was not turned back by `{rule}` (the answer was {answer:?}): {record:#}"
                        );
                    }
                }
                again
            })
            .await
            .unwrap();
            if again > 0 {
                println!("{again} request(s) made again because the lookup was late");
            }
        }
    }

    /// `rurge module …` end to end (`phase 5 M1 design 12`): each subcommand
    /// against a daemon on the loopback, with the local modules beside the
    /// profile and `modules.json` in the data directory.
    mod modules {
        use super::*;

        /// A `rurge module` command that reaches the daemon at `port`.
        fn module(port: u16, args: &[&str]) -> assert_cmd::Command {
            let mut cmd = rurge();
            cmd.arg("module").args(args).args([
                "--remote",
                &format!("127.0.0.1:{port}"),
                "--key",
                "k",
            ]);
            cmd
        }

        /// A module beside the profile, and the state that holds what the
        /// commands change: `entries` is `modules.json`'s `modules`.
        fn state(dir: &Path, entries: serde_json::Value) -> std::path::PathBuf {
            let data = dir.join("data");
            std::fs::create_dir_all(&data).unwrap();
            std::fs::write(
                data.join("modules.json"),
                serde_json::json!({"version": 1, "modules": entries}).to_string(),
            )
            .unwrap();
            data
        }

        /// The state as it stands on disk.
        fn read_state(data: &Path) -> serde_json::Value {
            let text = std::fs::read_to_string(data.join("modules.json")).unwrap();
            serde_json::from_str(&text).unwrap()
        }

        /// `YYYY-MM-DD HH:MM:SS UTC`, the one form a time is printed in.
        fn utc_shaped(text: &str) -> bool {
            let b = text.as_bytes();
            b.len() == 23
                && text.ends_with(" UTC")
                && b[4] == b'-'
                && b[7] == b'-'
                && b[10] == b' '
                && b[13] == b':'
                && b[16] == b':'
                && b[19] == b' '
                && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
                    .iter()
                    .all(|i| b[*i].is_ascii_digit())
        }

        /// The module `a.sgmodule` of the first test: a header, a rule that
        /// takes an argument, and a `[Proxy]` section, which a module cannot
        /// change and whose password is redacted.
        const A: &str = "#!name=A\n#!desc=first\n#!version=1.2\n#!arguments=token\n[Rule]\nDOMAIN,{{{token}}}.test,REJECT\n[Proxy]\nLocked = trojan, 1.2.3.4, 443, password=S3CR3T\n";

        #[test]
        fn module_list_and_show_never_print_a_value() {
            let dir = tempfile::tempdir().unwrap();
            let conf = write_conf(dir.path(), API_GENERAL);
            std::fs::write(dir.path().join("a.sgmodule"), A).unwrap();
            std::fs::write(
                dir.path().join("b.sgmodule"),
                "[General]\nloglevel = warning\n",
            )
            .unwrap();
            let data = state(
                dir.path(),
                serde_json::json!({"A": {"enabled": true, "arguments": {"token": "S3CR3T"}}}),
            );
            let daemon = spawn_daemon(&conf, &data);
            let port = api_port(&daemon);

            let out = module(port, &["list"]).assert().success();
            let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
            let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
            let lines: Vec<&str> = stdout.lines().collect();
            assert_eq!(lines.len(), 2, "{stdout}");
            let time_of = |line: &str, before: &str, after: &str| {
                let rest = line
                    .strip_prefix(before)
                    .unwrap_or_else(|| panic!("{line}"));
                let time = rest.strip_suffix(after).unwrap_or_else(|| panic!("{line}"));
                assert!(utc_shaped(time), "{time:?} of {line:?}");
            };
            time_of(
                lines[0],
                "A (local, enabled, version 1.2, modified ",
                "): Rule 1",
            );
            time_of(lines[1], "b (local, disabled, modified ", "): General 1");
            assert!(!stdout.contains("S3CR3T"), "the output carries a value");
            assert!(!stderr.contains("S3CR3T"), "{stderr}");

            // `show`: the header, the sections and the text, redacted
            let out = module(port, &["show", "A"]).assert().success();
            let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
            let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
            let head = "name: A\ntype: local\nenabled: yes\npath: ";
            let rest = stdout
                .strip_prefix(head)
                .unwrap_or_else(|| panic!("{stdout}"));
            let after_path = rest.split_once('\n').expect("a line after the path").1;
            let time = after_path
                .strip_prefix("modified: ")
                .expect("the time after the path")
                .split_once('\n')
                .expect("a line after the time")
                .0;
            assert!(utc_shaped(time), "{time:?}");
            assert!(
                stdout.contains(
                    "\nheader:\n  arguments: token\n  desc: first\n  name: A\n  version: 1.2\narguments: token\nsections: Rule 1\ntext:\n#!name=A\n"
                ),
                "{stdout}"
            );
            assert!(stdout.contains("password=***"), "{stdout}");
            assert!(stdout.contains("{{{token}}}"), "{stdout}");
            assert!(!stdout.contains("S3CR3T"), "the output carries a value");
            assert!(!stderr.contains("S3CR3T"), "{stderr}");

            let out = module(port, &["show", "A", "--sensitive"])
                .assert()
                .success();
            let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
            assert!(stdout.contains("password=S3CR3T"), "{stdout}");

            let out = module(port, &["show", "nope"]).assert().code(1);
            let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
            assert_eq!(
                stderr,
                format!(
                    "error: rurge at http://127.0.0.1:{port} answered 404: no module is named `nope`\n"
                )
            );
        }

        #[test]
        fn module_output_escapes_control_characters() {
            let dir = tempfile::tempdir().unwrap();
            let conf = write_conf(dir.path(), API_GENERAL);
            std::fs::write(
                dir.path().join("bell.sgmodule"),
                "#!name=Bell\u{7}\n#!version=1\u{1b}[2J\n[Rule]\nDOMAIN,bell.test,REJECT\n",
            )
            .unwrap();
            let data = state(dir.path(), serde_json::json!({}));
            let daemon = spawn_daemon(&conf, &data);
            let port = api_port(&daemon);
            let out = module(port, &["list"]).assert().success();
            let bytes = &out.get_output().stdout;
            assert!(!bytes.contains(&0x07), "the bell byte is in the output");
            assert!(!bytes.contains(&0x1b), "the escape byte is in the output");
            let stdout = String::from_utf8(bytes.clone()).unwrap();
            assert!(stdout.contains("Bell\\u{7}"), "{stdout}");
            assert!(stdout.contains("1\\u{1b}[2J"), "{stdout}");
        }

        #[test]
        fn module_commands_need_the_daemon() {
            let port = rurge_net::testing::closed_tcp_port();
            let out = module(port, &["list"]).assert().code(1);
            let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
            assert!(
                stderr.starts_with(&format!(
                    "error: cannot reach rurge at http://127.0.0.1:{port}"
                )),
                "{stderr}"
            );
        }

        /// The world of the state commands: `a.sgmodule` and `b.sgmodule`
        /// beside the profile, `A` enabled with a value stored.
        fn two_modules(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
            let conf = write_conf(dir, API_GENERAL);
            std::fs::write(dir.join("a.sgmodule"), A).unwrap();
            std::fs::write(dir.join("b.sgmodule"), "[General]\nloglevel = warning\n").unwrap();
            let data = state(
                dir,
                serde_json::json!({"A": {"enabled": true, "arguments": {"token": "S3CR3T"}}}),
            );
            (conf, data)
        }

        /// The two lines a command that changed something and reloaded
        /// prints: the line that says what was done, and the reload's
        /// (`the phase 5 / M1b plan's C4`).
        fn done(stdout: &[u8], expected: &str) {
            let stdout = String::from_utf8(stdout.to_vec()).unwrap();
            let lines: Vec<&str> = stdout.lines().collect();
            assert_eq!(lines.len(), 2, "{stdout}");
            assert_eq!(lines[0], expected, "{stdout}");
            assert!(lines[1].starts_with("reloaded: "), "{stdout}");
        }

        #[test]
        fn module_enable_and_disable_change_the_state_and_reload() {
            let dir = tempfile::tempdir().unwrap();
            let (conf, data) = two_modules(dir.path());
            let daemon = spawn_daemon(&conf, &data);
            let port = api_port(&daemon);

            let out = module(port, &["enable", "A", "b"]).assert().success();
            done(&out.get_output().stdout, "enabled: `A`, `b`");
            let state = read_state(&data);
            assert_eq!(state["modules"]["A"]["enabled"], serde_json::json!(true));
            assert_eq!(state["modules"]["b"]["enabled"], serde_json::json!(true));
            assert_eq!(state["modules"]["A"]["arguments"]["token"], "S3CR3T");
            let out = module(port, &["list"]).assert().success();
            let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
            assert_eq!(
                stdout
                    .lines()
                    .filter(|line| line.contains(", enabled,"))
                    .count(),
                2,
                "{stdout}"
            );

            let out = module(port, &["disable", "b"]).assert().success();
            done(&out.get_output().stdout, "disabled: `b`");
            let out = module(port, &["list"]).assert().success();
            let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
            assert!(stdout.contains("b (local, disabled,"), "{stdout}");
            assert!(stdout.contains("A (local, enabled,"), "{stdout}");

            let out = module(port, &["enable", "nope"]).assert().code(1);
            let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
            assert_eq!(
                stderr,
                format!(
                    "error: rurge at http://127.0.0.1:{port} answered 400: no module is named `nope`\n"
                )
            );
        }

        #[test]
        fn module_set_and_unset_never_print_a_value() {
            let dir = tempfile::tempdir().unwrap();
            let (conf, data) = two_modules(dir.path());
            let daemon = spawn_daemon(&conf, &data);
            let port = api_port(&daemon);

            let out = module(port, &["set", "A", "token=S3CR3T"])
                .assert()
                .success();
            done(
                &out.get_output().stdout,
                "set the arguments of `A`: `token`",
            );
            let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
            assert!(!stderr.contains("S3CR3T"), "{stderr}");
            assert_eq!(
                read_state(&data)["modules"]["A"]["arguments"]["token"],
                "S3CR3T"
            );

            let out = module(port, &["unset", "A", "token"]).assert().success();
            done(
                &out.get_output().stdout,
                "unset the arguments of `A`: `token`",
            );
            let state = read_state(&data);
            assert!(
                state["modules"]["A"]["arguments"].get("token").is_none(),
                "{state}"
            );

            let out = module(port, &["set", "A", "nope=x"]).assert().code(1);
            let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
            assert_eq!(
                stderr,
                format!(
                    "error: rurge at http://127.0.0.1:{port} answered 400: module `A` declares no argument `nope`\n"
                )
            );

            // an item without `=`: nothing is sent, and the item is not
            // quoted in the message
            let out = module(port, &["set", "A", "tokenS3CR3T"]).assert().code(2);
            let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
            assert_eq!(
                stderr,
                "error: an item has no \"=\": write each as <argument>=<value>\n"
            );
        }

        /// The state is written even when the reload fails (`phase 5 M1 design
        /// 15`): the line that was done is printed, the line of the failed
        /// reload goes to standard error, and the exit code is 1.
        #[test]
        fn module_commands_print_a_failed_reload_and_exit_1() {
            let dir = tempfile::tempdir().unwrap();
            let conf = write_conf(dir.path(), API_GENERAL);
            std::fs::write(dir.path().join("a.sgmodule"), A).unwrap();
            let data = state(dir.path(), serde_json::json!({}));
            let daemon = spawn_daemon(&conf, &data);
            let port = api_port(&daemon);
            // the profile loses its FINAL rule, so the reload the change
            // triggers fails and the running configuration stays the old one
            std::fs::write(
                &conf,
                format!(
                    "[General]\n{API_GENERAL}\n[Proxy]\n[Rule]\nDOMAIN,ads.test,REJECT\n[Host]\nads.test = 127.0.0.1\n"
                ),
            )
            .unwrap();
            let out = module(port, &["enable", "A"]).assert().code(1);
            let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
            assert_eq!(stdout, "enabled: `A`\n");
            let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
            assert_eq!(
                stderr,
                "the change is saved, but the reload failed: 1 error(s); the running configuration is unchanged\n"
            );
            assert_eq!(
                read_state(&data)["modules"]["A"]["enabled"],
                serde_json::json!(true)
            );
        }

        /// A daemon that may download, with the GeoIP databases asked of a
        /// server on the loopback.
        fn start_online(conf: &Path, data: &Path, geo: &TestServer) -> Daemon {
            spawn_command(rurge_run_online(conf, data, geo))
        }

        /// The files the daemon installed, by name.
        fn installed_files(data: &Path) -> Vec<String> {
            std::fs::read_dir(data.join("modules"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn module_install_update_and_remove_print_what_they_did() {
            let dir = tempfile::tempdir().unwrap();
            let conf = write_conf(dir.path(), API_GENERAL);
            let data = dir.path().join("data");
            let geo = TestServer::spawn().await;
            let server = TestServer::spawn().await;
            server.set(
                "/router.sgmodule",
                "#!name=Router\n[Rule]\nDOMAIN,router.test,REJECT\n",
            );
            let daemon = start_online(&conf, &data, &geo);
            let port = api_port(&daemon);

            let url = server.url("/router.sgmodule").to_string();
            let out = module(port, &["install", url.as_str()]).assert().success();
            done(&out.get_output().stdout, "installed `Router`");
            let out = module(port, &["list"]).assert().success();
            let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
            assert!(
                stdout.contains("Router (installed, disabled, modified "),
                "{stdout}"
            );
            assert!(!stdout.contains("version"), "{stdout}");

            // the server's text changes the name with the version: the
            // command says the name the module has now
            server.set(
                "/router.sgmodule",
                "#!name=Router2\n#!version=2\n[Rule]\nDOMAIN,router.test,REJECT\n",
            );
            let out = module(port, &["update", "Router"]).assert().success();
            done(&out.get_output().stdout, "updated `Router2`");
            let out = module(port, &["list"]).assert().success();
            let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
            assert!(
                stdout.contains("Router2 (installed, disabled, version 2, modified "),
                "{stdout}"
            );

            let out = module(port, &["remove", "Router2"]).assert().success();
            done(&out.get_output().stdout, "removed `Router2`");
            assert_eq!(installed_files(&data), Vec::<String>::new());
            let state = read_state(&data);
            assert!(
                state["installed"]
                    .as_object()
                    .is_none_or(|installed| installed.is_empty()),
                "{state}"
            );
        }

        /// A download and the reload after it may take longer than the 5 s a
        /// plain call waits (`the phase 5 / M1b plan's P7 ①`).
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn module_install_waits_longer_than_5_seconds() {
            let dir = tempfile::tempdir().unwrap();
            let conf = write_conf(dir.path(), API_GENERAL);
            let data = dir.path().join("data");
            let geo = TestServer::spawn().await;
            let server = TestServer::spawn().await;
            server.set(
                "/slow.sgmodule",
                "#!name=Slow\n[Rule]\nDOMAIN,slow.test,REJECT\n",
            );
            server.set_delay("/slow.sgmodule", Duration::from_secs(6));
            let daemon = start_online(&conf, &data, &geo);
            let port = api_port(&daemon);
            let url = server.url("/slow.sgmodule").to_string();
            let out = module(port, &["install", url.as_str()]).assert().success();
            done(&out.get_output().stdout, "installed `Slow`");
        }

        /// A daemon started with `--no-network` has no client to download
        /// with, and says so (`phase 5 M1 design 11.4`).
        #[test]
        fn module_install_without_the_network_says_so() {
            let dir = tempfile::tempdir().unwrap();
            let conf = write_conf(dir.path(), API_GENERAL);
            let data = dir.path().join("data");
            let daemon = spawn_daemon(&conf, &data);
            let port = api_port(&daemon);
            let url = format!(
                "http://127.0.0.1:{}/m.sgmodule",
                rurge_net::testing::closed_tcp_port()
            );
            let out = module(port, &["install", url.as_str()]).assert().code(1);
            let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
            assert_eq!(
                stderr,
                format!(
                    "error: rurge at http://127.0.0.1:{port} answered 400: rurge was started with --no-network and downloads no module\n"
                )
            );
        }

        /// The finished requests of the daemon, the newest first: the reading
        /// `mod processes` does with its own helper.
        fn recent(api: u16) -> Vec<serde_json::Value> {
            let (status, body) = api_call(api, "GET", "/v1/requests/recent", "k", None);
            assert_eq!(status, 200, "{body}");
            let listed: serde_json::Value =
                serde_json::from_str(&body).unwrap_or_else(|e| panic!("not JSON ({e}): {body}"));
            listed["requests"].as_array().unwrap().clone()
        }

        /// The finished requests that went to `127.0.0.1:<port>`, the newest
        /// first.
        fn records_to(api: u16, port: u16) -> Vec<serde_json::Value> {
            let prefix = format!("127.0.0.1:{port}");
            recent(api)
                .into_iter()
                .filter(|record| {
                    record["dst"]
                        .as_str()
                        .is_some_and(|dst| dst.starts_with(&prefix))
                })
                .collect()
        }

        /// A module changes where a request goes, end to end (`the phase 5 /
        /// M1b plan's P8 ①`): installed, it does nothing until it is enabled;
        /// enabled, its rule turns the request back and the record says which
        /// rule did it; removed, the server answers again.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_module_installed_and_enabled_changes_where_a_request_goes() {
            let target = TestServer::spawn().await;
            target.set("/x", "ok");
            let server = TestServer::spawn().await;
            server.set(
                "/block.sgmodule",
                "#!name=Block\n[Rule]\nIP-CIDR,127.0.0.1/32,REJECT,no-resolve\n",
            );
            let dir = tempfile::tempdir().unwrap();
            let conf = write_conf(dir.path(), API_GENERAL);
            let data = dir.path().join("data");
            let geo = TestServer::spawn().await;
            let daemon = start_online(&conf, &data, &geo);
            let port = api_port(&daemon);
            let url = target.url("/x").to_string();
            let target_port = target.url("/").port().unwrap();

            // 1. before it is installed the server answers
            assert!(
                http_get(daemon.http, &url).ends_with("ok"),
                "the server should have answered"
            );
            assert_eq!(target.hits("/x"), 1, "the server was asked once");

            // 2. installed and not enabled: still the server
            let from = server.url("/block.sgmodule").to_string();
            let out = module(port, &["install", from.as_str()]).assert().success();
            done(&out.get_output().stdout, "installed `Block`");
            assert!(
                http_get(daemon.http, &url).ends_with("ok"),
                "a module that is not enabled changes nothing"
            );
            assert_eq!(target.hits("/x"), 2, "the server was asked twice");

            // 3. enabled: its rule turns the request back
            let out = module(port, &["enable", "Block"]).assert().success();
            done(&out.get_output().stdout, "enabled: `Block`");
            let turned_back = http_get(daemon.http, &url);
            assert!(
                turned_back.is_empty(),
                "a rejected request is answered with nothing: {turned_back:?}"
            );
            assert_eq!(
                target.hits("/x"),
                2,
                "the rejected request reached the server"
            );
            // the record says which rule turned it back; a finished request
            // is listed a moment after its client sees the connection close
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let record = loop {
                if let Some(record) = records_to(port, target_port)
                    .into_iter()
                    .find(|record| record["status"] == "rejected")
                {
                    break record;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "the record of the rejected request never came"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            };
            assert_eq!(
                record["rule"], "IP-CIDR,127.0.0.1/32,REJECT,no-resolve",
                "{record:#}"
            );
            assert_eq!(
                record["policy"],
                serde_json::json!(["REJECT"]),
                "{record:#}"
            );

            // 4. removed: the server answers again
            let out = module(port, &["remove", "Block"]).assert().success();
            done(&out.get_output().stdout, "removed `Block`");
            assert!(
                http_get(daemon.http, &url).ends_with("ok"),
                "removing the module should let the request through again"
            );
            assert_eq!(target.hits("/x"), 3, "the server was asked once more");
        }
    }

    mod scripts {
        use super::*;
        use rurge_script::store::{Identity, Store};
        use serde_json::{Value, json};

        fn network_snapshot(ssid: &str, router: &str) -> Value {
            json!({
                "primary": { "interface": "en0", "kind": "wifi", "routers": [router] },
                "wifi": { "interface": "en0", "ssid": ssid },
                "dns": ["192.0.2.53"],
                "addresses": ["192.0.2.10"],
            })
        }

        fn read_script_log(logs_dir: &Path, name_prefix: &str) -> Option<String> {
            let entries = std::fs::read_dir(logs_dir).ok()?;
            for entry in entries.flatten() {
                let file_name = entry.file_name();
                let Some(file_name) = file_name.to_str() else {
                    continue;
                };
                if file_name.starts_with(&format!("{name_prefix}-")) && file_name.ends_with(".log")
                {
                    return std::fs::read_to_string(entry.path()).ok();
                }
            }
            None
        }

        fn has_session_prefixed_line(content: &str, rest: &str) -> bool {
            content.lines().any(|line| {
                let Some(after_open) = line.strip_prefix('[') else {
                    return false;
                };
                let Some((hex, tail)) = after_open.split_once("] ") else {
                    return false;
                };
                hex.len() == 8
                    && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                    && tail == rest
            })
        }

        #[test]
        fn daemon_script_http_api_works_without_an_http_listener() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let data = root.join("data");
            let conf = root.join("t.conf");
            std::fs::write(&conf,
                "[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\n\
                 [Rule]\nFINAL,DIRECT\n[Script]\nstart = type=event,event-name=engine-started,script-path=start.js\n"
            ).unwrap();
            std::fs::write(root.join("start.js"),r#"
                $httpAPI("POST", "/v1/outbound", {mode:"direct"}, reply => {
                    $httpAPI("GET", "/v1/outbound", null, result => {
                        $persistentStore.write(reply.error || result.mode || "missing", "api-result");
                        $done();
                    });
                });
            "#).unwrap();
            let _daemon = spawn_daemon(&conf, &data);
            let store = Store::open(data.join("scripts").join("store"));
            let key = Identity::key("api-result").unwrap();
            wait_until("script control result without an API listener", || {
                store.read(&key).is_some()
            });
            assert_eq!(store.read(&key).as_deref(), Some("direct"));
        }

        #[test]
        fn daemon_panel_cache_does_not_cross_a_profile_reload() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let conf = root.join("t.conf");
            let write_profile = |title: &str| {
                std::fs::write(
                    &conf,
                    format!(
                        "[General]\n{API_GENERAL}\n[Proxy]\n[Rule]\nFINAL,DIRECT\n\
                     [Script]\nrender = type=generic,script-path=render.js\n\
                     [Panel]\nHome = title={title},script-name=render\n"
                    ),
                )
                .unwrap();
            };
            std::fs::write(root.join("render.js"), "$done({title:'Cached'});").unwrap();
            write_profile("Original");
            let mut daemon = spawn_daemon(&conf, &root.join("data"));
            let api = api_port(&daemon);
            let read = || {
                let (code, body) = api_call(api, "GET", "/v1/panels", "k", None);
                assert_eq!(code, 200, "{body}");
                serde_json::from_str::<Value>(&body).unwrap()["panels"][0]["title"].clone()
            };
            assert_eq!(read(), "Original");
            let (code, body) = api_call(
                api,
                "POST",
                "/v1/panels/refresh",
                "k",
                Some(r#"{"panel_name":"Home"}"#),
            );
            assert_eq!(code, 200, "{body}");
            assert_eq!(read(), "Cached");
            write_profile("Replacement");
            let (code, body) = api_call(api, "POST", "/v1/profiles/reload", "k", Some("{}"));
            assert_eq!(code, 200, "{body}");
            assert_eq!(read(), "Replacement");
            assert_eq!(api_call(api, "POST", "/v1/stop", "k", Some("{}")).0, 200);
            assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
        }

        #[test]
        fn daemon_manual_scripts_use_the_current_profile_after_reload() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let data = root.join("data");
            let conf = root.join("t.conf");
            let write_profile = |kind: &str| {
                std::fs::write(
                    &conf,
                    format!(
                        "[General]\n{API_GENERAL}\n[Proxy]\n[Rule]\nFINAL,DIRECT\n\
                             [Script]\nmanual = type={kind}, script-path=manual.js\n"
                    ),
                )
                .unwrap();
            };
            std::fs::write(
                root.join("manual.js"),
                r#"
                const trigger = typeof $trigger === "undefined" ? "timer" : $trigger;
                const what = $script.type === "event" ? $event.name : $cronexp;
                $persistentStore.write(trigger + ":" + what, "manual-result");
                $done();
                "#,
            )
            .unwrap();
            write_profile("event");
            let mut daemon = spawn_daemon(&conf, &data);
            let api = api_port(&daemon);
            let store = Store::open(data.join("scripts").join("store"));
            let id = Identity::key("manual-result").unwrap();
            let call = |path, request: Value, code| {
                let (status, body) = api_call(api, "POST", path, "k", Some(&request.to_string()));
                assert_eq!(status, code, "{path}: {body}");
            };
            let named = json!({"script_name": "manual"});
            call("/v1/rurge/scripting/run", named.clone(), 200);
            assert_eq!(store.read(&id).as_deref(), Some("http-api:manually"));
            write_profile(r#"cron, cronexp="0 0 29 2 *""#);
            call("/v1/profiles/reload", json!({}), 200);
            call("/v1/rurge/scripting/run", named.clone(), 400);
            call("/v1/scripting/cron/evaluate", named, 200);
            assert_eq!(store.read(&id).as_deref(), Some("http-api:0 0 29 2 *"));
            call(
                "/v1/scripting/evaluate",
                json!({
                    "mock_type": "dns",
                    "script_text": "$persistentStore.write($trigger + ':' + $domain, 'manual-result'); $done();"
                }),
                200,
            );
            assert_eq!(store.read(&id).as_deref(), Some("http-api:example.test"));
            call("/v1/stop", json!({}), 200);
            assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
        }

        #[test]
        fn daemon_runs_started_reloaded_network_cron_and_debug_scripts() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let data = root.join("data");
            let net_file = root.join("network.json");
            let daemon_logs_dir = root.join("daemon-logs");
            std::fs::create_dir_all(&daemon_logs_dir).unwrap();
            put_network(&net_file, &network_snapshot("Office", "192.0.2.1"));

            let start_js = root.join("start.js");
            let reload_js = root.join("reload.js");
            let net_js = root.join("net.js");
            let cron_js = root.join("cron.js");

            std::fs::write(
                &start_js,
                concat!(
                    "console.log(\"started\", $environment.system, $script.type, $event.name);\n",
                    "$persistentStore.write(JSON.stringify({\n",
                    "  system: $environment.system,\n",
                    "  ver: $environment[\"surge-version\"],\n",
                    "  build: $environment[\"surge-build\"],\n",
                    "  type: $script.type,\n",
                    "  event: $event.name,\n",
                    "  arg: $argument\n",
                    "}), \"started\");\n",
                    "$done();\n",
                ),
            )
            .unwrap();
            std::fs::write(
                &reload_js,
                "$persistentStore.write(\"v1\", \"reloaded\");\n$done();\n",
            )
            .unwrap();
            std::fs::write(
                &net_js,
                "$persistentStore.write($event.name, \"net\");\n$done();\n",
            )
            .unwrap();
            std::fs::write(
                &cron_js,
                "console.log(\"cron-tick\", $cronexp);\n$persistentStore.write($cronexp, \"tick\");\n$done();\n",
            )
            .unwrap();

            let conf = root.join("t.conf");
            std::fs::write(
                &conf,
                concat!(
                    "[General]\n",
                    "http-listen = 127.0.0.1:0\n",
                    "socks5-listen = 127.0.0.1:0\n",
                    "http-api = testkey@127.0.0.1:0\n",
                    "[Proxy]\n",
                    "[Rule]\n",
                    "FINAL,DIRECT\n",
                    "[Script]\n",
                    "on-start = type=event, event-name=engine-started, script-path=start.js, argument=\"token=S3CR3T-start\"\n",
                    "on-reload = type=event, event-name=profile-reloaded, script-path=reload.js, debug=true\n",
                    "on-net = type=event, event-name=network-changed, script-path=net.js\n",
                    "tick = type=cron, cronexp=\"* * * * * *\", script-path=cron.js\n",
                ),
            )
            .unwrap();

            let mut cmd = rurge_run(&conf, &data);
            cmd.args([
                "--log-level",
                "info",
                "--script-concurrency",
                "2",
                "--script-memory-limit",
                "64m",
            ])
            .arg("--log-file")
            .arg(daemon_logs_dir.join("rurge.log"))
            .env(
                "RURGE_NETWORK_BACKEND",
                format!("file:{}", net_file.display()),
            );

            let (mut daemon, errors) = spawn_command_reading_stderr(cmd);
            let api = api_port(&daemon);

            let store = Store::open(data.join("scripts").join("store"));
            let logs_dir = data.join("scripts").join("logs");
            let started_id = Identity::key("started").unwrap();
            let reloaded_id = Identity::key("reloaded").unwrap();
            let net_id = Identity::key("net").unwrap();
            let tick_id = Identity::key("tick").unwrap();

            // 1. engine-started
            wait_until("engine-started script to write store", || {
                store.read(&started_id).is_some()
            });
            let started_raw = store.read(&started_id).expect("started store entry");
            let started: Value =
                serde_json::from_str(&started_raw).expect("started store entry must be JSON");
            let expected_system = rurge_config::Platform::current().system_name();
            assert_eq!(started["system"], expected_system, "{started:#}");
            assert_eq!(started["ver"], "5.7.0", "{started:#}");
            assert_eq!(started["build"], "5007000", "{started:#}");
            assert_eq!(started["type"], "event", "{started:#}");
            assert_eq!(started["event"], "engine-started", "{started:#}");
            assert_eq!(started["arg"], "token=S3CR3T-start", "{started:#}");

            let expected_start_log = format!("started {expected_system} event engine-started");
            wait_until("on-start script log", || {
                read_script_log(&logs_dir, "on-start")
                    .is_some_and(|c| has_session_prefixed_line(&c, &expected_start_log))
            });

            // 2. profile-reloaded + debug=true local disk overwrite
            std::fs::write(
                &reload_js,
                "$persistentStore.write(\"v2\", \"reloaded\");\n$done();\n",
            )
            .unwrap();
            let (status, reload_body) =
                api_call(api, "POST", "/v1/profiles/reload", "testkey", Some("{}"));
            assert_eq!(status, 200, "{reload_body}");
            let reload_json: Value = serde_json::from_str(&reload_body).expect("reload JSON");
            assert_eq!(reload_json["ok"], true, "{reload_json:#}");
            wait_until("profile-reloaded script to write v2", || {
                store.read(&reloaded_id).as_deref() == Some("v2")
            });

            // 3. network-changed via atomic file backend update
            put_network(&net_file, &network_snapshot("Cafe", "192.0.2.2"));
            wait_until("network-changed script to write store", || {
                store.read(&net_id).as_deref() == Some("network-changed")
            });

            // 4. 6-field cron tick within 5 seconds + session-prefixed log line
            let cron_deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                let store_ok = store.read(&tick_id).as_deref() == Some("* * * * * *");
                let log_ok = read_script_log(&logs_dir, "tick")
                    .is_some_and(|c| has_session_prefixed_line(&c, "cron-tick * * * * * *"));
                if store_ok && log_ok {
                    break;
                }
                assert!(
                    std::time::Instant::now() < cron_deadline,
                    "timed out waiting for cron tick store ({store_ok}) and log ({log_ok})"
                );
                std::thread::sleep(Duration::from_millis(50));
            }

            // 5. GET /v1/scripting reports all 4 scripts in order with runs >= 1 and no secrets
            let mut scripting_body = String::new();
            wait_until(
                "GET /v1/scripting to report done >= 1 for all 4 scripts",
                || {
                    let (status, body) = api_call(api, "GET", "/v1/scripting", "testkey", None);
                    if status != 200 {
                        return false;
                    }
                    let Ok(parsed) = serde_json::from_str::<Value>(&body) else {
                        return false;
                    };
                    let Some(scripts) = parsed["scripts"].as_array() else {
                        return false;
                    };
                    let all_done = scripts.len() == 4
                        && scripts.iter().all(|s| {
                            s["runs"]["done"].as_u64().is_some_and(|n| n >= 1)
                                && s["runs"]["queuedMs"].is_u64()
                                && s["runs"]["ranMs"].is_u64()
                        });
                    if all_done {
                        scripting_body = body;
                    }
                    all_done
                },
            );
            let scripting_json: Value = serde_json::from_str(&scripting_body).unwrap();
            let names: Vec<&str> = scripting_json["scripts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["name"].as_str().unwrap_or_default())
                .collect();
            assert_eq!(
                names,
                ["on-start", "on-reload", "on-net", "tick"],
                "{scripting_json:#}"
            );
            assert_eq!(
                scripting_json["scripts"][1]["debug"], true,
                "{scripting_json:#}"
            );
            assert!(!scripting_body.contains("S3CR3T"), "{scripting_body}");
            assert!(!scripting_body.contains("argument"), "{scripting_body}");

            // 6. graceful stop via POST /v1/stop
            let (stop_status, stop_body) = api_call(api, "POST", "/v1/stop", "testkey", Some("{}"));
            assert_eq!(stop_status, 200, "{stop_body}");
            assert_eq!(
                wait_for_exit(&mut daemon, 5),
                Some(0),
                "daemon should exit cleanly with code 0 after POST /v1/stop"
            );

            // Check daemon log files, stdout, stderr, and script logs did not leak the secret argument.
            let stdout_lines = drained(&daemon.lines);
            let stderr_lines = drained(&errors);
            assert!(
                stdout_lines.iter().all(|line| !line.contains("S3CR3T")),
                "daemon stdout leaked secret: {stdout_lines:#?}"
            );
            assert!(
                stderr_lines.iter().all(|line| !line.contains("S3CR3T")),
                "daemon stderr leaked secret: {stderr_lines:#?}"
            );

            let mut daemon_log_files = 0usize;
            let mut daemon_log_text = String::new();
            for entry in std::fs::read_dir(&daemon_logs_dir).unwrap() {
                let path = entry.unwrap().path();
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("rurge.log"))
                {
                    daemon_log_files += 1;
                    daemon_log_text.push_str(&std::fs::read_to_string(&path).unwrap());
                }
            }
            assert!(
                daemon_log_files >= 1,
                "expected at least one rurge.log* file in {}",
                daemon_logs_dir.display()
            );
            assert!(
                daemon_log_text.contains("rurge running"),
                "daemon log missing startup INFO line: {daemon_log_text}"
            );
            assert!(!daemon_log_text.contains("S3CR3T"), "{daemon_log_text}");

            let start_log = read_script_log(&logs_dir, "on-start")
                .expect("on-start script log file must exist");
            assert!(!start_log.contains("S3CR3T"), "{start_log}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn daemon_fetch_dispatches_notifications_after_reload_with_one_worker() {
            let origin = TestServer::spawn().await;
            origin.set("/status", r#"{"message":"ready"}"#);
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let data = root.join("data");
            let net = root.join("network.json");
            put_network(&net, &network_snapshot("Office", "192.0.2.1"));
            std::fs::write(root.join("deny.js"), "$done({matched:true});").unwrap();
            std::fs::write(
                root.join("post.js"),
                r#"
                    fetch($argument).then(response => response.json()).then(data => {
                        $notification.post($network.wifi.ssid, null, data.message, {test:true});
                        $done();
                    });
                "#,
            )
            .unwrap();
            std::fs::write(
                root.join("receive.js"),
                r#"
                    const d = $event.data;
                    if (d.title !== "Office" || d.body !== "ready" || !d["script-options"].test)
                        throw Error("bad notification");
                    $done();
                "#,
            )
            .unwrap();
            std::fs::write(
                root.join("guard.js"),
                "$notification.post('loop'); $done();",
            )
            .unwrap();
            let conf = root.join("t.conf");
            let profile = format!(
                "[General]\nhttp-listen = 127.0.0.1:0\nsocks5-listen = 127.0.0.1:0\n\
                 http-api = testkey@127.0.0.1:0\n[Rule]\nSCRIPT,deny,REJECT\nFINAL,DIRECT\n\
                 [Script]\ndeny = type=rule, script-path=deny.js\n\
                 post = type=event, event-name=profile-reloaded, script-path=post.js, argument={}\n",
                origin.url("/status")
            );
            std::fs::write(&conf, &profile).unwrap();
            let mut cmd = rurge_run(&conf, &data);
            cmd.args(["--script-concurrency", "1"])
                .env("RURGE_NETWORK_BACKEND", format!("file:{}", net.display()));
            let (mut daemon, _errors) = spawn_command_reading_stderr(cmd);
            let api = api_port(&daemon);

            // The sink must use the new generation. SCRIPT,deny must not run
            // recursively while fetch is holding the only worker.
            std::fs::write(
                &conf,
                profile
                    + "receive = type=event, event-name=notification, script-path=receive.js\n\
                           guard = type=event, event-name=notification, script-path=guard.js\n",
            )
            .unwrap();
            let (status, body) =
                api_call(api, "POST", "/v1/profiles/reload", "testkey", Some("{}"));
            assert_eq!(status, 200, "{body}");
            wait_until("notification guard to reject the recursive post", || {
                let (status, body) = api_call(api, "GET", "/v1/scripting", "testkey", None);
                assert_eq!(status, 200, "{body}");
                let report: Value = serde_json::from_str(&body).unwrap();
                let scripts = &report["scripts"];
                if scripts[3]["runs"]["exception"] != 1 {
                    return false;
                }
                assert!(scripts[0]["runs"]["done"].is_null(), "{body}");
                assert_eq!(scripts[1]["runs"]["done"], 1, "{body}");
                assert_eq!(scripts[2]["runs"]["done"], 1, "{body}");
                true
            });
            assert_eq!(origin.hits("/status"), 1);
            let log = read_script_log(&data.join("scripts/logs"), "guard").unwrap();
            assert!(
                log.contains("inside a notification event script is not allowed"),
                "{log}"
            );
            assert_eq!(
                api_call(api, "POST", "/v1/stop", "testkey", Some("{}")).0,
                200
            );
            assert_eq!(wait_for_exit(&mut daemon, 5), Some(0));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn daemon_runs_http_rule_and_dns_scripts_and_offline_cli_behaviors() {
            use rurge_dns::testing::MockDns;

            let mock_dns = MockDns::spawn().await;
            mock_dns.set("hooked.test", &["127.0.0.55"], &[], 60);

            let origin = TestServer::spawn().await;
            origin.set("/echo", "origin-body");
            origin.set_header("/echo", "content-type", "text/plain");
            origin.set_validators("/echo", false);
            let origin_port = origin.url("/").port().unwrap();

            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let data = root.join("data");
            let daemon_logs_dir = root.join("daemon-logs");
            std::fs::create_dir_all(&daemon_logs_dir).unwrap();

            std::fs::write(
                root.join("dns.js"),
                "$done({ address: \"127.0.0.1\", ttl: 120 });\n",
            )
            .unwrap();
            std::fs::write(
                root.join("rule.js"),
                "$done({ matched: $request.hostname === \"hooked.test\" });\n",
            )
            .unwrap();
            std::fs::write(
                root.join("req.js"),
                concat!(
                    "if ($argument !== \"token=S3CR3T-req\") { throw new Error(\"bad argument\"); }\n",
                    "$request.headers[\"X-Req-Script\"] = \"applied\";\n",
                    "$done({ headers: $request.headers });\n",
                ),
            )
            .unwrap();
            std::fs::write(
                root.join("resp.js"),
                concat!(
                    "$response.headers[\"X-Resp-Script\"] = \"patched\";\n",
                    "$done({ headers: $response.headers, body: $response.body + \":rewritten\" });\n",
                ),
            )
            .unwrap();

            let conf = root.join("t.conf");
            std::fs::write(
                &conf,
                format!(
                    "[General]\n\
                     http-listen = 127.0.0.1:0\n\
                     socks5-listen = 127.0.0.1:0\n\
                     http-api = testkey@127.0.0.1:0\n\
                     dns-server = {}\n\
                     ipv6 = false\n\
                     [Host]\n\
                     hooked.test = script:dns-hook\n\
                     [Rule]\n\
                     SCRIPT,rule-hook,DIRECT\n\
                     FINAL,REJECT\n\
                     [Script]\n\
                     dns-hook = type=dns, script-path=dns.js\n\
                     rule-hook = type=rule, script-path=rule.js\n\
                     req-hook = type=http-request, pattern=^http://hooked\\.test:\\d+/echo$, script-path=req.js, argument=\"token=S3CR3T-req\"\n\
                     resp-hook = type=http-response, pattern=^http://hooked\\.test:\\d+/echo$, script-path=resp.js, requires-body=true\n",
                    mock_dns.addr()
                ),
            )
            .unwrap();

            // 1. Offline `rurge check`: exit 0, no W0013, no W0027, no secret leak.
            let conf_check = conf.clone();
            let data_check = data.clone();
            let check_out = tokio::task::spawn_blocking(move || {
                rurge_command()
                    .args(["check", "-c"])
                    .arg(&conf_check)
                    .arg("--data-dir")
                    .arg(&data_check)
                    .output()
                    .unwrap()
            })
            .await
            .unwrap();
            let check_stdout = String::from_utf8_lossy(&check_out.stdout).into_owned();
            let check_stderr = String::from_utf8_lossy(&check_out.stderr).into_owned();
            assert!(
                check_out.status.success(),
                "rurge check failed: stdout={check_stdout} stderr={check_stderr}"
            );
            assert!(check_stdout.contains("0 error(s)"), "{check_stdout}");
            assert!(!check_stdout.contains("W0013"), "{check_stdout}");
            assert!(!check_stdout.contains("W0027"), "{check_stdout}");
            assert!(!check_stderr.contains("W0013"), "{check_stderr}");
            assert!(!check_stderr.contains("W0027"), "{check_stderr}");
            assert!(!check_stdout.contains("S3CR3T"), "{check_stdout}");
            assert!(!check_stderr.contains("S3CR3T"), "{check_stderr}");

            // 2. Offline `rurge rule match --explain`: reports daemon-only SCRIPT note.
            let conf_rule = conf.clone();
            let data_rule = data.clone();
            let rule_out = tokio::task::spawn_blocking(move || {
                rurge_command()
                    .args(["rule", "match", "-c"])
                    .arg(&conf_rule)
                    .arg("--data-dir")
                    .arg(&data_rule)
                    .args(["--no-network", "hooked.test", "--explain"])
                    .output()
                    .unwrap()
            })
            .await
            .unwrap();
            let rule_stdout = String::from_utf8_lossy(&rule_out.stdout).into_owned();
            let rule_stderr = String::from_utf8_lossy(&rule_out.stderr).into_owned();
            assert!(
                rule_out.status.success(),
                "rurge rule match failed: stdout={rule_stdout} stderr={rule_stderr}"
            );
            assert!(
                rule_stdout
                    .contains("SCRIPT rules run only in the rurge daemon; treated as no match"),
                "missing daemon-only SCRIPT note: stdout={rule_stdout} stderr={rule_stderr}"
            );

            // 3. Offline `rurge dns lookup --trace`: reports daemon-only [Host] script note, no W0027.
            let conf_dns = conf.clone();
            let data_dns = data.clone();
            let dns_out = tokio::task::spawn_blocking(move || {
                rurge_command()
                    .args(["dns", "lookup", "-c"])
                    .arg(&conf_dns)
                    .arg("--data-dir")
                    .arg(&data_dns)
                    .args(["--no-network", "--trace", "hooked.test"])
                    .output()
                    .unwrap()
            })
            .await
            .unwrap();
            let dns_stdout = String::from_utf8_lossy(&dns_out.stdout).into_owned();
            let dns_stderr = String::from_utf8_lossy(&dns_out.stderr).into_owned();
            assert!(
                dns_out.status.success(),
                "rurge dns lookup failed: stdout={dns_stdout} stderr={dns_stderr}"
            );
            assert!(
                dns_stderr.contains(
                    "[Host] `hooked.test`: scripts run only in the rurge daemon; resolved without the script"
                ),
                "missing daemon-only [Host] script trace: stdout={dns_stdout} stderr={dns_stderr}"
            );
            assert!(!dns_stdout.contains("W0027"), "{dns_stdout}");
            assert!(!dns_stderr.contains("W0027"), "{dns_stderr}");
            assert!(dns_stdout.contains("127.0.0.55"), "{dns_stdout}");

            // 4. Real `rurge run` daemon executing all four script hooks end to end.
            let mut cmd = rurge_run(&conf, &data);
            cmd.args(["--log-level", "info"])
                .arg("--log-file")
                .arg(daemon_logs_dir.join("rurge.log"));
            let (mut daemon, errors) =
                tokio::task::spawn_blocking(move || spawn_command_reading_stderr(cmd))
                    .await
                    .unwrap();
            let api = api_port(&daemon);
            let http_port = daemon.http;

            let url = format!("http://hooked.test:{origin_port}/echo");
            let response = http_get_off_the_runtime(http_port, &url, "").await;
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            assert!(
                response
                    .to_ascii_lowercase()
                    .contains("x-resp-script: patched"),
                "missing response script header: {response}"
            );
            assert!(
                response.ends_with("origin-body:rewritten"),
                "missing response script body rewrite: {response}"
            );

            let seen = origin.requests();
            assert_eq!(seen.len(), 1, "{seen:?}");
            assert_eq!(
                seen[0].header("x-req-script"),
                Some("applied"),
                "missing request script header at origin: {:?}",
                seen[0]
            );

            // Check GET /v1/requests/recent contains notes from all hooks and no secret.
            let recent_body = tokio::task::spawn_blocking(move || {
                let mut captured = String::new();
                wait_until("recent request record with script notes", || {
                    let (status, body) =
                        api_call(api, "GET", "/v1/requests/recent", "testkey", None);
                    if status != 200 {
                        return false;
                    }
                    let Ok(parsed) = serde_json::from_str::<Value>(&body) else {
                        return false;
                    };
                    let found = parsed["requests"].as_array().is_some_and(|reqs| {
                        reqs.iter().any(|r| {
                            r["url"].as_str().is_some_and(|u| u.ends_with("/echo"))
                                && r["status"] == "completed"
                        })
                    });
                    if found {
                        captured = body;
                    }
                    found
                });
                captured
            })
            .await
            .unwrap();
            assert!(!recent_body.contains("S3CR3T"), "{recent_body}");
            let recent_json: Value = serde_json::from_str(&recent_body).unwrap();
            let rec = recent_json["requests"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["url"].as_str().is_some_and(|u| u.ends_with("/echo")))
                .expect("request record for /echo");
            let notes: Vec<&str> = rec["notes"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|v| v.as_str())
                .collect();
            assert!(
                notes.contains(&"SCRIPT `rule-hook`: matched"),
                "missing SCRIPT rule note: {notes:?}"
            );
            assert!(
                notes.contains(&"http-request script `req-hook` changed the headers"),
                "missing http-request note: {notes:?}"
            );
            assert!(
                notes.contains(&"http-response script `resp-hook` changed the headers, body"),
                "missing http-response note: {notes:?}"
            );

            // Check GET /v1/dns contains `script:dns-hook` cache entry and no secret.
            let (dns_status, dns_api_body) = tokio::task::spawn_blocking(move || {
                api_call(api, "GET", "/v1/dns", "testkey", None)
            })
            .await
            .unwrap();
            assert_eq!(dns_status, 200, "{dns_api_body}");
            assert!(!dns_api_body.contains("S3CR3T"), "{dns_api_body}");
            let dns_json: Value = serde_json::from_str(&dns_api_body).unwrap();
            let dns_entry = dns_json["dnsCache"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["domain"] == "hooked.test")
                .expect("hooked.test must be cached in GET /v1/dns");
            assert_eq!(dns_entry["server"], "script:dns-hook", "{dns_json:#}");
            assert_eq!(dns_entry["data"], json!(["127.0.0.1"]), "{dns_json:#}");

            // Check GET /v1/scripting shows done == 1 for all 4 scripts and no secret.
            let (scripting_status, scripting_body) = tokio::task::spawn_blocking(move || {
                api_call(api, "GET", "/v1/scripting", "testkey", None)
            })
            .await
            .unwrap();
            assert_eq!(scripting_status, 200, "{scripting_body}");
            assert!(!scripting_body.contains("S3CR3T"), "{scripting_body}");
            assert!(!scripting_body.contains("argument"), "{scripting_body}");
            let scripting_json: Value = serde_json::from_str(&scripting_body).unwrap();
            let listed = scripting_json["scripts"].as_array().unwrap();
            assert_eq!(listed.len(), 4, "{scripting_json:#}");
            for name in ["dns-hook", "rule-hook", "req-hook", "resp-hook"] {
                let entry = listed
                    .iter()
                    .find(|s| s["name"] == name)
                    .unwrap_or_else(|| panic!("missing script {name} in {scripting_json:#}"));
                assert_eq!(
                    entry["runs"]["done"], 1,
                    "script {name} should have runs.done == 1: {entry:#}"
                );
            }

            // Graceful stop via POST /v1/stop and exit code 0.
            let (stop_status, stop_body) = tokio::task::spawn_blocking(move || {
                api_call(api, "POST", "/v1/stop", "testkey", Some("{}"))
            })
            .await
            .unwrap();
            assert_eq!(stop_status, 200, "{stop_body}");
            assert!(!stop_body.contains("S3CR3T"), "{stop_body}");
            let exit_code =
                tokio::task::spawn_blocking(move || (wait_for_exit(&mut daemon, 5), daemon))
                    .await
                    .unwrap();
            let (code, daemon) = exit_code;
            assert_eq!(
                code,
                Some(0),
                "daemon should exit cleanly with code 0 after POST /v1/stop"
            );

            // Verify stdout, stderr, and ALL daily-rotated `daemon-logs/rurge.log*` files.
            let stdout_lines = drained(&daemon.lines);
            let stderr_lines = drained(&errors);
            assert!(
                stdout_lines.iter().all(|line| !line.contains("S3CR3T")),
                "daemon stdout leaked secret: {stdout_lines:#?}"
            );
            assert!(
                stderr_lines.iter().all(|line| !line.contains("S3CR3T")),
                "daemon stderr leaked secret: {stderr_lines:#?}"
            );

            let mut daemon_log_files = 0usize;
            let mut daemon_log_text = String::new();
            for entry in std::fs::read_dir(&daemon_logs_dir).unwrap() {
                let path = entry.unwrap().path();
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("rurge.log"))
                {
                    daemon_log_files += 1;
                    daemon_log_text.push_str(&std::fs::read_to_string(&path).unwrap());
                }
            }
            assert!(
                daemon_log_files >= 1,
                "expected at least one rurge.log* file in {}",
                daemon_logs_dir.display()
            );
            assert!(
                daemon_log_text.contains("rurge running"),
                "daemon log missing startup INFO line: {daemon_log_text}"
            );
            assert!(!daemon_log_text.contains("S3CR3T"), "{daemon_log_text}");
        }

        #[test]
        fn script_cli_flags_reject_out_of_range_values() {
            let dir = tempfile::tempdir().unwrap();
            let conf = dir.path().join("t.conf");
            std::fs::write(&conf, "[General]\n[Rule]\nFINAL,DIRECT\n").unwrap();

            rurge_command()
                .arg("run")
                .arg("-c")
                .arg(&conf)
                .args(["--script-concurrency", "0"])
                .assert()
                .code(2)
                .stderr(predicate::str::contains("out of range"));

            rurge_command()
                .arg("run")
                .arg("-c")
                .arg(&conf)
                .args(["--script-concurrency", "65"])
                .assert()
                .code(2)
                .stderr(predicate::str::contains("out of range"));

            rurge_command()
                .arg("run")
                .arg("-c")
                .arg(&conf)
                .args(["--script-memory-limit", "512k"])
                .assert()
                .code(2)
                .stderr(predicate::str::contains("below the minimum"));

            rurge_command()
                .arg("run")
                .arg("-c")
                .arg(&conf)
                .env("RURGE_SCRIPT_CONCURRENCY", "0")
                .assert()
                .code(2)
                .stderr(predicate::str::contains("out of range"));

            rurge_command()
                .arg("run")
                .arg("-c")
                .arg(&conf)
                .env("RURGE_SCRIPT_MEMORY_LIMIT", "512k")
                .assert()
                .code(2)
                .stderr(predicate::str::contains("below the minimum"));
        }
    }
}

mod service {
    use super::rurge_command;
    use assert_cmd::Command;
    use predicates::prelude::*;

    /// `SUDO_UID` is removed: `service ... --user` refuses to run under sudo,
    /// and these dry runs must not depend on how the suite was started.
    fn rurge() -> Command {
        let mut cmd = rurge_command();
        cmd.env_remove("SUDO_UID");
        cmd
    }

    #[test]
    fn install_dry_run_prints_the_plan_for_this_platform() {
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("my rurge.conf");
        std::fs::write(&conf, "[General]\n[Rule]\nFINAL,DIRECT\n").unwrap();
        let out = rurge()
            .args([
                "service",
                "install",
                "--user",
                "--system-proxy",
                "--dry-run",
                "-c",
            ])
            .arg(&conf)
            .assert()
            .success();
        let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
        assert!(text.contains("my rurge.conf"), "{text}");
        assert!(text.contains("--system-proxy"), "{text}");
        assert!(text.ends_with("dry run: nothing was changed\n"), "{text}");
        if cfg!(windows) {
            assert!(
                text.contains("run: schtasks /create /tn rurge /sc onlogon /tr "),
                "{text}"
            );
        } else if cfg!(target_os = "macos") {
            assert!(
                text.contains("io.rurge.daemon.plist:")
                    && text.contains("run: launchctl bootstrap gui/"),
                "{text}"
            );
        } else {
            assert!(
                text.contains("rurge.service:") && text.contains("ExecStart="),
                "{text}"
            );
            assert!(
                text.contains("run: systemctl --user enable --now rurge"),
                "{text}"
            );
        }
    }

    #[test]
    fn uninstall_dry_run_and_a_missing_profile() {
        let out = rurge()
            .args(["service", "uninstall", "--user", "--dry-run"])
            .assert()
            .success();
        let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
        assert!(text.contains("run: "), "{text}");
        assert!(text.ends_with("dry run: nothing was changed\n"), "{text}");
        rurge()
            .args([
                "service",
                "install",
                "--dry-run",
                "-c",
                "no-such-profile.conf",
            ])
            .assert()
            .code(2)
            .stderr(predicate::str::contains("cannot find the profile"));
    }
}
