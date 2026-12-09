//! Live (real Btrfs, real `crun` pods, real registry pull) proof that the project verbs read the
//! nearest `Forkfile` above the working directory: `up`, `ps`, `exec`, and `down` run from a
//! subfolder act on the project root, and a `Forkfile` in the subfolder takes over from there.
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
use std::path::PathBuf;

use dead_root::{Scratch, is_btrfs, run, text};

const DOCKERFILE: &str = "FROM python:3.13-slim\nWORKDIR /project\n";

// `web` sleeps, so the world stays `running` while the verbs run from the subfolder.
const FORKFILE: &str = r#"# forkfile: 0.1
image app . {
  dockerfile Dockerfile
  service web {
    run: sh -c 'exec sleep 600'
  }
}
"#;

#[test]
fn project_verbs_from_a_subfolder_act_on_the_project_root() {
    // The scratch base is read here, in the test; `support/` never reads the environment.
    let base = std::env::var_os("SLIPFORK_TEST_ROOT")
        .map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from);
    assert!(
        is_btrfs(&base),
        "the project-root journey fails closed: set SLIPFORK_TEST_ROOT to a Btrfs scratch root \
         (next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test)"
    );
    let scratch = Scratch::new(&base);
    let root = scratch.root().to_path_buf();
    let project = root.join("notes");
    let api = project.join("api");
    fs::create_dir_all(&api).expect("the project subfolder");
    fs::write(project.join("Forkfile"), FORKFILE).expect("write the root Forkfile");
    fs::write(project.join("Dockerfile"), DOCKERFILE).expect("write the root Dockerfile");

    // `up` from the subfolder boots the project root, exactly as `up` from the root does.
    let up = run(&root, &api, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    let listing = text(&run(&root, &api, &["ps"]));
    assert!(
        listing
            .lines()
            .any(|line| line.contains("web") && line.contains("running")),
        "`ps` from the subfolder must show the root world:\n{listing}"
    );

    // `exec` from the subfolder reaches the root project's running service.
    let ran = run(
        &root,
        &api,
        &["exec", "web", "--", "sh", "-c", "echo from-api-$((6*7))"],
    );
    assert_eq!(ran.status.code(), Some(0), "{}", text(&ran));
    assert!(
        String::from_utf8_lossy(&ran.stdout).contains("from-api-42"),
        "{}",
        text(&ran)
    );

    // `down` from the subfolder stops the root world, which the root then reports as stopped.
    let down = run(&root, &api, &["down"]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down));
    let stopped = text(&run(&root, &project, &["ps"]));
    assert!(
        stopped.contains("stopped"),
        "`down` from the subfolder must stop the root world:\n{stopped}"
    );

    // A Forkfile inside the subfolder makes that folder the project: its own world, not the root's.
    fs::write(api.join("Forkfile"), FORKFILE).expect("write the nested Forkfile");
    fs::write(api.join("Dockerfile"), DOCKERFILE).expect("write the nested Dockerfile");
    let nested = run(&root, &api, &["up"]);
    assert_eq!(nested.status.code(), Some(0), "{}", text(&nested));
    let nested_listing = text(&run(&root, &api, &["ps"]));
    assert!(
        nested_listing.contains("api") && nested_listing.contains("running"),
        "the nested Forkfile must boot its own world:\n{nested_listing}"
    );
    let nested_down = run(&root, &api, &["down"]);
    assert_eq!(nested_down.status.code(), Some(0), "{}", text(&nested_down));
}
