//! Retiring a root world whose checkout is gone: its family rows, its data, and its pods.
//!
//! A root with no checkout can never boot again. `down` removes it, and a same-name checkout
//! retires it instead of adopting it when its store is gone too. A Btrfs store still holds the
//! family's subvolumes, so those are destroyed with the rows; an absent or foreign store holds
//! nothing reachable, so only its pod roots go. A store that cannot be read at all refuses.

use std::io;
use std::path::Path;

use slipfork_world::{
    Error as WorldError, RuntimePods, WorldName, WorldRow, WorldState, is_btrfs_path,
};

use super::core::{Core, ledger_failure};
use crate::daemon::Failure;

/// What a store root is right now, as far as retiring a row needs to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoreState {
    /// A Btrfs store: its subvolumes can be destroyed, and its rows are safe to adopt.
    Btrfs,
    /// Absent, or a directory that is not Btrfs: no world data can be reached through it.
    Gone,
}

/// Probes `store`; an I/O failure other than "absent" refuses rather than retiring anything.
pub(crate) fn store_state(store: &Path) -> Result<StoreState, Failure> {
    match is_btrfs_path(store) {
        Ok(true) => Ok(StoreState::Btrfs),
        Ok(false) => Ok(StoreState::Gone),
        Err(WorldError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            Ok(StoreState::Gone)
        }
        Err(error) => Err(Failure::new(
            "store-unreadable",
            format!(
                "cannot read the store `{}`: {}\nnext: make `{}` readable, then retry",
                store.display(),
                error.to_string().lines().next().unwrap_or_default(),
                store.display()
            ),
        )),
    }
}

impl Core {
    /// Refuses to retire a root while one of its forks is still active, naming the fork to stop.
    pub(crate) fn retire_blocker(&self, root: &WorldRow) -> Result<(), Failure> {
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let active = rows.worlds.iter().find(|row| {
            !matches!(row.state, WorldState::Stopped | WorldState::Broken)
                && rows
                    .forks
                    .iter()
                    .any(|fork| fork.root_id == root.id && fork.world_id == row.id)
        });
        match active {
            None => Ok(()),
            Some(fork) => Err(Failure::new(
                "world-running",
                format!(
                    "fork `{}` of `{}` is still active\nnext: run `slipfork down {}` first",
                    fork.world_name, root.world_name, fork.world_name
                ),
            )),
        }
    }

    /// Removes a root whose checkout is gone, with every fork beneath it.
    ///
    /// Every member's store is probed before anything changes: a Btrfs member loses its
    /// subvolumes, a gone member only its pod root, and an unreadable store refuses the whole
    /// retire. The ledger rows leave in one transaction last.
    pub(crate) fn retire_root(&mut self, root: &WorldRow) -> Result<(), Failure> {
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let family: Vec<WorldRow> = rows
            .worlds
            .iter()
            .filter(|row| {
                row.id == root.id
                    || rows
                        .forks
                        .iter()
                        .any(|fork| fork.root_id == root.id && fork.world_id == row.id)
            })
            .cloned()
            .collect();
        let states = family
            .iter()
            .map(|row| store_state(&row.store_root))
            .collect::<Result<Vec<StoreState>, Failure>>()?;
        for (row, state) in family.into_iter().zip(states) {
            let Ok(world) = WorldName::parse(&row.world_name) else {
                continue;
            };
            match state {
                StoreState::Btrfs => self.drop_world_store(&world, row.store_root),
                StoreState::Gone => {
                    if let Err(error) = RuntimePods::purge(&self.host.runtime_dir, &world) {
                        Self::note(&format!("purge the pods of `{world}`: {error}"));
                    }
                }
            }
        }
        self.ledger.retire_family(root.id).map_err(ledger_failure)?;
        self.ingress = None;
        Ok(())
    }
}
