//! One boot's event relay: the ledger row, the supervisor stream, and its publication.
//!
//! The daemon owns the supervisor `Child` in [`super::lifecycle::core::World`]; the session only
//! holds its stdout pipe, pid, and the row it publishes, so a rollback can never orphan a process.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::ChildStdout;
use std::time::Duration;

use serde_json::{Value, json};
use slipfork_world::LiveFork;
use slipfork_world::SlotsErrno;
use slipfork_world::WorldName;
use slipfork_world::control::{PROTOCOL_VERSION, Request, request_within};

use super::lease::setup_writes;
use super::lease::{self, Head, Planned};
use super::now_ms;
use super::rpc::world_answers;
use super::{Daemon, Failure};
use crate::host::ProcessSlots;
use crate::world::HostEnv;

const ABORT_CALL: Duration = Duration::from_secs(5);
const REAP_BUDGET: Duration = Duration::from_secs(5);

/// Which ledger row one boot publishes, the world it names, and the lease it writes verbatim.
#[derive(Debug)]
pub(super) struct BootIdentity {
    /// World-map key the `Booting` entry occupies.
    pub(super) key: String,
    /// Ledger row this boot publishes.
    pub(super) world_id: i64,
    /// The world name the ledger row reserved.
    pub(super) world: String,
    /// The preplanned head and the exact lease `ready` must persist verbatim.
    pub(super) planned: Planned,
}

/// The on-disk places one boot reads and writes.
#[derive(Debug)]
pub(super) struct BootPaths {
    /// `host.boot.log` in the store's per-world logs dir: the child's stderr is appended to it.
    pub(super) log: PathBuf,
    /// Canonical `<runtime_dir>/slipfork/pods/<world>` tmpfs root for this boot.
    pub(super) pods_dir: PathBuf,
    /// Project directory the world boots from.
    pub(super) project: PathBuf,
    /// Store root the published lease is written under.
    pub(super) store_root: PathBuf,
    /// The typed errno note a supervisor leaves when its boot ran out of process slots (`-v` row).
    pub(super) errno: PathBuf,
}

/// The supervisor process one boot owns: its event stream and its process group leader.
#[derive(Debug)]
pub(super) struct BootSupervisor {
    /// Supervisor stdout, taken before the `Child` moved into the world map.
    pub(super) stdout: Option<ChildStdout>,
    /// Supervisor process group leader, retained after the `Child` moves into the map.
    pub(super) pid: u32,
}

/// One in-flight boot, from the reserved ledger row to the published live world.
#[derive(Debug)]
pub(super) struct BootSession {
    /// The row, world, and lease this boot publishes.
    identity: BootIdentity,
    /// The on-disk places this boot reads and writes.
    paths: BootPaths,
    /// The supervisor this boot relays and stops.
    supervisor: BootSupervisor,
    /// The host a failed boot classifies its OS error with; read only on the failure path.
    host: HostEnv,
    /// Fork name when this boot is a fork world.
    fork: Option<String>,
    /// The daemon already streamed a merged `plan` frame (a fork's prep rows plus world steps).
    plan_announced: bool,
    /// Idempotence guard so repeated `stop()` calls on fork rollback do not double-poll.
    stopped: bool,
}

impl BootSession {
    /// Builds the session around one already-spawned supervisor.
    pub(super) fn new(
        identity: BootIdentity,
        paths: BootPaths,
        supervisor: BootSupervisor,
        host: HostEnv,
    ) -> Self {
        Self {
            identity,
            paths,
            supervisor,
            host,
            fork: None,
            plan_announced: false,
            stopped: false,
        }
    }

    /// Records the fork this boot belongs to, so its failure names the fork checkout.
    pub(super) fn reserve_fork(&mut self, fork: String) {
        self.fork = Some(fork);
    }

    /// Marks the `plan` frame as already streamed, so the supervisor's own frame is not repeated.
    pub(super) fn plan_already_announced(&mut self) {
        self.plan_announced = true;
    }

    /// Relays one boot's typed events, then publishes the live row or settles it `stopped`.
    pub(super) fn run(
        &mut self,
        daemon: &Daemon,
        emit: &mut dyn FnMut(Value),
    ) -> Result<Value, Failure> {
        let stdout = self.supervisor.stdout.take().ok_or_else(|| {
            Failure::new(
                "supervisor-spawn",
                "the world supervisor gave no event stream",
            )
        })?;
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            let read = reader.read_line(&mut line).map_err(|error| {
                Failure::new(
                    "supervisor-read",
                    format!("cannot read boot events: {error}"),
                )
            })?;
            if read == 0 {
                self.stop();
                daemon.core()?.forget(&self.identity.key);
                return Err(self.supervisor_exited());
            }
            let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            // A fork already streamed one merged plan frame (prep rows + world steps), so the
            // supervisor's own frame would only be a duplicate width announcement.
            if self.plan_announced && event["event"].as_str() == Some("plan") {
                continue;
            }
            // `ready` is published, not streamed: a ledger write that fails after the world booted
            // must never let the CLI print `✓` for a fork that is about to be rolled back.
            let ready = event["event"].as_str() == Some("ready");
            if !ready {
                emit(event.clone());
            }
            match event["event"].as_str().unwrap_or_default() {
                "ready" => return self.publish(daemon, event, emit),
                "failed" => {
                    let message = event["message"]
                        .as_str()
                        .unwrap_or("the world failed to boot")
                        .to_owned();
                    if let Some(reported) = event["pods_dir"].as_str() {
                        self.paths.pods_dir = PathBuf::from(reported);
                    }
                    // A failed service leaves the surviving pods serving: the supervisor keeps the
                    // world init alive and names its `world`/`pods_dir` only then. Publish that
                    // live row (with the head it sealed) so `status`, `restart`, heal and `down`
                    // still see the world instead of reaping a cluster that is still serving.
                    // Forks always roll back, and a boot that never entered the world stops.
                    if self.keep_serving(daemon, &event).is_err() {
                        self.fail_boot(daemon)?;
                    }
                    return Err(Failure::new("boot-failed", message));
                }
                _ => {}
            }
        }
    }

    /// The failure a supervisor that exited before `ready` leaves: its log tail as the reason, and the
    /// `-v` runtime row when its errno note says the boot ran out of process slots. The EOF branch of
    /// `run` is the only caller, so this is the one place that failure is built.
    fn supervisor_exited(&self) -> Failure {
        let kind = if self.fork.is_some() { "fork" } else { "world" };
        let tail = self.log_tail();
        let reason = if tail.is_empty() {
            format!(
                "the {kind} supervisor exited before `{}` was ready",
                self.identity.world
            )
        } else {
            format!(
                "the {kind} supervisor exited before `{}` was ready:\n{tail}",
                self.identity.world
            )
        };
        let runtime = slots_runtime(&self.host, &self.paths.errno);
        Failure::new("supervisor-exited", reason).with_runtime(runtime)
    }

    /// Whether the checkout still describes the planned head.
    ///
    /// The one move the boot may absorb is a setup step's own lockfile write (see
    /// `lease::setup_writes`): the planned head then adopts the head the checkout now has, so the
    /// lease `ready` persists describes the checkout it serves. Any other moved input answers `false`.
    fn checkout_matches(&mut self, world: &WorldName) -> bool {
        let Ok(current) = lease::desired_for(&self.paths.project, world) else {
            return false;
        };
        if current.spec == self.identity.planned.head.spec {
            return true;
        }
        if !setup_writes::accepts(
            &self.paths.project,
            &self.identity.planned.head.parts,
            &current.parts,
        ) {
            return false;
        }
        let lease = &mut self.identity.planned.lease;
        lease.spec = current.spec.clone();
        lease.world_epoch = current.world_epoch.clone();
        lease.head = lease.derived_head();
        self.identity.planned.head = Head {
            spec: current.spec,
            head: lease.head,
            world_epoch: current.world_epoch,
            parts: current.parts,
        };
        true
    }

    /// Writes the preplanned lease verbatim, then publishes the row `live`.
    fn publish(
        &mut self,
        daemon: &Daemon,
        event: Value,
        emit: &mut dyn FnMut(Value),
    ) -> Result<Value, Failure> {
        let Some(pods_dir) = event["pods_dir"].as_str().map(PathBuf::from) else {
            self.fail_boot(daemon)?;
            return Err(Failure::new(
                "world-state",
                "the world published no pod directory",
            ));
        };
        let Some(world) = event["world"]
            .as_str()
            .filter(|world| !world.is_empty())
            .map(str::to_owned)
        else {
            self.fail_boot(daemon)?;
            return Err(Failure::new("world-state", "the world published no name"));
        };
        let Ok(world_name) = WorldName::parse(&world) else {
            self.fail_boot(daemon)?;
            return Err(Failure::new("world-state", "the world published no name"));
        };
        self.identity.world = world.clone();
        self.paths.pods_dir = pods_dir.clone();
        // The plan was sealed before the boot; a checkout edit during the boot must fail closed
        // instead of publishing a stale head. This probe is pure and runs outside the core lock.
        if !self.checkout_matches(&world_name) {
            self.stop();
            daemon.core()?.forget(&self.identity.key);
            lease::remove(&self.paths.store_root, &world_name);
            return Err(Failure::new(
                "checkout-drift",
                "the checkout changed while the world was booting\nnext: run `slipfork up` again",
            ));
        }
        // Write the preplanned lease verbatim, never re-deriving it under the lock.
        if let Err(failure) = lease::write(
            &self.paths.store_root,
            &world_name,
            &self.identity.planned.lease,
        ) {
            self.stop();
            daemon.core()?.forget(&self.identity.key);
            return Err(failure);
        }
        let live = LiveFork {
            supervisor_pid: i64::from(self.supervisor.pid),
            pods_dir,
            started_at_ms: now_ms(),
        };
        if let Err(failure) =
            daemon
                .core()?
                .publish_live(&self.identity.key, self.identity.world_id, live)
        {
            self.stop();
            daemon.core()?.forget(&self.identity.key);
            return Err(failure);
        }
        // Only a published ledger row may announce `✓ Ready` / `{"event":"ready"}`.
        let url = event["url"].clone();
        emit(event);
        Ok(json!({
            "world": world,
            "url": url,
        }))
    }

    /// Shuts down any live `slipfork-world-init` and reaps `__supervise` plus escaped world groups.
    pub(super) fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        if world_answers(&self.paths.pods_dir) {
            let shutdown = Request::Shutdown {
                v: PROTOCOL_VERSION,
                id: "daemon-boot-abort".to_owned(),
            };
            let _ = request_within(&self.paths.pods_dir, &shutdown, ABORT_CALL);
        }
        if let Ok(pid) = i32::try_from(self.supervisor.pid) {
            slipfork_world::kill_group(pid);
        }
        slipfork_world::reap_world_tree(
            self.supervisor.pid,
            Some(&self.paths.pods_dir),
            REAP_BUDGET,
        );
    }

    /// Publishes a failed-but-serving root world, or rolls back a boot that never entered it.
    ///
    /// The supervisor names `world`/`pods_dir` only when surviving pods stayed in the world; the
    /// images were sealed and the head planned before the boot, so the verbatim lease is still the
    /// truth. Forks always roll back so no half-fork blocks a retry.
    fn keep_serving(&mut self, daemon: &Daemon, event: &Value) -> Result<(), Failure> {
        let Some(world) = event["world"].as_str().filter(|world| !world.is_empty()) else {
            return self.fail_boot(daemon);
        };
        if self.fork.is_some() {
            return self.fail_boot(daemon);
        }
        let Ok(world_name) = WorldName::parse(world) else {
            return self.fail_boot(daemon);
        };
        if !self.checkout_matches(&world_name) {
            return self.fail_boot(daemon);
        }
        lease::write(
            &self.paths.store_root,
            &world_name,
            &self.identity.planned.lease,
        )?;
        let live = LiveFork {
            supervisor_pid: i64::from(self.supervisor.pid),
            pods_dir: self.paths.pods_dir.clone(),
            started_at_ms: now_ms(),
        };
        daemon
            .core()?
            .publish_live(&self.identity.key, self.identity.world_id, live)
    }

    /// Stops an unusable half-boot and settles its row before the failure is reported.
    ///
    /// `forget` prunes the world's run catalog exactly once, so a half-boot never prunes twice.
    fn fail_boot(&mut self, daemon: &Daemon) -> Result<(), Failure> {
        self.stop();
        daemon.core()?.forget(&self.identity.key);
        Ok(())
    }

    /// The last ~20 non-empty lines of this boot's host log (`host.boot.log`), so the cause is not lost with
    /// the scratch tree that fork cleanup removes.
    fn log_tail(&self) -> String {
        let Ok(text) = std::fs::read_to_string(&self.paths.log) else {
            return String::new();
        };
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .map(|line| line.strip_prefix("error: ").unwrap_or(line))
            .collect();
        let start = lines.len().saturating_sub(20);
        lines[start..].join("\n")
    }
}

/// The `-v` runtime row of a boot whose supervisor left its errno note: the raw OS error of a slot
/// exhaustion, classified by the one `ProcessSlots` owner every slot failure uses. The note is
/// consumed here, so a later boot never reads it. A missing, malformed or non-slot note is `None`.
fn slots_runtime(host: &HostEnv, errno: &Path) -> Option<String> {
    let os_errno = match SlotsErrno::take(errno) {
        Ok(os_errno) => os_errno?,
        Err(error) => {
            eprintln!(
                "warning: cannot read the boot's OS error note `{}`: {error}",
                errno.display()
            );
            return None;
        }
    };
    ProcessSlots::read(host)
        .line(Some(os_errno))
        .map(|line| line.runtime)
}

#[cfg(test)]
mod tests;
