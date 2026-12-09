//! CLI-level check for `slipfork __ingress` usage errors.
//!
//! The descriptor handoff itself is proven by the protected `critical_daemon.rs` journey,
//! which forwards real loopback connections through a live daemon socket.

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::SpawnExplained;
use std::process::Command;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;
use live_lab::host_scratch;

#[test]
fn unknown_arguments_fail_with_exactly_one_error_and_next_line() {
    // Parsing runs before any privilege check or bind, so this holds at every uid.
    let root = host_scratch("ingress-usage", &[]);
    let output = Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .args(["__ingress", "--bogus"])
        .env("XDG_RUNTIME_DIR", &root)
        .output_explained("run the ingress usage check");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 2, "{stderr}");
    assert!(lines[0].starts_with("error: "), "{stderr}");
    assert!(lines[1].starts_with("next: "), "{stderr}");
}
