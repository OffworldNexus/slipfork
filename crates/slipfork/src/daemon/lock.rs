//! The runtime locks: one daemon per runtime dir, and one handover at a time.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;

/// Held for a daemon's whole life, so a second `slipfork __daemon` exits without binding.
pub(super) const RUNTIME: &str = "slipfork-daemon.lock";
/// Held only while a successor binds its private socket and renames it over `daemon.sock`.
pub(super) const HANDOVER: &str = "slipfork-handover.lock";

/// Takes the exclusive lock file `name` in `runtime_dir`; `None` means another process owns it.
pub(super) fn acquire(runtime_dir: &Path, name: &str) -> io::Result<Option<File>> {
    fs::create_dir_all(runtime_dir)?;
    let path = runtime_dir.join(name);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)?;
    // SAFETY: `flock` only locks the live descriptor; no memory is shared.
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if locked == 0 {
        return Ok(Some(file));
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
        Ok(None)
    } else {
        Err(error)
    }
}
