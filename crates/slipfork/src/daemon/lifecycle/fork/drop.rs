//! `drop`: stop a live fork, then delete both of its CoW snapshots and its single ledger row.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slipfork_vcs::Dirty;
use slipfork_world::{
    BtrfsEngine, Dirtiness, ForkName, LedgerError, Resolved, RuntimePods, StoreLayout, WorldEngine,
    WorldName, is_subvolume_path,
};

use super::super::core::Core;
use super::super::plan;
use super::super::retire::{ForkDoomed, Refusal};
use super::failure::first_line;
use super::snapshot::PreparedFork;
use super::{param_name, project_param};
use crate::daemon::Failure;
use crate::daemon::rpc::key_of;
use crate::world::elapsed_ms;

/// The family root a checkout belongs to: a fork's `<root>/.forks/<name>` maps to `<root>`, and any
/// other path is its own root.
fn family_root_path(checkout: &Path) -> PathBuf {
    slipfork_world::fork_checkout(checkout).map_or_else(|| checkout.to_path_buf(), |(root, _)| root)
}

impl Core {
    /// Refuses the commits only `fork` holds, unless the caller passed `-f`. A failed check is a
    /// refusal too: the commits cannot be proven kept.
    fn refuse_fork_only(
        &self,
        fork: &ForkName,
        checkout: &Path,
        root_checkout: &Path,
    ) -> Result<(), Failure> {
        match self
            .vcs
            .fork_only_commits(checkout, root_checkout, fork.as_str())
        {
            Ok(only) if only.is_empty() => Ok(()),
            Ok(only) => Err(Refusal::OnlyCommits {
                fork: fork.as_str().to_owned(),
                only,
            }
            .failure()),
            Err(error) => Err(Refusal::CommitsUnverified {
                fork: fork.as_str().to_owned(),
                error,
            }
            .failure()),
        }
    }

    /// Whether the fork's family root row exists while its checkout is gone: then no project
    /// owns the fork any more, and the ledger row is the only way to name it.
    fn owner_root_gone(&self, resolved: &Resolved) -> bool {
        resolved
            .fork
            .as_ref()
            .and_then(|fork| self.row_by_id(fork.root_id))
            .is_some_and(|root| !root.checkout_path.is_dir())
    }

    /// Deletes every trace of a fork that never published, so a retry is never blocked.
    ///
    /// The order is the invariant: `stop_world` shuts the supervisor's control plane down first
    /// (a `Booting` supervisor is waited on and its `-pgid` group killed, a `Live` one also drains
    /// its pods), then the registry entry is dropped and persisted, and only then is the tmpfs pod
    /// root purged and the Btrfs snapshots unlinked. Unlinking a still-running world's store
    /// would orphan a supervisor whose sockets and pod bundles live under the deleted tree.
    pub(in crate::daemon) fn discard_fork(&mut self, prepared: &PreparedFork) {
        let key = key_of(&prepared.project);
        // A boot that never registered answers `no-world`; the purge below still has to run.
        let _ = self.stop_world(&key, Duration::from_secs(10), &mut |_, _| {});
        self.remove_lease(&prepared.project, &prepared.world);
        self.worlds.remove(&key);
        self.ingress = None;
        // The ledger row exists only once `begin_fork` reserved it; an earlier failure has none.
        if let Some(row) = self.row_for_project(&prepared.project) {
            let outcome = if self.is_fork_row(row.id) {
                self.ledger.delete_world_row(row.id)
            } else {
                self.ledger.mark_stopped(row.id, crate::daemon::now_ms())
            };
            if let Err(error) = outcome {
                eprintln!(
                    "slipfork daemon: {}",
                    error.to_string().lines().next().unwrap_or_default()
                );
            }
        }
        let forked = StoreLayout::fork_world_name(&prepared.root_world, &prepared.fork_name);
        Self::report_retain(self.retain_runs(&prepared.parent, forked.as_str()));
        let _ = RuntimePods::purge(&self.host.runtime_dir, &forked);
        let engine = BtrfsEngine::new(StoreLayout::at(self.store_root(&prepared.parent)));
        let _ = engine.drop_fork(
            &prepared.parent,
            &prepared.root_world,
            &prepared.fork_name,
            Dirtiness::Clean,
            true,
        );
    }

    /// Resolves `fork` to one row for `drop`, or `None` for the artifact-only ghost path.
    ///
    /// The order is the safety rule:
    /// 1. the caller's own family, the scoped rule every verb shares;
    /// 2. the caller's ghost artifact `<root>/.forks/<name>` on disk, which no row names, so another
    ///    family's row can never shadow it;
    /// 3. every family by name: a unique root row drops through `drop_root` and its refusals; a fork
    ///    of another project fails closed while its owner root checkout exists, because only its own
    ///    project may drop it. Once that owner checkout is gone no project can, so the ledger row
    ///    resolves the fork and it drops by name.
    fn resolve_name(
        &self,
        project: &Path,
        root: &Path,
        fork: &ForkName,
    ) -> Result<Option<Resolved>, Failure> {
        let name = fork.as_str();
        // The scoped rule can hand back another family's fork for an unregistered project, so a
        // fork is accepted here only when its checkout sits under this project's family root.
        match self
            .ledger
            .resolve(&slipfork_world::ProjectScope::from_project(project), name)
        {
            Ok(Some(resolved))
                if resolved.fork.is_none()
                    || family_root_path(&resolved.world.checkout_path) == root =>
            {
                return Ok(Some(resolved));
            }
            Ok(_) | Err(LedgerError::UnknownTarget { .. }) => {}
            Err(error) => return Err(crate::daemon::lifecycle::core::ledger_failure(error)),
        }
        if StoreLayout::project_fork(root, fork).is_dir() {
            return Ok(None);
        }
        match self
            .ledger
            .resolve(&slipfork_world::ProjectScope::None, name)
        {
            Ok(Some(resolved)) if resolved.fork.is_none() => Ok(Some(resolved)),
            Ok(Some(resolved)) if self.owner_root_gone(&resolved) => {
                // The fork's checkout must sit under its gone root, which means it is no longer a
                // directory. A directory anywhere else is work `drop` never deletes.
                let checkout = &resolved.world.checkout_path;
                if checkout.is_dir() {
                    return Err(Refusal::ForkOutsideRoot {
                        fork: name.to_owned(),
                        checkout: checkout.clone(),
                    }
                    .failure());
                }
                Ok(Some(resolved))
            }
            Ok(Some(resolved)) => {
                let owner = family_root_path(&resolved.world.checkout_path);
                Err(Failure::new(
                    "fork-elsewhere",
                    format!(
                        "fork `{name}` belongs to `{}`, not this project\nnext: run `slipfork drop {name}` from that project's directory",
                        owner.display()
                    ),
                ))
            }
            Ok(None) | Err(LedgerError::UnknownTarget { .. }) => Ok(None),
            Err(error) => Err(crate::daemon::lifecycle::core::ledger_failure(error)),
        }
    }

    /// Stops the fork when live, then removes every fork artifact and its single ledger row.
    pub(in crate::daemon) fn drop_fork(
        &mut self,
        params: &Value,
        emit: &mut dyn FnMut(Value),
    ) -> Result<Value, Failure> {
        let started = Instant::now();
        let project = project_param(params)?;
        let name =
            param_name(params).ok_or_else(|| Failure::new("bad-params", "`name` is required"))?;
        let force = params
            .get("force")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let fork = ForkName::parse(name)
            .map_err(|error| Failure::new("invalid-fork", error.to_string()))?;
        // The family root owns both `<root>/.forks/<name>` and the world store.
        let root = slipfork_world::fork_checkout(&project)
            .map_or_else(|| project.clone(), |(root, _)| root);
        let rows = self
            .ledger
            .list()
            .map_err(crate::daemon::lifecycle::core::ledger_failure)?;
        let resolved = self.resolve_name(&project, &root, &fork)?;
        let (checkout, fork_row, root_checkout, root_world) = match resolved {
            // A row without a `forks` edge is a root: `drop` never deletes a root world.
            // A root is dropped only once its checkout is gone: then `drop` is the one verb that
            // deletes its data. A root with a checkout keeps the refusal.
            Some(Resolved { world, fork: None }) => {
                if world.checkout_path.is_dir() {
                    return Err(Failure::new(
                        "root-world",
                        format!(
                            "{name} is a root world; drop only removes forks\nnext: slipfork down {name}"
                        ),
                    ));
                }
                return self.drop_root(world, emit);
            }
            Some(Resolved {
                world,
                fork: Some(fork),
            }) => {
                let row = rows.worlds.iter().find(|row| row.id == fork.root_id).ok_or_else(|| {
                    Failure::new(
                        "ledger",
                        "the fork's root row is missing\nnext: run `slipfork up` in the root checkout",
                    )
                })?;
                let world_root = WorldName::parse(&row.world_name).map_err(|error| {
                    Failure::new("invalid-world", first_line(&error.to_string()))
                })?;
                (
                    world.checkout_path.clone(),
                    Some(fork),
                    row.checkout_path.clone(),
                    world_root,
                )
            }
            // Artifact-only ghost: no row survives, so only the canonical paths can be swept.
            None => {
                let root_world_name = rows
                    .worlds
                    .iter()
                    .find(|row| row.checkout_path == root)
                    .map(|row| row.world_name.clone())
                    .or_else(|| {
                        root.file_name()
                            .and_then(|name| name.to_str())
                            .map(str::to_owned)
                    })
                    .unwrap_or_default();
                let world_root = WorldName::parse(&root_world_name).map_err(|error| {
                    Failure::new("invalid-world", first_line(&error.to_string()))
                })?;
                (
                    StoreLayout::project_fork(&root, &fork),
                    None,
                    root.clone(),
                    world_root,
                )
            }
        };
        let layout = StoreLayout::at(self.store_root(&root_checkout));
        let fork_world = layout.fork_world(&root_world, &fork);
        let has_checkout = checkout.is_dir();
        let has_world = is_subvolume_path(&fork_world).unwrap_or(false);
        if fork_row.is_none() && !has_checkout && !has_world {
            return Err(Failure::new(
                "no-fork",
                format!("no fork named `{}` exists", fork.as_str()),
            ));
        }
        // Refuse dirty work before stopping anything: a refusal leaves the fork running.
        let dirtiness = if force || !has_checkout {
            Dirtiness::Clean
        } else {
            match self.vcs.dirtiness(&checkout) {
                Ok(Dirty::Clean) => Dirtiness::Clean,
                // Git reads the enclosing repository's status for this fork: name it, delete nothing.
                Err(slipfork_vcs::VcsError::Unverified { path }) => {
                    return Err(Failure::new(
                        "fork-state-unverified",
                        format!(
                            "cannot tell whether fork `{}` holds edits: git cannot read its own status\nnext: check `{}` by hand, then `slipfork drop {} -f`",
                            fork.as_str(),
                            path.display(),
                            fork.as_str()
                        ),
                    ));
                }
                // A failed probe is dirty work: never discard what cannot be proven clean.
                Ok(Dirty::Dirty) | Err(_) => Dirtiness::Dirty,
            }
        };
        if dirtiness.is_dirty() {
            return Err(Failure::new(
                "dirty-fork",
                format!("fork `{}` has uncommitted changes", fork.as_str()),
            ));
        }
        // Commits only the fork holds are deleted with its checkout: refuse them before anything
        // stops, unless `-f` accepted the loss. A fork whose checkout is gone has nothing to ask.
        if !force && has_checkout {
            self.refuse_fork_only(&fork, &checkout, &root_checkout)?;
        }
        // One two-row plan before the first `started`: `stop` owns row 1, `delete` row 2, so every
        // frame echoes `[i/2]` and the fork name is the target on both phases.
        let plan = plan::drop_plan(fork.as_str());
        plan::emit(&plan.rows, plan.rows.len(), emit);
        emit(plan.stop.started(format!("stopping {}", fork.as_str())));
        let stop_started = Instant::now();
        let fork_key = key_of(&checkout);
        if self.worlds.contains_key(&fork_key) {
            self.stop_world(&fork_key, Duration::from_secs(60), &mut |_, _| {})
                .map_err(|failure| Failure::new("fork-busy", first_line(&failure.message)))?;
        }
        emit(plan.stop.finished(
            "stopped".to_owned(),
            "pods stopped",
            elapsed_ms(stop_started),
        ));
        // The fork's shell may commit while its pods drain, so the guard runs again before anything is
        // deleted. A refusal here leaves the fork stopped and intact; a later `drop` checks afresh.
        if !force && has_checkout {
            self.refuse_fork_only(&fork, &checkout, &root_checkout)?;
        }
        emit(plan.delete.started(format!("deleting {}", fork.as_str())));
        let delete_started = Instant::now();
        self.destroy_fork(ForkDoomed {
            root_checkout: root_checkout.clone(),
            root_world: root_world.clone(),
            fork: fork.clone(),
            layout,
            row_id: fork_row.as_ref().map(|row| row.world_id),
            dirtiness,
            force,
        })?;
        emit(plan.delete.finished(
            "deleted".to_owned(),
            "project + world data",
            elapsed_ms(delete_started),
        ));
        self.worlds.remove(&fork_key);
        self.ingress = None;
        Ok(json!({
            "dropped": fork.as_str(),
            "elapsed_ms": elapsed_ms(started),
        }))
    }
}
