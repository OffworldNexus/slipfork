//! The one-off `exec` journey on real Btrfs, real crun pods, and a real image, in one boot: a
//! service that crashes at start is entered in a fresh pod that carries the service's runtime env,
//! the dev mount and `/opt/slipfork/venv`; the command's own exit code comes back; the service stays
//! `failed`; no one-off pod or rootfs clone is left behind; an unknown target in a running world
//! names `slipfork ps`; `exec` without `--` names `slipfork shell`; and a world that is down names
//! `slipfork up`.
//!
//! Feature `live` only (`make live-test`, which provisions `SLIPFORK_TEST_ROOT` on a Btrfs mount,
//! with registry egress for `python:3.13-slim`). Every missing capability fails closed.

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

// `web` exits 1 at start, so its record is `failed` once `up` finishes; the world keeps running.
// `ONEOFF_MARKER` is runtime `env` that the one-off pod must see, exactly as `web` would.
const FORKFILE: &str = r#"# forkfile: 0.1
env common {
  ONEOFF_MARKER = "oneoff-env-42"
}
image app . {
  dockerfile Dockerfile
  use env common
  service web {
    port 8000
    run: sh -c 'echo crash-marker >&2; exit 1'
  }
}
"#;

/// A host-only file: it reaches the pod only through the dev mount of the project folder.
const DEV_MARKER_FILE: &str = "dev-marker.txt";
const DEV_MARKER: &str = "dev-mount-42";

#[test]
fn exec_enters_a_crashed_service_in_a_fresh_pod_and_leaves_it_failed() {
    // The scratch base is read here, in the test; `support/` never reads the environment.
    let base = std::env::var_os("SLIPFORK_TEST_ROOT")
        .map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from);
    assert!(
        is_btrfs(&base),
        "the one-off journey fails closed: set SLIPFORK_TEST_ROOT to a Btrfs scratch root \
         (next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test)"
    );
    let scratch = Scratch::new(&base);
    let root = scratch.root().to_path_buf();
    let project = root.join("app");
    fs::create_dir_all(&project).expect("the project folder");
    fs::write(project.join("Forkfile"), FORKFILE).expect("write the Forkfile");
    fs::write(project.join("Dockerfile"), DOCKERFILE).expect("write the Dockerfile");
    fs::write(project.join(DEV_MARKER_FILE), DEV_MARKER).expect("write the dev marker");

    let _up = run(&root, &project, &["up"]);
    let listing = text(&run(&root, &project, &["ps"]));
    assert!(
        listing
            .lines()
            .any(|line| line.contains("web") && line.contains("failed")),
        "`web` must be failed after `up`:\n{listing}"
    );

    // The command runs in a fresh pod: its stdout, the one dim note on stderr, its exit code.
    let ran = run(
        &root,
        &project,
        &["exec", "web", "--", "sh", "-c", "echo ran-$((6*7)); exit 3"],
    );
    assert_eq!(ran.status.code(), Some(3), "{}", text(&ran));
    assert!(
        String::from_utf8_lossy(&ran.stdout).contains("ran-42"),
        "{}",
        text(&ran)
    );
    assert!(
        String::from_utf8_lossy(&ran.stderr)
            .contains("web isn't running; running in a fresh pod of image app"),
        "{}",
        text(&ran)
    );

    // The pod is the service's world, not a bare image: the runtime env, the dev mount and the
    // world's venv are all there.
    let probe = format!(
        "test -d /opt/slipfork/venv && echo ENVKEY=$ONEOFF_MARKER && test -f /project/{DEV_MARKER_FILE} && cat /project/{DEV_MARKER_FILE}"
    );
    let env = run(
        &root,
        &project,
        &["exec", "web", "--", "sh", "-c", probe.as_str()],
    );
    assert_eq!(env.status.code(), Some(0), "{}", text(&env));
    let out = String::from_utf8_lossy(&env.stdout);
    assert!(out.contains("ENVKEY=oneoff-env-42"), "{}", text(&env));
    assert!(out.contains(DEV_MARKER), "{}", text(&env));

    let zero = run(&root, &project, &["exec", "web", "--", "true"]);
    assert_eq!(zero.status.code(), Some(0), "{}", text(&zero));
    let one = run(&root, &project, &["exec", "web", "--", "false"]);
    assert_eq!(one.status.code(), Some(1), "{}", text(&one));

    // Entering the service changed nothing: still failed, and every one-off pod was reaped.
    let after = text(&run(&root, &project, &["ps"]));
    assert!(
        after
            .lines()
            .any(|line| line.contains("web") && line.contains("failed")),
        "`web` must stay failed after `exec`:\n{after}"
    );
    let leftover = leftover_oneoffs(&root)
        .into_iter()
        .chain(leftover_oneoffs(&runtime_of(&root)))
        .collect::<Vec<PathBuf>>();
    assert!(
        leftover.is_empty(),
        "one-off pods left behind: {leftover:?}"
    );

    // An unknown target in a running world points at `ps`, never back at `up`.
    let unknown = run(&root, &project, &["exec", "nosuch", "--", "true"]);
    assert_eq!(unknown.status.code(), Some(1), "{}", text(&unknown));
    let refusal = text(&unknown);
    assert!(
        refusal.contains("next: run `slipfork ps` to list the running targets, then pass one"),
        "{refusal}"
    );
    assert!(!refusal.contains("slipfork up"), "{refusal}");

    // No `--`: the remedy names the shell verb for this same target.
    let bare = run(&root, &project, &["exec", "web"]);
    assert_eq!(bare.status.code(), Some(2), "{}", text(&bare));
    assert!(
        text(&bare).contains("slipfork shell web"),
        "{}",
        text(&bare)
    );

    // World down: the one clear remedy is `slipfork up`, never a loop back into `exec`.
    let down = run(&root, &project, &["down"]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down));
    let gone = run(&root, &project, &["exec", "web", "--", "true"]);
    assert_eq!(gone.status.code(), Some(1), "{}", text(&gone));
    assert!(text(&gone).contains("run `slipfork up`"), "{}", text(&gone));
    assert_eq!(
        text(&gone).matches("slipfork up").count(),
        1,
        "{}",
        text(&gone)
    );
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
