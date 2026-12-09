//! One-off `exec` against a world that has a live service, and against an empty world (only its
//! image, no services), on real Btrfs, real crun pods, and a real image.
//!
//! Feature `live` only (`make live-test`, which provisions `SLIPFORK_TEST_ROOT` on a Btrfs mount,
//! with registry egress for `python:3.13-slim`). Every missing capability fails closed.
//!
//! What this proves: an `exec` into an image never stops a live service, its one-off pod is
//! reaped, and an `exec` into an empty world runs in a fresh pod that is reaped while `down` still
//! stops the world.
//!
//! What it does not prove: an empty world torn down after an idle window. The code has no idle
//! timer. The only empty-world teardown is a boot that fails before any declared-graph pod
//! launches (`world/supervise.rs`, `has_live_world`). The liveness decision itself is the unit
//! table in `world/runtime/pods.rs`.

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

use std::fs;
use std::path::{Path, PathBuf};

use dead_root::{Scratch, is_btrfs, run, runtime_of, text};

const DOCKERFILE: &str = "FROM python:3.13-slim\nWORKDIR /project\n";

// `web` listens on 8000 for as long as the world runs, so it is a live service.
const LIVE_SERVICE: &str = r#"# forkfile: 0.1
image app . {
  dockerfile Dockerfile
  service web {
    port 8000
    run: python -m http.server 8000
  }
}
"#;

// No service at all: the world is only its image.
const EMPTY: &str = "# forkfile: 0.1\nimage app . {\n  dockerfile Dockerfile\n}\n";

#[test]
fn a_one_off_exec_never_takes_down_a_world_with_a_live_service() {
    let (_scratch, root, project) = lab(LIVE_SERVICE);
    let _up = run(&root, &project, &["up"]);
    assert!(
        listed_as(&root, &project, "web", "running"),
        "`web` must be running before the one-off:\n{}",
        text(&run(&root, &project, &["ps"]))
    );

    // A running service execs into its own live pod: no one-off starts, so no "fresh pod" note.
    let live = run(
        &root,
        &project,
        &["exec", "web", "--", "sh", "-c", "echo live-ran"],
    );
    assert_eq!(live.status.code(), Some(0), "{}", text(&live));
    assert!(
        String::from_utf8_lossy(&live.stdout).contains("live-ran"),
        "{}",
        text(&live)
    );
    assert!(
        !text(&live).contains("fresh pod"),
        "a running service must not start a one-off pod:\n{}",
        text(&live)
    );
    assert!(
        listed_as(&root, &project, "web", "running"),
        "`web` must still run after exec into it:\n{}",
        text(&run(&root, &project, &["ps"]))
    );

    // The image target starts a fresh one-off pod; its command's stdout and exit code come back.
    let ran = run(
        &root,
        &project,
        &["exec", "app", "--", "sh", "-c", "echo oneoff-ran; exit 4"],
    );
    assert_eq!(ran.status.code(), Some(4), "{}", text(&ran));
    assert!(
        String::from_utf8_lossy(&ran.stdout).contains("oneoff-ran"),
        "{}",
        text(&ran)
    );

    // The one-off exit never stops `web`, and its pod is reaped.
    assert!(
        listed_as(&root, &project, "web", "running"),
        "`web` must still run after the one-off exec:\n{}",
        text(&run(&root, &project, &["ps"]))
    );
    let leftover = leftover_oneoffs(&root)
        .into_iter()
        .chain(leftover_oneoffs(&runtime_of(&root)))
        .collect::<Vec<PathBuf>>();
    assert!(
        leftover.is_empty(),
        "one-off pods left behind: {leftover:?}"
    );

    let down = run(&root, &project, &["down"]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down));
}

#[test]
fn exec_into_an_empty_world_runs_in_a_fresh_pod_and_down_still_stops_it() {
    let (_scratch, root, project) = lab(EMPTY);
    let up = run(&root, &project, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));

    // Nothing but the image is up, so the one-off is the only pod this world has.
    let ran = run(
        &root,
        &project,
        &["exec", "app", "--", "sh", "-c", "echo empty-ran"],
    );
    assert_eq!(ran.status.code(), Some(0), "{}", text(&ran));
    assert!(
        String::from_utf8_lossy(&ran.stdout).contains("empty-ran"),
        "{}",
        text(&ran)
    );
    let leftover = leftover_oneoffs(&root)
        .into_iter()
        .chain(leftover_oneoffs(&runtime_of(&root)))
        .collect::<Vec<PathBuf>>();
    assert!(
        leftover.is_empty(),
        "one-off pods left behind: {leftover:?}"
    );

    // `down` stops the empty world; a later `exec` names `up`, never a surviving one-off.
    let down = run(&root, &project, &["down"]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down));
    let gone = run(&root, &project, &["exec", "app", "--", "true"]);
    assert_eq!(gone.status.code(), Some(1), "{}", text(&gone));
    assert!(text(&gone).contains("run `slipfork up`"), "{}", text(&gone));
}

/// A fresh scratch root on Btrfs holding one project with `forkfile`; fails closed otherwise. The
/// returned `Scratch` reaps the daemon and every subvolume when the test ends.
fn lab(forkfile: &str) -> (Scratch, PathBuf, PathBuf) {
    // The scratch base is read here, in the test; `support/` never reads the environment.
    let base = std::env::var_os("SLIPFORK_TEST_ROOT")
        .map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from);
    assert!(
        is_btrfs(&base),
        "the one-off lab fails closed: set SLIPFORK_TEST_ROOT to a Btrfs scratch root \
         (next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test)"
    );
    let scratch = Scratch::new(&base);
    let root = scratch.root().to_path_buf();
    let project = root.join("app");
    fs::create_dir_all(&project).expect("the project folder");
    fs::write(project.join("Forkfile"), forkfile).expect("write the Forkfile");
    fs::write(project.join("Dockerfile"), DOCKERFILE).expect("write the Dockerfile");
    (scratch, root, project)
}

/// Whether `ps` lists a row naming `target` with `state`.
fn listed_as(root: &Path, project: &Path, target: &str, state: &str) -> bool {
    text(&run(root, project, &["ps"]))
        .lines()
        .any(|line| line.contains(target) && line.contains(state))
}

/// Every `oneoff-*` folder or subvolume below `dir`; a reaped one-off leaves none.
fn leftover_oneoffs(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_dir() {
            continue;
        }
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with("oneoff-") {
            found.push(path.clone());
        }
        found.extend(leftover_oneoffs(&path));
    }
    found
}
