//! Idle and heal for a head-matched world: one `up to date` row, or restart only down services.
//!
//! A restarted service is not healthy because its pod is `running`: a dev server takes seconds to
//! open its port. Each restarted pod is awaited under `restart`'s readiness rule, the same dial the
//! ingress makes, before `up` reports `✓ Ready`.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slipfork_world::control::{PROTOCOL_VERSION, Request, request_within};
use slipfork_world::{StoreLayout, WorldName};

use super::Heal;
use crate::daemon::Failure;
use crate::daemon::lifecycle::plan::restart_plan;
use crate::daemon::lifecycle::ps::LiveFacts;
use crate::ps::PsService;
use crate::ui::report::Outcome;
use crate::world::{RecycledReady, pod_readiness};

const HEAL_INSPECT: Duration = Duration::from_secs(2);
const HEAL_RESTART: Duration = Duration::from_secs(30);

/// Prints the one Idle row when every service is healthy, or restarts only the down services and
/// waits until each one answers before it reports ready.
pub(crate) fn settle(plan: Heal, emit: &mut dyn FnMut(Value)) -> Result<Value, Failure> {
    let started = Instant::now();
    if let Some(warning) = &plan.lock_warning {
        emit(warning.clone());
    }
    let latest = down_rows(&plan, "daemon-up-health", HEAL_INSPECT)?;
    if latest.is_empty() {
        let ms = millis(started);
        // Exactly one settled row for an unchanged world: no image row, no spinner frame.
        emit(json!({
            "event":"up-to-date","step":1,"total":1,"kind":"world","name":plan.world,
            "state":"up to date","elapsed_ms":0,"duration_ms":0,
        }));
        return Ok(ready(&plan.world, ms));
    }
    let label = format!("Verifying {}", plan.world);
    emit(
        json!({"event":"started","step":1,"total":1,"kind":"world","label":label,"outcome":Outcome::Running}),
    );
    let waits = restart_down(&plan, &latest)?;
    await_answering(waits)?;
    // A service that went down again while its port was awaited has not healed.
    if let Some(row) = down_rows(&plan, "daemon-up-recheck", HEAL_INSPECT)?.first() {
        return Err(unhealthy(&row.id, "it stopped again after its restart"));
    }
    let ms = millis(started);
    emit(
        json!({"event":"finished","step":1,"total":1,"kind":"world","name":plan.world,"state":"running","label":format!("Recovered {}", plan.world),"detail":"services running","elapsed_ms":ms,"duration_ms":ms}),
    );
    Ok(ready(&plan.world, ms))
}

/// Builds each down service's readiness under `restart`'s rule, then restarts those services.
///
/// Every readiness is built before the first pod is recycled, so a plan or readiness error leaves
/// every pod running. A restart request that fails stops the loop; the pods restarted before it
/// stay restarted.
fn restart_down(plan: &Heal, rows: &[PsService]) -> Result<Vec<(String, RecycledReady)>, Failure> {
    let declared = restart_plan(&plan.project).map_err(|cause| {
        Failure::new(
            "world-unhealthy",
            format!("cannot verify `{}`: {cause}\nnext: slipfork up", plan.world),
        )
    })?;
    let world = WorldName::parse(&plan.world)
        .map_err(|error| world_failure(&plan.world, &error.to_string()))?;
    let layout = StoreLayout::at(&plan.store_root);
    let mut waits = Vec::with_capacity(rows.len());
    for row in rows {
        let wait = pod_readiness(&layout, &world, &declared, &plan.pods_dir, &row.id)
            .map_err(|cause| unhealthy(&row.id, &cause))?;
        waits.push((row.id.clone(), wait));
    }
    for row in rows {
        let request = Request::Restart {
            v: PROTOCOL_VERSION,
            id: format!("daemon-up-restart-{}", row.id),
            service: Some(row.id.clone()),
        };
        request_within(&plan.pods_dir, &request, HEAL_RESTART)
            .map_err(|error| unhealthy(&row.id, &error.to_string()))?;
    }
    Ok(waits)
}

/// Waits for every restarted pod at once, then fails on the first, in listing order, that never
/// answered. The wait's own cause already names the service, so only its `next:` remedy is added.
fn await_answering(waits: Vec<(String, RecycledReady)>) -> Result<(), Failure> {
    for (id, _ended, outcome) in RecycledReady::await_all(waits) {
        if let Err(error) = outcome {
            let line = error.message.lines().next().unwrap_or_default();
            return Err(Failure::new(
                "world-unhealthy",
                format!("{line}\nnext: slipfork logs {id}"),
            ));
        }
    }
    Ok(())
}

/// The failure for a service that cannot be restarted or readied: its first line of cause and the
/// service's `next:` remedy.
fn unhealthy(id: &str, cause: &str) -> Failure {
    let line = cause.lines().next().unwrap_or_default();
    Failure::new(
        "world-unhealthy",
        format!("service `{id}` is not running: {line}\nnext: slipfork logs {id}"),
    )
}

fn ready(world: &str, elapsed_ms: u64) -> Value {
    json!({ "world": world, "url": format!("http://{world}.localhost"), "elapsed_ms": elapsed_ms })
}

fn millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn down_rows(plan: &Heal, id: &str, timeout: Duration) -> Result<Vec<PsService>, Failure> {
    let request = Request::List {
        v: PROTOCOL_VERSION,
        id: id.to_owned(),
    };
    let reply = request_within(&plan.pods_dir, &request, timeout)
        .map_err(|error| world_failure(&plan.world, &error.to_string()))?;
    let pods = slipfork_world::pod_statuses(&reply)
        .map_err(|error| world_failure(&plan.world, &error.to_string()))?;
    Ok(crate::daemon::lifecycle::ps::WorldView::new(
        &plan.project,
        &plan.world,
        plan.fork.as_deref(),
        LiveFacts {
            started_at_ms: plan.started_at_ms,
            supervisor_pid: plan.supervisor_pid,
            alive: true,
            booting: false,
            last_up_ms: None,
        },
        &pods,
    )
    .service_rows()
    .iter()
    .filter(|row| !row.orphaned && !row.running)
    .cloned()
    .collect())
}

fn world_failure(world: &str, error: &str) -> Failure {
    let message = format!("cannot inspect `{world}`: {error}\nnext: slipfork status");
    Failure::new("world-unhealthy", message)
}
