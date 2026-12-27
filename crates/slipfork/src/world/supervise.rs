//! Hidden detached-supervisor mode: boot the world, stream typed events, wait for the init.

pub(in crate::world) mod events;
mod log;
mod sink;

use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use slipfork_world::{
    BootEvent, BootFailure, BootScheduler, BootStep, LogStore, ResourceKind, SlotsErrno,
    StampStore, StepOutcome, StoreLayout, WorldName, WorldStamp, WorldStampStore, is_btrfs_path,
    plan_epoch, world_plan_with, write_pg_checkpoints,
};

use crate::commands::Session;
use crate::doctor::storage_remedy_for;
use crate::ui::report::{Failure, Report};
use crate::world::features::WorldFeatures;
use crate::world::runtime::frames::{
    ROTATION_NOTE, StepPin, UP_NOTE_ENV, failure_facts, note_frame,
};

use self::events::{boot_event_json, step_index};

use super::{HostEnv, SuperviseArgs, runtime::WorldBoot, runtime::WorldRuntime};

pub(super) use sink::{BootSink, Emitter};

impl Session {
    /// Hidden detached-supervisor mode: boot, wait until `down`, then exit.
    pub fn supervise(&self, args: &SuperviseArgs) -> ExitCode {
        // Detach from the terminal's process group so closing the shell cannot kill the world.
        // SAFETY: `setsid(2)` only moves this process into a new session.
        unsafe {
            libc::setsid();
        }
        // An adopted checkout keeps the store recorded on its row; every image, lease, log, and
        // world path below derives from this one injected store.
        let host = match &args.store {
            Some(store) => self.host().with_store_root(store.clone()),
            None => self.host().clone(),
        };
        match supervisor_main(
            &args.project,
            &args.world,
            &args.heads,
            args.locks.as_deref(),
            &host,
            args.no_cache,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                let (message, embedded) = crate::ui::report::split_remedy(&message);
                let next = embedded.unwrap_or_else(|| {
                    "inspect the world's `host.boot.log` in the store logs for the boot cause"
                        .to_owned()
                });
                let _ = self.renderer().emit(&Report::failure(Failure::new(
                    "supervise",
                    message,
                    next,
                )));
                ExitCode::FAILURE
            }
        }
    }
}

/// The lock plan the daemon wrote for this fork; a boot with no file locks nothing.
fn read_lock_plan(path: Option<&Path>) -> Result<slipfork_world::LockPlan, String> {
    let Some(path) = path else {
        return Ok(slipfork_world::LockPlan::default());
    };
    let bytes = std::fs::read(path).map_err(|error| {
        format!(
            "cannot read the lock plan `{}`: {error}\nnext: run `slipfork up` again",
            path.display()
        )
    })?;
    serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "the lock plan `{}` is unreadable: {error}\nnext: run `slipfork up` again",
            path.display()
        )
    })
}

fn supervisor_main(
    project: &Path,
    world: &str,
    heads_path: &Path,
    locks: Option<&Path>,
    env: &HostEnv,
    no_cache: bool,
) -> Result<(), String> {
    let world = WorldName::parse(world).map_err(|error| error.to_string())?;
    let lock_plan = read_lock_plan(locks)?;
    let checked = crate::daemon::lease::load_checked(project)?;
    let doc: slipfork_forkfile::ast::Forkfile = *checked.document;
    if !is_btrfs_path(project).unwrap_or(false) {
        return Err(format!(
            "`{}` is not on Btrfs\nnext: {}",
            project.display(),
            storage_remedy_for(env, "slipfork up")
        ));
    }
    let features = WorldFeatures::load_resolved(project, &doc)
        .map_err(|error| format!("{error}\nnext: {}", WorldFeatures::REMEDY))?;
    let plan = world_plan_with(&doc, project, &features).map_err(|error| error.to_string())?;
    // The daemon sealed every image before spawning this supervisor; a stale parent, changed
    // build inputs, or a vanished rootfs fails here instead of silently rebuilding during boot.
    let heads = crate::world::WorldHeads::load(heads_path)?;
    heads.validate(
        project,
        &doc,
        &world,
        &plan,
        &features,
        &env.store_root_for(project),
    )?;
    let emitter = Arc::new(Mutex::new(Emitter { open: true }));
    // A denied append rotated the boot log before spawn; narrate it once on the typed stream.
    if let Some(note) = env.env.get(UP_NOTE_ENV).filter(|note| !note.is_empty()) {
        let pin = StepPin {
            step: 1,
            total: 1,
            label: "up",
            name: "up",
            image: None,
            index: None,
        };
        if let Ok(mut emitter) = emitter.lock() {
            let mut frame = note_frame(&pin, note);
            frame["kind"] = json!(ROTATION_NOTE);
            emitter.send(frame);
        }
    }
    let runtime = Arc::new(
        WorldRuntime::new(WorldBoot {
            project,
            world: world.clone(),
            doc: &doc,
            plan: &plan,
            features: features.clone(),
            heads: &heads,
            no_cache,
            env,
            emitter: Arc::clone(&emitter),
            locks: lock_plan,
            locks_file: locks,
        })
        .map_err(|failure| {
            record_boot_errno(env, project, &world, failure.os_errno);
            boot_failure_message(failure)
        })?,
    );
    let pods_dir = runtime.pods_dir().to_path_buf();
    let world_dir = runtime.world_dir();
    // The one-off door answers `exec` into a service that is not running, or an image, for as long
    // as this supervisor lives; it is bound before any pod boots so a crash-looping service never
    // closes it.
    crate::world::oneoff::serve(Arc::clone(&runtime), &pods_dir)?;

    // Epoch-paired stamps gate every conditional skip: `fork` snapshots the world and each typed
    // PG sibling together, so matching pairs reuse `@<tool>` and `before-start`/`pre-deploy`
    // digests in 0ms while any stale sibling or modified plan forces the hooks to run again.
    let layout = runtime.store_layout();
    let pg_clones: Vec<_> = plan
        .resources
        .iter()
        .filter(|resource| resource.resource == ResourceKind::Postgres)
        .map(|resource| layout.world_clone(&world, resource.resource, &resource.id))
        .collect();
    let epoch = plan_epoch(&plan, &features, &heads.image_inputs);
    let stamp_store = WorldStampStore::new(&world_dir);
    let trusted = !no_cache
        && stamp_store
            .trusted_stamp(
                &plan,
                &features,
                &heads.image_inputs,
                pg_clones.iter().map(|clone| clone.as_path()),
            )
            .is_some();
    // Paired world + PG stamps reuse trusted `@<tool>`/`pre-deploy` digests across warm `up` and `fork`.
    // A recorded `uv sync` digest never overrides disk: a missing or broken world venv re-syncs.
    let stamps =
        stamps_for(project, &stamp_store, trusted).distrust(runtime.env_stale_stamps(&plan.steps));

    let step_commands: Arc<Vec<Option<String>>> =
        Arc::new(plan.steps.iter().map(|step| step.command.clone()).collect());
    let failed_frame: Arc<Mutex<Option<(usize, Value)>>> = Arc::new(Mutex::new(None));
    let sink_emitter = Arc::clone(&emitter);
    let sink_failed = Arc::clone(&failed_frame);
    let sink_total = plan.steps.len();
    let sink_commands = Arc::clone(&step_commands);
    let sink: Arc<slipfork_world::EventSink> = Arc::new(move |event: BootEvent| {
        let mut frame = boot_event_json(&event, sink_total);
        // The plan owns every step's command; the typed event only names the step index.
        if let Some(command) = step_index(&event)
            .and_then(|index| sink_commands.get(index))
            .and_then(Option::as_deref)
        {
            frame["command"] = json!(command);
        }
        if let BootEvent::Failed { step, .. } = event {
            if let Ok(mut slot) = sink_failed.lock()
                && slot.as_ref().is_none_or(|(existing, _)| step < *existing)
            {
                *slot = Some((step, frame));
            }
            return;
        }
        if let Ok(mut emitter) = sink_emitter.lock() {
            emitter.send(frame);
        }
    });
    let typed_exit: Arc<Mutex<Option<(usize, i32)>>> = Arc::new(Mutex::new(None));
    let executor: Arc<slipfork_world::StepExecutor> = {
        let runtime = Arc::clone(&runtime);
        let exit = Arc::clone(&typed_exit);
        Arc::new(
            move |index: usize, step: &BootStep| -> Result<StepOutcome, BootFailure> {
                let outcome = runtime.execute(index, step);
                if let Err(failure) = &outcome
                    && let Some(code) = failure.exit_code
                    && let Ok(mut slot) = exit.lock()
                    && slot.as_ref().is_none_or(|(existing, _)| index < *existing)
                {
                    *slot = Some((index, code));
                }
                outcome
            },
        )
    };
    // One composition-root runtime owns every worker; the library only ever receives a `Handle`.
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .map_err(|error| format!("build the boot runtime: {error}"))?;
    let scheduler = Arc::new(BootScheduler::new(
        tokio_runtime.handle().clone(),
        stamps,
        executor,
        sink,
    ));
    let outcome = scheduler.run(&plan);
    drop(scheduler);
    drop(tokio_runtime);
    match &outcome {
        Ok(()) => {
            // A clean cluster at the end of `up` is what keeps a later fork's crash recovery
            // sub-50ms: one SQL `CHECKPOINT` after post-deploy, then one `syncfs` so the
            // checkpoint is durable in the Btrfs tree the fork will snapshot.
            if let Err(error) = runtime.checkpoint_postgres() {
                eprintln!("slipfork: postgres checkpoint: {error}");
            }
            if let Err(error) = runtime.flush_store() {
                eprintln!("slipfork: store flush: {error}");
            }
            let checkpoint = WorldStamp::checkpoint(&plan, epoch.clone());
            if let Err(error) = stamp_store.save(&checkpoint) {
                eprintln!("slipfork: write world stamp: {error}");
            }
            if let Err(error) = write_pg_checkpoints(&pg_clones, &epoch) {
                eprintln!("slipfork: write pg stamp: {error}");
            }
            let url = format!("http://{}.localhost", world.as_str());
            if let Ok(mut emitter) = emitter.lock() {
                emitter.send(json!({
                    "event": "ready",
                    "url": url,
                    "world": world.as_str(),
                    "pods_dir": pods_dir.display().to_string(),
                }));
            }
        }
        Err(error) => {
            let captured = failed_frame.lock().ok().and_then(|mut slot| slot.take());
            let failed_step = captured.as_ref().map(|(step, _)| *step);
            // Failed-deploy hooks run once the in-flight steps settled and before the original
            // `failed` frame: the daemon reads the first `failed` frame as the boot's message.
            if let Some(step) = failed_step {
                runtime.run_failed_deploy(&plan, step);
            }
            let mut frame = captured.map(|(_, frame)| frame).unwrap_or_else(|| {
                json!({
                    "event": "failed",
                    "label": error.to_string().lines().next().unwrap_or("boot failed"),
                    "line": 0,
                    "message": error.to_string().lines().next().unwrap_or_default(),
                })
            });
            let record = frame["run_id"].as_str().and_then(|run_id| {
                LogStore::at(runtime.store_layout().store_root(), world.clone())
                    .records()
                    .ok()?
                    .records
                    .into_iter()
                    .find(|record| record.run_id == run_id)
            });
            if frame.get("exit_code").is_none()
                && let Some(code) = typed_exit.lock().ok().and_then(|slot| {
                    (*slot).and_then(|(step, code)| {
                        failed_step
                            .is_none_or(|wanted| wanted == step)
                            .then_some(code)
                    })
                })
            {
                frame["exit_code"] = json!(code);
            }
            let plumbing = crate::world::runtime::frames::failure_plumbing(&frame);
            failure_facts(&mut frame, record.as_ref(), plumbing.as_deref(), None);
            if !runtime.has_live_world() {
                // Zero resources or services entered the world (a cold image `RUN` or pre-pod
                // setup/hook failed): reap `unshare`/`slipfork-world-init`/`slirp4netns` before
                // announcing failure so no orphan world survives.
                let stopped = runtime.stop_and_cleanup();
                if let Ok(mut emitter) = emitter.lock() {
                    emitter.send(frame);
                }
                return stopped;
            }
            frame["world"] = json!(world.as_str());
            frame["pods_dir"] = json!(pods_dir.display().to_string());
            if let Ok(mut emitter) = emitter.lock() {
                emitter.send(frame);
            }
        }
    }
    // `down` reaches the init, which stops every pod and exits; this process follows.
    runtime.await_exit_and_cleanup()
}

/// The supervisor's exit message for a boot that failed before any step ran: the failure's message,
/// then its remedy as a `next:` line when it has one. A failure with no remedy is its text, byte for byte.
fn boot_failure_message(failure: BootFailure) -> String {
    match failure.remedy {
        Some(remedy) => format!("{}\nnext: {remedy}", failure.message),
        None => failure.message,
    }
}

/// Leaves the typed errno note a boot that ran out of process slots needs: `host.boot.errno.json`
/// beside the host log, which the daemon reads once this supervisor's stdout closes. Only the slot
/// errno is recorded. Any other failure leaves no note, and its output stays byte for byte.
fn record_boot_errno(env: &HostEnv, project: &Path, world: &WorldName, errno: Option<i32>) {
    let Some(os_errno) = errno else {
        return;
    };
    let path = StoreLayout::at(env.store_root_for(project)).host_boot_errno(world);
    let note = SlotsErrno { os_errno };
    if let Err(error) = note.write(&path) {
        eprintln!(
            "warning: cannot record the boot's OS error in `{}`: {error}",
            path.display()
        );
    }
}

/// The stamp store this boot may trust: only a checkpoint whose `world_epoch` matches the planned
/// DAG **and** whose PG siblings carry the same epoch decides `for_fork`, so a stale epoch or input
/// digest still re-runs `@<tool>`/`before-start`/`pre-deploy`.
fn stamps_for(project: &Path, store: &WorldStampStore, trusted: bool) -> StampStore {
    if trusted {
        StampStore::for_fork(project, true, store.load())
    } else {
        StampStore::gated(project, false)
    }
}

#[cfg(test)]
mod tests;
