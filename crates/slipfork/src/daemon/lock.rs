//! The runtime locks: one daemon per runtime dir, and one handover at a time.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;

/// Held for a daemon's whole life, so a second `slipfork __daemon` exits without binding.
pub(super) const RUNTIME: &str = "slipfork-daemon.lock";
/// Held only while a successor binds its private socket and renames it over `daemon.sock`.
pub(super) const HANDOVER: &str = "slipfork-handover.lock";

/// Takes the exclusive lock file `name` in `runtime_dir`, creating it; `None` means another process
/// owns it.
pub(super) fn acquire(runtime_dir: &Path, name: &str) -> io::Result<Option<File>> {
    fs::create_dir_all(runtime_dir)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(runtime_dir.join(name))?;
    if try_lock(&file)? {
        Ok(Some(file))
    } else {
        Ok(None)
    }
}

/// Whether nothing holds the lock `name` in `runtime_dir`. Side-effect free: it opens the existing
/// lock file read-only and never creates the file or its directory. A missing file is free, since
/// nothing can hold a lock that does not exist. Otherwise the probe takes the lock on its own
/// descriptor, and dropping that descriptor releases it at once.
pub(super) fn is_free(runtime_dir: &Path, name: &str) -> io::Result<bool> {
    let file = match OpenOptions::new().read(true).open(runtime_dir.join(name)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error),
    };
    try_lock(&file)
}

/// Non-blocking `flock(LOCK_EX)` on `file`: `Ok(true)` when it now holds the lock, `Ok(false)` when
/// another open file description holds it, and an error for any other failure.
fn try_lock(file: &File) -> io::Result<bool> {
    // SAFETY: `flock` only locks the live descriptor; no memory is shared.
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if locked == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
        Ok(false)
    } else {
        Err(error)
    }
}
