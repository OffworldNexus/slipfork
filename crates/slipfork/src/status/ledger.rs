//! The daemonless ledger reader behind `status`/`ps` (`specs/03` §7.5).
//!
//! No daemon answers, so nothing may be converged or written: this opens `state.db` read-only,
//! projects the rows the ledger already owns through the shared [`assemble_reply`] tree, and hands
//! the pure renderer the same typed `PsReply` the daemon would send. Nothing can be proven live
//! without a supervisor, so every row renders grey (`meta`) `○`; only a row the ledger itself
//! settled `broken` carries the one `!` remedy, and a row a crashed `drop` left `deleting` renders
//! as one grey `deleting` row. Duplicate rows sharing a world name collapse to one.

use std::collections::BTreeMap;
use std::path::Path;

use slipfork_world::{ForkLedger, LedgerError, LedgerRows, WorldState};

use crate::ps::{
    PsReply, PsWorld, PsWorldState, assemble_reply, checkout_problem, collapse_duplicate_worlds,
    lineage, with_remedy,
};

/// Reads the on-disk ledger as the typed `ps` schema; a missing `state.db` is an empty reply.
///
/// # Errors
///
/// Returns the ledger diagnostic (a pending or newer schema, an unreadable database) so the caller
/// can print one line and its remedy.
pub fn offline(state_dir: &Path) -> Result<PsReply, LedgerError> {
    let ledger = ForkLedger::open_reader(state_dir)?;
    let rows = ledger.list()?;
    let identities: BTreeMap<i64, Vec<String>> = ledger
        .fork_owners()?
        .into_iter()
        .map(|owners| (owners.world_id, owners.identities))
        .collect();
    Ok(reply(&rows, &identities))
}

/// Projection of settled ledger rows: no supervisor can be proven, so nothing is `live`.
///
/// Only a row the ledger settled `broken` renders that way; a stopped world with a vanished
/// checkout is still just stopped (`specs/03` §7.5), so the user's own `down` actually clears it.
fn reply(rows: &LedgerRows, identities: &BTreeMap<i64, Vec<String>>) -> PsReply {
    let fork_names: BTreeMap<i64, String> = rows
        .forks
        .iter()
        .map(|fork| (fork.world_id, fork.name.clone()))
        .collect();
    let mut built: BTreeMap<i64, PsWorld> = BTreeMap::new();
    for row in &rows.worlds {
        // A `creating` row is a boot the daemon has not settled, so it is not listed offline.
        if row.state == WorldState::Creating {
            continue;
        }
        let fork = fork_names.get(&row.id).map(String::as_str);
        let mut world = PsWorld::stopped(&row.checkout_path, &row.world_name, fork);
        if row.state == WorldState::Deleting {
            world.state = PsWorldState::Deleting;
        } else if row.state == WorldState::Broken {
            let problem = row
                .problem
                .clone()
                .unwrap_or_else(|| checkout_problem(fork, &row.world_name));
            world.problem = Some(with_remedy(&problem, fork, &row.world_name));
            world.state = PsWorldState::Broken;
        }
        world.lineage = lineage(rows, row.id);
        // Only a fork has an owner record, so a root row carries no identities and prints none.
        world.identities = identities.get(&row.id).cloned();
        built.insert(row.id, world);
    }
    collapse_duplicate_worlds(rows, &mut built);
    assemble_reply(rows, built)
}
