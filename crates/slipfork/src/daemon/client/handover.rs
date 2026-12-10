//! Hands an older running daemon over to this CLI's build, or refuses with one `next:` when unsafe.
//!
//! The old build's typed `shutdown` stops every world it owns, so it is used only when it owns no
//! live world. With worlds up, the old daemon is signalled instead, and only after a successor
//! (`__daemon --successor`) has renamed its own socket over `daemon.sock`: the front door names a
//! live listener at every instant, so connects queue and never refuse. Each world supervisor is a
//! session leader of its own and keeps serving; the successor adopts it through converge (M3.223).
//! Under the packaged unit, its own restart does the same, and only with `KillMode=process`. The
//! typed and unit paths replace the daemon one after the other: they still have a short gap.
//! A world still booting is never handed over: the refusal names the command to wait with.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Child;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::unit;
use super::{
    ConnectNotice, DaemonClient, DaemonError, POLL_INTERVAL, STARTUP_CEILING, daemon_log,
    exit_status, exited_startup, is_absent, wait_for_socket, wait_line_enabled,
};
use crate::daemon::door::{Inode, identity_of, takeover_line};
use crate::daemon::identity::{DaemonIdentity, StaleDaemon, Standing};
use crate::daemon::lock;
use crate::daemon::spawn::{spawn_daemon, spawn_successor};
use crate::world::HostEnv;

/// How long the old daemon may keep answering its socket after it was asked to leave.
const GONE_BUDGET: Duration = Duration::from_secs(10);
/// How long a spawned successor may take to rename its socket over `daemon.sock`.
const RENAME_BUDGET: Duration = Duration::from_secs(10);
/// How often the handover re-checks `daemon.sock` and the successor child.
const RENAME_POLL: Duration = Duration::from_millis(5);

/// One world the running daemon reports from `ps`, with the two facts a handover decides on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorldLoad {
    pub(super) world: String,
    /// Its supervisor still owns its control socket. Unknown counts as alive: fail closed.
    pub(super) alive: bool,
    /// It is still booting. Unknown counts as booting: fail closed.
    pub(super) booting: bool,
}

/// How the running daemon leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Exit {
    /// Its typed `shutdown`: it owns no live world, so nothing it should keep is stopped.
    Typed,
    /// `SIGTERM` to its pid: its live worlds keep serving and the new daemon adopts them.
    Signal,
    /// `systemctl --user restart slipfork`: the packaged unit owns the running daemon.
    Unit,
}

/// What the packaged unit says about the running daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct UnitState {
    /// The unit's main process is the running daemon.
    pub(super) owns_daemon: bool,
    /// The unit's `KillMode` is `process`, so a restart leaves the world supervisors alive.
    pub(super) kill_mode_process: bool,
}

/// Decides how the daemon `old` (its version label) leaves, or refuses when that is unsafe.
///
/// # Errors
///
/// Refuses with one `next:` line when a world is still booting, or when the packaged unit would
/// restart a daemon whose live supervisors it would reap.
pub(super) fn plan(old: &str, worlds: &[WorldLoad], unit: UnitState) -> Result<Exit, DaemonError> {
    if let Some(world) = worlds.iter().find(|world| world.booting) {
        return Err(refusal(
            format!(
                "world `{}` is still booting in the running daemon ({old})",
                world.world
            ),
            "wait for `slipfork status` to show it ready, then run `slipfork up`",
        ));
    }
    let live = worlds.iter().any(|world| world.alive);
    if unit.owns_daemon {
        if live && !unit.kill_mode_process {
            return Err(refusal(
                "the packaged unit would stop the running worlds' supervisors on restart (KillMode is not `process`)",
                "run `docs/install.sh` to refresh the user unit, then run `slipfork up`",
            ));
        }
        return Ok(Exit::Unit);
    }
    Ok(if live { Exit::Signal } else { Exit::Typed })
}

/// Every world the `ps` reply names, forks included, with their booting and alive flags.
pub(super) fn worlds_in(reply: &Value) -> Vec<WorldLoad> {
    let mut worlds = Vec::new();
    collect(reply.get("worlds"), &mut worlds);
    worlds
}

fn collect(rows: Option<&Value>, out: &mut Vec<WorldLoad>) {
    for row in rows.and_then(Value::as_array).into_iter().flatten() {
        out.push(WorldLoad {
            world: row
                .get("world")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            alive: row.get("alive").and_then(Value::as_bool).unwrap_or(true),
            booting: row.get("booting").and_then(Value::as_bool).unwrap_or(true),
        });
        collect(row.get("forks"), out);
    }
}

/// One typed handover refusal: a single message line, then the one `next:` remedy.
fn refusal(message: impl AsRef<str>, next: &str) -> DaemonError {
    DaemonError::new(
        "daemon-handover",
        format!("{}\nnext: {next}", message.as_ref()),
    )
}

impl DaemonClient {
    /// Replaces the stale daemon this connection reached with this CLI's build, then connects.
    ///
    /// # Errors
    ///
    /// Refuses with one `next:` when the handover is unsafe, or when the old daemon does not stop
    /// or the new one does not answer as this build in time.
    pub(super) fn hand_over(
        mut self,
        host: &HostEnv,
        identity: &DaemonIdentity,
        stale: &StaleDaemon,
        emit: &mut dyn FnMut(&ConnectNotice),
    ) -> Result<Self, DaemonError> {
        let Some(pid) = stale.pid else {
            return Err(refusal(
                format!(
                    "the running daemon at `{}` names no pid, so it cannot be handed over",
                    self.socket.display()
                ),
                "pkill -u \"$USER\" -f 'slipfork __daemon'; then run `slipfork up`",
            ));
        };
        let old = stale.version_label().to_owned();
        let worlds = self.running_worlds()?;
        let owns_daemon = unit::owns_daemon(pid);
        let kill_mode_process = owns_daemon && {
            unit::reload();
            unit::kill_mode_is_process()
        };
        let exit = plan(
            &old,
            &worlds,
            UnitState {
                owns_daemon,
                kill_mode_process,
            },
        )?;
        let socket = self.socket.clone();
        // The spawn appends to this log; its own `error:`/`next:` pair, if any, lies past `log_from`.
        let (log, log_from) = daemon_log(host);
        let mut stderr = io::stderr();
        let progress = wait_line_enabled(host).then_some(&mut stderr as &mut dyn Write);
        let fresh = match exit {
            Exit::Signal => {
                // With no socket to observe, no successor can take it over: refuse before spawning.
                let Some(observed) = identity_of(&socket) else {
                    return Err(refusal(
                        format!("`{}` is missing, nothing to hand over", socket.display()),
                        "slipfork doctor",
                    ));
                };
                drop(self);
                let mut successor = spawn_successor(host, observed)?;
                match await_takeover(&mut successor, &socket, observed, &log, log_from)? {
                    Takeover::Renamed => {
                        signal_term(pid);
                        await_current(
                            identity,
                            &socket,
                            Some(&mut successor),
                            &log,
                            log_from,
                            progress,
                        )?
                    }
                    // Another handover signals the old daemon: this CLI only waits for it.
                    Takeover::Won => {
                        await_current(identity, &socket, None, &log, log_from, progress)?
                    }
                }
            }
            Exit::Typed => {
                let _ = self.call_streaming("shutdown", json!({}), &mut |_| {});
                drop(self);
                await_gone(&socket, pid, &host.runtime_dir)?;
                let mut started = spawn_daemon(host)?;
                await_current(
                    identity,
                    &socket,
                    Some(&mut started),
                    &log,
                    log_from,
                    progress,
                )?
            }
            Exit::Unit => {
                unit::restart()?;
                drop(self);
                await_current(identity, &socket, None, &log, log_from, progress)?
            }
        };
        emit(&ConnectNotice::Upgraded {
            from: old,
            to: identity.version(),
            color: host.color,
        });
        Ok(fresh)
    }

    /// The live worlds of the running daemon, from its read-only `ps`.
    fn running_worlds(&mut self) -> Result<Vec<WorldLoad>, DaemonError> {
        let reply = self
            .call_streaming("ps", json!({}), &mut |_| {})
            .map_err(|error| {
                let first = error.message.lines().next().unwrap_or_default().to_owned();
                refusal(
                    format!("cannot read the running daemon's worlds: {first}"),
                    "slipfork doctor",
                )
            })?;
        Ok(worlds_in(&reply))
    }
}

/// Signals the running daemon's own pid, as its `ping` reply named it over its own socket.
fn signal_term(pid: u32) {
    if let Ok(pid) = i32::try_from(pid) {
        // SAFETY: `kill(2)` on the pid the running daemon reported over its own socket.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

/// Waits until the old daemon is gone: nothing answers `socket`, and the runtime lock is free. The
/// old daemon unlinks its socket before it exits, and the kernel drops its lock only at that exit;
/// the socket alone would let a successor start while the lock is still held and exit silently.
fn await_gone(socket: &Path, pid: u32, runtime_dir: &Path) -> Result<(), DaemonError> {
    let deadline = Instant::now() + GONE_BUDGET;
    loop {
        let socket_gone = match UnixStream::connect(socket) {
            Err(error) if is_absent(&error) => true,
            Ok(stream) => {
                drop(stream);
                false
            }
            Err(_) => false,
        };
        let lock_free = socket_gone
            && lock::is_free(runtime_dir, lock::RUNTIME).map_err(|error| {
                refusal(
                    format!(
                        "cannot read the runtime lock in `{}`: {error}",
                        runtime_dir.display()
                    ),
                    "check that XDG_RUNTIME_DIR is writable by this user",
                )
            })?;
        if lock_free {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(refusal(
                format!("the running daemon (pid {pid}) did not stop within 10 seconds"),
                &format!("kill {pid}, then run `slipfork up`"),
            ));
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// How a successor's takeover of `daemon.sock` ended.
enum Takeover {
    /// The successor renamed its socket over `daemon.sock`: the old daemon may now be signalled.
    Renamed,
    /// The successor declined: another handover holds the lock and signals the old daemon.
    Won,
}

/// Waits until the successor renames its socket over `daemon.sock`, or exits. The child's exit is
/// read before the path, so a rename made before the exit is never missed. A successor that fails
/// before it renames reports its own `error:`/`next:` pair, and the old daemon is left running.
fn await_takeover(
    successor: &mut Child,
    socket: &Path,
    observed: Inode,
    log: &Path,
    log_from: u64,
) -> Result<Takeover, DaemonError> {
    let pid = successor.id();
    let deadline = Instant::now() + RENAME_BUDGET;
    loop {
        // The exit is read before the marker, so a rename logged before the exit is never missed.
        let exited = exit_status(successor);
        if took_over(log, log_from, pid) {
            return Ok(Takeover::Renamed);
        }
        if let Some(status) = exited {
            return if status.success() {
                Ok(Takeover::Won)
            } else {
                Err(exited_startup(log, log_from, status, socket))
            };
        }
        if Instant::now() >= deadline {
            // A rename whose marker is not logged yet still names this live successor: keep it.
            if took_over(log, log_from, pid)
                || (exit_status(successor).is_none() && renamed_over(socket, observed, pid))
            {
                return Ok(Takeover::Renamed);
            }
            let _ = successor.kill();
            let _ = successor.wait();
            if took_over(log, log_from, pid) || renamed_over(socket, observed, pid) {
                return Ok(Takeover::Renamed);
            }
            let _ = fs::remove_file(socket.with_file_name(format!("daemon.sock.{pid}")));
            return Err(refusal(
                format!(
                    "the new daemon did not take `{}` over within 10 seconds",
                    socket.display()
                ),
                "slipfork doctor",
            ));
        }
        thread::sleep(RENAME_POLL);
    }
}

/// Whether `daemon.sock` moved off the inode observed before the spawn while the successor `pid`'s
/// private `daemon.sock.<pid>` is gone: its rename landed, whether or not its marker is logged yet.
fn renamed_over(socket: &Path, observed: Inode, pid: u32) -> bool {
    identity_of(socket).is_some_and(|now| now != observed)
        && !socket.with_file_name(format!("daemon.sock.{pid}")).exists()
}

/// Whether the successor `pid` logged its rename after `from`. It logs only after the rename, so the
/// line names exactly the child this handover spawned.
fn took_over(log: &Path, from: u64, pid: u32) -> bool {
    let Ok(mut file) = File::open(log) else {
        return false;
    };
    if file.seek(SeekFrom::Start(from)).is_err() {
        return false;
    }
    let mut text = Vec::new();
    if file.read_to_end(&mut text).is_err() {
        return false;
    }
    String::from_utf8_lossy(&text).contains(&takeover_line(pid))
}

/// Waits for the daemon this build started to answer as this build. While its child lives the wait
/// goes on; the child's exit ends it at once, and `STARTUP_CEILING` bounds a hung child. With no
/// child (the packaged unit restarted the daemon) only the socket and the ceiling bound it.
fn await_current(
    identity: &DaemonIdentity,
    socket: &Path,
    child: Option<&mut Child>,
    log: &Path,
    log_from: u64,
    progress: Option<&mut dyn Write>,
) -> Result<DaemonClient, DaemonError> {
    let deadline = Instant::now() + STARTUP_CEILING;
    wait_for_socket(socket, child, log, log_from, deadline, progress, |stream| {
        let mut client = DaemonClient::new(stream, socket.to_path_buf());
        let current = matches!(client.verify_identity(identity), Ok(Standing::Current));
        Ok(current.then_some(client))
    })
}

#[cfg(test)]
mod tests;
