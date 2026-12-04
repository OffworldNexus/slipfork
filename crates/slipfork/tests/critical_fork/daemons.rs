//! Daemon process selection and the exact-runtime scans shared by the fork journeys.

use super::*;

/// Every daemon-side process of ONE lab: its exact `XDG_RUNTIME_DIR` and `XDG_STATE_HOME`. The
/// suites share one runtime base, so a substring match here would count another lab's daemon.
pub(super) fn daemons_for(runtime: &Path, state: &Path) -> Vec<u32> {
    lab_daemons::LabDaemons::new(runtime, state).survivors()
}

/// Every process whose argv or environment names `scope`; a leaked supervisor or pod shows up here.
pub(super) fn processes_naming(scope: &Path) -> Vec<u32> {
    use std::os::unix::ffi::OsStrExt;
    let needle = scope.as_os_str().as_bytes();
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
        if pid == std::process::id() {
            continue;
        }
        let named = ["cmdline", "environ"].iter().any(|file| {
            fs::read(entry.path().join(file))
                .is_ok_and(|bytes| bytes.windows(needle.len()).any(|window| window == needle))
        });
        if named {
            found.push(pid);
        }
    }
    found
}

/// Refuses the fork's lease publish for real: `Lease::write_atomic` writes
/// `<world>/.slipfork-lease.json.tmp-<daemon pid>` before renaming it, and the parent world's CoW
/// snapshot inherits a directory planted at that exact temp name, so the publish `fs::write`
/// fails with `EISDIR` after every pod booted. The parent's live lease is never touched.
pub(super) struct BlockedLeaseInstall {
    pub(super) tmp: PathBuf,
}

impl BlockedLeaseInstall {
    pub(super) fn new(world_dir: &Path, daemon_pid: u32) -> Self {
        let tmp = world_dir.join(format!(".slipfork-lease.json.tmp-{daemon_pid}"));
        fs::create_dir(&tmp).unwrap_or_else(|error| {
            fail_closed(&format!(
                "plant the refused publish temp `{}`: {error}",
                tmp.display()
            ))
        });
        Self { tmp }
    }
}

impl Drop for BlockedLeaseInstall {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.tmp);
    }
}
