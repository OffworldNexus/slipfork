//! Reboot claims: one per project, opened when `up`/`restart` detaches a live world and closed when
//! that boot ends. A followed `logs -f` reads them to tell a reboot from a world that simply
//! stopped, and to tell a boot that failed from one that came back up.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Per-project reboot counters.
#[derive(Debug, Default)]
struct Reboot {
    started: u64,
    open: u32,
    /// Whether the newest closed reboot's boot failed (an unsettled claim counts as failed).
    failed: bool,
}

type Table = BTreeMap<String, Reboot>;

/// The daemon's reboot table, shared by every serving thread and by each open claim.
#[derive(Debug, Default)]
pub(crate) struct Reboots {
    table: Arc<Mutex<Table>>,
}

/// One project's reboot state at one instant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Epoch {
    /// Reboots begun for this project since the daemon started.
    pub(crate) started: u64,
    /// Whether a reboot is in flight: its boot has not finished yet.
    pub(crate) open: bool,
    /// Whether the newest closed reboot's boot failed.
    pub(crate) failed: bool,
}

/// An open reboot. Dropping it closes the reboot; only a claim settled with success counts as a
/// boot that came back up.
#[must_use = "dropping the claim closes the reboot"]
#[derive(Debug)]
pub(crate) struct RebootClaim {
    table: Arc<Mutex<Table>>,
    key: String,
    ok: bool,
}

impl Reboots {
    /// Opens a reboot for `key`. Take it before the live world detaches, so a follower whose stream
    /// ends because of that detach already sees the reboot open.
    pub(crate) fn claim(&self, key: &str) -> RebootClaim {
        {
            let mut table = lock(&self.table);
            let entry = table.entry(key.to_owned()).or_default();
            entry.started += 1;
            entry.open += 1;
        }
        RebootClaim {
            table: Arc::clone(&self.table),
            key: key.to_owned(),
            ok: false,
        }
    }

    /// The project's reboot state now.
    pub(crate) fn epoch(&self, key: &str) -> Epoch {
        let table = lock(&self.table);
        table.get(key).map_or_else(Epoch::default, |entry| Epoch {
            started: entry.started,
            open: entry.open > 0,
            failed: entry.failed,
        })
    }
}

impl RebootClaim {
    /// Records whether the boot came back up. The claim still closes when it drops.
    pub(crate) fn settle(mut self, ok: bool) {
        self.ok = ok;
    }
}

impl Drop for RebootClaim {
    fn drop(&mut self) {
        if let Some(entry) = lock(&self.table).get_mut(&self.key) {
            entry.open = entry.open.saturating_sub(1);
            entry.failed = !self.ok;
        }
    }
}

/// The table lock. A poisoned table still holds correct counters, so the guard is taken anyway.
fn lock(table: &Mutex<Table>) -> MutexGuard<'_, Table> {
    table.lock().unwrap_or_else(PoisonError::into_inner)
}
