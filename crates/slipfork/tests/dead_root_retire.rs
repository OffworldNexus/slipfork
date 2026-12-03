//! A root whose checkout is gone: dead rows are retired, never adopted into; `down` never destroys
//! data; `drop` destroys a missing root's family.
//!
//! Real disk and the real `slipfork` binary, no mocks. Every test owns one scratch root with its
//! own store, state, and runtime folder, and tears it all down even when an assertion fails. The
//! scratch root lives on `/var/tmp` (or `/dev/shm` when `/var/tmp` is Btrfs), so every refusal here
//! runs on every host. The Btrfs journey is in `dead_root_btrfs.rs` (feature `live`).
//! Run as a non-root user: the unreadable-store test relies on a 0o000 folder binding this user.

#[path = "support/daemon_reap.rs"]
#[allow(dead_code)]
mod daemon_reap;
#[path = "support/dead_root.rs"]
mod dead_root;
#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;

use dead_root::{Scratch, checkout, dead_hello, named_rows, plain_base, register, run, text};

/// A same-name checkout's `up` retires the dead row instead of adopting it.
#[test]
fn adopting_a_dead_root_retires_it_before_the_fresh_boot() {
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    let dead_store = dead_hello(&scratch);

    let new = root.join("b/hello");
    checkout(&new);
    let up = run(&root, &new, &["up"]);
    let out = text(&up);
    assert!(!out.contains("adopted world"), "no adoption: {out}");
    assert!(
        out.contains("retired `hello`: its checkout"),
        "one informational retire line: {out}"
    );
    assert!(
        !out.contains(&format!("store: `{}`", dead_store.display())),
        "the fresh boot never fails against the dead store: {out}"
    );
    let owned = named_rows(&scratch.state(), "hello");
    assert_eq!(owned.len(), 1, "exactly one `hello` row: {owned:?}");
    assert_eq!(
        owned[0].0,
        new.display().to_string(),
        "the new checkout owns it"
    );
    assert_ne!(
        owned[0].1, dead_store,
        "the new row never binds the dead store"
    );
}

/// A root whose store sits behind an unreadable folder refuses `up` and `down`, keeping its row.
#[test]
fn an_unreadable_store_refuses_up_and_down_and_keeps_the_row() {
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    let locked = root.join("locked");
    let store = locked.join(".slipfork-store");
    fs::create_dir_all(&store).expect("create the store folder");
    scratch.lock(&locked);
    assert!(
        fs::metadata(&store).is_err(),
        "the lock must bind: run this test as a non-root user (root reads 0o000 folders)"
    );
    let old = root.join("a/hello");
    checkout(&old);
    register(&scratch.state(), "hello", &old, &store);
    fs::remove_dir_all(&old).expect("the old checkout vanishes");

    let new = root.join("b/hello");
    checkout(&new);
    let up = run(&root, &new, &["up"]);
    let out = text(&up);
    // `up` observes every row's store before it boots, so the unreadable folder refuses there.
    assert_eq!(up.status.code(), Some(1), "{out}");
    assert!(out.contains("Permission denied"), "{out}");
    assert_eq!(
        named_rows(&scratch.state(), "hello").len(),
        1,
        "the row survives: {out}"
    );

    let down = run(&root, &root, &["down", "hello"]);
    let out = text(&down);
    assert_eq!(down.status.code(), Some(1), "{out}");
    assert!(
        out.contains("Permission denied") || out.contains("cannot read the store"),
        "{out}"
    );
    assert_eq!(
        named_rows(&scratch.state(), "hello").len(),
        1,
        "`down` keeps the row: {out}"
    );
    assert!(
        fs::metadata(&store).is_err(),
        "nothing was changed under the lock"
    );
    let _ = fs::set_permissions(&locked, Permissions::from_mode(0o755));
}

/// `down` on a root whose checkout and store are both gone removes its row.
#[test]
fn down_removes_a_root_whose_checkout_and_store_are_gone() {
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    dead_hello(&scratch);

    let down = run(&root, &root, &["down", "hello"]);
    let out = text(&down);
    assert_eq!(down.status.code(), Some(0), "{out}");
    assert!(
        out.contains("✓ Removed hello (checkout and store gone)"),
        "{out}"
    );
    assert!(
        named_rows(&scratch.state(), "hello").is_empty(),
        "the row is gone"
    );
}

/// `down` refuses while the root's store folder exists but its disk is not mounted.
#[test]
fn down_refuses_a_store_whose_disk_is_unmounted() {
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    let mount = root.join("mnt");
    fs::create_dir_all(&mount).expect("the mount point exists, the disk is not mounted");
    let old = root.join("a/hello");
    checkout(&old);
    register(
        &scratch.state(),
        "hello",
        &old,
        &mount.join(".slipfork-store"),
    );
    fs::remove_dir_all(&old).expect("the old checkout vanishes");

    let down = run(&root, &root, &["down", "hello"]);
    let out = text(&down);
    assert_eq!(down.status.code(), Some(1), "{out}");
    assert!(out.contains("is missing but its folder"), "{out}");
    assert!(out.contains("next: mount the filesystem"), "{out}");
    assert_eq!(
        named_rows(&scratch.state(), "hello").len(),
        1,
        "the row survives: {out}"
    );
}

/// A store that is a plain folder, not Btrfs, refuses `down` and keeps the row.
#[test]
fn down_refuses_a_store_that_is_not_btrfs() {
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    let store = root.join("plain/.slipfork-store");
    fs::create_dir_all(&store).expect("a plain store folder");
    let old = root.join("a/hello");
    checkout(&old);
    register(&scratch.state(), "hello", &old, &store);
    fs::remove_dir_all(&old).expect("the old checkout vanishes");

    let down = run(&root, &root, &["down", "hello"]);
    let out = text(&down);
    assert_eq!(down.status.code(), Some(1), "{out}");
    assert!(out.contains("is not on Btrfs"), "{out}");
    assert_eq!(
        named_rows(&scratch.state(), "hello").len(),
        1,
        "the row survives: {out}"
    );
}

/// `drop` of a root whose checkout is present keeps the existing refusal.
#[test]
fn drop_keeps_refusing_a_root_with_a_checkout() {
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    let present = root.join("a/hello");
    checkout(&present);
    register(
        &scratch.state(),
        "hello",
        &present,
        &root.join("gone/.slipfork-store"),
    );

    let drop = run(&root, &root, &["drop", "hello"]);
    let out = text(&drop);
    assert_eq!(drop.status.code(), Some(1), "{out}");
    assert!(
        out.contains("is a root world; drop only removes forks"),
        "{out}"
    );
    assert!(present.is_dir(), "the checkout is never touched");
    assert_eq!(named_rows(&scratch.state(), "hello").len(), 1);
}

/// `drop` of a root whose checkout is gone deletes its row and reports the family it removed.
#[test]
fn drop_removes_a_root_whose_checkout_is_gone() {
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    dead_hello(&scratch);

    let drop = run(&root, &root, &["drop", "hello"]);
    let out = text(&drop);
    assert_eq!(drop.status.code(), Some(0), "{out}");
    assert!(
        out.contains("✓ Dropped hello (checkout missing; forks and data deleted)"),
        "{out}"
    );
    assert!(
        named_rows(&scratch.state(), "hello").is_empty(),
        "the row is gone"
    );
}
