#![cfg(feature = "live")]
//! Live lab journey: `converge` reports an orphan fork checkout on the terminal of `slipfork up`.
//!
//! A real project boots on real Btrfs, so its first `up` registers the root world and converge
//! starts scanning its `.forks/` folder. Then an orphan checkout with uncommitted work and no fork
//! row is planted inside it. The next `up` must print the orphan's `warning:` line and its `next:`
//! line on its own reply (stdout or stderr), with no ANSI under `NO_COLOR`. The orphan must still
//! be on disk after that `up` and after `down`: converge reports it and never removes it.
//!
//! Feature `live` only (`make live-test`, which provisions `SLIPFORK_TEST_ROOT` on a Btrfs mount).
//! It fails closed when that root is not Btrfs.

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

use dead_root::{Scratch, is_btrfs, run, text};

/// The uncommitted work the orphan holds: it must be byte-identical after every verb.
const WORK: &str = "uncommitted work\n";

/// The Btrfs scratch base the `make live-test` recipe mounts at `SLIPFORK_TEST_ROOT`. It is read
/// here, in the test, because `support/` never reads the environment.
fn btrfs_base() -> PathBuf {
    let base = std::env::var_os("SLIPFORK_TEST_ROOT")
        .filter(|root| !root.is_empty())
        .map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from);
    assert!(
        is_btrfs(&base),
        "the orphan journey fails closed: `{}` is not on Btrfs\n\
         next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test",
        base.display()
    );
    base
}

/// Plants `<project>/.forks/orphan` with uncommitted work, no Forkfile and no fork row.
fn plant_orphan(project: &Path) -> PathBuf {
    let orphan = project.join(".forks/orphan");
    fs::create_dir_all(&orphan).expect("plant the orphan checkout");
    fs::write(orphan.join("notes.txt"), WORK).expect("write the orphan's work");
    orphan
}

/// True when a reply line, after its gutter, starts with `prefix` and mentions `path` and `must`.
fn has_line(reply: &str, prefix: &str, path: &str, must: &str) -> bool {
    reply.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with(prefix) && line.contains(path) && line.contains(must)
    })
}

/// A real `up` reports an orphan checkout on its own reply, not only in the daemon log, and the
/// orphan keeps its work after `up` and `down` (M3.254's guarantee).
#[test]
fn an_orphan_checkout_is_reported_on_the_up_reply_and_kept_on_disk() {
    let base = btrfs_base();
    let scratch = Scratch::new(&base);
    // Canonical, so the path `up` prints is the one this test compares against.
    let project = fs::canonicalize(scratch.root())
        .expect("the canonical scratch root")
        .join("app");
    fs::create_dir_all(&project).expect("the project folder");
    fs::write(project.join("Forkfile"), "# forkfile: 0.1\n").expect("write the Forkfile");

    // The first `up` boots the real root, so the ledger owns it before the orphan exists.
    let first = run(scratch.root(), &project, &["up"]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "the first `up` boots the root: {}",
        text(&first)
    );

    let orphan = plant_orphan(&project);
    let path = orphan.display().to_string();
    let reply = run(scratch.root(), &project, &["up"]);
    let shown = text(&reply);
    assert_eq!(
        reply.status.code(),
        Some(0),
        "the `up` that finds the orphan still succeeds: {shown}"
    );
    assert!(
        has_line(&shown, "warning: ", &path, "has no fork row"),
        "`up` prints the orphan's warning line on its own reply: {shown}"
    );
    assert!(
        has_line(
            &shown,
            "next: ",
            &path,
            "slipfork up` to adopt it, or remove it by hand"
        ),
        "`up` prints the orphan's next: line with both remedies: {shown}"
    );
    assert!(
        !shown.contains('\u{1b}'),
        "no ANSI on a piped reply under NO_COLOR: {shown:?}"
    );

    let down = run(scratch.root(), &project, &["down"]);
    assert_eq!(
        down.status.code(),
        Some(0),
        "`down` stops the root: {}",
        text(&down)
    );
    assert!(
        orphan.is_dir(),
        "the orphan checkout is still on disk after `down`"
    );
    assert_eq!(
        fs::read_to_string(orphan.join("notes.txt")).expect("the orphan keeps its work"),
        WORK,
        "the orphan's uncommitted work is intact"
    );
}
