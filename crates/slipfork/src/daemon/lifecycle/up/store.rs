//! The store decisions `up` makes before it writes the ledger: re-home a stuck family, and prove a
//! store usable before a new row records it. A refusal here leaves the ledger exactly as it was.

use std::path::Path;

use slipfork_world::{
    BtrfsEngine, ChainEntry, LedgerError, StoreLayout, WorldEngine, checkout_chain,
};

use super::super::core::{Core, ledger_failure};
use crate::daemon::Failure;
use crate::daemon::image::store_failure::store_failure;
use crate::daemon::now_ms;
use crate::daemon::store_choice::{StoreChoice, choose};

/// The refusal for a world name already registered in a store: the one `up` prints for it.
pub(super) fn name_taken(world_name: &str) -> Failure {
    Failure::new(
        "world-name-taken",
        format!(
            "world `{world_name}` is already registered in this store\nnext: rename this checkout (its world name derives from the directory name) and retry"
        ),
    )
}

impl Core {
    /// Moves the stuck family of `project`'s root, if one exists, onto the store the current mount
    /// table derives, and says so on one note line. A family that holds data is left as it is.
    pub(crate) fn rehome_stuck_store(&mut self, project: &Path) -> Result<(), Failure> {
        let root = checkout_chain(project)
            .first()
            .map_or_else(|| project.to_path_buf(), |(path, _)| path.clone());
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let StoreChoice::Rehome {
            world,
            from,
            to,
            ids,
        } = choose(self.host(), &rows, &root)
        else {
            return Ok(());
        };
        // The target store is created and proven before any row points at it, so a refusal here
        // leaves the ledger exactly as it was, and `adopt_moved` probes a store that exists.
        prove_store(&to)?;
        self.ledger
            .rehome_stores(&ids, &to, now_ms())
            .map_err(|error| match error {
                LedgerError::Duplicate => name_taken(&world),
                other => ledger_failure(other),
            })?;
        self.note_adoption(format!(
            "re-homed world `{world}`: its recorded store `{}` never held a live world, so it now uses `{}`",
            from.display(),
            to.display()
        ));
        Ok(())
    }

    /// Proves `store` usable before a chain with a row not yet in the ledger records it.
    pub(super) fn prove_new_store(
        &self,
        chain: &[ChainEntry],
        store: &Path,
    ) -> Result<(), Failure> {
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let new = chain.iter().any(|entry| {
            rows.worlds
                .iter()
                .all(|row| row.checkout_path != entry.checkout_path)
        });
        if !new {
            return Ok(());
        }
        prove_store(store)
    }
}

/// Creates `store` and proves it Btrfs and writable: the store a row is about to record.
fn prove_store(store: &Path) -> Result<(), Failure> {
    BtrfsEngine::new(StoreLayout::at(store))
        .ensure_store()
        .map_err(|error| store_failure(store, &error))
}
