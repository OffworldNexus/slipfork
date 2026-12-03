//! The daemons of exactly one lab, found by its exact environment, and their teardown.
//!
//! A lab owns a process only when that process's environment carries the lab's `XDG_RUNTIME_DIR`
//! AND its `XDG_STATE_HOME` as whole `KEY=value` entries. Labs can share one tmpfs runtime base
//! (every `do_vm.py test` suite exports the same `XDG_RUNTIME_DIR`), so a substring match would
//! count, or signal, another lab's daemon. Supervisors inherit both variables from the CLI that
//! spawned them, so the same rule covers the whole process family.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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

    /// Every live process of this lab: `__daemon`, `__supervise` or a pod helper whose environment
    /// names this lab's runtime and state exactly. Other labs' processes are never returned.
    pub fn survivors(&self) -> Vec<u32> {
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
            let is_lab_process = cmdline.split(|byte| *byte == 0).any(|arg| {
                arg == b"__daemon" || arg == b"__supervise" || arg.ends_with(b"slipfork-world-init")
            });
            if !is_lab_process {
                continue;
            }
            let Ok(environ) = fs::read(entry.path().join("environ")) else {
                continue;
            };
            if has_entry(&environ, "XDG_RUNTIME_DIR", &self.runtime)
                && has_entry(&environ, "XDG_STATE_HOME", &self.state)
            {
                found.push(pid);
            }
        }
        found
    }

    /// Asks this lab's daemon to shut down over its own socket, then SIGTERMs any owned survivor.
    /// Never SIGKILL: a daemon that ignores SIGTERM is reported by [`Self::assert_none_left`].
    pub fn stop(&self) {
        if let Ok(mut stream) = UnixStream::connect(self.runtime.join("daemon.sock")) {
            let _ = stream.write_all(b"{\"v\":1,\"id\":\"lab-stop\",\"method\":\"shutdown\"}\n");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reply = [0_u8; 128];
            let _ = stream.read(&mut reply);
        }
        if wait_until(|| self.survivors().is_empty(), Duration::from_secs(10)) {
            return;
        }
        for pid in self.survivors() {
            if let Ok(pid) = i32::try_from(pid) {
                // SAFETY: `kill(2)` only signals a pid; `survivors` just proved this pid is this lab's.
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
            }
        }
        wait_until(|| self.survivors().is_empty(), Duration::from_secs(5));
    }

    /// Stops this lab, then fails naming every of its processes that is still alive.
    pub fn assert_none_left(&self) {
        self.stop();
        let left = self.survivors();
        assert!(
            left.is_empty(),
            "this lab's daemon(s) {left:?} survived its teardown (runtime {}, state {})\nnext: `kill -TERM {}`, then inspect the lab's `daemon.log` under its state home",
            self.runtime.display(),
            self.state.display(),
            left.first().copied().unwrap_or_default()
        );
    }
}

/// Stops its lab's daemons when dropped, so a panicking test never leaks one.
pub struct StopOnDrop(pub LabDaemons);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Whether `environ` (NUL-separated `KEY=value` entries) holds exactly `KEY=<value>`.
fn has_entry(environ: &[u8], key: &str, value: &Path) -> bool {
    let mut wanted = key.as_bytes().to_vec();
    wanted.push(b'=');
    wanted.extend_from_slice(value.as_os_str().as_bytes());
    environ
        .split(|byte| *byte == 0)
        .any(|entry| entry == wanted.as_slice())
}

fn wait_until(mut done: impl FnMut() -> bool, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    done()
}
