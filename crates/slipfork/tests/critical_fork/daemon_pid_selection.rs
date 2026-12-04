//! `daemon_pid`'s exact-runtime selection, unit-tested over REAL spawned processes.

use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{SystemTime, UNIX_EPOCH};

use super::lab_daemons::exact_runtime_daemon;

/// A live `__daemon`-argv process group holding `XDG_RUNTIME_DIR=<runtime>`. Its `sleep` child
/// shares the group, so drop signals the whole group and leaves nothing behind.
struct Fixture(Child);

impl Fixture {
    fn spawn(runtime: &Path) -> Self {
        let child = Command::new("sh")
            .args(["-c", "sleep 30; exit 0", "__daemon"])
            .env("XDG_RUNTIME_DIR", runtime)
            .process_group(0)
            .spawn()
            .expect("spawn a real process standing in for a daemon");
        Self(child)
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Ok(pgid) = i32::try_from(self.pid()) {
            // SAFETY: `kill(2)` with a negative pid signals only this fixture's own process
            // group, created by `process_group(0)` in `spawn`.
            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }
        }
        let _ = self.0.wait();
    }
}

/// The `(pid, cmdline, environ)` triples `daemon_pid` reads from `/proc`, for live fixtures.
fn observe(fixtures: &[&Fixture]) -> Vec<(u32, Vec<u8>, Vec<u8>)> {
    fixtures
        .iter()
        .map(|fixture| {
            let pid = fixture.pid();
            let cmdline = fs::read(format!("/proc/{pid}/cmdline")).expect("read the argv");
            let environ = fs::read(format!("/proc/{pid}/environ")).expect("read the environ");
            (pid, cmdline, environ)
        })
        .collect()
}

fn unique_runtime() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    PathBuf::from(format!(
        "/run/slipfork-m3238-{}-{nanos}",
        std::process::id()
    ))
}

fn look_alike_old(runtime: &Path) -> PathBuf {
    PathBuf::from(format!("{}-old", runtime.display()))
}

#[test]
fn exact_runtime_daemon_is_selected_over_leaked_look_alikes() {
    let runtime = unique_runtime();
    let exact = Fixture::spawn(&runtime);
    let old = Fixture::spawn(&look_alike_old(&runtime));
    let nested = Fixture::spawn(&runtime.join("x"));
    let processes = observe(&[&exact, &old, &nested]);
    assert_eq!(exact_runtime_daemon(&runtime, &processes), Ok(exact.pid()));
}

#[test]
fn zero_exact_matches_fail_closed_and_name_the_look_alikes() {
    let runtime = unique_runtime();
    let old = Fixture::spawn(&look_alike_old(&runtime));
    let nested = Fixture::spawn(&runtime.join("x"));
    let processes = observe(&[&old, &nested]);
    let error =
        exact_runtime_daemon(&runtime, &processes).expect_err("no exact daemon must fail closed");
    assert!(error.contains("but found 0"), "{error}");
    assert!(error.contains(&format!("pid {}", old.pid())), "{error}");
    assert!(error.contains(&format!("pid {}", nested.pid())), "{error}");
}

#[test]
fn two_exact_matches_fail_closed() {
    let runtime = unique_runtime();
    let first = Fixture::spawn(&runtime);
    let second = Fixture::spawn(&runtime);
    let processes = observe(&[&first, &second]);
    let error =
        exact_runtime_daemon(&runtime, &processes).expect_err("two exact daemons must fail closed");
    assert!(error.contains("but found 2"), "{error}");
}
