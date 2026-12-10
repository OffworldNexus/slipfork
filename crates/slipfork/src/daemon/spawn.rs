//! Detached daemon start-up: the one path that runs `slipfork __daemon` for a client.

use std::fs::{self, OpenOptions};
use std::process::{Child, Command, Stdio};

use super::client::DaemonError;
use super::door::Inode;
use crate::host;
use crate::world::HostEnv;

/// Starts this very binary's daemon detached, logging to `<state_dir>/daemon.log`.
///
/// The spawned daemon *is* `host.exe`, so its `ping` identity always matches the client's. The
/// returned child lets the caller watch whether the daemon is still alive while it binds.
pub(crate) fn spawn_daemon(host: &HostEnv) -> Result<Child, DaemonError> {
    start_child(host, &["__daemon"])
}

/// Starts this binary as the successor that takes `daemon.sock` over from the running daemon. The
/// successor takes it only while `daemon.sock` still names `observed`, the inode this CLI saw.
pub(crate) fn spawn_successor(host: &HostEnv, observed: Inode) -> Result<Child, DaemonError> {
    let observed = format!("{}:{}", observed.0, observed.1);
    start_child(host, &["__daemon", "--successor", observed.as_str()])
}

fn start_child(host: &HostEnv, args: &[&str]) -> Result<Child, DaemonError> {
    fs::create_dir_all(&host.runtime_dir).map_err(|error| {
        DaemonError::new(
            "daemon-unavailable",
            format!("create `{}`: {error}", host.runtime_dir.display()),
        )
    })?;
    fs::create_dir_all(&host.state_dir).map_err(|error| {
        DaemonError::new(
            "daemon-unavailable",
            format!("create `{}`: {error}", host.state_dir.display()),
        )
    })?;
    let log_path = host.state_dir.join("daemon.log");
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|error| {
            DaemonError::new(
                "daemon-unavailable",
                format!("open `{}`: {error}", log_path.display()),
            )
        })?;
    Command::new(&host.exe)
        .args(args)
        // A vanished cwd must never outlive the CLI that auto-spawned the daemon.
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .map_err(|error| match host::ProcessSlots::read(host).spawn(&error) {
            Some(message) => DaemonError::new(host::CODE, message).with_runtime(error.to_string()),
            None => DaemonError::new(
                "daemon-unavailable",
                format!("start `slipfork {}`: {error}", args.join(" ")),
            ),
        })
}
