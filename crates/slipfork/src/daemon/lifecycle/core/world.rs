//! One owned world's supervisor state: booting (spawned, unpublished) or live (published).

use std::path::Path;
use std::process::Child;

use slipfork_world::WorldRow;

/// One owned world: either still booting, or live with its supervisor child.
pub(crate) enum World {
    /// Spawned but not published yet.
    Booting {
        /// Ledger row reserved for this boot.
        row: WorldRow,
        /// Supervisor child owned by the daemon until it publishes.
        child: Child,
    },
    /// Published and reachable through its pod control socket.
    Live {
        /// Durable ledger row.
        row: WorldRow,
        /// Supervisor child, when this daemon spawned it.
        child: Option<Child>,
    },
}

impl World {
    pub(crate) fn name(&self) -> &str {
        &self.row().world_name
    }

    pub(crate) fn row(&self) -> &WorldRow {
        match self {
            Self::Booting { row, .. } | Self::Live { row, .. } => row,
        }
    }

    pub(crate) fn pid(&self) -> Option<u32> {
        self.row()
            .supervisor_pid
            .and_then(|pid| u32::try_from(pid).ok())
    }

    /// Re-points an owned world at the ledger row that just adopted its moved checkout.
    ///
    /// Only the path moves; the boot/live state, child, and every other row field stay exactly
    /// as this daemon proved them, so a running supervisor is reconciled instead of double-booted.
    pub(crate) fn rebind(&mut self, checkout_path: &Path) {
        let row = match self {
            Self::Booting { row, .. } | Self::Live { row, .. } => row,
        };
        row.checkout_path = checkout_path.to_path_buf();
    }

    /// Reaps an exited supervisor without blocking on a live one.
    pub(crate) fn reap_if_exited(self) {
        let child = match self {
            Self::Booting { child, .. } => Some(child),
            Self::Live { child, .. } => child,
        };
        if let Some(mut child) = child {
            let _ = child.try_wait();
        }
    }
}
