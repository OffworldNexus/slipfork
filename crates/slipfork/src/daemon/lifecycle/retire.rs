//! Root-family removal: the one owner of a missing root's probes, data destruction, and rows.
//!
//! Every store and fork probe runs before any data is destroyed or any row leaves; the daemon's
//! survivor adoption (which only repairs rows a live supervisor proves) runs first, as in `down`.
//! `down` removes a root only when its family holds no data at all; `drop` destroys the family's
//! Btrfs subvolumes first. Each destroy is fallible and runs before any ledger row leaves, so a
//! failure keeps every row for a retry.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Instant;

use serde_json::{Value, json};
use slipfork_world::{
    BtrfsEngine, Error as WorldError, ForkRow, RuntimePods, StoreLayout, WorldEngine, WorldName,
    WorldRow, WorldState, is_btrfs_path,
};

use super::core::{Core, ledger_failure};
use super::plan;
use crate::daemon::Failure;
use crate::daemon::now_ms;
use crate::daemon::rpc::{key_of, scan_supervisors};
use crate::world::elapsed_ms;

/// What a root's store is, as far as removing its family needs to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoreKind {
    /// A Btrfs store: the family's subvolumes live here and only `drop` may destroy them.
    Btrfs,
    /// The whole store path is gone, so no world data can exist behind it.
    Absent,
}

/// One row of a family with its store probed.
pub(crate) struct Member {
    row: WorldRow,
    store: StoreKind,
}

/// A root row and every fork beneath it, every store probed before any side effect.
pub(crate) struct Family {
    pub(crate) root: WorldRow,
    members: Vec<Member>,
}

impl Family {
    /// True when no member has data on a store, so removing the rows destroys nothing.
    pub(crate) fn holds_no_data(&self) -> bool {
        self.members
            .iter()
            .all(|member| member.store == StoreKind::Absent)
    }
}

/// Probes `store` for `world`: a Btrfs store, or a store path that is wholly absent.
///
/// A store that is not Btrfs, cannot be read, or is missing while its folder still exists (an
/// unmounted disk) refuses with one `next:` line, so no row is ever retired over a live disk.
pub(crate) fn probe_store(store: &Path, world: &str) -> Result<StoreKind, Failure> {
    let shown = store.display();
    match is_btrfs_path(store) {
        Ok(true) => Ok(StoreKind::Btrfs),
        Ok(false) => Err(Failure::new(
            "store-not-btrfs",
            format!(
                "the store `{shown}` of `{world}` is not on Btrfs\nnext: mount the Btrfs store at `{shown}`, then retry"
            ),
        )),
        Err(WorldError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            let folder = store.parent().unwrap_or(store);
            match fs::symlink_metadata(folder) {
                Ok(_) => Err(Failure::new(
                    "store-unmounted",
                    format!(
                        "the store `{shown}` of `{world}` is missing but its folder `{}` exists\nnext: mount the filesystem that holds `{shown}`, then retry",
                        folder.display()
                    ),
                )),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(StoreKind::Absent),
                Err(error) => Err(unreadable(store, world, &error.to_string())),
            }
        }
        Err(error) => Err(unreadable(
            store,
            world,
            error.to_string().lines().next().unwrap_or_default(),
        )),
    }
}

/// The name a user types for a fork row: its edge's `name`, never the `<fork>--<root>` world id.
fn fork_label<'a>(forks: &'a [ForkRow], row: &'a WorldRow) -> &'a str {
    forks
        .iter()
        .find(|edge| edge.world_id == row.id)
        .map_or(row.world_name.as_str(), |edge| edge.name.as_str())
}

fn unreadable(store: &Path, world: &str, cause: &str) -> Failure {
    let shown = store.display();
    Failure::new(
        "store-unreadable",
        format!(
            "cannot read the store `{shown}` of `{world}`: {cause}\nnext: make `{shown}` readable, then retry"
        ),
    )
}

/// Destroys one world's data subvolume; a world that is already gone is not an error.
fn destroy_data(world: &WorldName, store: &Path, root: &str) -> Result<(), Failure> {
    match BtrfsEngine::new(StoreLayout::at(store)).drop_world(world) {
        Ok(()) => Ok(()),
        Err(WorldError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Failure::new(
            "destroy-failed",
            format!(
                "cannot delete the data of `{world}` in `{}`: {}\nnext: make `{}` writable, then retry `slipfork drop {root}`",
                store.display(),
                error.to_string().lines().next().unwrap_or_default(),
                store.display()
            ),
        )),
    }
}

/// Parses a row's world name; the cause line is kept and the one `next:` is this function's own.
fn world_of(row: &WorldRow) -> Result<WorldName, Failure> {
    WorldName::parse(&row.world_name).map_err(|error| {
        Failure::new(
            "invalid-world",
            format!(
                "{}\nnext: rename the checkout, or run `slipfork drop {}` to delete its ledger row",
                error.to_string().lines().next().unwrap_or_default(),
                row.world_name
            ),
        )
    })
}

impl Core {
    /// The family of `project` when it is a root whose checkout is gone; `None` for anything else.
    pub(crate) fn gone_root(&self, project: &Path) -> Result<Option<Family>, Failure> {
        let Some(root) = self.row_for_project(project) else {
            return Ok(None);
        };
        if self.is_fork_row(root.id) || root.checkout_path.is_dir() {
            return Ok(None);
        }
        self.probe_family(root).map(Some)
    }

    /// Probes a root and its forks: refuses an active fork, then every store, before anything moves.
    pub(crate) fn probe_family(&self, root: WorldRow) -> Result<Family, Failure> {
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let forks: Vec<i64> = rows
            .forks
            .iter()
            .filter(|fork| fork.root_id == root.id)
            .map(|fork| fork.world_id)
            .collect();
        let active = rows.worlds.iter().find(|row| {
            forks.contains(&row.id)
                && !matches!(row.state, WorldState::Stopped | WorldState::Broken)
        });
        if let Some(fork) = active {
            let name = fork_label(&rows.forks, fork);
            return Err(Failure::new(
                "world-running",
                format!(
                    "fork `{name}` of `{}` is still active\nnext: run `slipfork down {name}` first",
                    root.world_name
                ),
            ));
        }
        // A fork whose checkout is still a directory holds work the store never sees, wherever its
        // row says it lives: refuse before any data moves, as `drop` refuses a dirty fork.
        if let Some(fork) = rows
            .worlds
            .iter()
            .find(|row| forks.contains(&row.id) && row.checkout_path.is_dir())
        {
            let name = fork_label(&rows.forks, fork);
            return Err(Failure::new(
                "fork-checkout",
                format!(
                    "fork `{name}` of `{}` still has its checkout at `{}`\nnext: move or drop that fork first, then retry `slipfork drop {}`",
                    root.world_name,
                    fork.checkout_path.display(),
                    root.world_name
                ),
            ));
        }
        let mut members = Vec::new();
        for row in rows
            .worlds
            .iter()
            .filter(|row| row.id == root.id || forks.contains(&row.id))
        {
            let store = probe_store(&row.store_root, &row.world_name)?;
            members.push(Member {
                row: row.clone(),
                store,
            });
        }
        Ok(Family { root, members })
    }

    /// Settles a probed root whose checkout is gone without stopping anything: a family with no
    /// data is removed outright, otherwise the root stays stopped with its data. `true` = removed.
    pub(crate) fn settle_gone_root(&mut self, family: &Family) -> Result<bool, Failure> {
        if family.holds_no_data() {
            self.destroy_family(family)?;
            return Ok(true);
        }
        self.ledger
            .mark_stopped(family.root.id, now_ms())
            .map_err(ledger_failure)?;
        Ok(false)
    }

    /// Destroys the family's Btrfs data and pod roots, then deletes its rows in one transaction.
    ///
    /// Children are destroyed before their parents (a parent refuses while forks exist). Every
    /// fallible step runs before the first row leaves, so a failure keeps the family for a retry.
    pub(crate) fn destroy_family(&mut self, family: &Family) -> Result<(), Failure> {
        let root = family.root.world_name.as_str();
        let mut by_newest: Vec<&Member> = family.members.iter().collect();
        by_newest.sort_by_key(|member| std::cmp::Reverse(member.row.id));
        for member in &by_newest {
            if member.store == StoreKind::Btrfs {
                destroy_data(&world_of(&member.row)?, &member.row.store_root, root)?;
            }
        }
        for member in &by_newest {
            let world = world_of(&member.row)?;
            RuntimePods::purge(&self.host.runtime_dir, &world).map_err(|error| {
                Failure::new(
                    "pods-busy",
                    format!(
                        "cannot remove the pods of `{world}`: {error}\nnext: stop anything using them, then retry `slipfork drop {root}`"
                    ),
                )
            })?;
        }
        self.ledger
            .retire_family(family.root.id)
            .map_err(ledger_failure)?;
        self.ingress = None;
        Ok(())
    }

    /// `drop` for a root whose checkout is gone: refuses a live world, then destroys the family.
    pub(crate) fn drop_root(
        &mut self,
        root: WorldRow,
        emit: &mut dyn FnMut(Value),
    ) -> Result<Value, Failure> {
        let started = Instant::now();
        let name = root.world_name.clone();
        // A survivor is adopted first, so a serving root can never be mistaken for a stale row.
        self.adopt_survivors(&scan_supervisors(&self.host.runtime_dir))?;
        let owned = self.worlds.contains_key(&key_of(&root.checkout_path));
        if owned
            || matches!(
                root.state,
                WorldState::Live | WorldState::Booting | WorldState::Stopping
            )
        {
            return Err(Failure::new(
                "world-running",
                format!(
                    "world `{name}` is still running\nnext: run `slipfork down {name}`, then retry `slipfork drop {name}`"
                ),
            ));
        }
        let family = self.probe_family(root)?;
        let plan = plan::drop_plan(&name);
        plan::emit(&plan.rows, plan.rows.len(), emit);
        emit(plan.stop.started(format!("stopping {name}")));
        emit(plan.stop.finished("stopped".to_owned(), "no live pods", 0));
        emit(plan.delete.started(format!("deleting {name}")));
        let delete_started = Instant::now();
        self.destroy_family(&family)?;
        emit(plan.delete.finished(
            "deleted".to_owned(),
            "forks + data",
            elapsed_ms(delete_started),
        ));
        Ok(json!({
            "dropped": name,
            "root": true,
            "elapsed_ms": elapsed_ms(started),
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn an_invalid_world_name_prints_one_cause_and_exactly_one_next() {
        let row = WorldRow {
            id: 7,
            checkout_path: PathBuf::from("/var/tmp/Bad Name"),
            world_name: "Bad Name".to_owned(),
            store_root: PathBuf::from("/var/tmp/.slipfork-store"),
            state: WorldState::Broken,
            supervisor_pid: None,
            pods_dir: None,
            started_at_ms: None,
            problem: None,
            updated_at_ms: 0,
        };
        let failure = world_of(&row).expect_err("`Bad Name` is not a world name");
        assert_eq!(failure.code, "invalid-world");
        let lines: Vec<&str> = failure.message.lines().collect();
        assert_eq!(
            lines.len(),
            2,
            "one cause line and one next line: {lines:?}"
        );
        assert!(
            lines[0].starts_with("invalid "),
            "the cause leads: {lines:?}"
        );
        assert!(
            !lines[0].contains("next:"),
            "the cause has no next: {lines:?}"
        );
        assert_eq!(
            failure.message.matches("next:").count(),
            1,
            "exactly one next: {}",
            failure.message
        );
        assert!(
            lines[1].starts_with("next: rename the checkout, or run `slipfork drop Bad Name`"),
            "{lines:?}"
        );
    }
}
