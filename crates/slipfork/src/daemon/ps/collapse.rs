//! One identity per world name: collapse duplicate rows before the tree is assembled.

use std::collections::{BTreeMap, BTreeSet};

use slipfork_world::LedgerRows;

use super::{PsWorld, PsWorldState};

/// Collapses rows that share one world name into the single row the daemon owns (or, offline,
/// the one whose checkout still exists), dropping a duplicate row's whole subtree.
///
/// A world has one identity: two rows can only differ by the store they were registered under.
/// The daemon's proven-live row always wins, so a serving world can never render a duplicate.
pub fn collapse_duplicate_worlds(rows: &LedgerRows, built: &mut BTreeMap<i64, PsWorld>) {
    let mut groups: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
    for row in &rows.worlds {
        if built.contains_key(&row.id) {
            groups
                .entry(row.world_name.as_str())
                .or_default()
                .push(row.id);
        }
    }
    let updated: BTreeMap<i64, i64> = rows
        .worlds
        .iter()
        .map(|row| (row.id, row.updated_at_ms))
        .collect();
    let mut dropped: BTreeSet<i64> = BTreeSet::new();
    for ids in groups.values() {
        if ids.len() < 2 {
            continue;
        }
        let keeper = ids.iter().copied().max_by_key(|id| {
            let world = &built[id];
            let live = world.alive && world.state == PsWorldState::Live;
            (
                live,
                world.booting,
                world.project.is_dir(),
                updated.get(id).copied().unwrap_or(0),
            )
        });
        if let Some(keeper) = keeper {
            dropped.extend(ids.iter().copied().filter(|id| *id != keeper));
        }
    }
    let mut children: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    for fork in &rows.forks {
        children
            .entry(fork.parent_id)
            .or_default()
            .push(fork.world_id);
        children
            .entry(fork.root_id)
            .or_default()
            .push(fork.world_id);
    }
    let mut queue: Vec<i64> = dropped.iter().copied().collect();
    while let Some(id) = queue.pop() {
        for kid in children.get(&id).into_iter().flatten() {
            if built.remove(kid).is_some() || dropped.insert(*kid) {
                queue.push(*kid);
            }
        }
    }
    for id in dropped {
        built.remove(&id);
    }
}
