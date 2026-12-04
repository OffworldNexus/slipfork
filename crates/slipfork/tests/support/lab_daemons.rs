//! The daemons of exactly one lab, found by its exact environment, and their teardown.
//!
//! A lab owns a process only when that process's environment carries the lab's `XDG_RUNTIME_DIR`
//! AND its `XDG_STATE_HOME` as whole `KEY=value` entries. Labs can share one tmpfs runtime base
//! (every `do_vm.py test` suite exports the same `XDG_RUNTIME_DIR`), so a substring match would
//! count, or signal, another lab's daemon. Supervisors inherit both variables from the CLI that
//! spawned them, so the same rule covers the whole process family.
//!
//! Teardown order on every exit path: the lab's worlds are stopped through its own CLI while its
//! daemon still answers (`stop_lab_worlds`), then the daemon is asked to shut down over its socket,
//! then every survivor gets SIGTERM and, if it is still alive after `TERM_GRACE`, SIGKILL.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How long a clean stop (worlds down, daemon shutdown) may take before survivors are signalled.
const CLEAN_STOP: Duration = Duration::from_secs(15);
/// How long a SIGTERMed survivor gets to exit before it is SIGKILLed.
const TERM_GRACE: Duration = Duration::from_secs(5);

/// One lab's identity: the runtime directory and the state home its daemons were started with.
pub struct LabDaemons {
    runtime: PathBuf,
    state: PathBuf,
}

impl LabDaemons {
    pub fn new(runtime: &Path, state: &Path) -> Self {
        Self {
            runtime: runtime.to_path_buf(),
            state: state.to_path_buf(),
        }
    }

    /// Every live process of this lab: `__daemon`, `__supervise` or a world init whose environment
    /// names this lab's runtime and state exactly. Other labs' processes are never returned.
    pub fn survivors(&self) -> Vec<u32> {
        processes_where(lab_argv, |environ| {
            has_entry(environ, "XDG_RUNTIME_DIR", &self.runtime)
                && has_entry(environ, "XDG_STATE_HOME", &self.state)
        })
    }

    /// Stops this lab's worlds through its own CLI, then shuts its daemon down and ends every
    /// survivor. Never SIGKILLs straight away: a daemon gets its clean stop first.
    pub fn stop(&self) {
        stop_lab_worlds(&self.runtime, &self.state, &self.state.join("data"));
        if let Ok(mut stream) = UnixStream::connect(self.runtime.join("daemon.sock")) {
            let _ = stream.write_all(b"{\"v\":1,\"id\":\"lab-stop\",\"method\":\"shutdown\"}\n");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reply = [0_u8; 128];
            let _ = stream.read(&mut reply);
        }
        end_survivors(|| self.survivors());
    }

    /// Stops this lab, then fails naming every of its processes that is still alive.
    pub fn assert_none_left(&self) {
        self.stop();
        let left = self.survivors();
        assert!(
            left.is_empty(),
            "this lab's process(es) {left:?} survived its teardown (runtime {}, state {})\nnext: `kill -TERM {}`, then inspect the lab's `daemon.log` under its state home",
            self.runtime.display(),
            self.state.display(),
            left.first().copied().unwrap_or_default()
        );
    }
}

/// Stops every world of the lab that listens on `runtime`, through the shipped CLI and the lab's
/// own environment, while its daemon still answers. Skipped without a `daemon.sock`, so `down`
/// never spawns a fresh daemon just to stop nothing. Bounded: a `down` that hangs is killed.
pub fn stop_lab_worlds(runtime: &Path, state: &Path, data: &Path) {
    if !runtime.join("daemon.sock").exists() {
        return;
    }
    let Ok(mut child) = Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .arg("down")
        .env("XDG_RUNTIME_DIR", runtime)
        .env("XDG_STATE_HOME", state)
        .env("XDG_DATA_HOME", data)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    if !wait_until(|| matches!(child.try_wait(), Ok(Some(_))), CLEAN_STOP) {
        let _ = child.kill();
    }
    let _ = child.wait();
}

/// Ends every process `survivors` reports: waits for a clean exit, then SIGTERM, then SIGKILL for
/// whatever is still alive after `TERM_GRACE`. Callers pass a scope that names only their own lab.
pub fn end_survivors(survivors: impl Fn() -> Vec<u32>) {
    if wait_until(|| survivors().is_empty(), CLEAN_STOP) {
        return;
    }
    signal_all(&survivors(), libc::SIGTERM);
    if wait_until(|| survivors().is_empty(), TERM_GRACE) {
        return;
    }
    signal_all(&survivors(), libc::SIGKILL);
    wait_until(|| survivors().is_empty(), TERM_GRACE);
}

/// Whether `cmdline` (NUL-separated argv) is a lab-owned process: a daemon, a supervisor, or a world
/// init. Pod helpers inherit the lab environment and are caught by their supervisor's scope.
pub fn lab_argv(cmdline: &[u8]) -> bool {
    cmdline.split(|byte| *byte == 0).any(|arg| {
        arg == b"__daemon" || arg == b"__supervise" || arg.ends_with(b"slipfork-world-init")
    })
}

/// The live pids whose argv satisfies `argv` and whose environment (NUL-separated `KEY=value`
/// bytes from `/proc`) satisfies `environ`. Zombies have an empty cmdline and never match.
pub fn processes_where(argv: impl Fn(&[u8]) -> bool, environ: impl Fn(&[u8]) -> bool) -> Vec<u32> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(cmdline) = fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        if !argv(&cmdline) {
            continue;
        }
        let Ok(env) = fs::read(entry.path().join("environ")) else {
            continue;
        };
        if environ(&env) {
            found.push(pid);
        }
    }
    found
}

/// The one `__daemon` of a lab whose environment names `runtime` as a whole `XDG_RUNTIME_DIR=`
/// entry. `processes` holds `(pid, cmdline, environ)` as raw NUL-separated bytes read from `/proc`.
/// Only `__daemon` argv counts; a leaked `<runtime>-old` or `<runtime>/x` daemon is not an exact
/// match. Zero or two exact matches fail closed, returning the candidate list as the error.
#[allow(dead_code)]
pub fn exact_runtime_daemon(
    runtime: &Path,
    processes: &[(u32, Vec<u8>, Vec<u8>)],
) -> Result<u32, String> {
    let mut wanted = b"XDG_RUNTIME_DIR=".to_vec();
    wanted.extend_from_slice(runtime.as_os_str().as_encoded_bytes());
    let mut serving = Vec::new();
    let mut candidates = Vec::new();
    for (pid, cmdline, environ) in processes {
        if !cmdline
            .split(|byte| *byte == 0)
            .any(|arg| arg == b"__daemon")
        {
            continue;
        }
        let environ_runtime = environ
            .split(|byte| *byte == 0)
            .find(|entry| entry.starts_with(b"XDG_RUNTIME_DIR="))
            .map(|entry| String::from_utf8_lossy(entry).into_owned());
        let argv = cmdline
            .split(|byte| *byte == 0)
            .filter(|arg| !arg.is_empty())
            .map(|arg| String::from_utf8_lossy(arg).into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        candidates.push(format!(
            "pid {pid} [{}] `{argv}`",
            environ_runtime.unwrap_or_else(|| "no XDG_RUNTIME_DIR".to_owned())
        ));
        if environ
            .split(|byte| *byte == 0)
            .any(|entry| entry == wanted.as_slice())
        {
            serving.push(*pid);
        }
    }
    match serving.as_slice() {
        [pid] => Ok(*pid),
        _ => Err(format!(
            "expected exactly one `__daemon` with XDG_RUNTIME_DIR={} but found {}; candidates: [{}]",
            runtime.display(),
            serving.len(),
            candidates.join("; ")
        )),
    }
}

/// Stops this lab's daemons when dropped, so a panicking test never leaks one. On a clean exit it
/// also asserts that nothing of the lab is left, so a leak fails the test that caused it.
pub struct StopOnDrop(pub LabDaemons);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.stop();
        } else {
            self.0.assert_none_left();
        }
    }
}

/// Whether `environ` (NUL-separated `KEY=value` entries) holds exactly `KEY=<value>`.
fn has_entry(environ: &[u8], key: &str, value: &Path) -> bool {
    let mut wanted = key.as_bytes().to_vec();
    wanted.push(b'=');
    wanted.extend_from_slice(value.as_os_str().as_encoded_bytes());
    environ
        .split(|byte| *byte == 0)
        .any(|entry| entry == wanted.as_slice())
}

/// `kill(2)` with `signal` for every pid. Callers only pass pids that `processes_where` proved are
/// their own lab's, so nothing outside the lab is signalled.
fn signal_all(pids: &[u32], signal: libc::c_int) {
    for pid in pids {
        if let Ok(pid) = i32::try_from(*pid) {
            // SAFETY: `kill(2)` only signals a pid; the caller proved this pid belongs to its lab.
            unsafe {
                libc::kill(pid, signal);
            }
        }
    }
}

fn wait_until(mut done: impl FnMut() -> bool, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    done()
}
