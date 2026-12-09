//! A root whose checkout is gone: dead rows are retired, never adopted into; `down` never destroys
//! data; `drop` destroys a missing root's family.
//!
//! Real disk and the real `slipfork` binary, no mocks. Every test owns one scratch root with its
//! own store, state, and runtime folder, and tears it all down even when an assertion fails. The
//! scratch root lives on `/var/tmp` (or `/dev/shm` when `/var/tmp` is Btrfs), so every refusal here
//! runs on every host. The Btrfs journey is in `dead_root_btrfs.rs` (feature `live`).
//! Run as a non-root user: the unreadable-store test relies on a 0o000 folder binding this user.

#[path = "support/spawn.rs"]
mod spawn;

#[path = "support/daemon_reap.rs"]
#[allow(dead_code)]
mod daemon_reap;
#[path = "support/dead_root.rs"]
mod dead_root;
#[path = "dead_root/fork_owner.rs"]
mod fork_owner;
#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use dead_root::{
    NOW, Scratch, checkout, dead_hello, lab, ledger, named_rows, plain_base, register_root_at,
    rows, run, runtime_of, text,
};
use slipfork_world::{ChainEntry, ForkName, ForkRequest, RootRequest, WorldName};

/// A same-name checkout off Btrfs is refused before any registry change: the dead row keeps its
/// checkout and its store, and nothing is retired or booted. The retire path itself runs on Btrfs
/// in `dead_root_btrfs` (feature `live`).
#[test]
fn a_refused_off_btrfs_checkout_leaves_the_dead_row_unchanged() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    let dead_store = dead_hello(&scratch);
    let dead_checkout = root.join("a/hello");

    let new = root.join("b/hello");
    checkout(&new);
    let up = run(&root, &new, &["up"]);
    let out = text(&up);
    assert_eq!(up.status.code(), Some(1), "{out}");
    assert!(
        out.contains(&format!("`{}` is not on Btrfs", new.display())),
        "the refusal names the new checkout and its cause: {out}"
    );
    assert_eq!(out.matches("next:").count(), 1, "one remedy: {out}");
    assert!(
        !out.contains("adopted world") && !out.contains("retired `hello`"),
        "a refused checkout changes nothing in the registry: {out}"
    );
    let owned = named_rows(&scratch.state(), "hello");
    assert_eq!(
        owned,
        vec![(dead_checkout.display().to_string(), dead_store)],
        "the dead row still names its old checkout and store"
    );
}

/// A root whose store sits behind an unreadable folder refuses `up` and `down`, keeping its row.
#[test]
fn an_unreadable_store_refuses_up_and_down_and_keeps_the_row() {
    let _lab = lab();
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
    register_root_at(&scratch, "hello", &old, &store);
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
    let _lab = lab();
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
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    let mount = root.join("mnt");
    fs::create_dir_all(&mount).expect("the mount point exists, the disk is not mounted");
    let old = root.join("a/hello");
    checkout(&old);
    register_root_at(&scratch, "hello", &old, &mount.join(".slipfork-store"));
    fs::remove_dir_all(&old).expect("the old checkout vanishes");

    let down = run(&root, &root, &["down", "hello"]);
    let out = text(&down);
    assert_eq!(down.status.code(), Some(1), "{out}");
    assert!(out.contains("is missing but its folder"), "{out}");
    let store = mount.join(".slipfork-store");
    let remedy = format!(
        "next: mount the filesystem that holds `{}`, then retry `slipfork down`",
        store.display()
    );
    assert!(
        out.contains(&remedy),
        "the full remedy line names the store and the verb: {out}"
    );
    assert_eq!(
        named_rows(&scratch.state(), "hello").len(),
        1,
        "the row survives: {out}"
    );
}

/// A store that is a plain folder, not Btrfs, refuses `down` and keeps the row.
#[test]
fn down_refuses_a_store_that_is_not_btrfs() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    let store = root.join("plain/.slipfork-store");
    fs::create_dir_all(&store).expect("a plain store folder");
    let old = root.join("a/hello");
    checkout(&old);
    register_root_at(&scratch, "hello", &old, &store);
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
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    fs::create_dir_all(root.join(".slipfork")).expect("the project record");
    let present = root.join("a/hello");
    checkout(&present);
    register_root_at(
        &scratch,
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
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();
    fs::create_dir_all(root.join(".slipfork")).expect("the project record");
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

/// Registers `notes` as a root whose checkout is `a/notes` and whose store folder is never
/// created. Returns the checkout path and the root's row id.
fn register_notes(scratch: &Scratch) -> (PathBuf, i64) {
    register_notes_at(scratch, &scratch.root().join("gone/.slipfork-store"))
}

/// Registers `notes` as a root whose checkout is `a/notes` and whose store is `store`.
fn register_notes_at(scratch: &Scratch, store: &Path) -> (PathBuf, i64) {
    let checkout_path = scratch.root().join("a/notes");
    checkout(&checkout_path);
    let row = ledger(scratch)
        .register_root(RootRequest {
            name: WorldName::parse("notes").expect("valid name"),
            checkout_path: checkout_path.clone(),
            store_root: store.to_path_buf(),
            now_ms: NOW,
        })
        .expect("register the root");
    (checkout_path, row.id)
}

/// Adds a fork `name` of the root `root_id` to the ledger, as `fork` leaves it before its boot.
/// Returns the fork's world row id.
fn add_fork(scratch: &Scratch, root_id: i64, name: &str) -> i64 {
    ledger(scratch)
        .begin_fork(ForkRequest {
            root_id,
            parent_id: root_id,
            name: ForkName::parse(name).expect("valid fork name"),
            runtime_dir: runtime_of(scratch.root()),
            branch: name.to_owned(),
            now_ms: NOW,
        })
        .expect("begin the fork row")
        .world_id
}

/// A second project, `hello`, that owns the current directory: `drop notes` runs from inside it,
/// the way a user drops another root's world from their own project. Returns its checkout.
fn other_project(scratch: &Scratch) -> PathBuf {
    let hello = scratch.root().join("h/hello");
    checkout(&hello);
    register_root_at(
        scratch,
        "hello",
        &hello,
        &scratch.root().join("gone/.slipfork-store"),
    );
    hello
}

/// `drop <root>` from another project removes a root with a dropped fork in its history once its
/// checkout is gone, and `ps` stops listing it.
#[test]
fn drop_removes_a_root_with_a_dropped_fork_whose_checkout_is_gone() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let (checkout_path, root_id) = register_notes(&scratch);
    let fork = add_fork(&scratch, root_id, "try-it");
    ledger(&scratch)
        .delete_world_row(fork)
        .expect("the fork is dropped");
    fs::remove_dir_all(&checkout_path).expect("the root checkout vanishes");
    let project = other_project(&scratch);

    let drop = run(scratch.root(), &project, &["drop", "notes"]);
    let out = text(&drop);
    assert_eq!(drop.status.code(), Some(0), "{out}");
    assert!(
        out.contains("✓ Dropped notes (checkout missing; forks and data deleted)"),
        "{out}"
    );
    assert!(
        named_rows(&scratch.state(), "notes").is_empty(),
        "the root row is gone"
    );
    let ps = text(&run(scratch.root(), &project, &["ps"]));
    assert!(!ps.contains("notes"), "ps no longer lists it: {ps}");
}

/// `drop <root>` from another project removes a root whose stopped fork is still registered: the
/// family leaves the ledger in one go.
#[test]
fn drop_removes_a_root_whose_stopped_fork_is_still_registered() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let (checkout_path, root_id) = register_notes(&scratch);
    let fork = add_fork(&scratch, root_id, "try-it");
    ledger(&scratch)
        .mark_stopped(fork, NOW)
        .expect("the fork is stopped");
    fs::remove_dir_all(&checkout_path).expect("the root checkout vanishes");
    let project = other_project(&scratch);

    let drop = run(scratch.root(), &project, &["drop", "notes"]);
    let out = text(&drop);
    assert_eq!(drop.status.code(), Some(0), "{out}");
    assert!(
        out.contains("✓ Dropped notes (checkout missing; forks and data deleted)"),
        "{out}"
    );
    assert!(
        named_rows(&scratch.state(), "notes").is_empty(),
        "the root row is gone"
    );
    assert!(
        rows(&scratch.state())
            .worlds
            .iter()
            .all(|row| row.world_name != "try-it--notes"),
        "the stopped fork's row is gone too"
    );
    let ps = text(&run(scratch.root(), &project, &["ps"]));
    assert!(!ps.contains("notes"), "ps no longer lists it: {ps}");
}

/// Registers `name` as a fork of the root at `root_checkout` with `checkout` as its checkout. The
/// daemon's own chain registration writes the row, so the checkout may sit anywhere on disk.
/// Returns the fork's row id.
fn register_fork_at(
    scratch: &Scratch,
    store: &Path,
    root_checkout: &Path,
    checkout: &Path,
    name: &str,
) -> i64 {
    ledger(scratch)
        .ensure_chain(
            store.to_path_buf(),
            vec![
                ChainEntry {
                    world_name: WorldName::parse("notes").expect("valid name"),
                    checkout_path: root_checkout.to_path_buf(),
                    fork: None,
                },
                ChainEntry {
                    world_name: WorldName::parse(&format!("{name}--notes")).expect("valid name"),
                    checkout_path: checkout.to_path_buf(),
                    fork: Some(ForkName::parse(name).expect("valid fork name")),
                },
            ],
            NOW,
        )
        .expect("register the fork chain")
        .id
}

/// A stopped fork `x` of `notes` whose checkout is a live directory holding work.
fn stopped_fork_with_work(scratch: &Scratch, notes: &Path, checkout: &Path) -> (i64, PathBuf) {
    let store = scratch.root().join("gone/.slipfork-store");
    let fork = register_fork_at(scratch, &store, notes, checkout, "x");
    ledger(scratch)
        .mark_stopped(fork, NOW)
        .expect("the fork is stopped");
    fs::create_dir_all(checkout).expect("the fork checkout");
    let work = checkout.join("work.txt");
    fs::write(&work, "uncommitted").expect("the fork's work");
    (fork, work)
}

/// A ghost artifact `<project>/.forks/x` with no row must never be shadowed by another project's
/// fork `x`: the ghost path answers first, and a fork of another project is refused, not dropped.
#[test]
fn ghost_shadow_drop_leaves_the_other_familys_fork_alone() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let (notes, _root_id) = register_notes(&scratch);
    let (_fork, work) = stopped_fork_with_work(&scratch, &notes, &notes.join(".forks/x"));
    // Unregistered on purpose: converge sweeps `.forks` only under a registered root, so a
    // registered project's ghost is swept before `drop` can see it.
    let project = scratch.root().join("h/ghost");
    checkout(&project);
    let ghost = project.join(".forks/x");
    fs::create_dir_all(&ghost).expect("the ghost artifact");

    let drop = run(scratch.root(), &project, &["drop", "x"]);
    let out = text(&drop);
    assert_eq!(drop.status.code(), Some(1), "{out}");
    assert!(
        out.contains("has uncommitted changes"),
        "the ghost path answers: {out}"
    );
    assert_eq!(named_rows(&scratch.state(), "x--notes").len(), 1, "{out}");
    assert!(work.is_file(), "the other family's work is kept");

    fs::remove_dir_all(&ghost).expect("the ghost artifact goes");
    let drop = run(scratch.root(), &project, &["drop", "x"]);
    let out = text(&drop);
    assert_eq!(drop.status.code(), Some(1), "{out}");
    assert!(
        out.contains(&format!("fork `x` belongs to `{}`", notes.display())),
        "{out}"
    );
    assert!(
        out.contains("next: run `slipfork drop x` from that project's directory"),
        "{out}"
    );
    assert_eq!(named_rows(&scratch.state(), "x--notes").len(), 1, "{out}");
    assert!(work.is_file(), "the other family's work is kept");
}

/// `drop <root>` refuses while a fork's checkout is still a directory outside `<root>/.forks`:
/// the work survives and both rows stay.
#[test]
fn drop_refuses_a_root_whose_fork_checkout_is_still_a_directory() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let (notes, _root_id) = register_notes(&scratch);
    let outside = scratch.root().join("elsewhere/x");
    let (_fork, work) = stopped_fork_with_work(&scratch, &notes, &outside);
    fs::remove_dir_all(&notes).expect("the root checkout vanishes");
    let project = other_project(&scratch);

    let drop = run(scratch.root(), &project, &["drop", "notes"]);
    let out = text(&drop);
    assert_eq!(drop.status.code(), Some(1), "{out}");
    assert!(
        out.contains(&format!(
            "fork `x` of `notes` still has its checkout at `{}`",
            outside.display()
        )),
        "{out}"
    );
    assert!(out.contains("next: move or drop that fork first"), "{out}");
    assert!(work.is_file(), "the fork's work is never touched");
    assert_eq!(named_rows(&scratch.state(), "notes").len(), 1, "{out}");
    assert_eq!(named_rows(&scratch.state(), "x--notes").len(), 1, "{out}");
}
