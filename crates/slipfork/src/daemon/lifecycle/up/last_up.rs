//! The world's last successful `up`, recorded beside its data for `status --json`.
//!
//! `up` writes one epoch-millisecond marker after every successful run, idle or reconciled, so a
//! `Forkfile` or `Dockerfile` edit that `up` has applied stops reading as stale. A world without a
//! marker falls back to its ledger start time in `ps`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use slipfork_world::{StoreLayout, WorldName};

use crate::daemon::now_ms;

/// The marker file inside the world's own store folder.
const MARKER: &str = "last-up";

/// Writes the marker for `world` under `store_root`, replacing any earlier one.
pub(crate) fn record(store_root: &Path, world: &WorldName) -> io::Result<()> {
    let dir = world_dir(store_root, world);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join(MARKER), now_ms().to_string())
}

/// The epoch-millisecond marker of the world named `world`, `None` when it never recorded one.
pub(crate) fn read(store_root: &Path, world: &str) -> Option<u64> {
    let name = WorldName::parse(world).ok()?;
    fs::read_to_string(world_dir(store_root, &name).join(MARKER))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn world_dir(store_root: &Path, world: &WorldName) -> PathBuf {
    StoreLayout::at(store_root).world(world)
}
