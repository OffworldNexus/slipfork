//! Moving a checkout: adopt the one row that already owns this world name.
//!
//! A move keeps the world id, store, lease, world data, and fork edges; only the checkout path
//! and its `.forks/*` descendants move. The old checkout must be gone, or the boot fails closed
//! instead of forking one world into two identities. A row whose store is gone too has no data
//! left to adopt, so it is retired and this checkout boots fresh in its own store.

use std::path::Path;

use slipfork_world::{WorldName, WorldRow, WorldState};

use super::super::core::{Core, ledger_failure};
use super::super::retire::{StoreKind, probe_store};
use crate::daemon::Failure;
use crate::daemon::now_ms;
use crate::daemon::rpc::key_of;

impl Core {
    /// Adopts the row registered under `world` whose checkout no longer exists at `root_checkout`.
    ///
    /// Returns the adopted row, or `None` when no other row owns this world name, another row
    /// already owns the new path, or the old row's store is gone and was retired. The recorded
    /// `store_root` is never rewritten, so the world's images, lease, and data stay on the mount
    /// they were created on.
    pub(super) fn adopt_moved(
        &mut self,
        root_checkout: &Path,
        world: &WorldName,
    ) -> Result<Option<WorldRow>, Failure> {
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let Some(old) = rows
            .worlds
            .iter()
            .find(|row| row.world_name == world.as_str() && row.checkout_path != root_checkout)
            .cloned()
        else {
            return Ok(None);
        };
        if rows
            .worlds
            .iter()
            .any(|row| row.checkout_path == root_checkout)
        {
            // A pre-fix duplicate already owns the new path; never rewrite a row over it.
            return Ok(None);
        }
        if old.checkout_path.exists() {
            return Err(Failure::new(
                "world-name-taken",
                format!(
                    "world `{}` is already registered at `{}`, which still exists\nnext: run `slipfork up` in `{}`, or remove that checkout and retry",
                    old.world_name,
                    old.checkout_path.display(),
                    old.checkout_path.display()
                ),
            ));
        }
        // The store is probed before anything moves: Btrfs adopts, a wholly absent store retires the
        // dead row, and anything else (not Btrfs, unreadable, unmounted) refuses.
        if probe_store(&old.store_root, &old.world_name, "slipfork up")? == StoreKind::Absent {
            // Adopting would bind this checkout to a store that is gone, so the dead row is retired
            // and the new checkout registers its own fresh world. A row still serving is never retired.
            if !matches!(old.state, WorldState::Stopped | WorldState::Broken) {
                return Err(Failure::new(
                    "world-running",
                    format!(
                        "world `{}` is still active at `{}`\nnext: run `slipfork down {}` first",
                        old.world_name,
                        old.checkout_path.display(),
                        old.world_name
                    ),
                ));
            }
            // `up` never destroys data: a family with data anywhere (a fork on another store) refuses.
            let family = self
                .probe_family(old.clone(), "slipfork up")
                .map_err(|refusal| refusal.failure())?;
            if !family.holds_no_data() {
                return Err(Failure::new(
                    "world-has-data",
                    format!(
                        "world `{}` has data on a store that still exists\nnext: run `slipfork drop {}` to delete it, or restore its checkout",
                        old.world_name, old.world_name
                    ),
                ));
            }
            self.destroy_family(&family)?;
            self.note_adoption(format!(
                "retired `{}`: its checkout `{}` and store `{}` are gone, so `{}` starts fresh",
                old.world_name,
                old.checkout_path.display(),
                old.store_root.display(),
                root_checkout.display()
            ));
            return Ok(None);
        }
        let row = self
            .ledger
            .adopt_checkout(old.id, root_checkout, now_ms())
            .map_err(ledger_failure)?;
        // A supervisor this daemon still owns follows the world to its new checkout, so the
        // next `up` reconciles it instead of spawning a second process group under the same name.
        if let Some(mut owned) = self.worlds.remove(&key_of(&old.checkout_path)) {
            owned.rebind(root_checkout);
            self.worlds.insert(key_of(root_checkout), owned);
        }
        let derived = self.host.store_root_for(root_checkout);
        let note = if row.store_root == derived {
            format!(
                "adopted world `{}`: `{}` -> `{}`",
                old.world_name,
                old.checkout_path.display(),
                root_checkout.display()
            )
        } else {
            format!(
                "adopted world `{}`: `{}` -> `{}` (world data stays in `{}`)",
                old.world_name,
                old.checkout_path.display(),
                root_checkout.display(),
                row.store_root.display()
            )
        };
        self.note_adoption(note);
        Ok(Some(row))
    }
}
