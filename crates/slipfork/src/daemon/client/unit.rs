//! The packaged per-user unit (`slipfork.service`): who owns the daemon, and how a restart treats it.
//!
//! The package postinst and `make install` manage this same unit, so a handover through it and a
//! package upgrade agree. Every query is read-only except `restart`, and a host without a user
//! manager (a lab, a container) simply reports that the unit owns nothing.

use std::process::{Command, Stdio};

use super::DaemonError;

/// The packaged user unit's name, shared with the package postinst and `make install`.
const UNIT: &str = "slipfork.service";

/// Whether the packaged unit's main process is `pid`, the running daemon this CLI is replacing.
#[must_use]
pub(super) fn owns_daemon(pid: u32) -> bool {
    show("MainPID").and_then(|value| value.parse::<u32>().ok()) == Some(pid)
}

/// Whether the loaded unit stops only its main process on restart (`KillMode=process`), so the
/// world supervisors it did not start stay alive and the new daemon can adopt them.
#[must_use]
pub(super) fn kill_mode_is_process() -> bool {
    show("KillMode").as_deref() == Some("process")
}

/// Re-reads the unit files, so a package upgrade's unit (`KillMode=process`) is the one loaded.
///
/// Best effort: a failure leaves the old unit loaded, and [`kill_mode_is_process`] then refuses.
pub(super) fn reload() {
    let _ = systemctl(&["daemon-reload"]);
}

/// Restarts the packaged unit: systemd stops the old daemon and starts this binary's daemon.
///
/// # Errors
///
/// Returns `daemon-handover` with the one `next:` command when systemd refuses the restart.
pub(super) fn restart() -> Result<(), DaemonError> {
    match systemctl(&["restart", UNIT]) {
        Some(true) => Ok(()),
        _ => Err(DaemonError::new(
            "daemon-handover",
            format!(
                "systemctl --user restart {UNIT} did not restart the daemon\nnext: systemctl --user restart {UNIT}"
            ),
        )),
    }
}

/// One `systemctl --user show` property of the packaged unit, trimmed, when the query succeeds.
fn show(property: &str) -> Option<String> {
    let output = Command::new("systemctl")
        .args(["--user", "show", "--value", "-p", property, UNIT])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Runs one `systemctl --user` action; `None` when systemctl cannot be started at all.
fn systemctl(args: &[&str]) -> Option<bool> {
    Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()
        .map(|status| status.success())
}
