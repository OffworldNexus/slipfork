//! Status surface: the `doctor` rows and the real-PTY plain output.
#![recursion_limit = "256"]

#[path = "support/spawn.rs"]
mod spawn;

#[path = "support/status_surface.rs"]
mod support;
use crate::spawn::SpawnExplained;
use support::*;

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

#[test]
fn doctor_has_five_plain_rows_and_fails_closed_on_missing_tools() {
    let root = host_scratch("status-doctor", &[]);
    let injected_path = root.join("bin");
    fs::create_dir_all(&injected_path).expect("create injected PATH");
    let unshare_available = Path::new("/usr/bin/unshare").is_file();
    if unshare_available {
        std::os::unix::fs::symlink("/usr/bin/unshare", injected_path.join("unshare"))
            .expect("link unshare into the injected PATH");
        std::os::unix::fs::symlink("/usr/bin/true", injected_path.join("true"))
            .expect("link true into the injected PATH");
    }
    let btrfs = slipfork_world::is_btrfs_path(&root).unwrap_or(false)
        || slipfork_world::is_btrfs_path(&root.join("state")).unwrap_or(false);
    /// Whether a writable Btrfs mount is visible in this process's mount table.
    fn writable_btrfs_visible() -> bool {
        let Ok(table) = std::fs::read_to_string("/proc/self/mountinfo") else {
            return false;
        };
        table.lines().any(|line| {
            let Some((head, tail)) = line.split_once(" - ") else {
                return false;
            };
            let point = head.split_ascii_whitespace().nth(4).unwrap_or_default();
            let fstype = tail.split_ascii_whitespace().next().unwrap_or_default();
            let Ok(path) = std::ffi::CString::new(point) else {
                return false;
            };
            // SAFETY: `access(2)` reads only the NUL-terminated path, and this process's credentials.
            fstype == "btrfs" && unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0
        })
    }
    // A writable Btrfs mount on this host makes a non-Btrfs scratch root a `⚠` Storage row, which
    // never counts toward the verdict; without one that row fails.
    let storage_warns = !btrfs && writable_btrfs_visible();
    // The injected PATH has no crun and no systemctl, the runtime has no daemon socket, and a
    // non-Btrfs scratch root with no writable Btrfs mount fails Storage: every row is closed.
    let expected_issues = 4 - usize::from(btrfs || storage_warns);
    let output = Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .arg("doctor")
        .current_dir(&root)
        .env("PATH", &injected_path)
        .env("HOME", root.join("home"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("NO_COLOR", "1")
        .output_explained("doctor must run");
    let stdout = String::from_utf8(output.stdout).expect("doctor is UTF-8");
    assert_eq!(row_count(&stdout), 5, "{stdout}");
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert!(
        stdout.starts_with(&format!("✗ {expected_issues} issue(s) found")),
        "{stdout}"
    );
    assert_eq!(
        next_count(&stdout),
        expected_issues + usize::from(storage_warns),
        "{stdout}"
    );
    for name in [
        "Storage",
        "Containers",
        "Daemon",
        "Domains",
        "Process limits",
    ] {
        assert!(stdout.contains(name), "missing {name}: {stdout}");
    }
    assert!(stdout.contains("crun not installed"), "{stdout}");
    // The unit name is a copy-verbatim remedy; the jargon guard covers the rest.
    let readable = stdout.replace("slipfork-ingress", "");
    for jargon in ["netns", "ingress", "unprivileged user", ":80"] {
        assert!(!readable.contains(jargon), "leaked `{jargon}`: {stdout}");
    }
    assert!(!stdout.contains(ANSI), "piped doctor stays plain: {stdout}");

    let json = Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .args(["doctor", "--json"])
        .current_dir(&root)
        .env("PATH", &injected_path)
        .env("HOME", root.join("home"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output_explained("doctor --json must run");
    let parsed: Value = serde_json::from_slice(&json.stdout).expect("doctor --json parses");
    assert_eq!(parsed["ready"], false);
    let checks = parsed["checks"].as_array().expect("checks is an array");
    assert_eq!(checks.len(), 5);
    let names: Vec<&str> = checks
        .iter()
        .map(|check| check["name"].as_str().expect("check name"))
        .collect();
    assert_eq!(
        names,
        [
            "Storage",
            "Containers",
            "Daemon",
            "Domains",
            "Process limits"
        ]
    );
    assert!(!String::from_utf8_lossy(&json.stdout).contains(ANSI));

    // With real tools on PATH the five rows stay five and the verdict matches the header.
    let crun_available = Command::new("/usr/bin/crun")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());
    let ready = Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .arg("doctor")
        .current_dir(&root)
        .env("HOME", root.join("home"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("NO_COLOR", "1")
        .output_explained("doctor must run");
    let stdout = String::from_utf8(ready.stdout).expect("doctor is UTF-8");
    assert_eq!(row_count(&stdout), 5, "{stdout}");
    let ready_line = stdout.starts_with("✓ Ready") || stdout.starts_with("⚠ Ready");
    assert_eq!(
        ready.status.code(),
        Some(if ready_line { 0 } else { 1 }),
        "{stdout}"
    );
    if crun_available && unshare_available && userns_ok() {
        assert!(
            stdout.contains("rootless container sandboxing enabled"),
            "{stdout}"
        );
    } else {
        assert!(stdout.contains("rootless container sandboxing"), "{stdout}");
    }
}

#[test]
fn a_real_pty_stays_plain_under_no_color_and_term_dumb() {
    if !Command::new("script")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
    {
        eprintln!("skipping PTY assertion: `script` (util-linux) is not available");
        return;
    }
    let root = host_scratch("status-pty", &[]);
    for envs in [vec![("NO_COLOR", "1")], vec![("TERM", "dumb")]] {
        let line = format!("'{}' status", env!("CARGO_BIN_EXE_slipfork"));
        let mut command = Command::new("script");
        command
            .args(["-qec", &line, "/dev/null"])
            .current_dir(&root)
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_RUNTIME_DIR", root.join("run"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("TERM", "xterm-256color")
            .env_remove("NO_COLOR");
        for (key, value) in &envs {
            command.env(key, value);
        }
        let output = command.output().expect("script must run");
        assert!(output.status.success(), "{output:?}");
        assert!(
            !String::from_utf8_lossy(&output.stdout).contains(ANSI),
            "{envs:?} emitted ANSI on a PTY"
        );
    }
}
