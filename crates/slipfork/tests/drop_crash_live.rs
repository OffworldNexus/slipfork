//! The crash-resume journey on real Btrfs. A `drop` or `gc` killed mid-delete (the daemon aborts after
//! its first destroyed subvolume) leaves its fork `deleting`: `ps` shows that one grey row with no
//! services and no problem, `up` and `fork` refuse it with the `fork-deleting` code and the literal
//! `next:` remedy, and `drop <fork>` or a second `gc` finishes it with nothing left behind.
//! After a daemon crash (SIGKILL stops no world), `drop <fork>` ends the surviving supervisor and
//! its whole process group, and leaves nothing behind, with or without a stale `stopped` row.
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
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use dead_root::{
    NOW, Scratch, is_btrfs, ledger, rows, run, run_with_env, runtime_of, stop_daemon, text,
};
use gc_fixtures::{SharedWorlds, project, scratch_base};
use live_lab::{mount_store_for, wait_until};
use serde_json::Value;
use slipfork_world::WorldState;

/// The lab's crash point: the daemon aborts after its first destroyed subvolume.
const CRASH: (&str, &str) = ("SLIPFORK_LAB_DROP_FAULT", "abort-after-subvolume");

/// How long a crashed daemon or a dropped survivor's group may take before the journey fails.
const SURVIVOR_GONE: Duration = Duration::from_secs(20);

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

/// Whether `pid` is a running process: a zombie has exited and released its locks, so it does not
/// count. Same rule as `stop_daemon`.
fn process_runs(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        !matches!(
            stat.rsplit(')')
                .next()
                .and_then(|rest| rest.trim_start().chars().next()),
            Some('Z' | 'X')
        )
    })
}

/// Crashes the daemon `run()` left on `scratch` with SIGKILL, the unclean death a real crash is.
/// Unlike the typed `shutdown`, which stops every world, SIGKILL stops none: the supervisors are
/// detached (`setsid`, no parent-death signal) and keep serving. The pid comes from a `ping`, read
/// the way `stop_daemon` reads it, and the call waits (bounded, 20s) until that process is gone, so
/// the state lock is released. The socket file is left stale on purpose: the next CLI verb spawns a
/// fresh daemon, as `daemon_skew_live` proves for a killed daemon.
fn crash_daemon(scratch: &Scratch) {
    let socket = runtime_of(scratch.root()).join("daemon.sock");
    let mut stream = UnixStream::connect(&socket).unwrap_or_else(|error| {
        panic!(
            "the crash needs a running daemon at `{}`: {error}\nnext: run a verb first, then crash it",
            socket.display()
        )
    });
    stream
        .write_all(b"{\"v\":1,\"id\":\"crash-pid\",\"method\":\"ping\"}\n")
        .expect("ping the daemon");
    let mut line = String::new();
    BufReader::new(&stream)
        .read_line(&mut line)
        .expect("read the ping reply");
    let pid = serde_json::from_str::<Value>(&line).expect("the ping reply is JSON")["ok"]["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .expect("the daemon reports its pid");
    let signal = i32::try_from(pid).expect("a pid fits in i32");
    // SAFETY: `kill(2)` on the daemon pid this test's own `ping` reply just named; no other process
    // is signalled, and the wait below proves the daemon is gone.
    unsafe {
        libc::kill(signal, libc::SIGKILL);
    }
    assert!(
        wait_until(|| !process_runs(pid), SURVIVOR_GONE),
        "daemon {pid} of `{}` did not die 20s after SIGKILL",
        scratch.root().display()
    );
}

/// The pids of every live process whose process group is `pgid` (`/proc/<pid>/stat` field 5). A
/// zombie has exited and does not count. A supervisor is its own group leader (`setsid`), so its
/// group is its pid.
fn group_members(pgid: u32) -> Vec<u32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let stat = fs::read_to_string(entry.path().join("stat")).ok()?;
            // `pid (comm) state ppid pgrp ...`: `comm` may hold spaces or parentheses, so the fields
            // are read after the last `)`, where the state is first and the group fourth.
            let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
            let state = fields.next()?;
            let group: u32 = fields.nth(1)?.parse().ok()?;
            (group == pgid && !matches!(state, "Z" | "X")).then_some(pid)
        })
        .collect()
}

/// The ledger id and the recorded supervisor pid of the fork world `forked` (`<fork>--<root>`).
/// A fork whose supervisor is not recorded fails closed: the survivor journey needs one to adopt.
fn recorded_supervisor(scratch: &Scratch, forked: &str) -> (i64, u32) {
    let row = rows(&scratch.state())
        .worlds
        .into_iter()
        .find(|row| row.world_name == forked)
        .unwrap_or_else(|| panic!("`{forked}` keeps a ledger row"));
    let pid = row
        .supervisor_pid
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("`{forked}` records its live supervisor pid"));
    (row.id, pid)
}

/// The ledger's state, supervisor pid and pod root for the fork world `forked`, read from disk.
fn ledger_view(scratch: &Scratch, forked: &str) -> (WorldState, Option<i64>, Option<PathBuf>) {
    let row = rows(&scratch.state())
        .worlds
        .into_iter()
        .find(|row| row.world_name == forked)
        .unwrap_or_else(|| panic!("`{forked}` keeps a ledger row"));
    (row.state, row.supervisor_pid, row.pods_dir)
}

/// After the daemon crashed, `supervisor` still leads its live process group: the fork's pods
/// keep running, so the restarted daemon has a survivor that `drop` must end.
fn assert_survives_crash(supervisor: u32, fork: &str) {
    let members = group_members(supervisor);
    assert!(
        members.contains(&supervisor),
        "the daemon's crash leaves the supervisor {supervisor} of `{fork}` serving its group: {members:?}"
    );
}

/// Once `drop <fork>` has returned: the surviving supervisor and every process of its group are gone,
/// the row is gone, and nothing of the fork is left on disk, in the ledger, or in the runtime.
fn assert_survivor_dropped(
    root: &Path,
    cwd: &Path,
    store: &Path,
    fork: &str,
    keep: &str,
    supervisor: u32,
) {
    assert!(
        wait_until(|| group_members(supervisor).is_empty(), SURVIVOR_GONE),
        "drop ends the surviving supervisor {supervisor} of `{fork}` and its process group: still alive {:?}",
        group_members(supervisor)
    );
    assert!(
        fork_row(root, cwd, fork).is_none(),
        "drop deleted the row of `{fork}`"
    );
    assert_nothing_left(root, cwd, store, fork, keep);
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
    let (d, e) = (format!("{tag}d"), format!("{tag}e"));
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
            format!("{d}--{keep}"),
            format!("{e}--{keep}"),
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

    // `d`: the daemon crashes while the fork's pods still run. SIGKILL leaves the supervisor serving,
    // and the ledger still reads the row live with that pid. `drop <fork>` must end the supervisor,
    // its whole process group, the pods, the row and the snapshots.
    let up = run(&root, &keep_dir, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    let fork = run(&root, &keep_dir, &["fork", &d]);
    assert_eq!(fork.status.code(), Some(0), "{}", text(&fork));
    let (_, supervisor) = recorded_supervisor(&scratch, &format!("{d}--{keep}"));
    crash_daemon(&scratch);
    assert_survives_crash(supervisor, &d);
    let (state, pid, _) = ledger_view(&scratch, &format!("{d}--{keep}"));
    assert_eq!(
        state,
        WorldState::Live,
        "the crash leaves the ledger row of `{d}` live"
    );
    assert_eq!(
        pid,
        Some(i64::from(supervisor)),
        "the ledger row of `{d}` still names its supervisor"
    );
    // The first verb after the crash respawns the daemon, which converges and adopts the surviving
    // `keep` world; nothing is booted a second time.
    let dropped = run(&root, &keep_dir, &["drop", &d]);
    assert_eq!(
        dropped.status.code(),
        Some(0),
        "drop finishes `{d}` after the crash: {}",
        text(&dropped)
    );
    assert_survivor_dropped(&root, &keep_dir, &store, &d, &keep, supervisor);

    // `e`: the same survivor, but its ledger row is rewritten to a stale `stopped` (no pid, no pod
    // root) while its supervisor still serves. The daemon is crashed first, so the row is written
    // with no daemon holding the state lock, and the stale state is read back before any daemon runs.
    let up = run(&root, &keep_dir, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    let fork = run(&root, &keep_dir, &["fork", &e]);
    assert_eq!(fork.status.code(), Some(0), "{}", text(&fork));
    let (row_id, supervisor) = recorded_supervisor(&scratch, &format!("{e}--{keep}"));
    crash_daemon(&scratch);
    {
        // The daemon is dead, so `ledger` finds no socket to stop and opens the writer directly.
        let writer = ledger(&scratch);
        writer
            .mark_stopped(row_id, NOW)
            .expect("publish the stale stopped row over the live supervisor");
    }
    let (state, pid, pods) = ledger_view(&scratch, &format!("{e}--{keep}"));
    assert_eq!(
        state,
        WorldState::Stopped,
        "the stale row of `{e}` reads stopped"
    );
    assert_eq!(pid, None, "the stale row of `{e}` forgets its supervisor");
    assert_eq!(pods, None, "the stale row of `{e}` forgets its pod root");
    assert_survives_crash(supervisor, &e);
    // The first verb after the crash respawns the daemon, which converges and adopts the surviving
    // `keep` world; nothing is booted a second time.
    let dropped = run(&root, &keep_dir, &["drop", &e]);
    assert_eq!(
        dropped.status.code(),
        Some(0),
        "drop finishes `{e}` under the stale stopped row: {}",
        text(&dropped)
    );
    assert_survivor_dropped(&root, &keep_dir, &store, &e, &keep, supervisor);
}
