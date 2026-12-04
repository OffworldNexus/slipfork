//! Fork journey 2: a mismatched re-up, the dirty-drop refusal, and a fork that rolls back every trace.

use super::*;

pub(super) fn phase(lab: &Lab, fork_project: &Path, fork_world: &Path) {
    // Breaking the paired epoch re-runs `pre-deploy`, and a real `front/Dockerfile` input change
    // forces the re-evaluated build to miss at least one step instead of reporting `cached`.
    let layout = StoreLayout::at(&lab.store_root);
    let demo = WorldName::parse("demo").expect("valid world");
    let feat = ForkName::parse("feat-auth").expect("valid fork");
    let fork_pg = layout.fork_world_clone(&demo, &feat, ResourceKind::Postgres, "pg");
    let pg_stamp = fork_pg.join(slipfork_world::PG_STAMP_FILE);
    let mut stamp: serde_json::Value =
        serde_json::from_slice(&fs::read(&pg_stamp).expect("fork PG stamp")).expect("stamp JSON");
    stamp["world_epoch"] = serde_json::Value::String("mismatched".to_owned());
    fs::write(&pg_stamp, serde_json::to_vec(&stamp).expect("encode")).expect("break the epoch");
    // A stamp-only rewrite leaves every step digest intact, so the engine may legitimately report
    // `cached`. Insert a run-unique `RUN` instruction inside the `dev` stage the Forkfile actually
    // selects (`on dev: stage dev`); an EOF `RUN` would only edit an unused later stage, and a
    // constant instruction would stay `cached` on a second identical run.
    let front_dockerfile = fork_project.join("front/Dockerfile");
    let document =
        fs::read_to_string(&front_dockerfile).expect("read the fork `frontend` Dockerfile");
    let Some(build_stage) = document.find("FROM dev AS build") else {
        panic!("the demo `frontend` Dockerfile must define `FROM dev AS build`: {document:?}");
    };
    let mut changed = document[..build_stage].to_owned();
    if !changed.ends_with('\n') {
        changed.push('\n');
    }
    changed.push_str(&format!("RUN echo {}\n", unique_suffix()));
    changed.push_str(&document[build_stage..]);
    fs::write(&front_dockerfile, changed).expect("change a real `frontend` Dockerfile input");
    let down = lab.run_in(fork_project, &["down"]);
    assert!(
        down.status.success(),
        "{}",
        String::from_utf8_lossy(&down.stderr)
    );
    let reup = lab.run_in(fork_project, &["up", "--json"]);
    let reup_reply = lab.json(&reup, "mismatched re-up");
    assert!(
        reup_reply["nodes"].as_array().is_some_and(|nodes| nodes
            .iter()
            .any(|node| { node["name"] == "frontend" && node["state"] == "built" })),
        "a mismatched epoch plus a changed `front/Dockerfile` must rebuild `frontend`: {reup_reply}"
    );
    assert!(
        reup_reply["nodes"].as_array().is_some_and(|nodes| nodes
            .iter()
            .any(|node| node["kind"] == "hook" && node["name"] == "api:pre-deploy")),
        "a mismatched epoch must re-run `pre-deploy`: {reup_reply}"
    );

    // Dirty work is refused before anything stops, with exactly one remedy.
    fs::write(fork_project.join("untracked.txt"), "dirty\n").expect("write dirty work");
    let dirty = lab.run(&["drop", "feat-auth"]);
    assert_eq!(dirty.status.code(), Some(1), "{dirty:?}");
    let stderr = String::from_utf8_lossy(&dirty.stderr);
    assert!(stderr.contains("uncommitted changes"), "{stderr}");
    assert!(stderr.contains("slipfork drop feat-auth -f"), "{stderr}");
    assert_eq!(stderr.matches("next:").count(), 1, "{stderr}");

    let drop = lab.run(&["drop", "feat-auth", "-f", "--json"]);
    let dropped = lab.json(&drop, "drop feat-auth");
    assert_eq!(dropped["dropped"], "feat-auth");
    assert!(
        !fork_project.exists(),
        "the project snapshot must be removed"
    );
    assert!(
        !fork_world.exists(),
        "the fork world snapshot must be removed"
    );
    assert!(!fork_pg.exists(), "the fork PG clone must be removed");
    assert!(
        !layout
            .world_pods(&StoreLayout::fork_world_name(&demo, &feat))
            .exists(),
        "the fork's ephemeral pod clones must be removed"
    );
    let missing = lab.run(&["drop", "feat-auth"]);
    assert_eq!(missing.status.code(), Some(1), "{missing:?}");
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no fork named"));

    // A fork that fails after its snapshots must roll back every trace (project snapshot, world
    // clone, pod rootfs clones, tmpfs bundles) so the name is reusable immediately.
    let git = require_tool("git");
    let parent_branch = String::from_utf8_lossy(
        &Command::new(&git)
            .arg("-C")
            .arg(&lab.project)
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .output()
            .expect("read the parent branch")
            .stdout,
    )
    .trim()
    .to_owned();
    let git_run = |args: &[&str]| {
        let status = Command::new(&git)
            .arg("-C")
            .arg(&lab.project)
            .args(args)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    };
    git_run(&["branch", "-f", "feat-auth"]);
    git_run(&["switch", "-q", "feat-auth"]);
    fs::write(lab.project.join("guard.txt"), "committed\n").expect("write the branch guard");
    git_run(&["add", "guard.txt"]);
    git_run(&["commit", "-q", "-m", "guard"]);
    git_run(&["switch", "-q", &parent_branch]);
    // An untracked file whose path `feat-auth` tracks makes the fork's branch switch refuse.
    fs::write(lab.project.join("guard.txt"), "untracked\n").expect("write the conflicting file");
    let refused = lab.run(&["fork", "feat-auth"]);
    assert!(!refused.status.success(), "the conflicting fork must fail");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("next:"), "{stderr}");
    assert!(
        !lab.fork_project().exists(),
        "a failed fork must remove its project snapshot: {stderr}"
    );
    assert!(
        !lab.fork_world().exists(),
        "a failed fork must remove its world clone: {stderr}"
    );
    assert!(
        !lab.store_root.join("pods/feat-auth--demo").exists(),
        "a failed fork must remove its pod rootfs clones: {stderr}"
    );
    assert!(
        !lab.runtime.join("slipfork/pods/feat-auth--demo").exists(),
        "a failed fork must remove its tmpfs bundles and stale `crun` state: {stderr}"
    );
    fs::remove_file(lab.project.join("guard.txt")).expect("drop the conflicting file");
    let retry = lab.run(&["fork", "feat-auth", "--json"]);
    assert!(
        retry.status.success(),
        "the same fork name must be reusable immediately: stdout={}\nstderr={}",
        String::from_utf8_lossy(&retry.stdout),
        String::from_utf8_lossy(&retry.stderr)
    );
    assert!(
        is_subvolume_path(&lab.fork_project()).unwrap_or(false),
        "the retried fork must materialise its project snapshot"
    );
    let cleanup = lab.run(&["drop", "feat-auth", "-f"]);
    assert!(
        cleanup.status.success(),
        "dropping the retried fork failed: {}",
        String::from_utf8_lossy(&cleanup.stderr)
    );
    let _ = Command::new(&git)
        .arg("-C")
        .arg(&lab.project)
        .args(["branch", "-D", "feat-auth"])
        .status();

    let down = lab.run(&["down"]);
    assert!(
        down.status.success(),
        "{}",
        String::from_utf8_lossy(&down.stderr)
    );
    lab.shutdown_daemon();
    assert!(
        wait_until(
            || daemons_for(&lab.runtime, &lab.state_home).is_empty(),
            Duration::from_secs(10)
        ),
        "no `__daemon` or supervisor may survive: {:?}",
        daemons_for(&lab.runtime, &lab.state_home)
    );
}
