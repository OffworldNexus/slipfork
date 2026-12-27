//! The project + world CoW snapshot and branch switch that leave a fork ready to boot.

use std::path::PathBuf;
use std::time::Instant;

use serde_json::Value;
use slipfork_world::{
    BtrfsEngine, Dirtiness, ForkName, PostgresLauncher, StoreLayout, WorldEngine, WorldName,
    point_hooks,
};

use super::super::core::Core;
use super::super::plan;
use super::failure::{btrfs_failure, first_line, vcs_failure};
use super::owners::Notice;
use super::target::ForkTarget;
use crate::daemon::Failure;
use crate::world::elapsed_ms;

/// One project snapshot that is ready to boot as its own world.
pub(in crate::daemon) struct PreparedFork {
    /// The family root checkout, which owns both `.forks/<name>` and the store.
    pub(in crate::daemon) parent: PathBuf,
    pub(in crate::daemon) project: PathBuf,
    pub(in crate::daemon) fork: String,
    pub(in crate::daemon) fork_name: ForkName,
    /// The fork's world id (`<fork>--<root>`), taken from [`slipfork_world::ForkPaths`].
    pub(in crate::daemon) world: String,
    /// The family root world every fork world id is suffixed with.
    pub(in crate::daemon) root_world: WorldName,
    /// The immediate parent world (`origin` of the fork's lease).
    pub(in crate::daemon) parent_world: WorldName,
    pub(in crate::daemon) snapshot_ms: u64,
    /// Pre-fork preparation time (branch/slug resolution). No SQL runs here.
    pub(in crate::daemon) preflight_ms: u64,
    pub(in crate::daemon) started: Instant,
    /// Owner notices for stderr (`--as` identities that own nothing, skipped lines), printed by the
    /// client once the fork is up.
    pub(in crate::daemon) notices: Vec<Notice>,
    /// The `--as` identities the fork freezes, normalized; `fork --json` reports them.
    pub(in crate::daemon) identities: Vec<String>,
}

impl Core {
    /// Snapshots the project and its world data, then switches the fork checkout to its branch.
    pub(super) fn snapshot(
        &self,
        target: ForkTarget,
        name: &str,
        fork: ForkName,
        preflight_ms: u64,
        rows: &[plan::PlannedRow],
        emit: &mut dyn FnMut(Value),
    ) -> Result<PreparedFork, Failure> {
        let ForkTarget {
            project,
            world,
            store_root,
            pods_dir,
            vcs,
            started,
            ..
        } = target;
        let engine = BtrfsEngine::new(StoreLayout::at(store_root.clone()));
        engine
            .ensure_store()
            .map_err(|error| btrfs_failure(&error))?;
        // `.forks` is created beneath the held project folder. A link at the name is refused here,
        // before any checkpoint, snapshot or copy.
        if let Some(forks_dir) = StoreLayout::project_fork(&project, &fork).parent()
            && let (Some(holder), Some(name)) = (forks_dir.parent(), forks_dir.file_name())
        {
            slipfork_world::HeldFolder::open(holder)
                .and_then(|held| held.ensure(std::path::Path::new(name)))
                .map_err(|error| {
                    Failure::new(
                        "forks-unusable",
                        format!(
                            "cannot use `{}`: {}\nnext: remove the link at {}, then run `slipfork fork` again",
                            forks_dir.display(),
                            first_line(&error.to_string()),
                            forks_dir.display()
                        ),
                    )
                })?;
        }
        // PostgreSQL writes a fresh commit from `shared_buffers`/`wal_buffers` only on checkpoint,
        // so this `< 5ms` direct-TCP `CHECKPOINT` must land before any `SNAP_CREATE_V2`.
        PostgresLauncher::new(StoreLayout::at(store_root), world.clone())
            .checkpoint_live(&pods_dir)
            .map_err(|error| {
                Failure::new(
                    "pg-checkpoint",
                    format!(
                        "could not flush postgres buffers before the fork: {}",
                        first_line(&error.to_string())
                    ),
                )
            })?;
        let snapshot = plan::PrepFrame::planned(rows, "fork", "snapshot", 1);
        emit(snapshot.started(format!("snapshotting {}", fork.as_str())));
        let snapshot_started = Instant::now();
        let paths = engine
            .fork(&project, &world, &fork)
            .map_err(|error| btrfs_failure(&error))?;
        let snapshot_ms = elapsed_ms(snapshot_started);
        // Keep `.slipfork/*.stamp` hashes intact. Boot logs live in the store, never the checkout,
        // so no checkout file carries a parent world's boot output into its fork.
        emit(snapshot.finished("snapshot".to_owned(), "project + world data", snapshot_ms));
        let git_started = Instant::now();
        let git_name = format!("branch {name}");
        let git = plan::PrepFrame::planned(rows, "git", &git_name, 2);
        emit(git.started(format!("switching the fork to {name}")));
        // A linked worktree's copied `.git` file names the parent's git directory: the fork gets a
        // private one before any git call, so its branch switch never moves the parent's `HEAD`.
        if let Err(failure) = vcs
            .privatize_git(&paths.project, &project)
            .and_then(|()| vcs.switch(&paths.project, name))
            .map_err(|error| vcs_failure(&error))
        {
            let _ = engine.drop_fork(&project, &world, &fork, Dirtiness::Clean, true);
            return Err(failure);
        }
        // The fork's own `.git/config` now has a git directory that is the fork's alone, so its
        // `core.hooksPath` is pointed at the fork's `.git/hooks`, which the world cannot write.
        let hooks = match point_hooks(&paths.project) {
            Ok(previous) => previous,
            Err(error) => {
                let _ = engine.drop_fork(&project, &world, &fork, Dirtiness::Clean, true);
                return Err(Failure::new("fork-hooks", first_line(&error.to_string())));
            }
        };
        emit(git.finished(git_name.clone(), "checked out", elapsed_ms(git_started)));
        // `ForkPaths` is authoritative: the family root owns the store, the parent names the
        // lease origin, and the world snapshot's file name is the fork's world id.
        let world = paths
            .world
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| WorldName::parse(name).ok())
            .map_or_else(
                || {
                    StoreLayout::fork_world_name(&paths.root, &fork)
                        .as_str()
                        .to_owned()
                },
                |world| world.as_str().to_owned(),
            );
        Ok(PreparedFork {
            parent: slipfork_world::fork_checkout(&project)
                .map_or_else(|| project.clone(), |(root, _)| root),
            project: paths.project,
            fork: fork.as_str().to_owned(),
            fork_name: fork.clone(),
            world,
            root_world: paths.root,
            parent_world: paths.parent,
            snapshot_ms,
            preflight_ms,
            started,
            notices: hooks
                .map(|previous| {
                    Notice::info(format!("git hooks in {previous} are off in this fork"))
                })
                .into_iter()
                .collect(),
            identities: Vec::new(),
        })
    }
}
