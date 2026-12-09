//! Root-family removal: the one owner of a missing root's probes, data destruction, and rows.
//!
//! Every store and fork probe runs before any data is destroyed or any row leaves; the daemon's
//! survivor adoption (which only repairs rows a live supervisor proves) runs first, as in `down`.
//! `down` removes a root only when its family holds no data at all; `drop` destroys the family's
//! Btrfs subvolumes first. Each destroy is fallible and runs before any ledger row leaves, so a
//! failure keeps every row for a retry.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};
use slipfork_world::{
    BtrfsEngine, Dirtiness, Error as WorldError, ForkName, ForkRow, LedgerRows, RuntimePods,
    StoreLayout, WorldEngine, WorldName, WorldRow, WorldState, is_btrfs_path,
    remove_empty_forks_dir,
};

use super::core::{Core, ledger_failure};
use super::fork::failure::btrfs_failure;
use super::plan;
use crate::daemon::Failure;
use crate::daemon::now_ms;
use crate::daemon::rpc::{key_of, scan_supervisors};
use crate::world::elapsed_ms;

/// The one decision that keeps a world's data, shared by `drop` and `slipfork gc`.
///
/// Each variant is one refusal; [`Refusal::reason`] is the `kept` word `gc` prints and
/// [`Refusal::failure`] the one line `drop` prints, so the two verbs can never disagree.
pub(crate) enum Refusal {
    /// The world is serving: its supervisor is alive or its row says it is running.
    Running { world: String },
    /// A fork of the family is still active.
    ForkActive { fork: String, root: String },
    /// A fork of the family still has its checkout under the family root.
    ForkCheckout {
        fork: String,
        root: String,
        checkout: PathBuf,
    },
    /// A fork's checkout sits outside its gone root: work `drop` never deletes.
    ForkOutsideRoot { fork: String, checkout: PathBuf },
    /// The world's store is not usable: not Btrfs, unreadable, or its disk unmounted.
    StoreUnusable(Failure),
    /// The ledger could not be read, so no world can be decided: the verb fails.
    Ledger(Failure),
}

impl Refusal {
    /// The `kept` reason `slipfork gc --json` reports for this refusal.
    pub(crate) const fn reason(&self) -> &'static str {
        match self {
            Self::Running { .. } => "running",
            Self::ForkActive { .. } => "fork-active",
            Self::ForkCheckout { .. } => "fork-checkout",
            Self::ForkOutsideRoot { .. } => "fork-outside-root",
            Self::StoreUnusable(_) => "store-unusable",
            Self::Ledger(_) => "ledger",
        }
    }

    /// The one failure `drop` prints for this refusal, with its `next:` remedy.
    pub(crate) fn failure(self) -> Failure {
        match self {
            Self::Running { world } => Failure::new(
                "world-running",
                format!(
                    "world `{world}` is still running\nnext: run `slipfork down {world}`, then retry `slipfork drop {world}`"
                ),
            ),
            Self::ForkActive { fork, root } => Failure::new(
                "world-running",
                format!(
                    "fork `{fork}` of `{root}` is still active\nnext: run `slipfork down {fork}` first"
                ),
            ),
            Self::ForkCheckout {
                fork,
                root,
                checkout,
            } => Failure::new(
                "fork-checkout",
                format!(
                    "fork `{fork}` of `{root}` still has its checkout at `{}`\nnext: move or drop that fork first, then retry `slipfork drop {root}`",
                    checkout.display()
                ),
            ),
            Self::ForkOutsideRoot { fork, checkout } => Failure::new(
                "fork-outside-root",
                format!(
                    "fork `{fork}` has its checkout at `{}`, outside its gone root\nnext: move or delete that checkout yourself, then retry `slipfork drop {fork}`",
                    checkout.display()
                ),
            ),
            Self::StoreUnusable(failure) | Self::Ledger(failure) => failure,
        }
    }
}

/// What a root's store is, as far as removing its family needs to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoreKind {
    /// A Btrfs store: the family's subvolumes live here and only `drop` may destroy them.
    Btrfs,
    /// The whole store path is gone, so no world data can exist behind it.
    Absent,
}

/// The first fork of `root`'s family that `serving` names, refused as an active fork. This is the
/// one decision for "a fork is still running": `drop` asks for a stopped or broken row, `gc` for
/// its own running notion (live, or supervised on a dry run).
pub(crate) fn active_fork(
    root: &WorldRow,
    rows: &LedgerRows,
    serving: impl Fn(&WorldRow) -> bool,
) -> Option<Refusal> {
    rows.worlds
        .iter()
        .find(|row| {
            serving(row)
                && rows
                    .forks
                    .iter()
                    .any(|fork| fork.root_id == root.id && fork.world_id == row.id)
        })
        .map(|fork| Refusal::ForkActive {
            fork: fork_label(&rows.forks, fork).to_owned(),
            root: root.world_name.clone(),
        })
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

/// The refusal for a store that is not on Btrfs: its cause, then the mount that fixes it and the
/// command the user retries.
fn not_btrfs(store: &Path, world: &str, verb: &str) -> Failure {
    let shown = store.display();
    Failure::new(
        "store-not-btrfs",
        format!(
            "the store `{shown}` of `{world}` is not on Btrfs\nnext: mount the Btrfs store at `{shown}`, then retry `{verb}`"
        ),
    )
}

/// Probes `store` for `world`: a Btrfs store, or a store path that is wholly absent.
///
/// A store that is not Btrfs, cannot be read, or is missing while its folder still exists (an
/// unmounted disk) refuses with one `next:` line, so no row is ever retired over a live disk.
/// `verb` is the command the user retries once the store is fixed.
pub(crate) fn probe_store(store: &Path, world: &str, verb: &str) -> Result<StoreKind, Failure> {
    let shown = store.display();
    match is_btrfs_path(store) {
        Ok(true) => Ok(StoreKind::Btrfs),
        Ok(false) => Err(not_btrfs(store, world, verb)),
        Err(WorldError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            let folder = store.parent().unwrap_or(store);
            match fs::symlink_metadata(folder) {
                Ok(_) => Err(Failure::new(
                    "store-unmounted",
                    format!(
                        "the store `{shown}` of `{world}` is missing but its folder `{}` exists\nnext: mount the filesystem that holds `{shown}`, then retry `{verb}`",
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
    pub(crate) fn gone_root(&self, project: &Path, verb: &str) -> Result<Option<Family>, Failure> {
        let Some(root) = self.row_for_project(project) else {
            return Ok(None);
        };
        if self.is_fork_row(root.id) || root.checkout_path.is_dir() {
            return Ok(None);
        }
        self.probe_family(root, verb)
            .map(Some)
            .map_err(Refusal::failure)
    }

    /// Whether `row`'s world is serving: owned by this daemon or in a serving state.
    pub(crate) fn running(&self, row: &WorldRow) -> bool {
        self.worlds.contains_key(&key_of(&row.checkout_path))
            || matches!(
                row.state,
                WorldState::Live | WorldState::Booting | WorldState::Stopping
            )
    }

    /// Probes a root and its forks: refuses an active fork, then every store, before anything moves.
    pub(crate) fn probe_family(&self, root: WorldRow, verb: &str) -> Result<Family, Refusal> {
        let rows = self
            .ledger
            .list()
            .map_err(|error| Refusal::Ledger(ledger_failure(error)))?;
        let forks: Vec<i64> = rows
            .forks
            .iter()
            .filter(|fork| fork.root_id == root.id)
            .map(|fork| fork.world_id)
            .collect();
        if let Some(refusal) = active_fork(&root, &rows, |row| {
            !matches!(row.state, WorldState::Stopped | WorldState::Broken)
        }) {
            return Err(refusal);
        }
        // A fork whose checkout is still a directory holds work the store never sees, wherever its
        // row says it lives: refuse before any data moves, as `drop` refuses a dirty fork.
        if let Some(fork) = rows
            .worlds
            .iter()
            .find(|row| forks.contains(&row.id) && row.checkout_path.is_dir())
        {
            return Err(Refusal::ForkCheckout {
                fork: fork_label(&rows.forks, fork).to_owned(),
                root: root.world_name.clone(),
                checkout: fork.checkout_path.clone(),
            });
        }
        let mut members = Vec::new();
        for row in rows
            .worlds
            .iter()
            .filter(|row| row.id == root.id || forks.contains(&row.id))
        {
            let store = probe_store(&row.store_root, &row.world_name, verb)
                .map_err(Refusal::StoreUnusable)?;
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
        if self.running(&root) {
            return Err(Refusal::Running {
                world: name.clone(),
            }
            .failure());
        }
        let family = self
            .probe_family(root, "slipfork drop")
            .map_err(Refusal::failure)?;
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

/// One fork's removal: everything [`Core::destroy_fork`] needs, owned so the caller keeps no borrow.
pub(crate) struct ForkDoomed {
    /// The family root's checkout: the parent of the fork's `.forks/` folder.
    pub(crate) root_checkout: PathBuf,
    /// The family root's world name.
    pub(crate) root_world: WorldName,
    /// The fork's name.
    pub(crate) fork: ForkName,
    /// The store that holds the fork's snapshots.
    pub(crate) layout: StoreLayout,
    /// The fork's ledger row, when one exists.
    pub(crate) row_id: Option<i64>,
    /// Whether a dirty checkout may be discarded.
    pub(crate) dirtiness: Dirtiness,
    /// Whether the caller accepted discarding uncommitted changes.
    pub(crate) force: bool,
}

impl Core {
    /// Deletes one fork's Btrfs snapshots, its pod root, and its ledger row, in that order.
    ///
    /// Every fallible step runs before the row leaves, so a failure keeps the row for a retry.
    /// `drop <fork>` and the bulk `gc` both reach a fork's deletion only through here.
    pub(crate) fn destroy_fork(&mut self, doomed: ForkDoomed) -> Result<(), Failure> {
        let forked = StoreLayout::fork_world_name(&doomed.root_world, &doomed.fork);
        Self::report_retain(self.retain_runs(&doomed.root_checkout, forked.as_str()));
        BtrfsEngine::new(doomed.layout)
            .drop_fork(
                &doomed.root_checkout,
                &doomed.root_world,
                &doomed.fork,
                doomed.dirtiness,
                doomed.force,
            )
            .map_err(|error| btrfs_failure(&error, &doomed.root_checkout))?;
        // A stopped fork's pod root is not part of the deletion's contract: a leftover one is
        // reported on stderr, and never refuses the drop or the sweep.
        if let Err(error) = RuntimePods::purge(&self.host.runtime_dir, &forked) {
            eprintln!(
                "slipfork daemon: could not remove the pods of `{forked}`: {error}; next: remove that folder under the runtime directory by hand"
            );
        }
        // The last fork's removal leaves `.forks/` empty: sweep it, and keep it while any fork is left.
        if let Err(error) = remove_empty_forks_dir(&doomed.root_checkout) {
            eprintln!(
                "slipfork daemon: could not remove empty .forks/: {error}; next: remove `{}` by hand, then run `slipfork ps` to confirm nothing else is left",
                doomed.root_checkout.join(".forks").display()
            );
        }
        if let Some(id) = doomed.row_id {
            self.forget_row(id)?;
        }
        Ok(())
    }

    /// Deletes one fork's ledger row: the one ledger-row deleter for a fork, shared by
    /// [`Core::destroy_fork`] and `gc`'s row-only removal of a fork whose store is gone.
    pub(crate) fn forget_row(&self, id: i64) -> Result<(), Failure> {
        // `delete_world_row` splices the fork's children in one transaction, so no hand-reparent.
        self.ledger.delete_world_row(id).map_err(ledger_failure)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn a_store_that_is_not_btrfs_names_its_mount_and_the_retry_verb() {
        let failure = not_btrfs(std::path::Path::new("/srv/store"), "demo", "slipfork down");
        assert_eq!(failure.code, "store-not-btrfs");
        assert_eq!(
            failure.message,
            "the store `/srv/store` of `demo` is not on Btrfs\nnext: mount the Btrfs store at `/srv/store`, then retry `slipfork down`"
        );
    }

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
