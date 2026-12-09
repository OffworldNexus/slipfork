//! `exec` and `shell` remedies with no world running: real binary, real scratch folder, no pod.
//!
//! The scratch project lives on `/var/tmp` (disk, never RAM `/tmp`) and is deliberately never
//! booted, so no daemon starts and no engine runs. `exec web` with no `--` is refused before any
//! daemon is consulted and names `slipfork shell web`; `exec web -- <cmd>` with the world down
//! names `slipfork up` and nothing else.

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

const ANSI: &str = "\u{1b}[";

fn scratch() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock reads after the epoch")
        .as_nanos();
    let root = PathBuf::from("/var/tmp")
        .join(format!("slipfork-exec-down-{}-{nanos}", std::process::id()));
    // The `.slipfork` record makes `web-app` a project, so the daemon's own remedies are reached.
    fs::create_dir_all(root.join("web-app/.slipfork")).expect("create the scratch project");
    root
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .args(args)
        .current_dir(root.join("web-app"))
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output_explained(SLIPFORK_HINT)
}

fn shutdown(root: &Path) {
    let socket = root.join("run/daemon.sock");
    if let Ok(mut stream) = UnixStream::connect(socket) {
        let _ = stream.write_all(b"{\"v\":1,\"id\":\"bye\",\"method\":\"shutdown\"}\n");
        let mut reply = [0_u8; 256];
        let _ = stream.read(&mut reply);
    }
}

#[test]
fn exec_remedies_without_a_running_world_name_the_right_next_step() {
    let root = scratch();

    // `exec <service>` with no `--`: refused before any daemon, with the shell verb as the remedy.
    let bare = run(&root, &["exec", "web"]);
    assert_eq!(bare.status.code(), Some(2), "{bare:?}");
    let stderr = String::from_utf8_lossy(&bare.stderr);
    assert_eq!(stderr.matches("next:").count(), 1, "{stderr}");
    assert!(
        stderr.contains("next: run `slipfork shell web` for an interactive shell"),
        "{stderr}"
    );
    assert!(!stderr.contains(ANSI), "piped errors stay plain: {stderr}");

    // `exec` with neither a target nor `--`: the shipped help remedy, and nothing else.
    let alone = run(&root, &["exec"]);
    assert_eq!(alone.status.code(), Some(2), "{alone:?}");
    let stderr = String::from_utf8_lossy(&alone.stderr);
    assert_eq!(stderr.matches("next:").count(), 1, "{stderr}");
    assert!(
        stderr.contains("next: run `slipfork exec --help` to see the shipped form"),
        "{stderr}"
    );

    // `exec <service> -- <cmd>` with the world down: one clear `up` remedy, nothing started.
    let down = run(&root, &["exec", "web", "--", "true"]);
    assert_eq!(down.status.code(), Some(1), "{down:?}");
    let stderr = String::from_utf8_lossy(&down.stderr);
    assert_eq!(stderr.matches("next:").count(), 1, "{stderr}");
    assert!(stderr.contains("next: run `slipfork up`"), "{stderr}");
    assert_eq!(stderr.matches("slipfork up").count(), 1, "{stderr}");
    assert!(!stderr.contains(ANSI), "piped errors stay plain: {stderr}");
    assert!(
        !root.join("run/daemon.sock").exists(),
        "a refused exec must not start a daemon"
    );

    // `--json` carries the same typed code with zero ANSI.
    let json = run(&root, &["exec", "web", "--json", "--", "true"]);
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    let stdout = String::from_utf8_lossy(&json.stdout);
    assert!(stdout.contains("\"code\":\"no-world\""), "{stdout}");
    assert!(!stdout.contains(ANSI), "--json emits zero ANSI: {stdout}");

    // `exec -- <cmd>` names no target: the cwd is read only by a running world, so with the world
    // down the answer is the same `no-world` remedy, and the parser accepts the missing target.
    let cwd_pick = run(&root, &["exec", "--", "true"]);
    assert_eq!(cwd_pick.status.code(), Some(1), "{cwd_pick:?}");
    let stderr = String::from_utf8_lossy(&cwd_pick.stderr);
    assert_eq!(stderr.matches("next:").count(), 1, "{stderr}");
    assert!(stderr.contains("next: run `slipfork up`"), "{stderr}");
    let json_pick = run(&root, &["exec", "--json", "--", "true"]);
    assert_eq!(json_pick.status.code(), Some(1), "{json_pick:?}");
    let stdout = String::from_utf8_lossy(&json_pick.stdout);
    assert!(stdout.contains("\"code\":\"no-world\""), "{stdout}");
    assert!(
        stdout.contains("no world is running in this project"),
        "the refusal names the project, not the directory: {stdout}"
    );
    assert!(!stdout.contains("this directory"), "{stdout}");

    shutdown(&root);
    let _ = fs::remove_dir_all(&root);
}
