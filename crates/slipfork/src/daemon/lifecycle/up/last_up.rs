//! The world's last successful `up`, or `restart` that applied a changed plan, for `status --json`.
//!
//! The marker holds the time the request *began*, taken before it reads the `Forkfile`, so an edit
//! made while the request runs still reads as newer and stays visible. The marker is replaced by a
//! rename, so a reader never sees a partial value. A world without one falls back to its ledger start.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use slipfork_world::{StoreLayout, WorldName};

/// The marker file inside the world's own store folder.
const MARKER: &str = "last-up";
/// The staging name the marker is written under before the rename.
const STAGING: &str = "last-up.tmp";

/// Writes the marker for `world` under `store_root`: the epoch-ms time the request began at.
pub(crate) fn record(store_root: &Path, world: &WorldName, began_ms: i64) -> io::Result<()> {
    let dir = world_dir(store_root, world);
    fs::create_dir_all(&dir)?;
    let staging = dir.join(STAGING);
    fs::write(&staging, began_ms.to_string())?;
    fs::rename(staging, dir.join(MARKER))
}

/// The epoch-ms marker of the world named `world`, `None` when none was recorded or it is unreadable.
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
