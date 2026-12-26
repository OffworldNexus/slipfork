//! Which store a project's world uses, and whether that store can be used: the one read-only
//! decision the daemon's `up` and `doctor` share.
//!
//! A ledger row records the store its world's data lives in. A row that never went live, holds no
//! data, and records the data-home fallback no mount provides (absent, or not Btrfs) moves onto the
//! store the current mount table derives. The row is the one `up` would adopt for the checkout: the
//! row on it, or the row of the same world name that a moved checkout left behind. Every other row
//! keeps its recorded store and refuses through [`unusable`] when that store cannot be prepared.
//! Nothing here writes the ledger or creates a folder.

use std::io;
use std::path::{Path, PathBuf};

use slipfork_world::{Error as WorldError, LedgerRows, WorldRow, WorldState, is_btrfs_path};

use super::Failure;
use super::image::store_failure::store_failure;
use crate::world::{HostEnv, WorldIdentities};

/// The store one project's world uses, decided from one ledger read and one mount table.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StoreChoice {
    /// The world keeps this store: its recorded store, or the mount-derived one for a project with
    /// no row yet.
    Use(PathBuf),
    /// A stuck family moves from `from` onto `to`; `ids` are the rows to retarget, and `world` is
    /// the root's name for the one note line that says so.
    Rehome {
        world: String,
        from: PathBuf,
        to: PathBuf,
        ids: Vec<i64>,
    },
}

/// The store `root`'s world uses, given every ledger row and the host's current mount table.
pub(crate) fn choose(host: &HostEnv, rows: &LedgerRows, root: &Path) -> StoreChoice {
    let derived = host.store_root_for(root);
    let Some(row) = adopted_row(rows, root) else {
        return StoreChoice::Use(derived);
    };
    if row.store_root == derived {
        return StoreChoice::Use(derived);
    }
    match stuck_family(host, rows, row, &derived) {
        Some(ids) => StoreChoice::Rehome {
            world: row.world_name.clone(),
            from: row.store_root.clone(),
            to: derived,
            ids,
        },
        None => StoreChoice::Use(row.store_root.clone()),
    }
}

/// The refusal for a store that cannot be prepared, or `None` when it is Btrfs and writable.
///
/// Read-only: it probes the store's nearest existing folder and creates nothing. The message is the
/// one `up` prints for the same store, so `doctor` and `up` name the same cause and remedy.
pub(crate) fn unusable(store: &Path) -> Option<Failure> {
    let probe = store.ancestors().find(|path| path.exists())?;
    match is_btrfs_path(probe) {
        Ok(true) if HostEnv::can_write(probe) => None,
        Ok(true) => Some(store_failure(
            store,
            &WorldError::Io {
                action: "create",
                path: probe.to_path_buf(),
                source: io::Error::from(io::ErrorKind::PermissionDenied),
            },
        )),
        Ok(false) => Some(store_failure(
            store,
            &WorldError::NotBtrfs {
                path: store.to_path_buf(),
            },
        )),
        Err(error) => Some(store_failure(store, &error)),
    }
}

/// The refusal text `up` would print for `store`, or `None` when the store is usable.
pub(crate) fn unusable_message(store: &Path) -> Option<String> {
    unusable(store).map(|failure| failure.message)
}

/// The row `up` adopts for `root`, by the rule `adopt_moved` applies: the row on the checkout
/// itself, or else the row of the same world name whose checkout is gone (a moved checkout).
fn adopted_row<'a>(rows: &'a LedgerRows, root: &Path) -> Option<&'a WorldRow> {
    if let Some(row) = rows.worlds.iter().find(|row| row.checkout_path == root) {
        return Some(row);
    }
    let name = WorldIdentities::new(None).name(root, None).ok()?;
    rows.worlds.iter().find(|row| {
        row.world_name == name.as_str() && row.checkout_path != root && !row.checkout_path.exists()
    })
}

/// The ids of `row`'s family, when its recorded store is stuck and every row on it is untouched.
///
/// Stuck means: the derived store is usable, the recorded store is abandoned, and no row recorded
/// on it ever went live or left a world directory behind. A family with data is never returned.
fn stuck_family(
    host: &HostEnv,
    rows: &LedgerRows,
    row: &WorldRow,
    derived: &Path,
) -> Option<Vec<i64>> {
    if !abandoned(host, &row.store_root) || unusable(derived).is_some() {
        return None;
    }
    let mut family: Vec<&WorldRow> = vec![row];
    family.extend(
        rows.forks
            .iter()
            .filter(|fork| fork.root_id == row.id)
            .filter_map(|fork| rows.worlds.iter().find(|world| world.id == fork.world_id)),
    );
    let recorded: Vec<&WorldRow> = family
        .into_iter()
        .filter(|world| world.store_root == row.store_root)
        .collect();
    let untouched = recorded.iter().all(|world| {
        world.started_at_ms.is_none()
            && world.state == WorldState::Stopped
            && !row
                .store_root
                .join("worlds")
                .join(&world.world_name)
                .exists()
            && !derived.join("worlds").join(&world.world_name).exists()
    });
    untouched.then(|| recorded.iter().map(|world| world.id).collect())
}

/// Whether `recorded` is the data-home fallback and no world can live in it: absent, or a folder
/// that is not on Btrfs. Any other store, such as a `<mount>/.slipfork-store` whose mount is gone,
/// may hold a world's data on an unplugged disk, so it is never re-homed.
fn abandoned(host: &HostEnv, recorded: &Path) -> bool {
    if recorded != host.fallback_store() {
        return false;
    }
    match is_btrfs_path(recorded) {
        Ok(on_btrfs) => !on_btrfs,
        Err(WorldError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => true,
        Err(_) => false,
    }
}
