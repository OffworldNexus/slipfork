//! The Btrfs journey, end to end on real subvolumes in a private store: a checkout that moved
//! adopts its row and keeps the private store, the root serves, a live fork refuses `down`, a
//! serving root refuses `drop`, `down` keeps the data with its one remedy, and `drop` destroys the
//! family's data and rows.
//!
//! Feature `live` only (`make live-test`, which provisions `SLIPFORK_TEST_ROOT` on a Btrfs mount).
//! The store is `<scratch>/store`, never the host's mount-derived store, and the world name is
//! unique to the scratch root.

#[path = "support/dead_root.rs"]
mod dead_root;

use std::fs;

use dead_root::{
    Scratch, btrfs_base, checkout, git_checkout, named_rows, register, run, status_world, text,
};
use serde_json::Value;
use slipfork_world::is_subvolume_path;

#[test]
fn btrfs_journey_adopts_refuses_keeps_then_drops() {
    let base = btrfs_base().expect(
        "the Btrfs journey fails closed: set SLIPFORK_TEST_ROOT to a Btrfs scratch root \
         (next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test)",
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
    assert!(
        is_subvolume_path(&data).unwrap_or(false),
        "the world has data"
    );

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
    assert!(
        is_subvolume_path(&data).unwrap_or(false),
        "a refusal keeps the data"
    );

    // Stop the fork and drop its leftovers, then `down` the root: stopped, data kept, one remedy.
    let stop_fork = run(&root, &root, &["down", "bonjour"]);
    assert_eq!(stop_fork.status.code(), Some(0), "{}", text(&stop_fork));
    let drop_fork = run(&root, &root, &["drop", "bonjour"]);
    assert_eq!(drop_fork.status.code(), Some(0), "{}", text(&drop_fork));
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
    assert!(
        is_subvolume_path(&data).unwrap_or(false),
        "`down` keeps the data"
    );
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
    assert!(
        !is_subvolume_path(&data).unwrap_or(false),
        "drop destroys the data"
    );
    assert!(named_rows(&state, &name).is_empty(), "drop removes the row");
}
