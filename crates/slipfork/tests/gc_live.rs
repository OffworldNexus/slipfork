//! The `slipfork gc` journey on real Btrfs: a dry run lists what a deleted checkout left behind and
//! changes no byte under `worlds/`, `snapshots/`, the pods, or the ledger; a real run deletes the
//! gone worlds and clears the image nodes no running world uses; a stopped world with its checkout
//! restarts cold and rebuilds on its next `up`; a second run collects nothing.
//!
//! Feature `live` only (`make live-test`, which provisions `SLIPFORK_TEST_ROOT` on a Btrfs mount,
//! with registry egress for `python:3.13-slim`). Every missing host capability FAILS CLOSED.

#![cfg(feature = "live")]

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

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

use dead_root::{Scratch, is_btrfs, run, runtime_of, text};
use live_lab::mount_store_for;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const FORKFILE: &str = "# forkfile: 0.1\nimage app . {\n  dockerfile Dockerfile\n  service web {\n    run: sh -c 'exec sleep 600'\n  }\n}\n";

/// The Btrfs scratch base: `SLIPFORK_TEST_ROOT`, else `/var/tmp`. Read here, once per test file.
fn scratch_base() -> PathBuf {
    std::env::var_os("SLIPFORK_TEST_ROOT").map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from)
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "slipfork test")
        .env("GIT_AUTHOR_EMAIL", "test@slipfork.invalid")
        .env("GIT_COMMITTER_NAME", "slipfork test")
        .env("GIT_COMMITTER_EMAIL", "test@slipfork.invalid")
        .status()
        .expect("git must be runnable");
    assert!(status.success(), "git {args:?} failed");
}

/// A git checkout of one image project whose `RUN` step is unique to `tag`, so its image nodes are
/// its own and no other world in the store shares them.
fn project(dir: &Path, tag: &str) {
    fs::create_dir_all(dir).expect("create the checkout");
    fs::write(dir.join("Forkfile"), FORKFILE).expect("write the Forkfile");
    fs::write(
        dir.join("Dockerfile"),
        format!("FROM python:3.13-slim\nWORKDIR /project\nRUN echo {tag} > /gc-tag\n"),
    )
    .expect("write the Dockerfile");
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "init"]);
}

/// The image key a world's lease names for its one service, read from its `.slipfork-lease.json`.
fn lease_image(store: &Path, world: &str) -> String {
    let lease = store
        .join("worlds")
        .join(world)
        .join(".slipfork-lease.json");
    let json: Value = serde_json::from_slice(&fs::read(&lease).expect("the world has a lease"))
        .expect("the lease is JSON");
    json["services"]
        .as_object()
        .and_then(|services| services.values().next())
        .and_then(|entry| entry["image"].as_str())
        .unwrap_or_else(|| panic!("`{world}` leases an image: {json}"))
        .to_owned()
}

fn node_dir(store: &Path, key: &str) -> PathBuf {
    store.join("snapshots").join(key)
}

/// The run log a failed boot names (`next: slipfork logs -r <id>`), read back through the CLI.
fn failed_run_log(root: &Path, cwd: &Path, boot: &str) -> String {
    let Some(id) = boot
        .split("logs -r ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
    else {
        return "the boot named no run log".to_owned();
    };
    let mut out = text(&run(root, cwd, &["logs", "-r", id]));
    let mut stack = vec![runtime_of(root)];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() && meta.len() <= 65536 {
                let body = fs::read_to_string(&path).unwrap_or_default();
                let tail: Vec<&str> = body.lines().rev().take(30).collect();
                let tail: Vec<&str> = tail.into_iter().rev().collect();
                out.push_str(&format!("== {}\n{}\n", path.display(), tail.join("\n")));
            } else {
                out.push_str(&format!("-- {}\n", path.display()));
            }
        }
    }
    out
}

/// Prints one captured invocation under a label: the command, its exit code, and both streams,
/// so `--nocapture` shows exactly what the shipped binary printed.
fn show(label: &str, args: &[&str], output: &Output) {
    eprintln!("=== {label}");
    eprintln!("$ slipfork {}", args.join(" "));
    eprintln!("exit {}", output.status.code().unwrap_or(-1));
    eprintln!("--- stdout");
    eprintln!("{}", String::from_utf8_lossy(&output.stdout).trim_end());
    eprintln!("--- stderr");
    eprintln!("{}", String::from_utf8_lossy(&output.stderr).trim_end());
}

/// Whether `status --json` lists `name`.
fn listed(root: &Path, name: &str) -> bool {
    let status = run(root, root, &["status", "--json"]);
    let json: Value = serde_json::from_slice(&status.stdout).expect("status --json");
    json["worlds"]
        .as_array()
        .is_some_and(|worlds| worlds.iter().any(|world| world["world"] == name))
}

/// One line of stat per entry under `dir`: inode, size, and mtime, so any create, rename, or
/// rewrite shows. Files under `state/` also carry their digest: the ledger is the byte-exact file.
fn walk(dir: &Path, prefix: &str, digest: bool, out: &mut BTreeMap<String, String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        out.insert(prefix.to_owned(), "absent".to_owned());
        return;
    };
    out.insert(prefix.to_owned(), stat(dir, false));
    for entry in entries {
        let entry = entry.expect("read the directory");
        let path = entry.path();
        let key = format!("{prefix}/{}", entry.file_name().to_string_lossy());
        let meta = fs::symlink_metadata(&path).expect("stat the entry");
        if meta.is_dir() {
            walk(&path, &key, digest, out);
        } else {
            out.insert(key, stat(&path, digest));
        }
    }
}

fn stat(path: &Path, digest: bool) -> String {
    let meta = fs::symlink_metadata(path).expect("stat the entry");
    let sum = if digest && meta.is_file() {
        format!(
            " sha256={:x}",
            Sha256::digest(fs::read(path).expect("read the file"))
        )
    } else {
        String::new()
    };
    format!(
        "ino={} size={} mtime={}.{}{sum}",
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec()
    )
}

/// Every path a dry run must leave alone: the world data, the image nodes, the pods, and the ledger.
fn fingerprint(root: &Path, store: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    walk(&store.join("worlds"), "worlds", false, &mut map);
    walk(&store.join("snapshots"), "snapshots", false, &mut map);
    walk(&runtime_of(root), "pods", false, &mut map);
    walk(&root.join("state"), "state", true, &mut map);
    map
}

#[test]
fn gc_dry_runs_then_collects_what_gone_checkouts_left() {
    let base = scratch_base();
    assert!(
        is_btrfs(&base),
        "the gc journey fails closed: set SLIPFORK_TEST_ROOT to a Btrfs scratch root \
         (next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test)"
    );
    let scratch = Scratch::new(&base);
    let root = scratch.root().to_path_buf();
    // The store the CLI resolves for an unregistered root: the Btrfs mount's `.slipfork-store`.
    // A private store under the scratch root boots every image but refuses to start a `run:`
    // service, so the journey uses the store a real project does.
    let store = mount_store_for(&root);
    let tag = scratch.world_name();
    let keep = format!("{tag}k");
    let stop = format!("{tag}s");
    let gone = format!("{tag}g");
    let busy = format!("{tag}b");
    // Declared after `scratch`, so it drops first: a failing assertion still reaps the daemon and
    // deletes the shared-store worlds this journey creates.
    let _shared = SharedWorlds {
        root: root.clone(),
        store: store.clone(),
        names: vec![
            format!("busyfork--{busy}"),
            format!("spare--{keep}"),
            busy.clone(),
            stop.clone(),
            gone.clone(),
            keep.clone(),
        ],
    };
    let work = root.join("work");
    let keep_dir = work.join(&keep);
    let stop_dir = work.join(&stop);
    let gone_dir = work.join(&gone);
    let busy_dir = work.join(&busy);
    project(&keep_dir, &keep);
    project(&stop_dir, &stop);
    project(&gone_dir, &gone);
    project(&busy_dir, &busy);

    // `keep` runs; `stop` runs then stops with its checkout; `gone` stops, then its checkout vanishes.
    let up = run(&root, &keep_dir, &["up"]);
    assert_eq!(
        up.status.code(),
        Some(0),
        "{}\n{}",
        text(&up),
        failed_run_log(&root, &keep_dir, &text(&up))
    );
    let up = run(&root, &stop_dir, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    // `down` removes a world's lease, so the stopped world's image key is read while it still runs.
    let stop_image = lease_image(&store, &stop);
    let down = run(&root, &root, &["down", &stop]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down));
    let up = run(&root, &gone_dir, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    let down = run(&root, &root, &["down", &gone]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down));
    fs::remove_dir_all(&gone_dir).expect("the stopped checkout vanishes");

    // `busy` keeps a live fork when its checkout vanishes: its family is refused, never deleted.
    let up = run(&root, &busy_dir, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    let fork = run(&root, &busy_dir, &["fork", "busyfork"]);
    assert_eq!(fork.status.code(), Some(0), "{}", text(&fork));
    fs::remove_dir_all(&busy_dir).expect("the serving checkout vanishes");

    // `keep` forks `spare`, which stops and then loses its checkout while `keep` still serves.
    let fork = run(&root, &keep_dir, &["fork", "spare"]);
    assert_eq!(fork.status.code(), Some(0), "{}", text(&fork));
    let down = run(&root, &keep_dir, &["down", "spare"]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down));
    fs::remove_dir_all(keep_dir.join(".forks").join("spare")).expect("the fork checkout vanishes");

    let keep_image = lease_image(&store, &keep);
    assert!(
        node_dir(&store, &stop_image).is_dir(),
        "the stopped world's node is on disk"
    );
    let before = fingerprint(&root, &store);
    let status_before = run(&root, &root, &["status", "--json"]).stdout;

    // Phase 1: a dry run lists both sections and changes nothing, byte for byte.
    let dry = run(&root, &keep_dir, &["gc", "--dry-run"]);
    show("gc --dry-run", &["gc", "--dry-run"], &dry);
    let out = text(&dry);
    assert_eq!(dry.status.code(), Some(0), "{out}");
    assert!(out.contains("would delete worlds (2)"), "{out}");
    assert!(out.contains(&format!("○ {gone}")), "{out}");
    assert!(
        out.contains("○ spare"),
        "the fork is listed on its own: {out}"
    );
    assert!(out.contains("would clear image nodes"), "{out}");
    assert!(out.contains("would restart cold (1)"), "{out}");
    assert!(out.contains(&format!("○ {stop}")), "{out}");
    assert!(
        out.contains(&format!("● {keep}")) && out.contains("running"),
        "{out}"
    );
    assert!(
        out.contains(&format!("● {busy}")) && out.contains("fork-active"),
        "{out}"
    );
    assert!(
        out.contains("✓ Dry run: 2 worlds and") && out.ends_with("next: slipfork gc\n"),
        "{out}"
    );
    assert!(
        !out.contains('\x1b'),
        "NO_COLOR and a pipe emit no escapes: {out:?}"
    );

    // `--json` is one pure object: the same decisions, no progress rows, no escapes.
    let json_run = run(&root, &keep_dir, &["gc", "--dry-run", "--json"]);
    show(
        "gc --dry-run --json",
        &["gc", "--dry-run", "--json"],
        &json_run,
    );
    assert_eq!(json_run.status.code(), Some(0), "{}", text(&json_run));
    let reply: Value = serde_json::from_slice(&json_run.stdout)
        .expect("`gc --dry-run --json` is exactly one JSON object");
    assert_eq!(reply["dry_run"], json!(true), "{reply}");
    assert_eq!(reply["worlds"].as_array().map(Vec::len), Some(2), "{reply}");
    assert!(
        reply["nodes"]
            .as_array()
            .is_some_and(|nodes| !nodes.is_empty()),
        "{reply}"
    );
    assert!(
        reply["cold"]
            .as_array()
            .is_some_and(|cold| cold.iter().any(|row| row["world"] == json!(stop))),
        "{reply}"
    );
    assert!(
        reply["kept"]
            .as_array()
            .is_some_and(|kept| kept.contains(&json!({"world": busy, "reason": "fork-active"}))),
        "{reply}"
    );
    let after = fingerprint(&root, &store);
    // SQLite's `-shm` is the wal-index: a derived, memory-mapped cache that every reader rewrites
    // (even `status`), not ledger content. `state.db` and its `-wal` are compared byte for byte.
    let mut changed: Vec<String> = before
        .iter()
        .filter(|(path, _)| !path.ends_with("-shm"))
        .filter(|(path, stat)| after.get(*path) != Some(*stat))
        .map(|(path, stat)| format!("{path}: {stat} -> {:?}", after.get(path)))
        .collect();
    changed.extend(
        after
            .keys()
            .filter(|path| !before.contains_key(*path))
            .map(|path| format!("{path}: created")),
    );
    assert!(
        changed.is_empty(),
        "a dry run changes no byte under worlds/, snapshots/, pods, or the ledger; \
         {} path(s) differ: {:#?}",
        changed.len(),
        changed.iter().take(40).collect::<Vec<_>>()
    );
    assert_eq!(
        run(&root, &root, &["status", "--json"]).stdout,
        status_before,
        "status is unchanged by a dry run"
    );

    // Phase 2: the real run deletes the gone worlds, clears unused nodes, and keeps the rest.
    let gc = run(&root, &keep_dir, &["gc"]);
    show("gc (real run)", &["gc"], &gc);
    let out = text(&gc);
    assert_eq!(gc.status.code(), Some(0), "{out}");
    assert!(out.contains("✓ Collected 2 worlds and"), "{out}");
    assert!(!listed(&root, &gone), "`{gone}` is deleted: {out}");
    assert!(!listed(&root, "spare"), "the fork is deleted: {out}");
    assert!(listed(&root, &keep) && listed(&root, &stop), "{out}");
    assert!(listed(&root, &busy), "a refused family stays listed: {out}");
    assert!(
        !store.join("worlds").join(&gone).exists(),
        "the gone world's data is destroyed"
    );
    assert!(
        node_dir(&store, &keep_image).is_dir(),
        "a running world keeps its node"
    );
    assert!(
        !node_dir(&store, &stop_image).exists(),
        "a stopped world loses its node"
    );

    // A second run right after the first has nothing to collect. A boot seals nodes its lease does
    // not name (a failed build's prefix stays warm for the reconcile grace), so the restart comes
    // after this run.
    let again = run(&root, &keep_dir, &["gc"]);
    show("gc (second run)", &["gc"], &again);
    let out = text(&again);
    assert_eq!(again.status.code(), Some(0), "{out}");
    assert!(out.contains("✓ Nothing to collect"), "{out}");

    // The same real run as JSON: nothing is left, so the arrays are empty and nothing changes.
    let last = run(&root, &keep_dir, &["gc", "--json"]);
    show("gc --json (real run)", &["gc", "--json"], &last);
    assert_eq!(last.status.code(), Some(0), "{}", text(&last));
    let last_reply: Value =
        serde_json::from_slice(&last.stdout).expect("`gc --json` is one object");
    assert_eq!(last_reply["dry_run"], json!(false), "{last_reply}");
    assert!(
        last_reply["worlds"].as_array().is_some_and(Vec::is_empty),
        "{last_reply}"
    );
    assert!(
        last_reply["nodes"].as_array().is_some_and(Vec::is_empty),
        "{last_reply}"
    );

    // The stopped world with its checkout restarts cold: its next `up` rebuilds the node.
    let up = run(&root, &stop_dir, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    assert!(
        node_dir(&store, &stop_image).is_dir(),
        "the next up rebuilt the cleared node"
    );
}

/// The shared-store worlds this journey creates, deleted when the journey ends, pass or fail.
/// `Scratch` removes only its own folder, so the guard reaps the daemon and its worlds first (their
/// data is live until then), then deletes each subvolume: made writable, then removed.
struct SharedWorlds {
    root: PathBuf,
    store: PathBuf,
    names: Vec<String>,
}

impl Drop for SharedWorlds {
    fn drop(&mut self) {
        let _ = daemon_reap::reap(
            &runtime_of(&self.root),
            &self.root.join("state"),
            &self.root.join("data"),
        );
        for name in &self.names {
            let path = self.store.join("worlds").join(name);
            if !path.exists() {
                continue;
            }
            let _ = Command::new("btrfs")
                .args(["property", "set", "-ts"])
                .arg(&path)
                .args(["ro", "false"])
                .status();
            match Command::new("btrfs")
                .args(["subvolume", "delete"])
                .arg(&path)
                .output()
            {
                Ok(output) if output.status.success() => {}
                _ => eprintln!(
                    "could not delete the shared-store world `{name}` at `{}`",
                    path.display()
                ),
            }
        }
    }
}
