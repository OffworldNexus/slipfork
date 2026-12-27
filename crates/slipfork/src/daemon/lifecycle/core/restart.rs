//! The `restart` verb: pods are recycled under the daemon lock, and their readiness is awaited
//! after the lock is released, so one slow service never stalls another request.

use std::thread;
use std::time::Instant;

use serde_json::{Value, json};
use slipfork_world::control::{PROTOCOL_VERSION, Request};
use slipfork_world::{StoreLayout, WorldName};

use super::{Core, World};
use crate::daemon::Failure;
use crate::daemon::lease::Head;
use crate::daemon::lifecycle::plan;
use crate::daemon::rpc::{key_of, scan_supervisors, world_call};
use crate::ui::report::Outcome;
use crate::world::{RecycledReady, pod_readiness};

/// What one `restart` must do, decided under the daemon lock and executed outside it.
pub(crate) enum RestartAction {
    /// The live world still leases the desired head: its pods were recycled in place.
    Restarting(Restarting),
    /// The head changed on disk: pre-plan images, stop the live world, then boot the edited plan.
    Reconcile,
}

/// A restart whose pods were recycled but whose services have not answered yet. The readiness
/// wait runs after the daemon lock is released, so other requests are never stalled behind it.
pub(crate) struct Restarting {
    world: String,
    subject: String,
    /// Every recycled pod with the readiness its declaration asks for.
    pods: Vec<(String, RecycledReady)>,
    reply: Value,
    /// When the restart began: every row's `elapsed_ms` is measured from here, not from its own wait.
    started: Instant,
}

impl Restarting {
    /// Waits for every recycled service under `up`'s readiness rule, all in parallel, then settles
    /// its rows with the real time each one took. The first service that never answers fails the
    /// restart with one line and a `next:` remedy, and no row claims `running` before that.
    pub(crate) fn settle(self, emit: &mut dyn FnMut(Value)) -> Result<Value, Failure> {
        let Self {
            world,
            subject,
            pods,
            reply,
            started,
        } = self;
        let (ids, waits): (Vec<String>, Vec<RecycledReady>) = pods.into_iter().unzip();
        let waits: Vec<Result<u64, Failure>> = thread::scope(|scope| {
            let handles: Vec<_> = ids
                .iter()
                .zip(waits)
                .map(|(id, wait)| {
                    scope.spawn(move || {
                        wait.await_ready()
                            .map(|()| elapsed_ms(started))
                            .map_err(|error| {
                                Failure::new(
                                    "restart-failed",
                                    format!("{}\nnext: slipfork logs {id}", error.message),
                                )
                            })
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| {
                    handle.join().unwrap_or_else(|_| {
                        Err(Failure::new(
                            "restart-failed",
                            "a service readiness wait panicked",
                        ))
                    })
                })
                .collect()
        });
        let mut ready = Vec::with_capacity(waits.len());
        for wait in waits {
            ready.push(wait?);
        }
        let elapsed = elapsed_ms(started);
        emit(json!({
            "event": "finished", "step": 1, "total": 1, "kind": "restarting",
            "name": subject, "state": "restarted",
            "elapsed_ms": elapsed, "duration_ms": elapsed,
        }));
        for (id, ms) in ids.iter().zip(ready) {
            emit(json!({
                "event": "finished", "kind": "service", "name": id,
                "state": "running", "elapsed_ms": ms, "duration_ms": ms,
            }));
        }
        Ok(json!({ "restarted": reply["restarted"], "world": world }))
    }
}

/// Milliseconds since `started`, saturating at `u64::MAX`.
fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

impl Core {
    pub(crate) fn restart(
        &mut self,
        params: &Value,
        current: Option<&Head>,
        emit: &mut dyn FnMut(Value),
    ) -> Result<RestartAction, Failure> {
        // A serving world whose row is stale is adopted before the decision, so `restart` restarts
        // it instead of refusing with `no-world` (or double-booting it).
        let supervisors = scan_supervisors(&self.host.runtime_dir);
        self.adopt_survivors(&supervisors)?;
        let project = crate::daemon::lifecycle::up::project_path(params)?;
        let key = key_of(&project);
        let Some(entity) = self.worlds.get(&key) else {
            return Err(Failure::new(
                "no-world",
                "no world is running in this project",
            ));
        };
        let world = match entity {
            World::Booting { row, .. } => {
                return Err(Failure::new(
                    "world-booting",
                    format!("world `{}` is still starting", row.world_name),
                ));
            }
            World::Live { row, .. } => row.world_name.clone(),
        };
        // The same head check `up` uses: an edited `Forkfile`, feature set, `Dockerfile`, or
        // copied context stops the old world and boots the new plan instead of restarting stale
        // pods. An unchanged head restarts both pods in place on the images already leased.
        if !self.head_matches(&project, &world, current) {
            // The caller detaches only after the daemon sealed the edited images.
            return Ok(RestartAction::Reconcile);
        }
        let Some(World::Live { row, .. }) = self.worlds.get(&key) else {
            return Err(Failure::new(
                "no-world",
                "no world is running in this project",
            ));
        };
        let Some(pods_dir) = row.pods_dir.clone() else {
            return Err(Failure::new(
                "no-world",
                "no world is running in this project",
            ));
        };
        // A file that appeared since the boot is locked before the pods are recycled.
        if let Some(warning) = self.refresh_live_locks(row, &pods_dir)? {
            emit(warning);
        }
        let service = params
            .get("service")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let subject = service.clone().unwrap_or_else(|| world.clone());
        let started = Instant::now();
        // Every declared step is announced before the first row so the CLI measures its six
        // columns once; `restart` itself is one operation, hence `total = 1`.
        plan::emit(&plan::world_rows(&project), 1, emit);
        // Learn which pods this call will recycle before it runs, so the settled row can name
        // each one instead of leaving a dangling `→ restarting` header.
        let mut targets: Vec<String> = world_call(
            &pods_dir,
            &Request::List {
                v: PROTOCOL_VERSION,
                id: "daemon-restart-list".to_owned(),
            },
        )
        .ok()
        .and_then(|reply| slipfork_world::pod_statuses(&reply).ok())
        .map(|pods| {
            pods.into_iter()
                .filter(|pod| pod.running)
                .filter(|pod| service.as_ref().is_none_or(|id| id == &pod.id))
                .map(|pod| pod.id)
                .collect()
        })
        .unwrap_or_default();
        if let Some(service) = &service
            && !targets.iter().any(|id| id == service)
        {
            targets.push(service.clone());
        }
        // Each pod's readiness comes from the owner's rule for its declaration, built before any pod
        // is recycled: a plan that cannot load fails the restart closed, with every pod still running.
        let plan = plan::restart_plan(&project).map_err(|cause| {
            Failure::new(
                "restart-failed",
                format!(
                    "cannot restart `{subject}`: {cause}\nnext: fix the Forkfile, then run `slipfork up`"
                ),
            )
        })?;
        let world_name = WorldName::parse(&world).map_err(|error| {
            Failure::new("restart-failed", format!("{error}\nnext: slipfork status"))
        })?;
        let layout = StoreLayout::at(self.store_root(&project));
        let mut pods = Vec::with_capacity(targets.len());
        for id in targets {
            let wait =
                pod_readiness(&layout, &world_name, &plan, &pods_dir, &id).map_err(|cause| {
                    Failure::new(
                        "restart-failed",
                        format!("cannot restart `{id}`: {cause}\nnext: slipfork up"),
                    )
                })?;
            pods.push((id, wait));
        }
        let request = Request::Restart {
            v: PROTOCOL_VERSION,
            id: "daemon-restart".to_owned(),
            service: service.clone(),
        };
        // The row opens before the pods are recycled, so a slow readiness wait stays visibly live.
        emit(json!({
            "event": "started", "step": 1, "total": 1, "kind": "restarting",
            "name": subject, "label": format!("Restarting {subject}"),
            "outcome": Outcome::Running,
        }));
        let reply = world_call(&pods_dir, &request)
            .map_err(|message| Failure::new("restart-failed", message))?;
        // The recycled pods replace the ones the ingress view was built from. Readiness is awaited
        // in `Restarting::settle`, after this lock is released.
        self.ingress = None;
        Ok(RestartAction::Restarting(Restarting {
            world,
            subject,
            pods,
            reply,
            started,
        }))
    }
}
