//! The daemon's serving loop: one socket, one connection per thread, every verb dispatched here.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use slipfork_vcs::VcsWorkspace;
use slipfork_world::{ForkLedger, StatePaths};

use super::door::Door;
use super::frames::{self, FrameReader, write_frame};
use super::identity::DaemonIdentity;
use super::lifecycle::core::Core;
use super::mount_source::MountSource;
use super::reboot::Reboots;
use super::{
    Failure, StartMode, Startup, host, ingress, lifecycle, lock, rpc, socket_path, startup_ledger,
    wire,
};
use crate::world::HostEnv;
use crate::world::elapsed_ms;

pub(crate) struct Daemon {
    pub(super) core: Mutex<Core>,
    /// Serializes image builds/pulls so `images/refs.json` and `built.json` never race.
    pub(super) image_lock: Mutex<()>,
    /// The front door: `daemon.sock`, bound before converge and served after it.
    pub(super) door: Door,
    pub(super) state_dir: PathBuf,
    /// This daemon's own binary and version, so a client can refuse a stale daemon.
    pub(super) identity: DaemonIdentity,
    /// The invoking process environment, snapshotted by the composition root.
    pub(super) env: BTreeMap<String, String>,
    /// The host mount table, re-read for every request so a Btrfs mount made later is seen.
    pub(super) mounts: MountSource,
    /// Open reboots per project: a followed `logs -f` waits on them instead of ending.
    pub(super) reboots: Reboots,
}

impl Daemon {
    /// Opens the ledger and converges before any request is dispatched. The front door is bound
    /// before converge, so connects made meanwhile queue in its backlog and are served after it.
    pub(super) fn start(
        host: HostEnv,
        vcs: Arc<dyn VcsWorkspace>,
        mode: StartMode,
        mounts: MountSource,
        term: &'static AtomicBool,
    ) -> Result<Option<Self>, Startup> {
        fs::create_dir_all(&host.state_dir).map_err(|error| {
            Startup::new(
                format!("create `{}`: {error}", host.state_dir.display()),
                "check that the state directory is writable",
            )
        })?;
        let socket = socket_path(&host);
        // A successor takes the front door over before it waits for the old daemon's lock.
        let (lock, handed) = match mode {
            StartMode::Primary => {
                let Some(lock) =
                    lock::acquire(&host.runtime_dir, lock::RUNTIME).map_err(|error| {
                        Startup::new(
                            format!("lock `{}`: {error}", host.runtime_dir.display()),
                            "check that XDG_RUNTIME_DIR is writable by this user",
                        )
                    })?
                else {
                    eprintln!("slipfork daemon: another daemon already holds the runtime lock");
                    return Ok(None);
                };
                (lock, None)
            }
            StartMode::Successor(observed) => {
                let Some(door) = Door::take_over(&host.runtime_dir, &socket, observed, term)?
                else {
                    return Ok(None);
                };
                let Some(lock) = door.await_runtime_lock(&host.runtime_dir)? else {
                    return Ok(None);
                };
                (lock, Some(door))
            }
        };
        // Detach from the invoking terminal; the daemon outlives the CLI that spawned it.
        // SAFETY: `setsid(2)` only moves this process into a fresh session.
        unsafe {
            libc::setsid();
        }
        let identity = DaemonIdentity::new(&host.exe);
        let state_dir = host.state_dir.clone();
        let env = host.env.clone();
        let ledger = match ForkLedger::open_writer(StatePaths::new(state_dir.clone()), lock) {
            Ok(ledger) => ledger,
            Err(error) => {
                if let Some(door) = &handed {
                    door.unlink_if_ours();
                }
                return Err(startup_ledger(error));
            }
        };
        let door = match handed {
            Some(door) => door,
            None => Door::bind(socket, term)?,
        };
        let mut core = Core::new(host, vcs, ledger);
        if let Err(failure) = core.converge() {
            door.unlink_if_ours();
            return Err(Startup::new(
                failure
                    .message
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
                "fix the reported world state, then retry",
            ));
        }
        // SIGTERM during converge: a daemon that has not served exits without a drain.
        if door.stopping() {
            door.unlink_if_ours();
            return Ok(None);
        }
        Ok(Some(Self {
            core: Mutex::new(core),
            image_lock: Mutex::new(()),
            door,
            state_dir,
            identity,
            env,
            mounts,
            reboots: Reboots::default(),
        }))
    }

    /// Serves every connection on the front door until the process exits.
    pub(super) fn serve(&self) {
        self.door.accept_each(|stream| {
            if let Err(error) = self.handle_connection(stream) {
                if !matches!(
                    error.kind(),
                    io::ErrorKind::BrokenPipe
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::UnexpectedEof
                ) {
                    eprintln!("slipfork daemon: connection ended: {error}");
                }
            }
        });
    }

    pub(super) fn core(&self) -> Result<std::sync::MutexGuard<'_, Core>, Failure> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| Failure::new("daemon-poisoned", "daemon state lock is poisoned"))?;
        // Every request decides against the mount table as it is now, so a Btrfs mount made after
        // this daemon started is seen without a restart.
        core.host.mount_table = self.mounts.read();
        Ok(core)
    }

    fn handle_connection(&self, stream: UnixStream) -> io::Result<()> {
        let mut writer = stream.try_clone()?;
        let mut reader = FrameReader::new(stream);
        loop {
            let (payload, descriptor) = match reader.next()? {
                Some(frame) => frame,
                None => return Ok(()),
            };
            let request: wire::Request = match serde_json::from_slice(&payload) {
                Ok(request) => request,
                Err(error) => {
                    write_frame(
                        &mut writer,
                        &wire::error("", "bad-frame", &format!("malformed JSON request: {error}")),
                    )?;
                    continue;
                }
            };
            let id = request.id.clone();
            if request.v != wire::VERSION {
                write_frame(
                    &mut writer,
                    &wire::error(
                        &id,
                        "unsupported-version",
                        &format!("daemon protocol v{} is not v{}", request.v, wire::VERSION),
                    ),
                )?;
                continue;
            }
            if request.method == "shutdown" {
                self.stop_and_unlink();
                let _ = write_frame(&mut writer, &wire::ok(&id, json!({ "stopped": true })));
                let _ = writer.flush();
                std::process::exit(0);
            }
            if request.method == "exec" {
                let outcome = self.handle_exec(&request, &mut reader, &mut writer);
                match outcome {
                    Ok(value) => write_frame(&mut writer, &wire::ok(&id, value))?,
                    Err(failure) => write_frame(&mut writer, &wire::failure(&id, &failure))?,
                }
                return Ok(());
            }
            if request.method == "shell" {
                let outcome = self.handle_shell(&request, &mut reader, &mut writer);
                match outcome {
                    Ok(value) => write_frame(&mut writer, &wire::ok(&id, value))?,
                    Err(failure) => write_frame(&mut writer, &wire::failure(&id, &failure))?,
                }
                continue;
            }
            if request.method == "logs" {
                // The core lock is taken only to plan: a followed stream never blocks `up`/`down`.
                let value = {
                    let probe = writer.try_clone()?;
                    let mut emit =
                        |event: Value| write_frame(&mut writer, &wire::event(&id, event)).is_ok();
                    let mut alive = || !frames::peer_closed(&probe);
                    self.run_logs(&request.params, &mut emit, &mut alive)
                };
                match value {
                    Ok(value) => {
                        if value.get("closed").and_then(Value::as_bool) == Some(true) {
                            eprintln!("slipfork daemon: logs follower closed {{\"closed\":true}}");
                        }
                        write_frame(&mut writer, &wire::ok(&id, value))?;
                    }
                    Err(failure) => write_frame(&mut writer, &wire::failure(&id, &failure))?,
                }
                continue;
            }
            if matches!(request.method.as_str(), "image.build" | "image.pull") {
                self.handle_image(&id, &request.method, &request.params, &mut writer)?;
                continue;
            }
            let outcome = self.dispatch(&request, descriptor, &mut |event| {
                if write_frame(&mut writer, &wire::event(&id, event)).is_err() {
                    eprintln!("slipfork daemon: client closed during `{}`", request.method);
                }
            });
            match outcome {
                Ok(Some(value)) => write_frame(&mut writer, &wire::ok(&id, value))?,
                Ok(None) => {}
                Err(failure) => {
                    write_frame(&mut writer, &wire::failure(&id, &failure))?;
                }
            }
        }
    }

    fn dispatch(
        &self,
        request: &wire::Request,
        descriptor: Option<std::os::fd::OwnedFd>,
        emit: &mut dyn FnMut(Value),
    ) -> Result<Option<Value>, Failure> {
        match request.method.as_str() {
            "ingress.accept" => self.dispatch_ingress(descriptor),
            "up" => self.dispatch_up(&request.params, emit),
            "fork" => {
                // Settle any divergence from a previous daemon before snapshotting a parent.
                self.core()?.converge()?;
                self.dispatch_fork(&request.params, emit)
            }
            "drop" => {
                // Settle any divergence before the ledger row that names the fork is deleted.
                let mut core = self.core()?;
                core.converge()?;
                core.drop_fork(&request.params, emit).map(Some)
            }
            "gc" => {
                // A real run settles divergence first, as `drop` does; a dry run changes nothing.
                let dry_run = request
                    .params
                    .get("dry_run")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut core = self.core()?;
                if !dry_run {
                    core.converge()?;
                }
                core.gc(dry_run, emit).map(Some)
            }
            "ping" => {
                let mut reply = self.identity.ping_fields();
                reply["pong"] = json!(true);
                reply["pid"] = json!(std::process::id());
                reply["worlds"] = json!(self.core()?.world_count());
                Ok(Some(reply))
            }
            "ps" => {
                // Inspection is read-only: `ps` observes liveness and never converges, sweeps,
                // destroys, or writes. Divergence is reported with `next: slipfork up`.
                // `scan` (set by `status --json`) reads the checkouts for the freshness fields. The
                // lock covers only the facts: the scan runs after it is released.
                let scan = request
                    .params
                    .get("scan")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let plan = self.core()?.ps_plan()?;
                let reply = plan.finish(scan);
                let value = serde_json::to_value(reply)
                    .map_err(|error| Failure::new("ps-encode", error.to_string()))?;
                Ok(Some(value))
            }
            "down" => self.core()?.down(&request.params, emit).map(Some),
            "restart" => self.dispatch_restart(&request.params, emit),
            "env" => host::env(&self.state_dir, &self.env, &request.params),
            "secret.list" => host::secret_list(&self.state_dir, &request.params),
            "secret.set" => host::secret_set(&self.state_dir, &request.params),
            "secret.unset" => host::secret_unset(&self.state_dir, &request.params),
            other => Err(Failure::new(
                "unknown-method",
                format!("unknown method `{other}`"),
            )),
        }
    }

    fn dispatch_ingress(
        &self,
        descriptor: Option<std::os::fd::OwnedFd>,
    ) -> Result<Option<Value>, Failure> {
        let Some(descriptor) = descriptor else {
            return Err(Failure::new(
                "missing-descriptor",
                "`ingress.accept` must carry exactly one accepted connection descriptor",
            ));
        };
        let (registry, pods) = self.core()?.ingress_view()?;
        ingress::serve(registry, pods, descriptor)?;
        Ok(None)
    }

    fn dispatch_up(
        &self,
        params: &Value,
        emit: &mut dyn FnMut(Value),
    ) -> Result<Option<Value>, Failure> {
        // The time this request began, taken before it reads any `Forkfile`: an edit made while it
        // runs still reads as newer than the marker it leaves.
        let began = crate::daemon::now_ms();
        // Refuse an unset `$env.KEY` against the request's own environment before anything starts.
        let project = lifecycle::up::project_path(params)?;
        lifecycle::up::require_env_refs(&project, &lifecycle::up::invoking_env(params)?, None)?;
        // A note a `restart`/`fork` left undrained is dropped before this request sets its own, so
        // it never rides on this boot's note line.
        self.core()?.drop_adoption_note();
        // Settle any divergence from a previous daemon before deciding this boot.
        self.core()?.converge()?;
        // A stuck row is re-homed before the image plan reads its recorded store.
        self.core()?.rehome_stuck_store(&project)?;
        // Decide under the daemon lock, then release it: heal/reconcile run typed world calls
        // that must never block `ps`/`ping`, exactly like the `logs` stream path.
        // The head walks the build context, so it is computed before taking the lock.
        let (project, world, _) = self.up_target(params)?;
        if let Some(note) = self.core()?.take_adoption_note() {
            emit(json!({
                "event": "note",
                "kind": crate::world::ADOPTION_NOTE,
                "text": note,
            }));
        }
        let origin = self.core()?.origin_world(&project);
        let host = { self.core()?.host_for(&project) };
        let desired = crate::daemon::lease::prepare(&host, &project, &world, origin.as_ref())
            .ok()
            .map(|planned| planned.head);
        // Disk decides the idle gate too: a deleted `uv` env re-syncs even on a matching head.
        let envs_ready =
            desired.is_some() && lifecycle::up::setup_envs_ready(&host, &project, &world);
        let action = self.core()?.up_plan(params, desired.as_ref(), envs_ready)?;
        let result = match action {
            lifecycle::up::UpAction::Idle(plan) => {
                lifecycle::up::settle(*plan, emit).map(|reply| {
                    emit(json!({
                        "event": "ready",
                        "url": reply["url"],
                        "world": reply["world"],
                        "elapsed_ms": reply["elapsed_ms"],
                    }));
                    Some(reply)
                })
            }
            lifecycle::up::UpAction::Reconcile => {
                let (project, world, no_cache) = self.up_target(params)?;
                let _boot = self.core()?.boot_marker();
                let planned = self.preplan(&project, &world, no_cache, emit)?;
                // The reboot opens before the live world detaches, so a follower sees it at once.
                let reboot = self.reboots.claim(&rpc::key_of(&project));
                let plan = self
                    .core()?
                    .detach_live(&rpc::key_of(&project))
                    .ok_or_else(|| {
                        Failure::new("no-world", "no world is running in this project")
                    })?;
                lifecycle::up::reconcile(plan);
                let mut session = self.core()?.begin_up(params, planned, None)?;
                session.plan_already_announced();
                let booted = session.run(self, emit);
                reboot.settle(booted.is_ok());
                booted.map(Some)
            }
            lifecycle::up::UpAction::Boot => {
                let (project, world, no_cache) = self.up_target(params)?;
                let _boot = self.core()?.boot_marker();
                let planned = self.preplan(&project, &world, no_cache, emit)?;
                let mut session = self.core()?.begin_up(params, planned, None)?;
                session.plan_already_announced();
                session.run(self, emit).map(Some)
            }
        };
        if result.is_ok() {
            // Best effort: a marker that fails to write leaves `ps` on the ledger's start time.
            let _ =
                lifecycle::up::last_up::record(&self.core()?.store_root(&project), &world, began);
        }
        result
    }

    /// Snapshots the fork, then boots it through the same `up` path and answers its coordinates.
    fn dispatch_fork(
        &self,
        params: &Value,
        emit: &mut dyn FnMut(Value),
    ) -> Result<Option<Value>, Failure> {
        // Claimed before the fork seals or snapshots any node, and held until its lease is written.
        let _boot = self.core()?.boot_marker();
        let target = self.core()?.inspect_fork(params)?;
        target.require_env()?;
        let (raw_name, fork, preflight_ms) = target.prepare_outside_locks()?;
        let (mut session, prepared) =
            self.core()?
                .begin_fork(target, &raw_name, fork, preflight_ms, emit)?;
        let fork_name = prepared.fork.clone();
        let mut annotate = |mut event: Value| {
            if event.get("event").and_then(Value::as_str) == Some("ready") {
                event["fork"] = Value::String(fork_name.clone());
            }
            emit(event);
        };
        if let Err(failure) = session.run(self, &mut annotate) {
            // A booting child is only a pid in `stop_world`; reap the session's own child first
            // so no supervisor outlives the rollback even when the world was never published.
            session.stop();
            // A failed boot must not leave a half-fork that blocks a retry: stop its supervisor
            // and pods, drop the registry entry, then unlink the snapshots.
            if let Ok(mut core) = self.core() {
                core.discard_fork(&prepared);
            }
            return Err(failure);
        }
        Ok(Some(json!({
            "fork": prepared.fork,
            "world": prepared.world.clone(),
            "project": prepared.project,
            "url": format!("http://{}.localhost", prepared.world),
            "elapsed_ms": elapsed_ms(prepared.started),
            "snapshot_ms": prepared.snapshot_ms,
            "preflight_ms": prepared.preflight_ms,
            "notices": prepared.notices,
            "identities": prepared.identities,
        })))
    }

    fn stop_and_unlink(&self) {
        if let Ok(mut core) = self.core.lock() {
            core.stop_all();
            self.door.unlink_if_ours();
        }
    }
}
