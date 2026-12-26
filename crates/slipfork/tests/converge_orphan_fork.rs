//! Converge never removes a fork checkout it does not own: an orphan `.forks/<name>` with
//! uncommitted work is reported and left on disk, a registered fork is untouched, restoring the
//! orphan's Forkfile adopts it, and `drop` still deletes a fork it owns.
//!
//! Real disk and the real `slipfork` binary, no mocks. The root and its forks are plain checkouts
//! on `/var/tmp` (or `/dev/shm`), so every test runs without Btrfs. Converge runs when the daemon
//! starts, so every verb that starts one settles the store first. The daemon's stderr, where every
//! converge note goes, is `<state>/daemon.log`.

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
use std::path::PathBuf;

use dead_root::{
    NOW, Scratch, checkout, git_checkout, git_fork, lab, ledger, named_rows, plain_base,
    register_root_at, rows, run, runtime_of, text,
};
use slipfork_world::{ForkName, ForkRequest, WorldState};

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

/// Reserves the fork row `<name>--hello` for `<root>/.forks/<name>`, settled as `stopped` when
/// `settle` is set, as `up` leaves a fork it has booted.
fn fork_row(scratch: &Scratch, name: &str, settle: bool) {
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
    if settle {
        writer
            .mark_stopped(row.world_id, NOW)
            .expect("settle the fork row");
    }
}

/// Everything converge printed to the daemon log so far.
fn daemon_log(scratch: &Scratch) -> String {
    fs::read_to_string(scratch.state().state_dir.join("daemon.log")).expect("the daemon log")
}

/// Plants `<root>/.forks/orphan` with uncommitted work and no Forkfile and no row.
fn plant_orphan(root: &std::path::Path) -> PathBuf {
    let orphan = root.join(".forks/orphan");
    fs::create_dir_all(&orphan).expect("plant the orphan checkout");
    fs::write(orphan.join("notes.txt"), "uncommitted work\n").expect("write the work");
    orphan
}

/// An orphan `.forks/<name>` with uncommitted work and no row survives `up` and `down`; each pass
/// reports it with one `next:` line naming the path, and its content is intact.
#[test]
fn an_orphan_checkout_with_uncommitted_work_survives_up_and_down() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = hello_root(&scratch);
    let orphan = plant_orphan(&root);

    run(scratch.root(), &root, &["up"]);
    run(scratch.root(), &root, &["down"]);

    assert_eq!(
        fs::read_to_string(orphan.join("notes.txt")).expect("the orphan keeps its work"),
        "uncommitted work\n"
    );
    let path = orphan.display().to_string();
    let log = daemon_log(&scratch);
    assert!(
        log.lines()
            .any(|line| line.contains(&path) && line.contains("has no fork row")),
        "converge names the orphan: {log}"
    );
    assert!(
        log.lines().any(|line| line.starts_with(
            "next: add its Forkfile back and run `slipfork up` to adopt it, or remove it by hand"
        ) && line.contains(&path)),
        "the orphan's next: line names the path and both choices: {log}"
    );
}

/// Restoring the orphan's Forkfile adopts it as a `stopped` fork on the next `up`, so the remedy
/// the report prints is one the binary performs. Its uncommitted work is untouched throughout.
#[test]
fn restoring_the_forkfile_adopts_the_orphan_on_the_next_up() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = hello_root(&scratch);
    let orphan = plant_orphan(&root);

    run(scratch.root(), &root, &["up"]);
    assert!(
        named_rows(&scratch.state(), "orphan--hello").is_empty(),
        "an orphan with no Forkfile is not adopted"
    );
    fs::write(orphan.join("Forkfile"), "# forkfile: 0.1\n").expect("restore the Forkfile");
    run(scratch.root(), &root, &["up"]);

    let found = named_rows(&scratch.state(), "orphan--hello");
    assert_eq!(found.len(), 1, "the orphan is adopted: {found:?}");
    assert_eq!(found[0].0, orphan.display().to_string());
    let state = rows(&scratch.state())
        .worlds
        .into_iter()
        .find(|row| row.world_name == "orphan--hello")
        .expect("the adopted row")
        .state;
    assert_eq!(state, WorldState::Stopped, "an adopted fork is stopped");
    assert_eq!(
        fs::read_to_string(orphan.join("notes.txt")).expect("the work survives adoption"),
        "uncommitted work\n"
    );
}

/// A registered fork with a `stopped` row and uncommitted work is untouched by `up` and `down`.
#[test]
fn a_registered_fork_with_a_row_is_left_alone_by_converge() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = hello_root(&scratch);
    let fork = root.join(".forks/feat");
    git_checkout(&fork);
    fs::write(fork.join("wip.txt"), "uncommitted work\n").expect("write the work");
    fork_row(&scratch, "feat", true);

    run(scratch.root(), &root, &["up"]);
    run(scratch.root(), &root, &["down"]);

    assert_eq!(
        fs::read_to_string(fork.join("wip.txt")).expect("the fork keeps its work"),
        "uncommitted work\n"
    );
    let found = named_rows(&scratch.state(), "feat--hello");
    assert_eq!(found.len(), 1, "the fork row survives: {found:?}");
    assert_eq!(found[0].0, fork.display().to_string());
    assert!(
        !daemon_log(&scratch).contains(&fork.display().to_string()),
        "converge reports nothing about a registered fork"
    );
}

/// A fork row left `creating` over a checkout with uncommitted work keeps both: converge marks
/// it broken, and the next round of the same converge settles it `stopped`, instead of rolling the checkout and its row
/// away.
#[test]
fn a_fork_left_creating_over_its_checkout_keeps_the_checkout_and_row() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = hello_root(&scratch);
    let fork = root.join(".forks/feat");
    git_checkout(&fork);
    fs::write(fork.join("wip.txt"), "uncommitted work\n").expect("write the work");
    fork_row(&scratch, "feat", false);

    run(scratch.root(), &root, &["up"]);

    assert_eq!(
        fs::read_to_string(fork.join("wip.txt")).expect("the checkout survives"),
        "uncommitted work\n"
    );
    assert_eq!(
        named_rows(&scratch.state(), "feat--hello").len(),
        1,
        "the fork row survives for `drop`"
    );
    let state = rows(&scratch.state())
        .worlds
        .into_iter()
        .find(|row| row.world_name == "feat--hello")
        .expect("the fork row")
        .state;
    assert_eq!(
        state,
        WorldState::Stopped,
        "the fork settles stopped with its work kept; `broken` is only the first round"
    );
}

/// The drop path still deletes a clean fork it owns: the regression for the converge guard.
#[test]
fn drop_still_deletes_a_fork_it_owns() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = hello_root(&scratch);
    git_checkout(&root);
    let fork = root.join(".forks/feat");
    git_fork(&root, &fork);
    fork_row(&scratch, "feat", true);

    // The fork is a copy of its root's repository, so its one commit is already kept: no `-f`.
    let drop = run(scratch.root(), &root, &["drop", "feat"]);

    assert_eq!(drop.status.code(), Some(0), "{}", text(&drop));
    assert!(!fork.exists(), "drop deletes the fork it owns");
    assert!(
        named_rows(&scratch.state(), "feat--hello").is_empty(),
        "drop deletes the fork row"
    );
}
