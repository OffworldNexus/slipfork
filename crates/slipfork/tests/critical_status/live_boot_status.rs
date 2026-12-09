//! Journey 2: typed `status`/`ps` rows, the orphan reap, stopped and broken forks.

use super::*;

pub(super) fn phase(project: &Path, env: &LabEnv, world_id: &str) {
    // 2. The typed status/ps surfaces: rows, resources, colours, and `--json` fields.
    let status = run(project, env, &["status", "--json"]);
    assert!(status.status.success(), "{status:?}");
    let status_json: serde_json::Value =
        serde_json::from_slice(&status.stdout).expect("status --json parses");
    let world = &status_json["worlds"][0];
    assert_eq!(world["url"], format!("http://{world_id}.localhost"));
    let rows = services(world);
    let ids: Vec<&str> = rows
        .iter()
        .filter_map(|service| service["id"].as_str())
        .collect();
    for id in ["alpha", "beta", "pg", "cache", "uploads"] {
        assert!(ids.contains(&id), "missing `{id}`: {ids:?}");
    }
    let uploads = rows
        .iter()
        .find(|service| service["id"] == "uploads")
        .expect("uploads row");
    assert_eq!(uploads["cdn"], "assets-cdn");
    assert_eq!(uploads["policy"], "public-read");
    assert_eq!(uploads["running"], true);
    assert_eq!(uploads["orphaned"], false);

    let human = run(project, env, &["status"]);
    assert!(human.status.success());
    let human = String::from_utf8(human.stdout).expect("status is UTF-8");
    assert!(human.contains(&format!("● {world_id}")), "{human}");
    assert!(human.contains("postgres 18"), "{human}");
    // The declared database is a grey child under its postgres row, indented under `support`.
    assert!(
        human
            .lines()
            .any(|line| line.starts_with("     ") && line.ends_with("└─ app_db")),
        "the `app_db` child must print under the postgres row: {human}"
    );
    assert!(human.contains("valkey 9"), "{human}");
    assert!(human.contains("s3 (public-read)"), "{human}");
    assert!(!human.contains('\u{1b}'), "{human}");

    let ps = run(project, env, &["ps", "--json"]);
    assert!(ps.status.success(), "{ps:?}");
    let reply: serde_json::Value = serde_json::from_slice(&ps.stdout).expect("ps --json");
    let rows = services(&reply["worlds"][0]);
    for id in ["alpha", "beta"] {
        let row = rows
            .iter()
            .find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("missing `{id}`: {rows:?}"));
        assert_eq!(row["running"], true, "{row}");
        assert_eq!(row["orphaned"], false, "{row}");
    }
    let pg = rows.iter().find(|row| row["id"] == "pg").expect("pg row");
    assert_eq!(pg["kind"], "postgres");
    assert_eq!(pg["databases"], serde_json::json!(["app_db"]), "{pg}");
    let scoped = run(project, env, &["ps"]);
    assert!(scoped.status.success());
    assert!(String::from_utf8_lossy(&scoped.stdout).contains("postgres 18"));
    assert!(String::from_utf8_lossy(&scoped.stdout).contains("└─ app_db"));

    // 3. Delete `beta`: the live pod stays visible yellow `orphaned`, then `up` reaps it.
    fs::write(project.join("Forkfile"), ONE_SERVICE).expect("write the reduced Forkfile");
    assert!(project.join("Forkfile").is_file());
    let ps = run(project, env, &["ps", "--json"]);
    let reply: serde_json::Value = serde_json::from_slice(&ps.stdout).expect("ps --json");
    let rows = services(&reply["worlds"][0]);
    let beta = rows
        .iter()
        .find(|row| row["id"] == "beta")
        .unwrap_or_else(|| panic!("orphaned `beta` must stay visible: {rows:?}"));
    assert_eq!(beta["orphaned"], true, "{beta}");
    assert_eq!(beta["running"], true, "{beta}");
    let human = run(project, env, &["ps"]);
    let human = String::from_utf8(human.stdout).expect("ps is UTF-8");
    assert!(human.contains("orphaned"), "{human}");
    let coloured = run_pty(project, env, &["ps"], &[], None);
    assert!(
        coloured.output.contains("\u{1b}[33morphaned\u{1b}[0m"),
        "`orphaned` must be bold yellow on a colour TTY: {:?}",
        coloured.output
    );

    let up = run(project, env, &["up"]);
    assert!(
        up.status.success(),
        "reconcile `up` failed: {}",
        String::from_utf8_lossy(&up.stderr)
    );
    assert!(!String::from_utf8_lossy(&up.stdout).contains('\u{1b}'));
    let ps = run(project, env, &["ps", "--json"]);
    let reply: serde_json::Value = serde_json::from_slice(&ps.stdout).expect("ps --json");
    let rows = services(&reply["worlds"][0]);
    assert!(
        rows.iter().all(|row| row["id"] != "beta"),
        "the reaped orphan must leave the tree: {rows:?}"
    );
    let alpha = rows
        .iter()
        .find(|row| row["id"] == "alpha")
        .expect("alpha survives");
    assert_eq!(alpha["running"], true, "{alpha}");
    let http = run(
        project,
        env,
        &[
            "exec",
            "alpha",
            "--",
            "python3",
            "-c",
            "import urllib.request; print(urllib.request.urlopen('http://127.0.0.1:8101/').status)",
        ],
    );
    assert!(
        http.status.success(),
        "the remaining service must answer HTTP: {}",
        String::from_utf8_lossy(&http.stderr)
    );
    assert!(
        String::from_utf8_lossy(&http.stdout).contains("200"),
        "the remaining service must answer HTTP: {:?}",
        String::from_utf8_lossy(&http.stdout)
    );

    // 3b. A real fork that is stopped stays visible as a grey (`meta`) `○ ... stopped` row
    // from the parent.
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(project)
            .env("GIT_AUTHOR_NAME", "slipfork-lab")
            .env("GIT_AUTHOR_EMAIL", "lab@slipfork.invalid")
            .env("GIT_COMMITTER_NAME", "slipfork-lab")
            .env("GIT_COMMITTER_EMAIL", "lab@slipfork.invalid")
            .output()
            .expect("git must run for the live fork journey")
    };
    assert!(git(&["init", "-q"]).status.success(), "git init");
    let added = git(&["add", "-A"]);
    assert!(added.status.success(), "git add");
    let committed = git(&["commit", "-qm", "live baseline"]);
    assert!(committed.status.success(), "git commit");
    let fork = run(project, env, &["fork", "feat-stopped", "--json"]);
    assert!(
        fork.status.success(),
        "fork failed:\n{}",
        failure_detail(env, &fork)
    );
    let stopped = run(project, env, &["down", "feat-stopped"]);
    assert!(
        stopped.status.success(),
        "down feat-stopped failed:\n{}",
        failure_detail(env, &stopped)
    );
    let ps = run(project, env, &["ps", "--json"]);
    let reply: serde_json::Value = serde_json::from_slice(&ps.stdout).expect("ps --json");
    let forks = reply["worlds"][0]["forks"]
        .as_array()
        .unwrap_or_else(|| panic!("forks must be an array: {reply}"));
    let stopped = forks
        .iter()
        .find(|fork| fork["fork"] == "feat-stopped")
        .unwrap_or_else(|| panic!("a stopped fork must stay discoverable: {reply}"));
    assert_eq!(stopped["state"], "stopped", "{stopped}");
    assert_eq!(
        stopped["lineage"],
        serde_json::json!([world_id]),
        "a stopped fork still names its root lineage: {stopped}"
    );
    assert!(
        stopped["forks"]
            .as_array()
            .is_some_and(|rows| rows.is_empty()),
        "a stopped row nests zero forks: {stopped}"
    );
    assert!(
        stopped["services"]
            .as_array()
            .is_some_and(|rows| rows.iter().all(|row| row["running"] == false)),
        "a stopped row renders zero running sub-rows: {stopped}"
    );
    let human = run(project, env, &["ps"]);
    let human = String::from_utf8(human.stdout).expect("ps is UTF-8");
    assert!(
        human.contains("○ feat-stopped") && human.contains("stopped"),
        "the stopped fork row must render grey (`meta`) with its name: {human}"
    );
    assert!(!human.contains('\u{1b}'), "{human}");
    assert_stopped_rows_have_no_sub_rows(&human);
    let coloured = run_pty(project, env, &["ps"], &[], None);
    assert!(
        coloured
            .output
            .contains(&format!("\u{1b}[38;5;244m← {world_id}")),
        "the grey (`meta`) `← parent` lineage suffix must render on a colour TTY: {:?}",
        coloured.output
    );

    // A plain `up <fork>` from the parent must publish the fork flag so `ps` nests it live.
    let reup = run(project, env, &["up", "feat-stopped", "--json"]);
    assert!(
        reup.status.success(),
        "up feat-stopped failed: {}",
        String::from_utf8_lossy(&reup.stderr)
    );
    let ps = run(project, env, &["ps", "--json"]);
    let reply: serde_json::Value = serde_json::from_slice(&ps.stdout).expect("ps --json");
    let live_fork = reply["worlds"][0]["forks"]
        .as_array()
        .and_then(|forks| forks.iter().find(|fork| fork["fork"] == "feat-stopped"))
        .unwrap_or_else(|| panic!("the live fork must nest under its parent: {reply}"));
    assert_eq!(live_fork["alive"], true, "{live_fork}");
    assert_eq!(
        live_fork["world"],
        format!("feat-stopped--{world_id}"),
        "{live_fork}"
    );
    let human = run(project, env, &["ps"]);
    let human = String::from_utf8(human.stdout).expect("ps is UTF-8");
    assert!(
        human.contains("● feat-stopped") && !human.contains("○ feat-stopped"),
        "a live fork renders as a `●` world, never a stopped row: {human}"
    );
    let stopped = run(project, env, &["down", "feat-stopped"]);
    assert!(
        stopped.status.success(),
        "down feat-stopped failed: {}",
        String::from_utf8_lossy(&stopped.stderr)
    );
    let ps = run(project, env, &["ps", "--json"]);
    let reply: serde_json::Value = serde_json::from_slice(&ps.stdout).expect("ps --json");
    let stopped = reply["worlds"][0]["forks"]
        .as_array()
        .and_then(|forks| forks.iter().find(|fork| fork["fork"] == "feat-stopped"))
        .unwrap_or_else(|| panic!("after `down` the fork returns to a stopped row: {reply}"));
    assert_eq!(stopped["state"], "stopped", "{reply}");

    // 3c. A world whose checkout vanished is a `✗` broken row with exactly one `!` remedy; it is
    //     never a fake `●` world with invented sub-rows, and `drop` splices the row away.
    //     (Replaces the pre-M3.141 `PsStoppedFork`/`stopped_forks` shape: forks are `forks[]` rows
    //     whose `state` is `broken`, and a broken row owns zero services/children.)
    let missing = run(project, env, &["fork", "feat-missing", "--json"]);
    assert!(
        missing.status.success(),
        "fork failed: {}",
        String::from_utf8_lossy(&missing.stderr)
    );
    // Remove only the user's checkout; the fork's world data survives, so converge must settle on
    // the honest `broken` row instead of deleting the ledger entry.
    let missing_checkout = project.join(".forks/feat-missing");
    fs::remove_dir_all(&missing_checkout).expect("remove the live fork checkout");
    let ps = run(project, env, &["ps", "--json"]);
    let reply: serde_json::Value = serde_json::from_slice(&ps.stdout).expect("ps --json");
    let forks = reply["worlds"][0]["forks"]
        .as_array()
        .unwrap_or_else(|| panic!("forks must be an array: {reply}"));
    let fork_row = forks
        .iter()
        .find(|fork| fork["fork"] == "feat-missing")
        .unwrap_or_else(|| panic!("the broken fork row must stay: {reply}"));
    assert_eq!(fork_row["state"], "broken", "{fork_row}");
    let problem = fork_row["problem"]
        .as_str()
        .unwrap_or_else(|| panic!("a broken row must name its problem: {fork_row}"));
    assert!(
        problem.contains("checkout") && problem.contains("missing"),
        "a vanished checkout must name its problem: {fork_row}"
    );
    let expected = "run `slipfork drop feat-missing`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)";
    assert_eq!(
        problem.rsplit_once(" — ").map(|(_, remedy)| remedy),
        Some(expected),
        "the broken row ends with the exact drop and gc remedy: {fork_row}"
    );
    assert_eq!(
        problem.matches("slipfork drop ").count(),
        1,
        "one drop remedy: {fork_row}"
    );
    assert_eq!(
        problem.matches("slipfork gc").count(),
        1,
        "one gc remedy: {fork_row}"
    );
    assert_eq!(
        problem.matches("slipfork ").count(),
        2,
        "the broken row names one drop and one gc remedy and nothing else: {fork_row}"
    );
    assert_eq!(
        fork_row["lineage"],
        serde_json::json!([world_id]),
        "a broken fork keeps its root lineage: {fork_row}"
    );
    for sub_row in ["services", "forks"] {
        assert!(
            fork_row[sub_row]
                .as_array()
                .is_some_and(|rows| rows.is_empty()),
            "a broken row owns zero `{sub_row}`: {fork_row}"
        );
    }
    let broken_at = forks
        .iter()
        .position(|fork| fork["fork"] == "feat-missing")
        .expect("broken row");
    let stopped_at = forks
        .iter()
        .position(|fork| fork["state"] == "stopped")
        .expect("stopped row");
    assert!(
        broken_at < stopped_at,
        "live/broken rows render before stopped ones: {reply}"
    );
    let human = run(project, env, &["ps"]);
    let human = String::from_utf8(human.stdout).expect("ps is UTF-8");
    assert!(
        human.lines().any(|line| line.starts_with("✗ feat-missing")),
        "the broken row renders a `✗`: {human}"
    );
    let remedies: Vec<&str> = human
        .lines()
        .filter(|line| line.trim_start().starts_with("! "))
        .collect();
    assert_eq!(
        remedies.len(),
        1,
        "exactly one `!` remedy line for the broken row: {human}"
    );
    let expected = "— run `slipfork drop feat-missing`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)";
    assert!(
        remedies[0].ends_with(expected),
        "the one `!` line ends with the exact drop and gc remedy: {human}"
    );
    assert_eq!(
        remedies[0].matches("`slipfork ").count(),
        2,
        "the one `!` line names one drop and one gc and nothing else: {human}"
    );
    let coloured = run_pty(project, env, &["ps"], &[], None);
    assert!(
        coloured.output.contains("\u{1b}[31m✗")
            && coloured
                .output
                .contains(&format!("\u{1b}[38;5;244m← {world_id}")),
        "the broken row keeps the red `✗` and grey (`meta`) lineage: {:?}",
        coloured.output
    );

    // Post-`drop` splice: the ledger row vanishes, so no stale `✗`/`!` row survives.
    let dropped = run(project, env, &["drop", "feat-missing", "-f", "--json"]);
    assert!(
        dropped.status.success(),
        "drop feat-missing failed: {}",
        failure_detail(env, &dropped)
    );
    let ps = run(project, env, &["ps", "--json"]);
    let reply: serde_json::Value = serde_json::from_slice(&ps.stdout).expect("ps --json");
    let human = String::from_utf8(run(project, env, &["ps"]).stdout).expect("ps is UTF-8");
    assert!(
        !reply.to_string().contains("feat-missing") && !human.contains("feat-missing"),
        "the dropped fork is spliced out of `ps`: {reply}\n{human}"
    );
    assert!(
        !human
            .lines()
            .any(|line| line.trim_start().starts_with("! ")),
        "the dropped row leaves no dangling remedy: {human}"
    );
}
