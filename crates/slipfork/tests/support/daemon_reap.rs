//! Reaps the daemon a lifecycle verb may have started for one scratch root, and everything it owns.
//!
//! `DaemonClient::connect` spawns a real `__daemon` for every lifecycle verb, so a lab that only
//! removes its scratch root leaves a live process holding deleted sockets. `reap` stops the worlds
//! through the CLI first, sends the typed `shutdown`, then ends every survivor whose environment
//! names the runtime directory: SIGTERM, then SIGKILL after a grace period. Both return what is
//! still alive; callers assert that is nothing.

use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use crate::lab_daemons::{end_survivors, lab_argv, processes_where, stop_lab_worlds};

/// Stops the worlds, then the daemon and everything that names `runtime`. Returns the survivors.
pub fn reap(runtime: &Path, state: &Path, data: &Path) -> Vec<u32> {
    stop_lab_worlds(runtime, state, data);
    reap_scope(runtime)
}

/// Sends the typed shutdown to the daemon on `runtime`, then ends every process that names it.
/// Used where the lab's state home is not known; returns the survivors.
pub fn reap_scope(runtime: &Path) -> Vec<u32> {
    if let Ok(mut stream) = UnixStream::connect(runtime.join("daemon.sock")) {
        let _ = stream.write_all(b"{\"v\":1,\"id\":\"reap-bye\",\"method\":\"shutdown\"}\n");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut reply = [0_u8; 128];
        let _ = stream.read(&mut reply);
    }
    end_survivors(|| scoped(runtime));
    scoped(runtime)
}

/// Every lab daemon, supervisor, world init or old-style test daemon whose environment names
/// `runtime` as a substring: the scratch-root rule these suites use for their private roots.
fn scoped(runtime: &Path) -> Vec<u32> {
    let scope = runtime.as_os_str().as_bytes().to_vec();
    processes_where(
        |cmdline| lab_argv(cmdline) || contains(cmdline, b"old_style_daemon_server"),
        |environ| contains(environ, &scope),
    )
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}
