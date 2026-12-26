//! `slipfork auth` through the shipped binary, against the loopback OSPP v1 reference server.
//!
//! One journey walks the `specs/05` §5.1 contract: the no-endpoint and bad-endpoint refusals (text
//! and `--json`), a `wss://` URL aimed at a plain loopback port, a silent server that the handshake
//! bound ends, `--ospp-endpoint` winning over a decoy positional, a record that refuses another URL
//! before any socket opens, same-URL re-pairing, `--json` success and refusal, and a browser denial
//! mapped from its `error` frame code. A second test pins the corrupt-record refusal, which must
//! open no socket. Every child process runs under a deadline and is killed if it overstays.

#[allow(dead_code, unused_imports)]
#[path = "../../slipfork-ospp/tests/support/server.rs"]
mod server;
#[path = "support/spawn.rs"]
mod spawn;

use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use server::{ReferenceOsppServer, ReferenceServerConfig};
use spawn::{SLIPFORK_HINT, SpawnExplained};
use tempfile::TempDir;

/// The longest a browser stand-in may take to see a `pair_handle` and answer it.
const PAIR_LIMIT: Duration = Duration::from_secs(30);
/// The longest any other run may take. The handshake bound is 10 s, so a hang fails well before this.
const REFUSAL_LIMIT: Duration = Duration::from_secs(60);
/// The `next:` remedy for an endpoint the rules refuse (`specs/05` §5.1).
const BAD_ENDPOINT_NEXT: &str =
    "use wss://, or ws:// on localhost, 127.0.0.1, or ::1 with no credentials, query, or fragment";

/// What the browser stand-in does with the one pending handle.
#[derive(Clone, Copy)]
enum Verdict {
    Approve,
    Deny,
}

/// A `slipfork` command with HOME, XDG state, config and runtime all under `root`.
fn slipfork(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_slipfork"));
    command
        .args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root.join("home"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::null());
    command
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8 output")
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).expect("read record")).expect("record is JSON")
}

fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777
}

fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Waits for `child` under `limit`; a run that overstays is killed and fails the test.
fn wait_bounded(mut child: Child, limit: Duration) -> Output {
    let deadline = Instant::now() + limit;
    while child.try_wait().expect("poll child").is_none() {
        if Instant::now() >= deadline {
            kill_and_reap(&mut child);
            panic!("slipfork auth did not finish within {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().expect("collect output")
}

/// Spawns `command` with piped output and waits for it under `limit`.
fn run_bounded(mut command: Command, limit: Duration) -> Output {
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_explained(SLIPFORK_HINT);
    wait_bounded(child, limit)
}

/// Runs `command` while the browser stand-in decides the one pending pairing on `server`.
fn run_pairing(server: &ReferenceOsppServer, mut command: Command, verdict: Verdict) -> Output {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_explained(SLIPFORK_HINT);
    let deadline = Instant::now() + PAIR_LIMIT;
    loop {
        let pending = server
            .state()
            .pairings
            .iter()
            .find(|pairing| !pairing.approved)
            .map(|pairing| pairing.handle.clone());
        if let Some(handle) = pending {
            match verdict {
                Verdict::Approve => server.approve_pairing(&handle),
                Verdict::Deny => server.reject_pairing(&handle),
            }
            break;
        }
        if child.try_wait().expect("poll child").is_some() {
            break;
        }
        if Instant::now() >= deadline {
            kill_and_reap(&mut child);
            panic!("no pair_handle was issued within {PAIR_LIMIT:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    wait_bounded(child, REFUSAL_LIMIT)
}

/// One refusal: exit 1, and exactly the `error:` and `next:` lines on stderr. Stdout is empty
/// unless the pairing had already printed its pair URL, which is the only stdout line allowed.
fn assert_refusal(output: &Output, error: &str, next: &str) {
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    let stdout = text(&output.stdout);
    assert!(
        stdout
            .lines()
            .all(|line| line.starts_with("http://127.0.0.1:") && line.contains("/pair#handle=")),
        "{stdout}"
    );
    // Progress lines (`→ ...`) may precede the refusal; the refusal itself is exactly two lines.
    let refusal: Vec<&str> = stderr
        .lines()
        .filter(|line| !line.starts_with('→'))
        .collect();
    assert_eq!(refusal, [error, next], "{stderr}");
    assert!(!stderr.contains('\u{1b}'), "{stderr}");
}

/// One `--json` refusal: exit 1, one object on stdout with the three fields, and zero ANSI.
fn assert_json_refusal(output: &Output, code: &str, message: &str, next: &str) {
    let stdout = text(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(!stdout.contains('\u{1b}'), "{stdout}");
    assert_eq!(
        serde_json::from_str::<Value>(&stdout).expect("one JSON object"),
        json!({"error": {"code": code, "message": message, "next": next}})
    );
}

/// A TCP listener that accepts one connection and never answers it.
fn silent_server_url() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind silent listener");
    let port = listener.local_addr().expect("silent addr").port();
    std::thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            std::thread::sleep(Duration::from_secs(20));
            drop(stream);
        }
    });
    format!("ws://127.0.0.1:{port}/ospp")
}

#[test]
fn slipfork_auth_pairs_this_machine_and_refuses_another_endpoint() {
    let fresh = TempDir::new_in("/var/tmp").expect("disk root");
    let paired = TempDir::new_in("/var/tmp").expect("disk root");
    let record: PathBuf = paired.path().join("state/slipfork/ospp.json");
    let approved = ReferenceOsppServer::start(ReferenceServerConfig::default());
    let other = ReferenceOsppServer::start(ReferenceServerConfig::default());
    let url = approved.endpoint().as_str().to_owned();
    let other_url = other.endpoint().as_str().to_owned();

    // 1. No endpoint anywhere: one refusal and no record.
    let output = run_bounded(slipfork(fresh.path(), &["auth"]), REFUSAL_LIMIT);
    assert_refusal(
        &output,
        "error: this machine has no OSPP endpoint",
        "next: slipfork auth <endpoint-url>",
    );

    // 2. An https URL is not an ospp-v1 endpoint, in text and in --json.
    let output = run_bounded(
        slipfork(fresh.path(), &["auth", "https://ci.example.com/ospp"]),
        REFUSAL_LIMIT,
    );
    assert_refusal(
        &output,
        "error: endpoint is not a valid ospp-v1 URL",
        &format!("next: {BAD_ENDPOINT_NEXT}"),
    );
    let output = run_bounded(
        slipfork(
            fresh.path(),
            &["auth", "https://ci.example.com/ospp", "--json"],
        ),
        REFUSAL_LIMIT,
    );
    assert_json_refusal(
        &output,
        "bad-endpoint",
        "endpoint is not a valid ospp-v1 URL",
        BAD_ENDPOINT_NEXT,
    );

    // 3. wss:// aimed at a plain loopback port is a refusal, never a TLS provider panic.
    let plain = ReferenceOsppServer::start(ReferenceServerConfig::default());
    let wss = format!("wss://127.0.0.1:{}/_ospp/v1", plain.endpoint().port());
    let output = run_bounded(
        slipfork(fresh.path(), &["auth", wss.as_str()]),
        REFUSAL_LIMIT,
    );
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert_eq!(
        stderr
            .lines()
            .filter(|line| line.starts_with("error: "))
            .count(),
        1,
        "{stderr}"
    );
    assert!(output.stdout.is_empty(), "{}", text(&output.stdout));
    assert!(!fresh.path().join("state/slipfork/ospp.json").exists());

    // 4. A silent server: the handshake bound turns the wait into one refusal.
    let silent = silent_server_url();
    let output = run_bounded(
        slipfork(fresh.path(), &["auth", silent.as_str()]),
        REFUSAL_LIMIT,
    );
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert_eq!(
        stderr
            .lines()
            .filter(|line| line.starts_with("error: "))
            .count(),
        1,
        "{stderr}"
    );
    assert!(
        stderr.contains("next: run slipfork auth again, or check the endpoint"),
        "{stderr}"
    );

    // 5. --ospp-endpoint wins over a decoy positional URL on a closed port, then pairs.
    let output = run_pairing(
        &approved,
        slipfork(
            paired.path(),
            &[
                "auth",
                "ws://127.0.0.1:9/ospp",
                "--ospp-endpoint",
                url.as_str(),
            ],
        ),
        Verdict::Approve,
    );
    let stdout = text(&output.stdout);
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout}");
    assert!(
        lines[0].starts_with("http://127.0.0.1:") && lines[0].contains("/pair#handle="),
        "{stdout}"
    );
    assert!(
        lines[1].starts_with("[auth] paired p256:")
            && lines[1].contains('…')
            && lines[1].ends_with("account=alice"),
        "{stdout}"
    );
    assert_eq!(lines[2], "next: slipfork up", "{stdout}");
    assert!(!stdout.contains('\u{1b}'), "{stdout}");
    for phase in ["→ solving ALTCHA", "→ awaiting approval", "→ approved"] {
        assert!(stderr.contains(phase), "{stderr}");
    }
    assert_eq!(
        read_json(&record),
        json!({ "endpoint": url, "account": "alice", "machine": "dev-laptop" })
    );
    assert_eq!(mode_of(&record), 0o600);
    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname").expect("hostname");
    assert_eq!(approved.state().pairings[0].hostname, hostname.trim());

    // 6. The same URL pairs again and atomically replaces the record.
    let output = run_pairing(
        &approved,
        slipfork(paired.path(), &["auth", url.as_str()]),
        Verdict::Approve,
    );
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(approved.state().pairings.len(), 2);
    assert_eq!(mode_of(&record), 0o600);

    // 7. A different URL is refused before any socket opens; the record is untouched.
    let before = std::fs::read(&record).expect("record");
    let remedy = format!(
        "next: delete {} and run slipfork auth <endpoint-url>",
        record.display()
    );
    let output = run_bounded(
        slipfork(paired.path(), &["auth", other_url.as_str()]),
        REFUSAL_LIMIT,
    );
    assert_refusal(
        &output,
        &format!("error: this machine is already paired with {url}"),
        &remedy,
    );
    assert_eq!(std::fs::read(&record).expect("record"), before);
    assert!(
        other.state().requests.is_empty(),
        "the refused endpoint was contacted"
    );

    // 8. --json success: one object on stdout, the pair URL on stderr, no progress lines.
    let output = run_pairing(
        &approved,
        slipfork(paired.path(), &["auth", url.as_str(), "--json"]),
        Verdict::Approve,
    );
    let stdout = text(&output.stdout);
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert_eq!(
        serde_json::from_str::<Value>(&stdout).expect("one JSON object"),
        json!({ "endpoint": url, "account": "alice", "machine": "dev-laptop" })
    );
    assert!(!stdout.contains('\u{1b}'), "{stdout}");
    assert!(stderr.contains("#handle="), "{stderr}");
    assert!(!stderr.contains('→'), "{stderr}");

    // 9. --json refusal: one object on stdout, and the other endpoint is never contacted.
    let output = run_bounded(
        slipfork(paired.path(), &["auth", other_url.as_str(), "--json"]),
        REFUSAL_LIMIT,
    );
    assert_json_refusal(
        &output,
        "ospp",
        &format!("this machine is already paired with {url}"),
        &format!(
            "delete {} and run slipfork auth <endpoint-url>",
            record.display()
        ),
    );
    assert!(
        other.state().requests.is_empty(),
        "the refused endpoint was contacted"
    );

    // 10. A browser denial maps from its `error` frame code; the server's own text never prints.
    let before = std::fs::read(&record).expect("record");
    let output = run_pairing(
        &approved,
        slipfork(paired.path(), &["auth", url.as_str()]),
        Verdict::Deny,
    );
    assert_refusal(
        &output,
        "error: the pairing was denied in the browser",
        "next: run slipfork auth again and approve the pairing",
    );
    assert!(
        !text(&output.stderr).contains("reference-denial-text"),
        "server text reached the terminal"
    );
    assert_eq!(std::fs::read(&record).expect("record"), before);
}

#[test]
fn a_corrupt_pairing_record_is_refused_before_any_socket_opens() {
    let root = TempDir::new_in("/var/tmp").expect("disk root");
    let record: PathBuf = root.path().join("state/slipfork/ospp.json");
    std::fs::create_dir_all(record.parent().expect("record directory")).expect("state directory");
    std::fs::write(&record, b"{not json").expect("corrupt record");
    std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o600)).expect("mode 0600");
    let server = ReferenceOsppServer::start(ReferenceServerConfig::default());
    let url = server.endpoint().as_str().to_owned();
    let remedy = format!(
        "next: delete {} and run slipfork auth <endpoint-url>",
        record.display()
    );

    // Text: one `error:` line naming the cause, then the one `next:` remedy.
    let output = run_bounded(
        slipfork(root.path(), &["auth", url.as_str()]),
        REFUSAL_LIMIT,
    );
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(output.stdout.is_empty(), "{}", text(&output.stdout));
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 2, "{stderr}");
    assert!(
        lines[0].starts_with("error: cannot read the pairing record: "),
        "{stderr}"
    );
    assert_eq!(lines[1], remedy, "{stderr}");
    assert!(
        server.state().requests.is_empty(),
        "a corrupt record must open no socket"
    );

    // --json: one object with the `pairing-store` code, the same message and the same remedy.
    let output = run_bounded(
        slipfork(root.path(), &["auth", url.as_str(), "--json"]),
        REFUSAL_LIMIT,
    );
    let stdout = text(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(!stdout.contains('\u{1b}'), "{stdout}");
    let object: Value = serde_json::from_str(&stdout).expect("one JSON object");
    assert_eq!(object["error"]["code"], "pairing-store", "{stdout}");
    assert!(
        object["error"]["message"]
            .as_str()
            .is_some_and(|message| message.starts_with("cannot read the pairing record: ")),
        "{stdout}"
    );
    assert_eq!(
        object["error"]["next"].as_str(),
        remedy.strip_prefix("next: "),
        "{stdout}"
    );
    assert!(
        server.state().requests.is_empty(),
        "a corrupt record must open no socket"
    );
}
