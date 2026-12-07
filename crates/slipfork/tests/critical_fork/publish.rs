//! A fork whose registry publish cannot persist rolls back atomically, leaking no pods or snapshots.

use super::*;

pub(super) fn body() {
    let _guard = LAB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let lab = Lab::new();
    let up = lab.run(&["up", "--json"]);
    let _ = lab.json(&up, "up");
    let git = require_tool("git");
    let git_run = |args: &[&str]| {
        let status = Command::new(&git)
            .arg("-C")
            .arg(&lab.project)
            .args(args)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    };
    const ROLLBACK_FORKFILE: &str = concat!(
        "# forkfile: 0.1\n",
        "domain main\n",
        "image backend ./api {\n",
        "  service api {\n",
        "    run: sleep 3600\n",
        "  }\n",
        "  service worker {\n",
        "    run: sleep 3600\n",
        "  }\n",
        "}\n",
    );
    fs::write(lab.project.join("Forkfile"), ROLLBACK_FORKFILE).expect("write the rollback fixture");
    git_run(&["add", "Forkfile"]);
    git_run(&["commit", "-q", "-m", "rollback fixture"]);
    let canonical_parent = fs::canonicalize(&lab.project).expect("canonical parent project");
    let rollback_project = canonical_parent.join(".forks/rollback");
    let rollback_world = lab.store_root.join("worlds/rollback--demo");
    let state_dir = lab.state_home.join("slipfork");
    // A directory planted at the daemon's lease publish temp name is inherited by the fork's own
    // world snapshot, so `Lease::write_atomic`'s `fs::write` is refused with `EISDIR` after every
    // pod booted; the parent's live lease is untouched: a real refusal, no mocks.
    let blocked = BlockedLeaseInstall::new(&lab.store_root.join("worlds/demo"), lab.daemon_pid());
    let failed = lab.run(&["fork", "rollback", "--json"]);
    // `--json` reports the daemon failure as a final `{"error": …}` frame on stdout.
    let transcript = format!(
        "{}{}",
        String::from_utf8_lossy(&failed.stdout),
        String::from_utf8_lossy(&failed.stderr)
    );
    assert!(
        !failed.status.success(),
        "a refused lease publish must fail the fork: {transcript}"
    );
    assert!(
        transcript.contains(".slipfork-lease.json"),
        "the fork must fail publishing its lease, not during boot: {transcript}"
    );
    // `--json` carries its one remedy in `error.next` (never a literal `next:` line), so exactly
    // one remedy key may appear and the message must not smuggle an embedded one.
    assert_eq!(
        transcript.matches("\"next\":").count(),
        1,
        "one refused publish surfaces exactly one remedy: {transcript}"
    );
    assert!(
        !transcript.contains("next:"),
        "a `--json` failure must not carry a second `next:` remedy: {transcript}"
    );
    assert!(
        !transcript.contains("exited with"),
        "the `api`/`worker` services must stay healthy: {transcript}"
    );
    // The streamed frames prove both sibling pods were live before the publish failed.
    let booted: Vec<serde_json::Value> = String::from_utf8_lossy(&failed.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str(line.trim()).ok())
        .collect();
    for service in ["api", "worker"] {
        assert!(
            booted.iter().any(|frame| {
                frame["event"] == "started"
                    && frame["kind"] == "service"
                    && frame["name"] == service
            }),
            "`{service}` must already be live when the registry write fails: {booted:?}"
        );
    }
    assert!(
        !booted.iter().any(|frame| frame["event"] == "ready"),
        "a rolled-back fork must never announce `ready` to the CLI: {booted:?}"
    );
    assert!(
        !rollback_project.exists(),
        "the failed fork must remove its project snapshot"
    );
    assert!(
        !is_subvolume_path(&rollback_world).unwrap_or(false) && !rollback_world.exists(),
        "the failed fork must remove its world snapshot"
    );
    let world_leftovers: Vec<String> = fs::read_dir(lab.store_root.join("worlds"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("rollback--demo"))
        .collect();
    assert!(
        world_leftovers.is_empty(),
        "the failed fork must leave no world or `.pg` clone: {world_leftovers:?}"
    );
    assert!(
        !lab.store_root.join("pods/rollback--demo").exists(),
        "the failed fork must remove its pod rootfs clones"
    );
    assert!(
        !lab.runtime.join("slipfork/pods/rollback--demo").exists(),
        "the failed fork must remove its tmpfs bundles and stale `crun` state"
    );
    assert!(
        wait_until(
            || processes_naming(&rollback_project).is_empty(),
            Duration::from_secs(10)
        ),
        "no supervisor or pod may survive a rolled-back fork: {:?}",
        processes_naming(&rollback_project)
    );
    // The blocker is only needed for the refusal: remove it before the ledger view and the retry.
    std::mem::drop(blocked);
    assert!(
        state_dir.join("state.db").is_file(),
        "the daemon's SQLite ledger lives at `state.db`, not `worlds.json`"
    );
    // The daemon's live view must agree: parent present, no rolled-back fork row or nested fork.
    fn world_rows<'a>(rows: &'a [serde_json::Value], out: &mut Vec<&'a serde_json::Value>) {
        for row in rows {
            out.push(row);
            if let Some(forks) = row["forks"].as_array() {
                world_rows(forks, out);
            }
        }
    }
    let status = lab.run(&["status", "--json"]);
    let status_reply = lab.json(&status, "status after the rollback");
    let mut rows = Vec::new();
    world_rows(
        status_reply["worlds"].as_array().expect("status worlds"),
        &mut rows,
    );
    assert!(
        rows.iter().any(|row| row["world"] == "demo"),
        "the daemon must still report the live parent world: {status_reply}"
    );
    assert!(
        !rows
            .iter()
            .any(|row| row["world"] == "rollback--demo" || row["fork"] == "rollback"),
        "the daemon must not report a rolled-back fork: {status_reply}"
    );
    // The ledger is writable again and the parent lease is restored, so the same name must pass
    // preflight and boot to `ready`.
    let retry = lab.run(&["fork", "rollback", "--json"]);
    let retry_stderr = String::from_utf8_lossy(&retry.stderr);
    assert!(
        retry.status.success(),
        "the same fork name must be reusable immediately: {retry_stderr}"
    );
    let retried = lab.json(&retry, "retried fork");
    assert_eq!(retried["world"], "rollback--demo", "{retried}");
    assert!(
        is_subvolume_path(&rollback_project).unwrap_or(false),
        "the retried fork must materialise its project snapshot"
    );
    let rollback_drop = lab.run(&["drop", "rollback", "-f", "--json"]);
    let _ = lab.json(&rollback_drop, "drop rollback");
    lab.daemons.0.assert_none_left();
}
