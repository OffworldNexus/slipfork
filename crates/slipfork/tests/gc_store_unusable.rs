//! `slipfork gc` on a store that is not Btrfs: the kept row prints the store's cause line and one
//! `next:` remedy, and `--json` carries the same two strings on that kept entry. Nothing is
//! deleted: the ledger row and the plain store both survive.
//!
//! Real disk and the real `slipfork` binary, no mocks. The scratch root lives on `/var/tmp` (or
//! `/dev/shm` when `/var/tmp` is Btrfs), so this journey runs on every host.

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
use serde_json::{Value, json};

const ANSI: &str = "\u{1b}[";

#[test]
fn gc_names_the_store_that_is_not_btrfs_and_keeps_the_row() {
    let _lab = lab();
    let scratch = Scratch::new(&plain_base());
    let root = scratch.root().to_path_buf();

    // A root `hello` whose checkout is gone and whose store is a plain folder, not Btrfs.
    let store = root.join("plain/.slipfork-store");
    fs::create_dir_all(&store).expect("a plain store folder");
    let old = root.join("a/hello");
    checkout(&old);
    register_root_at(&scratch, "hello", &old, &store);
    fs::remove_dir_all(&old).expect("the old checkout vanishes");

    let cause = format!("the store `{}` of `hello` is not on Btrfs", store.display());
    let next = format!(
        "mount the Btrfs store at `{}`, then retry `slipfork gc`",
        store.display()
    );

    // The real run: the kept row, its cause line, and exactly one `next:` line.
    let gc = run(&root, &root, &["gc"]);
    let out = text(&gc);
    assert_eq!(gc.status.code(), Some(0), "{out}");
    assert!(out.contains("● hello  store-unusable"), "{out}");
    assert!(out.lines().any(|line| line.trim() == cause), "{out}");
    assert_eq!(out.matches("next:").count(), 1, "one next: line: {out}");
    assert!(
        out.lines()
            .any(|line| line.trim() == format!("next: {next}")),
        "{out}"
    );
    assert!(
        !out.contains(ANSI),
        "NO_COLOR and a pipe emit zero ANSI: {out}"
    );
    assert_eq!(
        named_rows(&scratch.state(), "hello").len(),
        1,
        "the row survives: {out}"
    );

    // `--json`: the kept entry carries the same two strings, with no ANSI.
    let json_run = run(&root, &root, &["gc", "--json"]);
    let stdout = String::from_utf8_lossy(&json_run.stdout).into_owned();
    assert_eq!(json_run.status.code(), Some(0), "{stdout}");
    assert!(!stdout.contains(ANSI), "--json emits zero ANSI: {stdout}");
    let reply: Value = serde_json::from_str(&stdout).expect("`gc --json` is one JSON object");
    assert_eq!(reply["kept"].as_array().map(Vec::len), Some(1), "{stdout}");
    assert_eq!(
        reply["kept"][0],
        json!({
            "world": "hello",
            "reason": "store-unusable",
            "detail": cause,
            "next": next,
        }),
        "{stdout}"
    );
    assert_eq!(
        named_rows(&scratch.state(), "hello").len(),
        1,
        "the row survives `--json`: {stdout}"
    );
    assert!(store.is_dir(), "the plain store is never touched");

    // A dry run keeps the same row with the same cause line.
    let dry = run(&root, &root, &["gc", "--dry-run"]);
    let dry_out = text(&dry);
    assert_eq!(dry.status.code(), Some(0), "{dry_out}");
    assert!(
        dry_out.lines().any(|line| line.trim() == cause),
        "{dry_out}"
    );
}
