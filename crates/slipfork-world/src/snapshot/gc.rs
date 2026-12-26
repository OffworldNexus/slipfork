//! Mark-and-sweep over one snapshots root (`specs/03-under-the-hood.md` §6.3).
//!
//! A sweep is two steps: [`SnapshotStore::plan_gc`] reads the store and decides, without touching
//! it; [`SnapshotStore::sweep`] holds the exclusive lock, plans, and destroys exactly that plan.
//! The reconcile sweep marks every lease at a 24h grace; `slipfork gc` marks only running worlds
//! at zero grace (see [`LeaseScope`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use super::key::{NodeKey, NodeKind};
use super::lease::{LEASE_FILE, Lease};
use super::store::{LOCK_FILE, NodeRecord, Pin, SnapshotStore};
use super::{SnapshotError, SnapshotResult};

/// Unmarked nodes stay warm for 24h before gc sweeps them.
pub const GC_GRACE_MS: u64 = 24 * 60 * 60 * 1000;

/// The one reason a sweep gives when a reconcile holds the snapshots lock.
pub const LOCKED_REASON: &str = "a reconcile holds the snapshots lock";

/// The one reason the node sweep gives while a boot is in flight: its sealed images are unleased
/// until its lease is written at `ready`.
pub const BOOT_IN_FLIGHT_REASON: &str = "a boot is in flight";

/// Which worlds' leases protect the nodes they lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseScope {
    /// Every lease: the reconcile sweep, which keeps a stopped world's nodes for the grace window.
    AllWorlds,
    /// Only the named worlds: `slipfork gc` keeps the nodes of running worlds and nothing else.
    Worlds(BTreeSet<String>),
}

impl LeaseScope {
    fn marks(&self, world: &str) -> bool {
        match self {
            Self::AllWorlds => true,
            Self::Worlds(names) => names.contains(world),
        }
    }
}

/// One node a sweep destroys, with the kind its record names when the record survived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunedNode {
    /// The node key.
    pub key: NodeKey,
    /// The node kind, when its `<key>.json` record was readable.
    pub kind: Option<NodeKind>,
}

/// What one sweep pruned and kept.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GcReport {
    /// Swept node keys.
    pub pruned: Vec<NodeKey>,
    /// The swept nodes with their kinds, in the same order as `pruned`.
    pub nodes: Vec<PrunedNode>,
    /// Nodes kept (marked or still inside the grace window).
    pub kept: usize,
}

/// Either a completed sweep or a fail-closed skip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GcOutcome {
    /// The sweep ran.
    Swept(GcReport),
    /// Nothing was swept.
    Skipped {
        /// One-line reason (a running reconcile, or an unreadable lease).
        reason: String,
    },
}

impl GcOutcome {
    /// How many nodes were swept.
    #[must_use]
    pub fn pruned(&self) -> usize {
        match self {
            Self::Swept(report) => report.pruned.len(),
            Self::Skipped { .. } => 0,
        }
    }
}

/// A planned sweep: what it would destroy and keep, and the paths it would destroy them at.
///
/// Building one mutates nothing. [`SnapshotStore::sweep`] applies it under the lock.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GcPlan {
    /// The nodes the sweep destroys, in key order.
    pub nodes: Vec<PrunedNode>,
    /// Nodes kept: marked, or inside the grace window.
    pub kept: usize,
    dirs: BTreeMap<NodeKey, PathBuf>,
    record_files: BTreeMap<NodeKey, PathBuf>,
    slots: Vec<PathBuf>,
}

/// A planning outcome: a plan, or a fail-closed skip that names its reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GcPlanOutcome {
    /// The store was read and the sweep decided.
    Planned(GcPlan),
    /// The store cannot be swept now (an unreadable lease).
    Skipped {
        /// One-line reason.
        reason: String,
    },
}

/// The pure sweep decision: what the marked leases protect, and what every other node loses.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SweepDecision {
    /// Keys to destroy, in key order.
    pub prune: Vec<NodeKey>,
    /// Keys kept, marked or fresh.
    pub kept: usize,
}

/// The pure mark set: lease image/seed keys, heads, pins, plus every parent closure through records.
#[must_use]
pub fn gc_mark_set(
    leases: &[Lease],
    pins: &[Pin],
    records: &BTreeMap<NodeKey, NodeRecord>,
) -> BTreeSet<NodeKey> {
    let mut queue: Vec<NodeKey> = Vec::new();
    for lease in leases {
        queue.extend(lease.gc_mark());
        queue.push(lease.head);
    }
    for pin in pins {
        queue.extend(pin.keys().iter().copied());
        queue.push(pin.head());
    }
    let mut marked = BTreeSet::new();
    while let Some(key) = queue.pop() {
        if !marked.insert(key) {
            continue;
        }
        if let Some(record) = records.get(&key) {
            queue.extend(record.parents.iter().copied());
        }
    }
    marked
}

/// Decides one sweep without I/O: `keys` is every node on disk, `leases` every readable lease.
///
/// Only the leases `scope` marks protect their nodes, and pins always do. A node is kept when it
/// is marked or its record was used within `grace_ms`; every other node is pruned. A stopped
/// world has no lease (`down` unlinks it), so no decision here names one as cold.
#[must_use]
pub fn plan_sweep(
    leases: &[(String, Lease)],
    scope: &LeaseScope,
    pins: &[Pin],
    records: &BTreeMap<NodeKey, NodeRecord>,
    keys: &BTreeSet<NodeKey>,
    now_ms: u64,
    grace_ms: u64,
) -> SweepDecision {
    let marking: Vec<Lease> = leases
        .iter()
        .filter(|(world, _)| scope.marks(world))
        .map(|(_, lease)| lease.clone())
        .collect();
    let marked = gc_mark_set(&marking, pins, records);
    let mut prune = Vec::new();
    let mut kept = 0usize;
    for key in keys {
        if marked.contains(key) {
            kept += 1;
            continue;
        }
        let fresh = records
            .get(key)
            .is_some_and(|record| now_ms.saturating_sub(record.last_used_ms) <= grace_ms);
        if fresh {
            kept += 1;
            continue;
        }
        prune.push(*key);
    }
    SweepDecision { prune, kept }
}

impl SnapshotStore<'_> {
    /// Sweeps unmarked nodes older than `grace_ms`; never touches `worlds/`, `pods/`, or `logs/`.
    pub fn gc(&self, now_ms: u64, grace_ms: u64, pins: &[Pin]) -> SnapshotResult<GcOutcome> {
        self.sweep(now_ms, grace_ms, pins, &LeaseScope::AllWorlds)
    }

    /// Plans and applies one sweep under the exclusive lock; a held lock skips with one reason.
    pub fn sweep(
        &self,
        now_ms: u64,
        grace_ms: u64,
        pins: &[Pin],
        scope: &LeaseScope,
    ) -> SnapshotResult<GcOutcome> {
        let Some(_lock) = self.try_lock_exclusive()? else {
            return Ok(GcOutcome::Skipped {
                reason: LOCKED_REASON.to_owned(),
            });
        };
        match self.plan_gc(now_ms, grace_ms, pins, scope)? {
            GcPlanOutcome::Planned(plan) => Ok(GcOutcome::Swept(self.apply(&plan)?)),
            GcPlanOutcome::Skipped { reason } => Ok(GcOutcome::Skipped { reason }),
        }
    }

    /// Reads the store and plans one sweep. Nothing is locked, written, or destroyed.
    pub fn plan_gc(
        &self,
        now_ms: u64,
        grace_ms: u64,
        pins: &[Pin],
        scope: &LeaseScope,
    ) -> SnapshotResult<GcPlanOutcome> {
        let leases = match self.read_leases() {
            Ok(leases) => leases,
            Err(reason) => return Ok(GcPlanOutcome::Skipped { reason }),
        };
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
                return Ok(GcPlanOutcome::Planned(GcPlan::default()));
            }
            Err(source) => return Err(SnapshotError::io("read", &self.root, source)),
        };
        let mut dirs: BTreeMap<NodeKey, PathBuf> = BTreeMap::new();
        let mut record_files: BTreeMap<NodeKey, PathBuf> = BTreeMap::new();
        let mut slots = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|source| SnapshotError::io("read", &self.root, source))?;
            let path = entry.path();
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name == LOCK_FILE {
                continue;
            }
            if name.starts_with(".tmp-") {
                slots.push(path);
                continue;
            }
            if let Some(stem) = name.strip_suffix(".json") {
                if let Ok(key) = stem.parse::<NodeKey>() {
                    record_files.insert(key, path);
                }
                continue;
            }
            if let Ok(key) = name.parse::<NodeKey>() {
                dirs.insert(key, path);
            }
        }
        let mut records = BTreeMap::new();
        for (key, path) in &record_files {
            if let Ok(bytes) = fs::read(path)
                && let Ok(record) = serde_json::from_slice::<NodeRecord>(&bytes)
            {
                records.insert(*key, record);
            }
        }
        let keys: BTreeSet<NodeKey> = dirs.keys().chain(record_files.keys()).copied().collect();
        let decision = plan_sweep(&leases, scope, pins, &records, &keys, now_ms, grace_ms);
        let nodes = decision
            .prune
            .iter()
            .map(|key| PrunedNode {
                key: *key,
                kind: records.get(key).map(|record| record.kind),
            })
            .collect();
        Ok(GcPlanOutcome::Planned(GcPlan {
            nodes,
            kept: decision.kept,
            dirs,
            record_files,
            slots,
        }))
    }

    /// Whether a reconcile holds the snapshots lock right now. Never creates the lock file.
    pub fn lock_held(&self) -> SnapshotResult<bool> {
        if !self.root.join(LOCK_FILE).exists() {
            return Ok(false);
        }
        Ok(self.try_lock_exclusive()?.is_none())
    }

    /// Destroys exactly the nodes and slots of `plan`; the caller holds the exclusive lock.
    fn apply(&self, plan: &GcPlan) -> SnapshotResult<GcReport> {
        for node in &plan.nodes {
            if let Some(path) = plan.dirs.get(&node.key) {
                self.destroy_path(path)?;
            }
            if let Some(path) = plan.record_files.get(&node.key) {
                fs::remove_file(path)
                    .map_err(|source| SnapshotError::io("remove", path, source))?;
            }
        }
        for slot in &plan.slots {
            self.destroy_path(slot)?;
        }
        Ok(GcReport {
            pruned: plan.nodes.iter().map(|node| node.key).collect(),
            nodes: plan.nodes.clone(),
            kept: plan.kept,
        })
    }

    fn read_leases(&self) -> Result<Vec<(String, Lease)>, String> {
        let worlds = self.layout.worlds_root();
        if !worlds.is_dir() {
            return Ok(Vec::new());
        }
        let entries = fs::read_dir(&worlds)
            .map_err(|source| format!("could not read `{}`: {source}", worlds.display()))?;
        let mut leases = Vec::new();
        for entry in entries {
            let entry = entry
                .map_err(|source| format!("could not read `{}`: {source}", worlds.display()))?;
            if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                continue;
            }
            let path = entry.path().join(LEASE_FILE);
            if !path.exists() {
                continue;
            }
            let lease = Lease::read(&path).map_err(|error| error.to_string())?;
            if !lease.is_consistent() {
                return Err(format!(
                    "lease `{}` head does not match its entries",
                    path.display()
                ));
            }
            leases.push((entry.file_name().to_string_lossy().into_owned(), lease));
        }
        Ok(leases)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{NodeKind, Parallelism};
    use super::*;

    fn key(byte: u8) -> NodeKey {
        NodeKey::from_digest([byte; 32])
    }

    fn record(parents: Vec<NodeKey>) -> NodeRecord {
        NodeRecord {
            v: 1,
            kind: NodeKind::Step,
            parents,
            canon: "RUN x".to_owned(),
            line: 1,
            created_ms: 0,
            last_used_ms: 0,
            facts: serde_json::Value::Null,
        }
    }

    fn lease(world: &str, head: NodeKey) -> Lease {
        Lease {
            v: 1,
            world: world.to_owned(),
            origin: world.to_owned(),
            world_epoch: "k".to_owned(),
            spec: "spec".to_owned(),
            head,
            seeds: Vec::new(),
            services: BTreeMap::new(),
            effects: BTreeMap::new(),
        }
    }

    #[test]
    fn mark_set_follows_leases_pins_and_records() {
        let image = key(9);
        let seed = key(8);
        let service = key(7);
        let parent = key(6);
        let step = key(5);
        let unmarked = key(4);
        let lease = Lease {
            v: 1,
            world: "demo".to_owned(),
            origin: "demo".to_owned(),
            world_epoch: "k".to_owned(),
            spec: "spec".to_owned(),
            head: key(3),
            seeds: vec![seed],
            services: BTreeMap::from([(
                "api".to_owned(),
                super::super::LeaseEntry {
                    key: service,
                    image,
                },
            )]),
            effects: BTreeMap::new(),
        };
        let mut records = BTreeMap::new();
        records.insert(step, record(vec![parent]));
        records.insert(parent, record(vec![]));
        let marked = gc_mark_set(
            &[lease],
            &[Pin::new(step, BTreeSet::from([step]))],
            &records,
        );
        for expected in [image, seed, step, parent] {
            assert!(marked.contains(&expected), "{expected} must be marked");
        }
        assert!(
            !marked.contains(&service),
            "gc marks entry images, not the service key itself"
        );
        assert!(!marked.contains(&unmarked));
        assert_eq!(Parallelism::new(0).get(), 1);
    }

    #[test]
    fn running_scope_prunes_a_stopped_worlds_nodes_and_keeps_a_running_one() {
        let running_head = key(1);
        let stopped_head = key(2);
        let fresh = key(3);
        let orphan = key(4);
        let leases = vec![
            ("live".to_owned(), lease("live", running_head)),
            ("stopped".to_owned(), lease("stopped", stopped_head)),
        ];
        let keys = BTreeSet::from([running_head, stopped_head, fresh, orphan]);
        let mut records = BTreeMap::new();
        records.insert(running_head, record(vec![]));
        records.insert(stopped_head, record(vec![]));
        let mut recent = record(vec![]);
        recent.last_used_ms = 10_000;
        records.insert(fresh, recent);
        let running = LeaseScope::Worlds(BTreeSet::from(["live".to_owned()]));
        let decision = plan_sweep(&leases, &running, &[], &records, &keys, 10_000, 0);
        assert_eq!(decision.prune, vec![stopped_head, orphan], "{decision:?}");
        assert_eq!(decision.kept, 2, "the running head and the fresh node stay");

        let everything = plan_sweep(
            &leases,
            &LeaseScope::AllWorlds,
            &[],
            &records,
            &keys,
            10_000,
            0,
        );
        assert_eq!(
            everything.prune,
            vec![orphan],
            "a reconcile keeps leased nodes"
        );
        assert_eq!(
            everything.kept, 3,
            "the stopped head is pruned, the rest kept"
        );
    }
}
