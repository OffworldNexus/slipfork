//! `drop <root>` for a root that never had a fork: its checkout is gone, and another project's
//! directory runs the verb.
//!
//! Real disk and the real `slipfork` binary, no mocks. The sibling suite `dead_root_retire.rs`
//! covers the fork-history variants. Both files share the lab lock and daemon stop in `support`.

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

use dead_root::{Scratch, checkout, lab, named_rows, plain_base, register_root_at, run, text};

/// A root with no fork history, its checkout gone, dropped from another project's directory: the
/// M3.227 verdict line prints and `ps` stops listing it.
#[test]
fn drop_removes_a_root_with_no_fork_history_from_another_project() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let notes = scratch.root().join("a/notes");
    checkout(&notes);
    register_root_at(
        &scratch,
        "notes",
        &notes,
        &scratch.root().join("gone/.slipfork-store"),
    );
    fs::remove_dir_all(&notes).expect("the root checkout vanishes");
    let project = scratch.root().join("h/hello");
    checkout(&project);
    register_root_at(
        &scratch,
        "hello",
        &project,
        &scratch.root().join("gone/.slipfork-store"),
    );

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
