//! The daemon-owned world head and its durable `Lease` (`specs/03-under-the-hood.md` §6.3).
//!
//! The lease is the only owner of "is this world current": `WorldStamp` still carries the
//! hook/PG effect digests, but currentness is `lease.head == planned head`. A planned lease is
//! derived from the sealed `WorldHeads` image keys, so the world node is never synthetic: gc pins
//! exactly the image/seed entries the booted world runs on. No network call and no build happens
//! here; every input is already on disk.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use slipfork_forkfile::ast::Forkfile;
use slipfork_forkfile::{CheckedForkfile, FeatureSet};
use slipfork_world::{
    BtrfsEngine, GC_GRACE_MS, LEASE_FILE, Lease, LeaseEntry, NodeKey, Pin, SnapshotStore,
    StoreLayout, WorldName, WorldPlan,
};

use crate::daemon::Failure;

mod head;
pub(crate) mod setup_writes;
use crate::world::features::WorldFeatures;
use crate::world::{HostEnv, WorldHeads};
use head::spec_head;

/// The named inputs a head digest is built from, keyed by identity (`epoch`, `canonical`,
/// `image|<id>`, `setup|<image>|<dir>|<command>`, `manifest|<dir>`), so a boot can name the one
/// input that moved.
pub(crate) type Parts = BTreeMap<String, String>;

/// One desired head: the canonical spec digest, the `world` key, the paired `world_epoch`, and the
/// named parts the digest is built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Head {
    pub(crate) spec: String,
    pub(crate) head: NodeKey,
    pub(crate) world_epoch: String,
    pub(crate) parts: Parts,
}

/// A preplanned head plus the exact lease its boot must persist verbatim.
#[derive(Debug)]
pub(crate) struct Planned {
    pub(crate) head: Head,
    pub(crate) lease: Lease,
}

/// `<store>/worlds/<world>/.slipfork-lease.json`.
pub(crate) fn path(store_root: &Path, world: &WorldName) -> PathBuf {
    StoreLayout::at(store_root.to_path_buf())
        .world(world)
        .join(LEASE_FILE)
}

/// Compiles the checkout and derives its stable head spec for `world` from every on-disk input.
///
/// This never reads `WorldHeads`, so it is the cheap drift probe a boot re-runs at `ready`.
pub(crate) fn desired_for(project: &Path, world: &WorldName) -> Result<Head, Failure> {
    let (doc, features, plan) = compile_checkout(project)?;
    spec_head(project, world, &doc, &features, &plan)
}

/// Reads the sealed `WorldHeads` and pairs the head spec with a lease over their image keys.
pub(crate) fn prepare(
    host: &HostEnv,
    project: &Path,
    world: &WorldName,
    origin: Option<&WorldName>,
) -> Result<Planned, Failure> {
    let Head {
        spec,
        world_epoch,
        parts,
        ..
    } = desired_for(project, world)?;
    let heads = WorldHeads::load(&WorldHeads::path(&host.runtime_dir, world))
        .map_err(|message| Failure::new("image-heads", message))?;
    // Every sealed image is one service slot over its own key; every Postgres seed is one lease
    // seed, sorted and deduplicated so the head is the same however the resources were declared.
    let mut seeds: Vec<NodeKey> = heads.seeds.values().copied().collect();
    seeds.sort();
    seeds.dedup();
    let services: BTreeMap<String, LeaseEntry> = heads
        .images
        .iter()
        .map(|(id, image)| {
            (
                format!("image:{id}"),
                LeaseEntry {
                    key: image.key,
                    image: image.key,
                },
            )
        })
        .collect();
    let mut lease = Lease {
        v: 1,
        world: world.as_str().to_owned(),
        origin: origin.map_or_else(
            || world.as_str().to_owned(),
            |origin| origin.as_str().to_owned(),
        ),
        world_epoch,
        spec: spec.clone(),
        head: NodeKey::from_digest([0; 32]),
        seeds,
        services,
        effects: BTreeMap::new(),
    };
    lease.head = lease.derived_head();
    let head = Head {
        spec,
        head: lease.head,
        world_epoch: lease.world_epoch.clone(),
        parts,
    };
    Ok(Planned { head, lease })
}

/// The one checkout `Forkfile` load: read `<project>/Forkfile` and compile it with the folder test.
/// Every daemon and supervisor path shares it; a refusal is the one-line `refusal_line()`.
pub(crate) fn load_checked(project: &Path) -> Result<CheckedForkfile, String> {
    let path = project.join("Forkfile");
    let source = fs::read_to_string(&path).map_err(|error| {
        format!(
            "cannot read `{}`: {error}\nnext: create a Forkfile, then retry",
            path.display()
        )
    })?;
    slipfork_forkfile::compile_in(&source, project)
        .map_err(|diagnostics| diagnostics.refusal_line())
}

/// Compiles the checkout into its `Forkfile`, resolved features, and compiled world plan.
pub(crate) fn compile_checkout(
    project: &Path,
) -> Result<(Forkfile, FeatureSet, WorldPlan), Failure> {
    let checked =
        load_checked(project).map_err(|message| Failure::new("invalid-forkfile", message))?;
    let features = WorldFeatures::load_resolved(project, &checked.document).map_err(|message| {
        Failure::new(
            "feature",
            format!("{message}\nnext: {}", WorldFeatures::REMEDY),
        )
    })?;
    let plan = slipfork_world::world_plan_with(&checked.document, project, &features).map_err(
        |error| {
            Failure::new(
                "forkfile-plan",
                format!("{error}\nnext: fix the Forkfile, then run `slipfork doctor`"),
            )
        },
    )?;
    Ok((*checked.document, features, plan))
}
/// Writes the lease beside its world with tmp + rename; a missing world fails closed.
pub(crate) fn write(store_root: &Path, world: &WorldName, lease: &Lease) -> Result<(), Failure> {
    let world_dir = StoreLayout::at(store_root.to_path_buf()).world(world);
    if !world_dir.is_dir() {
        return Err(Failure::new(
            "world-state",
            format!(
                "world data `{}` is missing\nnext: run `slipfork down`, then `slipfork up`",
                world_dir.display()
            ),
        ));
    }
    lease
        .write_atomic(&path(store_root, world))
        .map_err(|error| {
            Failure::new(
                "lease-write",
                format!("cannot write the world lease: {error}\nnext: retry `slipfork up`"),
            )
        })
}

/// Reads a world's lease; a missing or malformed file is simply "no current head".
pub(crate) fn read(store_root: &Path, world: &WorldName) -> Option<Lease> {
    Lease::read(&path(store_root, world)).ok()
}

/// Removes a lease a failed boot, rollback, or detached world must never leave behind.
pub(crate) fn remove(store_root: &Path, world: &WorldName) {
    let _ = fs::remove_file(path(store_root, world));
}

/// Sweeps unreachable snapshot nodes after a successful plan (24h grace).
///
/// The entry image/seed keys and their record closure are pinned; the synthetic world key is
/// never pinned. A gc error is returned so the caller can trace it instead of hiding it.
pub(crate) fn collect_garbage(
    host: &HostEnv,
    project: &Path,
    lease: Option<&Lease>,
) -> Result<(), String> {
    let root = host.store_root_for(project);
    let layout = StoreLayout::at(root.clone());
    if !layout.snapshots_root().is_dir() {
        return Ok(());
    }
    let engine = BtrfsEngine::new(StoreLayout::at(root));
    let store = SnapshotStore::new(&layout, &engine);
    let pins: Vec<Pin> = lease
        .map(|lease| {
            lease
                .gc_mark()
                .into_iter()
                .map(|key| Pin::new(key, BTreeSet::from([key])))
                .collect()
        })
        .unwrap_or_default();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        });
    store
        .gc(now_ms, GC_GRACE_MS, &pins)
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// `<fork>--<world>` leases its parent world as `origin`; every other world is its own origin.
impl crate::daemon::lifecycle::core::Core {
    /// Deletes a lease whose world failed to boot, was detached, or was dropped.
    ///
    /// The store is the world's recorded one, never a fresh mount-derived store: an adopted
    /// checkout keeps its lease (and the world data it pins) in the original store.
    pub(crate) fn remove_lease(&self, project: &Path, world: &str) {
        if let Ok(world) = WorldName::parse(world) {
            remove(&self.store_root(project), &world);
        }
    }
}

#[cfg(test)]
mod tests;
