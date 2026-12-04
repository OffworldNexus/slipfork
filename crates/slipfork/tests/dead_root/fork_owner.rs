//! Fork-owner drops: `drop <fork>` from another project removes a fork whose owner root checkout is
//! gone, and fails closed while the owner checkout still exists or the fork's checkout sits outside
//! its gone root. Loaded by `dead_root_retire.rs`; the shared helpers come from `dead_root`.

use std::fs;
use std::path::{Path, PathBuf};

use slipfork_world::{ForkName, StoreLayout, WorldName};

use super::dead_root::{NOW, Scratch, lab, ledger, named_rows, plain_base, run, text};
use super::{other_project, register_fork_at, register_notes_at};

/// Where fork `name` of `notes` keeps its data in `store`: the world `drop` deletes. Here that data
/// is a plain folder, so these tests run on any filesystem and cover the plain-directory delete
/// path; the real Btrfs subvolume delete path is in `dead_root_btrfs.rs`.
fn fork_data(store: &Path, name: &str) -> PathBuf {
    StoreLayout::at(store.to_path_buf()).fork_world(
        &WorldName::parse("notes").expect("valid name"),
        &ForkName::parse(name).expect("valid fork name"),
    )
}

/// Writes a stopped fork `x` of `notes` into `store`, with its data on disk. Returns the data path.
fn stopped_fork_with_data(
    scratch: &Scratch,
    store: &Path,
    notes: &Path,
    checkout: &Path,
) -> PathBuf {
    let fork = register_fork_at(scratch, store, notes, checkout, "x");
    ledger(scratch)
        .mark_stopped(fork, NOW)
        .expect("the fork is stopped");
    let data = fork_data(store, "x");
    fs::create_dir_all(&data).expect("the fork's data");
    fs::write(data.join("state.db"), "rows").expect("the fork's data");
    data
}

/// `drop <fork>` from another project removes a fork whose owner root checkout is gone: its row and
/// its data go, and the root row stays.
#[test]
fn drop_removes_a_fork_whose_owner_checkout_is_gone() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let store = scratch.root().join("store/.slipfork-store");
    let (notes, _) = register_notes_at(&scratch, &store);
    let data = stopped_fork_with_data(&scratch, &store, &notes, &notes.join(".forks/x"));
    fs::remove_dir_all(&notes).expect("the owner root checkout vanishes");
    let project = other_project(&scratch);

    let drop = run(scratch.root(), &project, &["drop", "x"]);
    let out = text(&drop);
    assert_eq!(drop.status.code(), Some(0), "{out}");
    assert!(out.contains("✓ Dropped x ("), "{out}");
    assert!(
        named_rows(&scratch.state(), "x--notes").is_empty(),
        "the fork row is gone: {out}"
    );
    assert!(!data.exists(), "the fork's data is deleted: {out}");
    assert_eq!(
        named_rows(&scratch.state(), "notes").len(),
        1,
        "the root row stays: {out}"
    );
}

/// While the owner root checkout exists, `drop <fork>` from another project still fails closed: the
/// fork's row and its data are untouched.
#[test]
fn drop_of_a_fork_with_a_present_owner_still_fails_closed() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let store = scratch.root().join("store/.slipfork-store");
    let (notes, _) = register_notes_at(&scratch, &store);
    let data = stopped_fork_with_data(&scratch, &store, &notes, &notes.join(".forks/x"));
    let project = other_project(&scratch);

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
    assert!(notes.is_dir(), "the owner checkout is untouched");
    assert!(data.is_dir(), "the fork's data is kept");
    assert_eq!(named_rows(&scratch.state(), "x--notes").len(), 1, "{out}");
}

/// A fork whose checkout is a directory outside its gone root is never dropped: its work, its data,
/// and both rows survive, and the refusal names the checkout.
#[test]
fn drop_refuses_a_fork_whose_checkout_is_outside_its_gone_root() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let store = scratch.root().join("store/.slipfork-store");
    let (notes, _) = register_notes_at(&scratch, &store);
    let outside = scratch.root().join("elsewhere/x");
    let data = stopped_fork_with_data(&scratch, &store, &notes, &outside);
    fs::create_dir_all(&outside).expect("the fork checkout, outside its root");
    let work = outside.join("work.txt");
    fs::write(&work, "uncommitted").expect("the fork's work");
    fs::remove_dir_all(&notes).expect("the owner root checkout vanishes");
    let project = other_project(&scratch);

    let drop = run(scratch.root(), &project, &["drop", "x"]);
    let out = text(&drop);
    assert_eq!(drop.status.code(), Some(1), "{out}");
    assert!(
        out.contains(&format!(
            "fork `x` has its checkout at `{}`, outside its gone root",
            outside.display()
        )),
        "{out}"
    );
    assert_eq!(out.matches("next:").count(), 1, "one remedy: {out}");
    assert!(work.is_file(), "the fork's work is never touched");
    assert!(data.is_dir(), "the fork's data is kept");
    assert_eq!(named_rows(&scratch.state(), "x--notes").len(), 1, "{out}");
    assert_eq!(named_rows(&scratch.state(), "notes").len(), 1, "{out}");
}
