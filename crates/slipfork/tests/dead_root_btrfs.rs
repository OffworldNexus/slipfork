//! The Btrfs journey, end to end on real subvolumes in a private store: a checkout that moved
//! adopts its row and keeps the private store, the root serves, a live fork refuses `down`, a
//! serving root refuses `drop`, `down` keeps the data with its one remedy, and `drop` destroys the
//! family's data and rows.
//!
//! Feature `live` only (`make live-test`, which provisions `SLIPFORK_TEST_ROOT` on a Btrfs mount).
//! The store is `<scratch>/store`, never the host's mount-derived store, and the world name is
//! unique to the scratch root.

#[path = "support/spawn.rs"]
mod spawn;

#[path = "support/daemon_reap.rs"]
#[allow(dead_code)]
mod daemon_reap;
#[path = "support/dead_root.rs"]
mod dead_root;
#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use dead_root::{
    Scratch, checkout, git_checkout, is_btrfs, named_rows, register, run, status_world, text,
};
use serde_json::Value;
use slipfork_world::{Error as WorldError, ForkName, StoreLayout, WorldName, is_subvolume_path};

/// The Btrfs scratch base: `SLIPFORK_TEST_ROOT`, else `/var/tmp`. Read here, once per test file.
fn scratch_base() -> PathBuf {
    std::env::var_os("SLIPFORK_TEST_ROOT").map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from)
}

/// Whether `path` is a live subvolume. A path that is gone (`NotFound`) is destroyed, so `false`;
/// any other probe error is a failed probe and panics, never counted as destroyed.
fn exists_as_subvolume(path: &Path) -> bool {
    match is_subvolume_path(path) {
        Ok(present) => present,
        Err(WorldError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => false,
        Err(error) => panic!("probe {}: {error}", path.display()),
    }
}

#[test]
fn btrfs_journey_adopts_refuses_keeps_then_drops() {
    let base = scratch_base();
    assert!(
        is_btrfs(&base),
        "the Btrfs journey fails closed: set SLIPFORK_TEST_ROOT to a Btrfs scratch root \
         (next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test)"
    );
    let scratch = Scratch::new(&base);
    let root = scratch.root().to_path_buf();
    let state = scratch.state();
    let name = scratch.world_name();
    let store = root.join("store");
    fs::create_dir_all(&store).expect("the private store folder");
    let data = store.join("worlds").join(&name);

    // A checkout moves: the row keeps its private Btrfs store, and the new checkout serves.
    let old = root.join("a").join(&name);
    checkout(&old);
    register(&state, &name, &old, &store);
    fs::remove_dir_all(&old).expect("the old checkout vanishes");
    let new = root.join("b").join(&name);
    git_checkout(&new);
    let up = run(&root, &new, &["up"]);
    let out = text(&up);
    assert_eq!(up.status.code(), Some(0), "{out}");
    assert!(out.contains(&format!("adopted world `{name}`")), "{out}");
    let listed = status_world(&root, &name);
    assert_eq!(listed["alive"], Value::Bool(true), "{listed}");
    assert_eq!(
        listed["project"],
        Value::String(new.display().to_string()),
        "{listed}"
    );
    let owned = named_rows(&state, &name);
    assert_eq!(owned.len(), 1, "one ledger row: {owned:?}");
    assert_eq!(owned[0].1, store, "the adopted row keeps its private store");
    assert!(exists_as_subvolume(&data), "the world has data");

    // A live fork: the checkout vanishes with the serving root and its fork.
    let fork = run(&root, &new, &["fork", "bonjour"]);
    assert_eq!(fork.status.code(), Some(0), "{}", text(&fork));
    fs::remove_dir_all(&new).expect("the live checkout vanishes");
    let refused = run(&root, &root, &["drop", &name]);
    let out = text(&refused);
    assert_eq!(refused.status.code(), Some(1), "{out}");
    assert!(out.contains("is still running"), "{out}");
    assert!(
        out.contains(&format!("next: run `slipfork down {name}`")),
        "{out}"
    );
    let blocked = run(&root, &root, &["down", &name]);
    let out = text(&blocked);
    assert_eq!(blocked.status.code(), Some(1), "{out}");
    assert!(out.contains("fork `bonjour` of"), "{out}");
    assert!(
        out.contains("next: run `slipfork down bonjour` first"),
        "{out}"
    );
    assert!(exists_as_subvolume(&data), "a refusal keeps the data");

    // The owner's checkout comes back at its path, so its fork is stopped and dropped from there.
    git_checkout(&new);
    let stop_fork = run(&root, &new, &["down", "bonjour"]);
    assert_eq!(stop_fork.status.code(), Some(0), "{}", text(&stop_fork));

    // A sibling project's directory never drops this fork: the refusal names the owner, and the
    // fork's subvolume and row are untouched.
    let fork_name = ForkName::parse("bonjour").expect("a valid fork name");
    let root_world = WorldName::parse(&name).expect("a valid root name");
    let fork_world = StoreLayout::fork_world_name(&root_world, &fork_name);
    let fork_data = StoreLayout::at(&store).fork_world(&root_world, &fork_name);
    let foreign_dir = root.join("h").join("hello");
    checkout(&foreign_dir);
    let foreign = run(&root, &foreign_dir, &["drop", "bonjour"]);
    let out = text(&foreign);
    assert_ne!(foreign.status.code(), Some(0), "{out}");
    assert!(
        out.contains(&format!(
            "fork `bonjour` belongs to `{}`, not this project",
            new.display()
        )),
        "{out}"
    );
    assert!(
        exists_as_subvolume(&fork_data),
        "a refused drop keeps the data"
    );
    assert_eq!(
        named_rows(&state, &fork_world.to_string()).len(),
        1,
        "a refused drop keeps the fork row: {out}"
    );

    // The owner drops its own fork, then its checkout vanishes again, as the rest of the journey
    // expects; the root is stopped with its data kept.
    let drop_fork = run(&root, &new, &["drop", "bonjour"]);
    assert_eq!(drop_fork.status.code(), Some(0), "{}", text(&drop_fork));
    fs::remove_dir_all(&new).expect("the owner checkout vanishes again");
    let down = run(&root, &root, &["down", &name]);
    let out = text(&down);
    assert_eq!(down.status.code(), Some(0), "{out}");
    assert!(out.contains(&format!("✓ Stopped {name}")), "{out}");
    assert!(
        out.contains(&format!(
            "next: restore the checkout, or run `slipfork drop {name}` to delete it and its data"
        )),
        "{out}"
    );
    assert!(exists_as_subvolume(&data), "`down` keeps the data");
    assert_eq!(named_rows(&state, &name).len(), 1, "`down` keeps the row");

    // `drop` deletes the data and every row of the family.
    let drop = run(&root, &root, &["drop", &name]);
    let out = text(&drop);
    assert_eq!(drop.status.code(), Some(0), "{out}");
    assert!(
        out.contains(&format!(
            "✓ Dropped {name} (checkout missing; forks and data deleted)"
        )),
        "{out}"
    );
    assert!(!exists_as_subvolume(&data), "drop destroys the data");
    assert!(named_rows(&state, &name).is_empty(), "drop removes the row");
}

/// A fork whose checkout vanished: `down` settles its row and keeps its Btrfs subvolume, and only
/// the fork drop path (`drop`) destroys the subvolume and the row.
#[test]
fn a_gone_fork_keeps_its_subvolume_through_down_and_drop_destroys_it() {
    let base = scratch_base();
    assert!(
        is_btrfs(&base),
        "the gone-fork journey fails closed: set SLIPFORK_TEST_ROOT to a Btrfs scratch root \
         (next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test)"
    );
    let scratch = Scratch::new(&base);
    let root = scratch.root().to_path_buf();
    let state = scratch.state();
    let name = scratch.world_name();
    let store = root.join("store");
    fs::create_dir_all(&store).expect("the private store folder");
    let root_world = WorldName::parse(&name).expect("a valid root name");
    let fork_name = ForkName::parse("bonjour").expect("a valid fork name");
    let fork_world = StoreLayout::fork_world_name(&root_world, &fork_name);
    let fork_data = StoreLayout::at(&store).fork_world(&root_world, &fork_name);

    // The root serves from a moved checkout, then forks `bonjour`, which `down` stops.
    let old = root.join("a").join(&name);
    checkout(&old);
    register(&state, &name, &old, &store);
    fs::remove_dir_all(&old).expect("the old checkout vanishes");
    let new = root.join("b").join(&name);
    git_checkout(&new);
    let up = run(&root, &new, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    let fork = run(&root, &new, &["fork", "bonjour"]);
    assert_eq!(fork.status.code(), Some(0), "{}", text(&fork));
    let stop = run(&root, &root, &["down", "bonjour"]);
    assert_eq!(stop.status.code(), Some(0), "{}", text(&stop));

    // The fork's checkout vanishes while its row and subvolume remain: a gone fork.
    let fork_row = named_rows(&state, &fork_world.to_string());
    assert_eq!(fork_row.len(), 1, "one fork row: {fork_row:?}");
    fs::remove_dir_all(&fork_row[0].0).expect("the fork checkout vanishes");
    assert!(exists_as_subvolume(&fork_data), "the fork has data");

    // `down` settles the gone fork without destroying its subvolume, and names the drop remedy.
    let down = run(&root, &root, &["down", "bonjour"]);
    let out = text(&down);
    assert_eq!(down.status.code(), Some(0), "{out}");
    assert!(
        out.contains("next: run `slipfork drop bonjour` to delete it and its data"),
        "{out}"
    );
    assert!(
        exists_as_subvolume(&fork_data),
        "`down` never destroys a fork's data"
    );
    assert_eq!(
        named_rows(&state, &fork_world.to_string()).len(),
        1,
        "`down` keeps the fork row: {out}"
    );

    // `drop` runs the fork drop path from the owner's directory: the subvolume and the row are both
    // destroyed.
    let drop = run(&root, &new, &["drop", "bonjour"]);
    assert_eq!(drop.status.code(), Some(0), "{}", text(&drop));
    assert!(
        !exists_as_subvolume(&fork_data),
        "the drop path destroys the fork's subvolume"
    );
    assert!(
        named_rows(&state, &fork_world.to_string()).is_empty(),
        "the drop path removes the fork row"
    );
}

/// A fork whose owner root checkout is gone, on a real Btrfs subvolume: `drop <fork>` from another
/// project takes the subvolume-delete branch, destroys the subvolume and the fork row, and keeps the
/// root row.
#[test]
fn drop_of_a_fork_whose_owner_checkout_is_gone_deletes_its_subvolume() {
    let base = scratch_base();
    assert!(
        is_btrfs(&base),
        "the owner-gone fork journey fails closed: set SLIPFORK_TEST_ROOT to a Btrfs scratch root \
         (next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test)"
    );
    let scratch = Scratch::new(&base);
    let root = scratch.root().to_path_buf();
    let state = scratch.state();
    let name = scratch.world_name();
    let store = root.join("store");
    fs::create_dir_all(&store).expect("the private store folder");
    let root_world = WorldName::parse(&name).expect("a valid root name");
    let fork_name = ForkName::parse("bonjour").expect("a valid fork name");
    let fork_world = StoreLayout::fork_world_name(&root_world, &fork_name);
    let fork_data = StoreLayout::at(&store).fork_world(&root_world, &fork_name);

    // The root serves from a moved checkout, then forks `bonjour`, which `down` stops.
    let old = root.join("a").join(&name);
    checkout(&old);
    register(&state, &name, &old, &store);
    fs::remove_dir_all(&old).expect("the old checkout vanishes");
    let new = root.join("b").join(&name);
    git_checkout(&new);
    let up = run(&root, &new, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    let fork = run(&root, &new, &["fork", "bonjour"]);
    assert_eq!(fork.status.code(), Some(0), "{}", text(&fork));
    let stop = run(&root, &root, &["down", "bonjour"]);
    assert_eq!(stop.status.code(), Some(0), "{}", text(&stop));
    assert!(exists_as_subvolume(&fork_data), "the fork has data");
    assert_eq!(
        named_rows(&state, &fork_world.to_string()).len(),
        1,
        "one fork row before the drop"
    );

    // The owner's checkout vanishes: no project owns the fork any more, so the ledger row names it.
    fs::remove_dir_all(&new).expect("the owner checkout vanishes");
    let elsewhere = root.join("h").join("hello");
    checkout(&elsewhere);
    let drop = run(&root, &elsewhere, &["drop", "bonjour"]);
    let out = text(&drop);
    assert_eq!(drop.status.code(), Some(0), "{out}");
    assert!(out.contains("✓ Dropped bonjour ("), "{out}");
    assert!(
        !exists_as_subvolume(&fork_data),
        "the owner-gone drop destroys the fork's subvolume: {out}"
    );
    assert!(
        named_rows(&state, &fork_world.to_string()).is_empty(),
        "the owner-gone drop removes the fork row: {out}"
    );
    assert_eq!(
        named_rows(&state, &name).len(),
        1,
        "the root row stays: {out}"
    );
}
