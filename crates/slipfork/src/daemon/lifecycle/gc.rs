//! `slipfork gc [--dry-run]`: `drop` in bulk over every gone-checkout world, then a zero-grace
//! sweep of the image nodes no running world uses (`specs/03-under-the-hood.md` §6.3).
//!
//! This module only chooses. The refusal decision is [`Refusal`] and the deletions are
//! `destroy_family`, `destroy_fork`, and `forget_row` in the retire module, so `gc` and `drop`
//! share one owner of every refusal and every deletion. A dry run takes the same decisions and
//! mutates nothing.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Instant;

use serde_json::{Value, json};
use slipfork_vcs::Dirty;
use slipfork_world::snapshot::{
    BOOT_IN_FLIGHT_REASON, GcOutcome, GcPlanOutcome, LOCKED_REASON, LeaseScope, PrunedNode,
    SnapshotStore,
};
use slipfork_world::{
    BtrfsEngine, Dirtiness, ForkName, LedgerRows, StoreLayout, WorldName, WorldRow, WorldState,
};

use super::core::{Core, ledger_failure};
use super::plan;
use super::retire::{Family, ForkDoomed, Refusal, StoreKind, active_fork, probe_store};
use crate::daemon::Failure;
use crate::daemon::rpc::{key_of, scan_supervisors};
use crate::world::elapsed_ms;

/// What `gc` does to one world: its whole family, one fork, or only the row of a forked store
/// that is gone.
enum Action {
    /// A gone root with its forks: destroyed by the family path.
    Family(Family),
    /// One fork whose root is still alive: destroyed by the fork path.
    Fork(ForkDoomed),
    /// A fork whose store is wholly absent: nothing to destroy, only its ledger row.
    Forget(i64),
}

/// One world `gc` deletes (or, on a dry run, would delete).
struct Doomed {
    world: String,
    kind: &'static str,
    checkout: PathBuf,
    forks: usize,
    action: Action,
}

/// One world `gc` keeps: its `kept` reason, and a store refusal's cause and `next:` remedy.
struct Kept {
    world: String,
    reason: &'static str,
    store: Option<(String, String)>,
}

impl Kept {
    fn plain(world: String, reason: &'static str) -> Self {
        Self {
            world,
            reason,
            store: None,
        }
    }

    fn refused(world: String, refusal: &Refusal) -> Self {
        let store = match refusal {
            Refusal::StoreUnusable(failure) => {
                let (cause, next) = crate::ui::report::split_remedy(&failure.message);
                next.map(|next| (cause, next))
            }
            _ => None,
        };
        Self {
            world,
            reason: refusal.reason(),
            store,
        }
    }

    fn to_json(&self) -> Value {
        let mut entry = json!({ "world": self.world, "reason": self.reason });
        if let Some((detail, next)) = &self.store {
            entry["detail"] = json!(detail);
            entry["next"] = json!(next);
        }
        entry
    }
}

/// The worlds decision: what goes, and what stays with the reason it stays.
struct Decision {
    doomed: Vec<Doomed>,
    kept: Vec<Kept>,
}

/// The worlds phase after it ran (or, on a dry run, was only decided).
struct WorldPhase {
    /// The `worlds` array of the reply: every world deleted, or that would be.
    worlds: Vec<Value>,
    /// The names of those worlds, for the `cold` filter.
    deleted: BTreeSet<String>,
    /// Every kept world with its `kept` reason.
    kept: Vec<Kept>,
}

/// The node phase: the nodes cleared (or that would be), and why a store was skipped, if one was.
struct NodeSweep {
    nodes: Vec<PrunedNode>,
    skipped_reason: Option<String>,
}

impl Core {
    /// Runs `gc`: a real run adopts survivors first; a dry run changes nothing and counts any
    /// supervisor it finds as running.
    pub(crate) fn gc(
        &mut self,
        dry_run: bool,
        emit: &mut dyn FnMut(Value),
    ) -> Result<Value, Failure> {
        let started = Instant::now();
        let supervisors = scan_supervisors(&self.host.runtime_dir);
        if !dry_run {
            self.adopt_survivors(&supervisors)?;
        }
        let phases = plan::gc_phases();
        plan::emit(&phases.rows, phases.rows.len(), emit);

        let rows = self.ledger.list().map_err(ledger_failure)?;
        let serving: BTreeSet<i64> = rows
            .worlds
            .iter()
            .filter(|row| {
                self.running(row)
                    || (dry_run && supervisors.contains_key(&key_of(&row.checkout_path)))
            })
            .map(|row| row.id)
            .collect();

        emit(
            phases
                .worlds
                .started("collecting gone checkouts".to_owned()),
        );
        let worlds_started = Instant::now();
        let worlds = self.collect_worlds(&rows, &serving, dry_run)?;
        let mut kept = worlds.kept;
        // Every running world is listed under `kept`, even one whose checkout is still present.
        kept.extend(
            rows.worlds
                .iter()
                .filter(|row| row.checkout_path.is_dir() && serving.contains(&row.id))
                .map(|row| Kept::plain(label_of(&rows, row), running_reason(row))),
        );
        emit(phases.worlds.finished(
            "collected".to_owned(),
            &format!("{} deleted", worlds.deleted.len()),
            elapsed_ms(worlds_started),
        ));

        emit(phases.nodes.started("sweeping image nodes".to_owned()));
        let nodes_started = Instant::now();
        let sweep = self.sweep_nodes(&rows, &serving, dry_run)?;
        // `cold`: every stopped world that keeps its checkout, listed only when the sweep cleared a
        // node. `down` unlinks a stopped world's lease, so no node can be tied to one; any of them
        // may have lost what its next `up` needs.
        let cold: Vec<Value> = if sweep.nodes.is_empty() {
            Vec::new()
        } else {
            rows.worlds
                .iter()
                .filter(|row| !serving.contains(&row.id) && row.checkout_path.is_dir())
                .map(|row| {
                    json!({
                        "world": label_of(&rows, row),
                        "kind": kind_of(&rows, row),
                        "checkout": row.checkout_path.display().to_string(),
                    })
                })
                .collect()
        };
        let nodes_json: Vec<Value> = sweep
            .nodes
            .iter()
            .map(|node| {
                json!({
                    "key": node.key.to_string(),
                    "kind": node.kind.map_or("unknown", |kind| kind.as_str()),
                })
            })
            .collect();
        emit(phases.nodes.finished(
            "collected".to_owned(),
            &format!("{} cleared", sweep.nodes.len()),
            elapsed_ms(nodes_started),
        ));

        let kept_json: Vec<Value> = kept.iter().map(Kept::to_json).collect();
        Ok(json!({
            "dry_run": dry_run,
            "worlds": worlds.worlds,
            "nodes": nodes_json,
            "cold": cold,
            "kept": kept_json,
            "nodes_skipped": sweep.skipped_reason.is_some(),
            "nodes_skipped_reason": sweep.skipped_reason,
            "elapsed_ms": elapsed_ms(started),
        }))
    }

    /// The worlds phase: decides every gone-checkout world, then deletes the ones it may (a dry
    /// run only decides). A real run stops at the first failure, names the world, and keeps every
    /// row it did not destroy; the retry is `slipfork gc` again.
    fn collect_worlds(
        &mut self,
        rows: &LedgerRows,
        serving: &BTreeSet<i64>,
        dry_run: bool,
    ) -> Result<WorldPhase, Failure> {
        let decision = self.decide_worlds(rows, serving)?;
        let (worlds, deleted) = self.delete_worlds(decision.doomed, dry_run)?;
        Ok(WorldPhase {
            worlds,
            deleted,
            kept: decision.kept,
        })
    }

    /// Decides which gone-checkout worlds go and which stay, with the reason each stays. Every
    /// refusal comes from the retire module's [`Refusal`] and [`active_fork`]; nothing is deleted.
    fn decide_worlds(
        &self,
        rows: &LedgerRows,
        serving: &BTreeSet<i64>,
    ) -> Result<Decision, Failure> {
        let is_serving = |row: &WorldRow| serving.contains(&row.id);
        let fork_ids: BTreeSet<i64> = rows.forks.iter().map(|fork| fork.world_id).collect();
        let gone = |row: &WorldRow| !row.checkout_path.is_dir();
        let gone_roots: BTreeSet<i64> = rows
            .worlds
            .iter()
            .filter(|row| !fork_ids.contains(&row.id) && gone(row))
            .map(|row| row.id)
            .collect();
        let mut doomed = Vec::new();
        let mut kept = Vec::new();

        for root in rows
            .worlds
            .iter()
            .filter(|row| gone_roots.contains(&row.id))
        {
            let family_forks: Vec<i64> = rows
                .forks
                .iter()
                .filter(|fork| fork.root_id == root.id)
                .map(|fork| fork.world_id)
                .collect();
            // An active fork names the refusal first: it is what keeps the whole family.
            if let Some(refusal) = active_fork(root, rows, is_serving) {
                kept.push(Kept::refused(root.world_name.clone(), &refusal));
                continue;
            }
            if is_serving(root) {
                kept.push(Kept::plain(root.world_name.clone(), running_reason(root)));
                continue;
            }
            match self.probe_family(root.clone(), "slipfork gc") {
                Ok(family) => doomed.push(Doomed {
                    world: root.world_name.clone(),
                    kind: "root",
                    checkout: root.checkout_path.clone(),
                    forks: family_forks.len(),
                    action: Action::Family(family),
                }),
                // A ledger that cannot be read decides nothing, so the whole verb fails.
                Err(Refusal::Ledger(failure)) => return Err(failure),
                Err(refusal) => {
                    // `gc` reports a family fork whose checkout strayed outside its root as
                    // `fork-outside-root`; the family refusal's own wording stays `drop`'s.
                    let mut entry = Kept::refused(root.world_name.clone(), &refusal);
                    if let Refusal::ForkCheckout { checkout, .. } = &refusal
                        && !fork_under(checkout, &root.checkout_path)
                    {
                        entry.reason = "fork-outside-root";
                    }
                    kept.push(entry);
                }
            }
        }

        // A fork goes when its checkout is gone, or when a crashed `drop` left it `deleting` (its
        // checkout is then still here, and only a clean one is discarded).
        for fork in rows.worlds.iter().filter(|row| {
            fork_ids.contains(&row.id) && (gone(row) || row.state == WorldState::Deleting)
        }) {
            let Some(edge) = rows.forks.iter().find(|edge| edge.world_id == fork.id) else {
                continue;
            };
            if gone_roots.contains(&edge.root_id) {
                continue;
            }
            if is_serving(fork) {
                kept.push(Kept::plain(edge.name.clone(), running_reason(fork)));
                continue;
            }
            if !gone(fork) && !matches!(self.vcs.dirtiness(&fork.checkout_path), Ok(Dirty::Clean)) {
                let refusal = Refusal::Dirty {
                    fork: edge.name.clone(),
                };
                kept.push(Kept::refused(edge.name.clone(), &refusal));
                continue;
            }
            // A crashed `drop` resumed here never reached its own commit guard: the same guard runs.
            if !gone(fork) {
                let Some(parent) = rows.worlds.iter().find(|row| row.id == edge.root_id) else {
                    let refusal = Refusal::CommitsUnverified {
                        fork: edge.name.clone(),
                        error: slipfork_vcs::VcsError::Command {
                            action: "root lookup",
                            reason: "the fork's root row is missing".to_owned(),
                        },
                    };
                    kept.push(Kept::refused(edge.name.clone(), &refusal));
                    continue;
                };
                let refusal = match self.vcs.fork_only_commits(
                    &fork.checkout_path,
                    &parent.checkout_path,
                    &edge.name,
                ) {
                    Ok(only) if only.is_empty() => None,
                    Ok(only) => Some(Refusal::OnlyCommits {
                        fork: edge.name.clone(),
                        only,
                    }),
                    Err(error) => Some(Refusal::CommitsUnverified {
                        fork: edge.name.clone(),
                        error,
                    }),
                };
                if let Some(refusal) = refusal {
                    kept.push(Kept::refused(edge.name.clone(), &refusal));
                    continue;
                }
            }
            let store = match probe_store(&fork.store_root, &fork.world_name, "slipfork gc") {
                Ok(store) => store,
                Err(failure) => {
                    kept.push(Kept::refused(
                        edge.name.clone(),
                        &Refusal::StoreUnusable(failure),
                    ));
                    continue;
                }
            };
            if store == StoreKind::Absent {
                doomed.push(Doomed {
                    world: edge.name.clone(),
                    kind: "fork",
                    checkout: fork.checkout_path.clone(),
                    forks: 0,
                    action: Action::Forget(fork.id),
                });
                continue;
            }
            let Some(root) = rows.worlds.iter().find(|row| row.id == edge.root_id) else {
                continue;
            };
            let root_world = WorldName::parse(&root.world_name).map_err(|error| {
                Failure::new(
                    "invalid-world",
                    error.to_string().lines().next().unwrap_or_default(),
                )
            })?;
            let fork_name = ForkName::parse(&edge.name).map_err(|error| {
                Failure::new(
                    "invalid-fork",
                    error.to_string().lines().next().unwrap_or_default(),
                )
            })?;
            doomed.push(Doomed {
                world: edge.name.clone(),
                kind: "fork",
                checkout: fork.checkout_path.clone(),
                forks: 0,
                action: Action::Fork(ForkDoomed {
                    root_checkout: root.checkout_path.clone(),
                    root_world,
                    fork: fork_name,
                    layout: StoreLayout::at(fork.store_root.clone()),
                    row_id: Some(fork.id),
                    dirtiness: Dirtiness::Clean,
                    force: false,
                }),
            });
        }
        Ok(Decision { doomed, kept })
    }

    /// Deletes the decided worlds in order, unless `dry_run`. Returns the reply's `worlds` array
    /// and the names of every world it (would have) deleted.
    fn delete_worlds(
        &mut self,
        doomed: Vec<Doomed>,
        dry_run: bool,
    ) -> Result<(Vec<Value>, BTreeSet<String>), Failure> {
        let mut worlds = Vec::new();
        let mut deleted = BTreeSet::new();
        for item in doomed {
            if !dry_run {
                let outcome = match item.action {
                    Action::Family(family) => self.destroy_family(&family),
                    Action::Fork(fork) => self.destroy_fork(fork),
                    Action::Forget(id) => self.forget_row(id),
                };
                if let Err(failure) = outcome {
                    return Err(Failure::new(
                        failure.code,
                        format!(
                            "cannot delete `{}`: {}\nnext: run `slipfork gc` to retry",
                            item.world,
                            failure.message.lines().next().unwrap_or_default()
                        ),
                    ));
                }
            }
            worlds.push(json!({
                "world": item.world,
                "kind": item.kind,
                "checkout": item.checkout.display().to_string(),
                "forks": item.forks,
            }));
            deleted.insert(item.world);
        }
        Ok((worlds, deleted))
    }

    /// The node phase: a zero-grace sweep of every store, marking only the running worlds of each.
    /// A store that cannot be swept is skipped and its reason kept; the other stores still sweep.
    fn sweep_nodes(
        &self,
        rows: &LedgerRows,
        serving: &BTreeSet<i64>,
        dry_run: bool,
    ) -> Result<NodeSweep, Failure> {
        // A boot seals its images before it writes the lease that names them, so until `ready` a
        // sealed node is unleased: no store may be swept while any boot is in flight.
        if self.boot_in_flight() {
            return Ok(NodeSweep {
                nodes: Vec::new(),
                skipped_reason: Some(BOOT_IN_FLIGHT_REASON.to_owned()),
            });
        }
        let now = u64::try_from(crate::daemon::now_ms()).unwrap_or(0);
        let stores: BTreeSet<PathBuf> = rows
            .worlds
            .iter()
            .map(|row| row.store_root.clone())
            .collect();
        let mut sweep = NodeSweep {
            nodes: Vec::new(),
            skipped_reason: None,
        };
        for store in &stores {
            let layout = StoreLayout::at(store.clone());
            if !layout.snapshots_root().is_dir() {
                continue;
            }
            let engine = BtrfsEngine::new(StoreLayout::at(store.clone()));
            let snapshots = SnapshotStore::new(&layout, &engine);
            let running: BTreeSet<String> = rows
                .worlds
                .iter()
                .filter(|row| &row.store_root == store && serving.contains(&row.id))
                .map(|row| row.world_name.clone())
                .collect();
            let scope = LeaseScope::Worlds(running);
            let outcome: Result<Vec<PrunedNode>, String> = if dry_run {
                if snapshots.lock_held().map_err(sweep_failure)? {
                    Err(LOCKED_REASON.to_owned())
                } else {
                    match snapshots
                        .plan_gc(now, 0, &[], &scope)
                        .map_err(sweep_failure)?
                    {
                        GcPlanOutcome::Planned(plan) => Ok(plan.nodes),
                        GcPlanOutcome::Skipped { reason } => Err(reason),
                    }
                }
            } else {
                match snapshots
                    .sweep(now, 0, &[], &scope)
                    .map_err(sweep_failure)?
                {
                    GcOutcome::Swept(report) => Ok(report.nodes),
                    GcOutcome::Skipped { reason } => Err(reason),
                }
            };
            match outcome {
                Ok(swept) => sweep.nodes.extend(swept),
                Err(reason) => {
                    sweep.skipped_reason.get_or_insert(reason);
                }
            }
        }
        Ok(sweep)
    }
}

/// The `kept` reason for a world that is serving: the one [`Refusal::Running`] reason.
fn running_reason(row: &WorldRow) -> &'static str {
    Refusal::Running {
        world: row.world_name.clone(),
    }
    .reason()
}

/// The name a user types for a row: a fork's edge name, a root's world name.
fn label_of(rows: &LedgerRows, row: &WorldRow) -> String {
    rows.forks
        .iter()
        .find(|edge| edge.world_id == row.id)
        .map_or_else(|| row.world_name.clone(), |edge| edge.name.clone())
}

/// `fork` for a row with a `forks` edge, `root` otherwise.
fn kind_of(rows: &LedgerRows, row: &WorldRow) -> &'static str {
    if rows.forks.iter().any(|edge| edge.world_id == row.id) {
        "fork"
    } else {
        "root"
    }
}

/// The failure a snapshot store error becomes: its one cause line and the retry.
fn sweep_failure(error: slipfork_world::snapshot::SnapshotError) -> Failure {
    Failure::new(
        "snapshot-gc",
        format!(
            "{}\nnext: run `slipfork gc` to retry",
            error.to_string().lines().next().unwrap_or_default()
        ),
    )
}

/// Whether `checkout` is a fork checkout whose family root is `root`.
fn fork_under(checkout: &std::path::Path, root: &std::path::Path) -> bool {
    slipfork_world::fork_checkout(checkout).is_some_and(|(owner, _)| owner == root)
}
