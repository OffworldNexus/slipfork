//! Moving a checkout: adopt the one row that already owns this world name.
//!
//! A move keeps the world id, store, lease, world data, and fork edges; only the checkout path
//! and its `.forks/*` descendants move. The old checkout must be gone, or the boot fails closed
//! instead of forking one world into two identities.

use std::path::Path;

use slipfork_world::{WorldName, WorldRow};

use super::super::core::{Core, ledger_failure};
use crate::daemon::Failure;
use crate::daemon::now_ms;
use crate::daemon::rpc::key_of;

impl Core {
    /// Adopts the row registered under `world` whose checkout no longer exists at `root_checkout`.
    ///
    /// Returns the adopted row, or `None` when no other row owns this world name (or another row
    /// already owns the new path). The recorded `store_root` is never rewritten, so the world's
    /// images, lease, and data stay on the mount they were created on.
    pub(super) fn adopt_moved(
        &mut self,
        root_checkout: &Path,
        world: &WorldName,
    ) -> Result<Option<WorldRow>, Failure> {
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let candidate = rows
            .worlds
            .iter()
            .find(|row| row.world_name == world.as_str() && row.checkout_path != root_checkout)
            .map(|row| (row.id, row.checkout_path.clone(), row.world_name.clone()));
        let Some((old_id, old_path, old_name)) = candidate else {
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
        if old_path.exists() {
            return Err(Failure::new(
                "world-name-taken",
                format!(
                    "world `{old_name}` is already registered at `{}`, which still exists\nnext: run `slipfork up` in `{}`, or remove that checkout and retry",
                    old_path.display(),
                    old_path.display()
                ),
            ));
        }
        let row = self
            .ledger
            .adopt_checkout(old_id, root_checkout, now_ms())
            .map_err(ledger_failure)?;
        // A supervisor this daemon still owns follows the world to its new checkout, so the
        // next `up` reconciles it instead of spawning a second process group under the same name.
        if let Some(mut owned) = self.worlds.remove(&key_of(&old_path)) {
            owned.rebind(root_checkout);
            self.worlds.insert(key_of(root_checkout), owned);
        }
        let derived = self.host.store_root_for(root_checkout);
        let note = if row.store_root == derived {
            format!(
                "adopted world `{old_name}`: `{}` -> `{}`",
                old_path.display(),
                root_checkout.display()
            )
        } else {
            format!(
                "adopted world `{old_name}`: `{}` -> `{}` (world data stays in `{}`)",
                old_path.display(),
                root_checkout.display(),
                row.store_root.display()
            )
        };
        self.note_adoption(note);
        Ok(Some(row))
    }
}
