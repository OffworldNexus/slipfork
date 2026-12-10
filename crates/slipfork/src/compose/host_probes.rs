//! The ambient host probes `slipfork doctor` and the Btrfs store need, as methods on [`HostEnv`].
//!
//! These are the only places below the entry point that stat `/proc`, `/sys`, the working
//! directory's filesystem, `access(2)`, or spawn a host tool to learn what the machine can do.
//! Callers receive plain verdicts; `doctor` decides what they mean and what to print.

use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::host::cgroup;
use crate::host::{self, Limit, ProcessLimits};
use crate::world::HostEnv;

/// The cgroup v2 hierarchy the process slots are read from.
const CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// One kernel sysctl read as a plain number, `None` when absent or not a number.
fn sysctl(path: &str) -> Option<u64> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| text.trim().parse().ok())
}

/// One soft `getrlimit(2)` value, `None` when the kernel refuses the query.
fn soft_limit(resource: libc::c_int) -> Option<Limit> {
    let mut rlimit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `getrlimit(2)` writes only into `rlimit`, which lives across the call.
    let status = unsafe { libc::getrlimit(resource as _, &mut rlimit) };
    (status == 0).then(|| Limit::from_rlimit(rlimit.rlim_cur))
}

impl HostEnv {
    /// Whether this user may write `path`: the `access(2)` probe that decides which Btrfs mounts
    /// the doctor lists and which mount the store root lands on.
    #[must_use]
    pub(crate) fn can_write(path: &Path) -> bool {
        let Ok(text) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `access(2)` reads only `text`, a NUL-terminated string that lives across the
        // call, and this process's credentials.
        unsafe { libc::access(text.as_ptr(), libc::W_OK) == 0 }
    }

    /// Whether `path` lies on a Btrfs filesystem; an unreadable path is not Btrfs.
    #[must_use]
    pub(crate) fn on_btrfs(&self, path: &Path) -> bool {
        slipfork_world::is_btrfs_path(path).unwrap_or(false)
    }

    /// The full stdout of `crun --version`, or `None` when the binary cannot be run.
    #[must_use]
    pub(crate) fn crun_version_text(&self, crun: &Path) -> Option<String> {
        Command::new(crun)
            .arg("--version")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// The kernel's `user.max_user_namespaces` ceiling, or `None` when the sysctl is absent.
    #[must_use]
    pub(crate) fn user_namespace_limit(&self) -> Option<u64> {
        fs::read_to_string("/proc/sys/user/max_user_namespaces")
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
    }

    /// Whether `unshare --user true` succeeds on this host: user namespaces can be cloned.
    #[must_use]
    pub(crate) fn can_unshare_user(&self) -> bool {
        let Some(unshare) = self.tool("unshare").ok() else {
            return false;
        };
        let Some(true_binary) = self.tool("true").ok() else {
            return false;
        };
        Command::new(unshare)
            .arg("--user")
            .arg(true_binary)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Whether the kernel's AppArmor LSM reports itself enabled.
    #[must_use]
    pub(crate) fn apparmor_enabled(&self) -> bool {
        fs::read_to_string("/sys/module/apparmor/parameters/enabled")
            .is_ok_and(|text| text.trim().eq_ignore_ascii_case("Y"))
    }

    /// Whether the ingress socket or OpenRC service reports active: `systemctl is-active` on the
    /// socket unit, or `rc-service slipfork-ingress status`, whichever tool is on `PATH`.
    #[must_use]
    pub(crate) fn ingress_service_active(&self) -> bool {
        self.tool("systemctl").ok().is_some_and(|systemctl| {
            Command::new(systemctl)
                .args(["is-active", "--quiet", "slipfork-ingress.socket"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        }) || self.tool("rc-service").ok().is_some_and(|rc_service| {
            Command::new(rc_service)
                .args(["slipfork-ingress", "status"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
    }

    /// The caller's process slots. Each fact is optional: an unreadable file omits only its fact.
    ///
    /// The pid counters describe the tightest finite cap above this process (a per-command scope
    /// is judged by its slice), else the process's own cgroup directory. On a cgroup v1 host there
    /// is no `0::` line, so every pid fact is absent.
    #[must_use]
    pub(crate) fn process_limits(&self) -> ProcessLimits {
        let root = Path::new(CGROUP_ROOT);
        let own = fs::read_to_string("/proc/self/cgroup")
            .ok()
            .and_then(|text| host::cgroup_path(&text));
        let (cgroup, pids_current, pids_max, pids_events_max) = match own {
            Some(own) => match cgroup::tightest_cap(root, &own) {
                Some(cap) => (
                    Some(cap.path),
                    Some(cap.current),
                    Some(Limit::Value(cap.max)),
                    cap.events_max,
                ),
                None => {
                    let counters = cgroup::own_counters(root, &own);
                    (
                        Some(counters.path),
                        counters.current,
                        counters.max,
                        counters.events_max,
                    )
                }
            },
            None => (None, None, None, None),
        };
        ProcessLimits {
            cgroup,
            pids_current,
            pids_max,
            pids_events_max,
            nproc_soft: soft_limit(libc::RLIMIT_NPROC as libc::c_int),
            nofile_soft: soft_limit(libc::RLIMIT_NOFILE as libc::c_int),
            pid_max: sysctl("/proc/sys/kernel/pid_max"),
            threads_max: sysctl("/proc/sys/kernel/threads-max"),
        }
    }
}
