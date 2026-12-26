//! `drop` removes `.forks/` once its last fork is gone, and never removes anything else.
//!
//! Real disk and the real `slipfork` binary, no mocks. The drop cases run on plain checkouts under
//! `/var/tmp`, so they need no Btrfs. The git exclude lines are proven in `slipfork-vcs` and by the
//! live `forks_exclude_live` suite.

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
use std::path::{Path, PathBuf};

use dead_root::{
    NOW, Scratch, checkout, git_checkout, git_fork, lab, ledger, plain_base, register_root_at,
    rows, run, runtime_of, text,
};
use slipfork_world::{ForkName, ForkRequest, remove_empty_forks_dir};
use tempfile::TempDir;

/// Registers the root `hello` at `<scratch>/a/hello`, a plain checkout with no fork history.
fn hello_root(scratch: &Scratch) -> PathBuf {
    let root = scratch.root().join("a/hello");
    checkout(&root);
    register_root_at(
        scratch,
        "hello",
        &root,
        &scratch.root().join("gone/.slipfork-store"),
    );
    root
}

/// Reserves the settled fork row `<name>--hello`, as `up` leaves a fork it has booted.
fn settled_fork_row(scratch: &Scratch, name: &str) {
    let root_id = rows(&scratch.state())
        .worlds
        .iter()
        .find(|row| row.world_name == "hello")
        .expect("the root row")
        .id;
    let writer = ledger(scratch);
    let row = writer
        .begin_fork(ForkRequest {
            root_id,
            name: ForkName::parse(name).expect("a valid fork name"),
            parent_id: root_id,
            runtime_dir: runtime_of(scratch.root()),
            branch: String::new(),
            now_ms: NOW,
        })
        .expect("reserve the fork row");
    writer
        .mark_stopped(row.world_id, NOW)
        .expect("settle the fork row");
}

/// `drop` removes the empty `.forks/` after the last fork, and a fork still present keeps it.
#[test]
fn the_last_drop_removes_an_empty_forks_dir_and_a_remaining_fork_keeps_it() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = hello_root(&scratch);
    git_checkout(&root);
    let feat = root.join(".forks/feat");
    let keep = root.join(".forks/keep");
    git_fork(&root, &feat);
    git_fork(&root, &keep);
    settled_fork_row(&scratch, "feat");
    settled_fork_row(&scratch, "keep");

    // Each fork is a copy of the root's repository, so its commits are already kept: no `-f`.
    let first = run(scratch.root(), &root, &["drop", "feat"]);
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));
    assert!(!feat.exists(), "drop deletes the fork it owns");
    assert!(
        keep.is_dir(),
        "a fork still present leaves its `.forks/` in place"
    );

    let last = run(scratch.root(), &root, &["drop", "keep"]);
    assert_eq!(last.status.code(), Some(0), "{}", text(&last));
    assert!(
        !root.join(".forks").exists(),
        "the last drop removes the empty `.forks/`"
    );
    assert!(
        root.join("Forkfile").is_file(),
        "the project's own checkout is never removed"
    );
}

/// `.forks/` is removed only when empty: a stray entry in it is never deleted.
#[test]
fn remove_empty_forks_dir_never_removes_an_entry() {
    let base = TempDir::new_in("/var/tmp").expect("disk-backed project");
    let project: &Path = base.path();
    assert!(
        !remove_empty_forks_dir(project).expect("a missing `.forks/` is not an error"),
        "nothing to remove"
    );

    fs::create_dir_all(project.join(".forks/stray")).expect("a stray entry");
    assert!(
        !remove_empty_forks_dir(project).expect("a non-empty `.forks/` is kept"),
        "a stray entry keeps `.forks/`"
    );
    assert!(
        project.join(".forks/stray").is_dir(),
        "the stray entry survives"
    );
}
