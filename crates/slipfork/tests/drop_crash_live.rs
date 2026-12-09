//! The crash-resume journey on real Btrfs. A `drop` or `gc` killed mid-delete (the daemon aborts after
//! its first destroyed subvolume) leaves its fork `deleting`: `ps` shows that one grey row with no
//! services and no problem, `up` and `fork` refuse it with the `fork-deleting` code and the literal
//! `next:` remedy, and `drop <fork>` or a second `gc` finishes it with nothing left behind.
//!
//! Feature `live` only (`make live-test`, which provisions `SLIPFORK_TEST_ROOT` on a Btrfs mount).
//! Every missing host capability FAILS CLOSED. The crash point is armed by `SLIPFORK_LAB_DROP_FAULT`,
//! which only the composition root reads; nothing here sleeps.

#![cfg(feature = "live")]

#[path = "support/daemon_reap.rs"]
#[allow(dead_code)]
mod daemon_reap;
#[path = "support/dead_root.rs"]
mod dead_root;
#[path = "support/gc_fixtures.rs"]
#[allow(dead_code)]
mod gc_fixtures;
#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;
#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;
#[path = "support/spawn.rs"]
mod spawn;

use std::fs;
use std::path::Path;
use std::process::Output;

use dead_root::{Scratch, is_btrfs, run, run_with_env, runtime_of, stop_daemon, text};
use gc_fixtures::{SharedWorlds, project, scratch_base};
use live_lab::mount_store_for;
use serde_json::Value;

/// The lab's crash point: the daemon aborts after its first destroyed subvolume.
const CRASH: (&str, &str) = ("SLIPFORK_LAB_DROP_FAULT", "abort-after-subvolume");

/// The `ps --json` row of the fork `name`, found through the nested `forks` tree.
fn fork_row(root: &Path, cwd: &Path, name: &str) -> Option<Value> {
    let out = run(root, cwd, &["ps", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let reply: Value = serde_json::from_slice(&out.stdout).expect("`ps --json` is one object");
    let worlds = reply["worlds"].as_array().cloned().unwrap_or_default();
    find_fork(&worlds, name)
}

fn find_fork(worlds: &[Value], name: &str) -> Option<Value> {
    worlds.iter().find_map(|world| {
        if world["fork"] == name {
            return Some(world.clone());
        }
        let children = world["forks"].as_array().cloned().unwrap_or_default();
        find_fork(&children, name)
    })
}

/// The `{"error": ...}` object `--json` prints for a refused verb, from the last line that is one.
fn error_frame(output: &Output) -> Option<Value> {
    let body = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    body.lines().rev().find_map(|line| {
        serde_json::from_str::<Value>(line)
            .ok()?
            .get("error")
            .cloned()
    })
}

/// Runs `args` with the crash point armed, then asserts the crash: the process died, the checkout
/// (a fork loses it last) is there exactly when `checkout_present` says, and `ps` reads the row as a
/// single grey `deleting` row with no services and no problem.
fn assert_killed_mid_delete(
    root: &Path,
    cwd: &Path,
    args: &[&str],
    fork: &str,
    checkout: &Path,
    checkout_present: bool,
) {
    let killed = run_with_env(root, cwd, args, &[CRASH]);
    assert!(
        !killed.status.success(),
        "the armed `{args:?}` must die mid-delete: {}",
        text(&killed)
    );
    assert_eq!(
        checkout.is_dir(),
        checkout_present,
        "the crash point decides the checkout of `{fork}`"
    );
    let row = fork_row(root, cwd, fork).unwrap_or_else(|| panic!("`{fork}` keeps its row"));
    assert_eq!(
        row["state"], "deleting",
        "a crashed delete reads deleting: {row}"
    );
    assert_eq!(row["services"], serde_json::json!([]), "no services: {row}");
    assert!(row["problem"].is_null(), "no problem line: {row}");
    let plain = text(&run(root, cwd, &["ps"]));
    assert!(
        plain
            .lines()
            .any(|line| line.contains(fork) && line.contains("deleting")),
        "the `ps` text shows one `deleting` row for `{fork}`: {plain}"
    );
}

/// `up` in a half-deleted fork's checkout and `fork <name>` onto it are refused: the cause and the
/// literal remedy print, and the `--json` error frame carries the `fork-deleting` code.
fn assert_refused_until_finished(root: &Path, cwd: &Path, args: &[&str], fork: &str) {
    let plain = run(root, cwd, args);
    let shown = text(&plain);
    assert!(
        !plain.status.success(),
        "a half-deleted fork is refused: {shown}"
    );
    let remedy = format!("next: slipfork drop {fork} (or slipfork gc, which finishes it too)");
    assert!(
        shown.contains(&remedy),
        "the refusal prints `{remedy}`: {shown}"
    );
    let mut json_args = args.to_vec();
    json_args.push("--json");
    let frame = run(root, cwd, &json_args);
    let error = error_frame(&frame)
        .unwrap_or_else(|| panic!("`--json` prints an error frame: {}", text(&frame)));
    assert_eq!(
        error["code"], "fork-deleting",
        "the refusal's failure code: {error}"
    );
}

/// Nothing of `fork` is left once its deletion finished: no checkout, no `.partial-*` stage, no world
/// subvolume or clone, no pod root in the runtime or the store, and no snapshot node that names it.
/// A snapshot node carries its world only through its lease, so the node check reads every node
/// file's contents for the fork's world name.
fn assert_nothing_left(root: &Path, keep_dir: &Path, store: &Path, fork: &str, keep: &str) {
    let forked = format!("{fork}--{keep}");
    assert!(
        !keep_dir.join(".forks").join(fork).exists(),
        "the checkout of `{fork}` is gone"
    );
    let stages: Vec<String> = names_in(&keep_dir.join(".forks"))
        .into_iter()
        .filter(|name| name.starts_with(".partial-"))
        .collect();
    assert!(
        stages.is_empty(),
        "no `.partial-*` stage is left under .forks: {stages:?}"
    );
    let clones: Vec<String> = names_in(&store.join("worlds"))
        .into_iter()
        .filter(|name| name.starts_with(&forked))
        .collect();
    assert!(
        clones.is_empty(),
        "no subvolume or clone of `{forked}` is left: {clones:?}"
    );
    assert!(
        !runtime_of(root)
            .join("slipfork")
            .join("pods")
            .join(&forked)
            .exists(),
        "the runtime pod root of `{forked}` is gone"
    );
    assert!(
        !store.join("pods").join(&forked).exists(),
        "the store pod root of `{forked}` is gone"
    );
    let nodes: Vec<String> = fs::read_dir(store.join("snapshots"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.contains(&forked)
                || (name.ends_with(".json")
                    && fs::read_to_string(entry.path()).is_ok_and(|body| body.contains(&forked)))
        })
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        nodes.is_empty(),
        "no snapshot node names `{forked}`: {nodes:?}"
    );
}

fn names_in(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

/// A drop or gc killed after its `deleting` mark leaves a row that never reads as running, refuses
/// `up` and `fork`, and is finished by `drop <fork>` or by `gc`. The crash is the daemon's own abort
/// after its first destroyed subvolume, armed by the lab's environment variable.
#[test]
fn a_killed_delete_resumes_through_drop_and_gc() {
    let base = scratch_base();
    assert!(
        is_btrfs(&base),
        "the crash-resume journey fails closed: set SLIPFORK_TEST_ROOT to a Btrfs scratch root \
         (next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test)"
    );
    let scratch = Scratch::new(&base);
    let root = scratch.root().to_path_buf();
    let store = mount_store_for(&root);
    let tag = scratch.world_name();
    let keep = format!("{tag}k");
    let (a, b, c) = (format!("{tag}a"), format!("{tag}b"), format!("{tag}c"));
    // Declared after `scratch`, so it drops first: a failing assertion still reaps the daemon and
    // deletes the shared-store worlds this journey creates.
    let _shared = SharedWorlds {
        root: root.clone(),
        store: store.clone(),
        names: vec![
            keep.clone(),
            format!("{a}--{keep}"),
            format!("{b}--{keep}"),
            format!("{c}--{keep}"),
        ],
    };
    let keep_dir = root.join("work").join(&keep);
    project(&keep_dir, &keep);
    let fork_dir = |name: &str| keep_dir.join(".forks").join(name);
    let worlds = store.join("worlds");
    let world_of = |name: &str| worlds.join(format!("{name}--{keep}"));

    let up = run(&root, &keep_dir, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    let fork = run(&root, &keep_dir, &["fork", &a]);
    assert_eq!(fork.status.code(), Some(0), "{}", text(&fork));
    let down = run(&root, &keep_dir, &["down", &a]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down));

    // `a`: a `drop` killed mid-delete is finished by `gc`, which deletes the clean checkout too.
    stop_daemon(&scratch);
    assert_killed_mid_delete(&root, &keep_dir, &["drop", &a], &a, &fork_dir(&a), true);
    assert_refused_until_finished(&root, &fork_dir(&a), &["up"], &a);
    assert_refused_until_finished(&root, &keep_dir, &["fork", &a], &a);
    let gc = run(&root, &keep_dir, &["gc"]);
    assert_eq!(
        gc.status.code(),
        Some(0),
        "gc finishes a deleting fork: {}",
        text(&gc)
    );
    assert!(
        fork_row(&root, &keep_dir, &a).is_none(),
        "gc deleted the row"
    );
    assert_nothing_left(&root, &keep_dir, &store, &a, &keep);

    // `b`: a `drop` killed mid-delete is finished by `drop <fork>`.
    let up = run(&root, &keep_dir, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    let fork = run(&root, &keep_dir, &["fork", &b]);
    assert_eq!(fork.status.code(), Some(0), "{}", text(&fork));
    let down = run(&root, &keep_dir, &["down", &b]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down));
    stop_daemon(&scratch);
    assert_killed_mid_delete(&root, &keep_dir, &["drop", &b], &b, &fork_dir(&b), true);
    let finish = run(&root, &keep_dir, &["drop", &b]);
    assert_eq!(
        finish.status.code(),
        Some(0),
        "drop finishes it: {}",
        text(&finish)
    );
    assert!(
        fork_row(&root, &keep_dir, &b).is_none(),
        "drop deleted the row"
    );
    assert_nothing_left(&root, &keep_dir, &store, &b, &keep);

    // `c`: its checkout vanished, and a `gc` killed mid-delete is finished by a second `gc`.
    let up = run(&root, &keep_dir, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    let fork = run(&root, &keep_dir, &["fork", &c]);
    assert_eq!(fork.status.code(), Some(0), "{}", text(&fork));
    let down = run(&root, &keep_dir, &["down", &c]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down));
    fs::remove_dir_all(fork_dir(&c)).expect("the stopped checkout vanishes");
    stop_daemon(&scratch);
    assert_killed_mid_delete(&root, &keep_dir, &["gc"], &c, &fork_dir(&c), false);
    let again = run(&root, &keep_dir, &["gc"]);
    assert_eq!(
        again.status.code(),
        Some(0),
        "a second gc resumes it: {}",
        text(&again)
    );
    assert!(
        fork_row(&root, &keep_dir, &c).is_none(),
        "the second gc deleted the row"
    );
    assert!(
        !world_of(&c).exists(),
        "the second gc destroyed the world data"
    );
    assert_nothing_left(&root, &keep_dir, &store, &c, &keep);
}
