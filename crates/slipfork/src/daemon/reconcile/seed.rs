//! The Postgres `initdb` seed: one sealed `seed` node per `postgres` resource (`specs/03` §6.5).
//!
//! The seed key is a pure function of the pulled image, so every `up` plans it and the lease names
//! it. `initdb` runs only when the world does not already own its `PGDATA` clone: a world or fork
//! with data never pays for a node it will not clone. The run's output streams as `log` rows under
//! the resource's boot row, through the same frame vocabulary the image rows use.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use serde_json::{Value, json};
use slipfork_image::{BuildEvent, CrunStepRuntime, StepLog, Stream};
use slipfork_world::{
    BuildGraph, Cache, Dirtiness, Facts, Node, NodeKey, NodeKind, PGDATA, PgSeed, ResourceKind,
    ResourceNode, SeedSpec, SnapshotError, SnapshotResult, SnapshotStore, WorldName,
};

use crate::daemon::Failure;
use crate::daemon::image::{ImageLab, now_ms};
use crate::daemon::lifecycle::plan::{self, PlannedRow};
use crate::world::{HostEnv, ImageHead};

/// The seed pass of one world build: keys every `postgres` resource and seals the ones to clone.
pub(super) struct SeedBuild<'a> {
    pub(super) lab: &'a ImageLab,
    pub(super) host: &'a HostEnv,
    pub(super) world: &'a WorldName,
    pub(super) arch: &'a str,
    pub(super) images: &'a BTreeMap<String, ImageHead>,
    pub(super) resources: &'a [ResourceNode],
    pub(super) rows: &'a [PlannedRow],
    pub(super) cache: Cache,
}

impl SeedBuild<'_> {
    /// Plans one seed key per `postgres` resource and seals the node a world must clone.
    ///
    /// The first failure returns before any head file is written, so a world never boots on a seed
    /// the daemon could not build.
    pub(super) fn seal(
        &self,
        emit: &mut dyn FnMut(Value),
    ) -> Result<BTreeMap<String, NodeKey>, Failure> {
        let mut keys = BTreeMap::new();
        for resource in self
            .resources
            .iter()
            .filter(|resource| resource.resource == ResourceKind::Postgres)
        {
            let reference = resource
                .resource
                .image_for(resource.version.as_deref())
                .ok_or_else(|| {
                    Failure::new(
                        "postgres-seed",
                        format!("resource `{}` names no postgres image", resource.id),
                    )
                })?;
            let image = self.images.get(&reference).ok_or_else(|| {
                Failure::new(
                    "image-heads",
                    format!(
                        "no sealed image head for `{reference}`\nnext: run `slipfork up` again"
                    ),
                )
            })?;
            let spec = PgSeed::spec(&image.rootfs, &reference).map_err(|error| {
                let cause = error.to_string();
                let first = cause.lines().next().unwrap_or_default();
                Failure::new(
                    "postgres-seed",
                    format!(
                        "{first}\nnext: declare a postgres image that ships `initdb`, then run `slipfork up`"
                    ),
                )
            })?;
            let key = NodeKey::seed(self.arch, &image.key, spec.argv(), spec.template_version());
            let owned = self
                .lab
                .store
                .world_clone(self.world, ResourceKind::Postgres, &resource.id)
                .exists();
            if !owned {
                self.materialize(resource, &spec, key, image, emit)?;
            }
            keys.insert(resource.id.clone(), key);
        }
        Ok(keys)
    }

    /// Runs one `initdb` seed reconcile, streaming its rows under the resource's boot row.
    fn materialize(
        &self,
        resource: &ResourceNode,
        spec: &SeedSpec,
        key: NodeKey,
        image: &ImageHead,
        emit: &mut dyn FnMut(Value),
    ) -> Result<(), Failure> {
        let step = plan::index(self.rows, "resource", &resource.id).unwrap_or(1);
        let total = plan::total(self.rows);
        let label = format!("postgres {}", resource.id);
        let started = Instant::now();
        // The `command` registers the live row: the renderer drops a resource `started` without one,
        // and every streamed `log` line under it with it.
        emit(json!({
            "event": "started",
            "step": step,
            "total": total,
            "kind": "resource",
            "name": resource.id,
            "label": label,
            "command": "initdb",
            "state": "running",
        }));
        let graph = BuildGraph::new(
            key,
            vec![Node {
                key,
                kind: NodeKind::Seed,
                parents: Vec::new(),
                canon: "seed".to_owned(),
                line: 0,
            }],
        )
        .map_err(|error| {
            Failure::new(
                "postgres-seed",
                format!("{error}\nnext: run `slipfork up` again"),
            )
        })?;
        let runtime = CrunStepRuntime::new(self.lab.step_host(self.host)?);
        let engine = &*self.lab.engine;
        let store = SnapshotStore::new(&self.lab.store, engine);
        let run_id = format!("seed-{}", &key.as_hex()[..12]);
        let rootfs = image.rootfs.as_path();
        let materialize =
            |_: &Node, slot: &Path, _: &mut dyn FnMut(&str)| -> SnapshotResult<Facts> {
                // The image rootfs is sealed read-only: `initdb`'s `crun` root is a writable clone of
                // it, and the cluster is written only into the slot bound as `PGDATA`.
                let scratch = slot.with_file_name(format!(
                    ".tmp-rootfs-{}-{}",
                    key.as_hex(),
                    std::process::id()
                ));
                engine.clone_subvolume(rootfs, &scratch)?;
                let outcome = {
                    let mut events = |event: BuildEvent<'_>| {
                        if let Some(frame) = seed_frame(&label, &resource.id, step, total, event) {
                            emit(frame);
                        }
                    };
                    let mut log = StepLog::with_events(&mut events);
                    runtime.run_seed(
                        &run_id,
                        &scratch,
                        "postgres",
                        slot,
                        PGDATA,
                        spec.argv(),
                        &mut log,
                    )
                };
                let _ = engine.destroy(&scratch, Dirtiness::Clean, true);
                outcome.map_err(|error| SnapshotError::Materialize(error.to_string()))?;
                PgSeed::finish(slot)?;
                Ok(json!({ "initdb": spec.argv() }))
            };
        let result = store.reconcile_serial(&graph, self.cache, now_ms(), |_, _| {}, materialize);
        let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        match result {
            // A sealed seed settles nothing here: the boot's own `postgres <id>` row settles once its
            // pod answers, and the renderer keeps the first `finished` per row.
            Ok(_) => Ok(()),
            Err(failed) => {
                emit(finished_frame(
                    &label,
                    &resource.id,
                    step,
                    total,
                    "failed",
                    elapsed,
                ));
                // The materializer's own cause is the `initdb` failure; the image-build remedy the
                // snapshot error adds does not apply to a seed, so only its first line is kept.
                let cause = match *failed.cause {
                    SnapshotError::Materialize(message) => {
                        message.lines().next().unwrap_or_default().to_owned()
                    }
                    other => other.to_string(),
                };
                Err(Failure::new(
                    "postgres-seed",
                    format!(
                        "the postgres seed for `{}` failed: {cause}\nnext: see the error above, then run `slipfork up`",
                        resource.id
                    ),
                ))
            }
        }
    }
}

/// One live frame for the seed's output: `log` for child lines, `note` for engine narration.
fn seed_frame(
    label: &str,
    name: &str,
    step: u64,
    total: u64,
    event: BuildEvent<'_>,
) -> Option<Value> {
    match event {
        BuildEvent::Line { stream, text } => {
            let text = text.trim_end_matches('\r');
            if text.trim().is_empty() {
                return None;
            }
            let stream = match stream {
                Stream::Stdout => "stdout",
                Stream::Stderr => "stderr",
            };
            Some(json!({
                "event": "log",
                "line": text,
                "stream": stream,
                "step": step,
                "total": total,
                "kind": "resource",
                "label": label,
                "name": name,
            }))
        }
        BuildEvent::Note { text } => Some(json!({
            "event": "note",
            "text": text,
            "step": step,
            "total": total,
            "kind": "resource",
            "label": label,
            "name": name,
        })),
        BuildEvent::Step(_) => None,
    }
}

/// Settles the resource's row once the seed reconcile returns.
fn finished_frame(
    label: &str,
    name: &str,
    step: u64,
    total: u64,
    state: &str,
    elapsed: u64,
) -> Value {
    json!({
        "event": "finished",
        "step": step,
        "total": total,
        "kind": "resource",
        "name": name,
        "label": label,
        "state": state,
        "elapsed_ms": elapsed,
    })
}
