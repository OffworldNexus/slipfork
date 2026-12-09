//! Live and stopped fork rows survive the root world going down.

use super::*;

pub(super) fn body() {
    let mut scratch = super::live_lab::RunRoot::create_at(test_root(), "status");
    let root = scratch.to_path_buf();
    let store_root = mount_store_for(&root);
    let env = LabEnv::isolated(&mut scratch);
    let suffix = unique_suffix();
    let project_name = format!("scope-{suffix}");
    let world_id = project_name.clone();
    let project = root.join(&project_name);
    prepare(&project, &store_root, &world_id, ONE_SERVICE);
    let _guard = WorldGuard {
        run: scratch,
        project: project.clone(),
        env: env.clone(),
        store_root,
        world: world_id.clone(),
        keep: false,
    };
    assert_socket_fits(&env, &format!("feat-auth--{world_id}"));
    assert_socket_fits(&env, &format!("youpi--{world_id}"));
    assert_socket_fits(&env, &format!("salut--{world_id}"));

    let up = run(&project, &env, &["up"]);
    assert!(
        up.status.success(),
        "root `up` failed:\n{}",
        failure_detail(&env, &up)
    );

    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&project)
            .env("GIT_AUTHOR_NAME", "slipfork-lab")
            .env("GIT_AUTHOR_EMAIL", "lab@slipfork.invalid")
            .env("GIT_COMMITTER_NAME", "slipfork-lab")
            .env("GIT_COMMITTER_EMAIL", "lab@slipfork.invalid")
            .output()
            .expect("git must run for the fork scope journey")
    };
    assert!(git(&["init", "-q"]).status.success(), "git init");
    assert!(git(&["add", "-A"]).status.success(), "git add");
    assert!(
        git(&["commit", "-qm", "fork scope baseline"])
            .status
            .success(),
        "git commit"
    );

    for fork in ["feat-auth", "youpi"] {
        let forked = run(&project, &env, &["fork", fork, "--json"]);
        assert!(
            forked.status.success(),
            "fork `{fork}` failed:\n{}",
            failure_detail(&env, &forked)
        );
    }
    // A fork of a live fork proves the three-deep lineage on the shipped surface.
    let nested = run(
        &project.join(".forks/feat-auth"),
        &env,
        &["fork", "salut", "--json"],
    );
    assert!(
        nested.status.success(),
        "nested fork `salut` failed:\n{}",
        failure_detail(&env, &nested)
    );
    let down = run(&project, &env, &["down", "youpi"]);
    assert!(
        down.status.success(),
        "`down youpi` failed:\n{}",
        failure_detail(&env, &down)
    );
    let down = run(&project, &env, &["down"]);
    assert!(
        down.status.success(),
        "root `down` failed:\n{}",
        failure_detail(&env, &down)
    );

    // 1. The project root still names the stopped root, the stopped sibling, and the live fork.
    let human = String::from_utf8(run(&project, &env, &["ps"]).stdout).expect("ps is UTF-8");
    for row in [
        format!("○ {world_id}"),
        "○ youpi".to_owned(),
        "● feat-auth".to_owned(),
    ] {
        assert!(human.contains(&row), "missing `{row}`:\n{human}");
    }
    for row in [
        format!("○ {world_id}"),
        "○ youpi".to_owned(),
        "● feat-auth".to_owned(),
    ] {
        assert_eq!(
            human.matches(&row).count(),
            1,
            "`{row}` must render exactly once:\n{human}"
        );
    }
    assert!(!human.contains('\u{1b}'), "{human}");
    // The shipped `forks[]` surface: typed `state`, ancestor lineage, live/broken rows before
    // stopped rows, and zero sub-rows on a stopped row. (Replaces the deleted
    // `PsStoppedFork`/`stopped_forks` shape from `M3.141`.)
    let ps = run(&project, &env, &["ps", "--json"]);
    let reply: serde_json::Value = serde_json::from_slice(&ps.stdout).expect("ps --json");
    let worlds = reply["worlds"].as_array().expect("worlds");
    assert_eq!(reply["worlds"][0]["state"], "stopped", "{reply}");
    let feat =
        find_row(worlds, "feat-auth").unwrap_or_else(|| panic!("missing `feat-auth`: {reply}"));
    assert_eq!(feat["state"], "live", "{feat}");
    assert_eq!(
        feat["lineage"],
        serde_json::json!([world_id]),
        "a fork names its root: {feat}"
    );
    let salut = find_row(worlds, "salut").unwrap_or_else(|| panic!("missing `salut`: {reply}"));
    assert_eq!(salut["state"], "live", "{salut}");
    assert_eq!(
        salut["lineage"],
        serde_json::json!(["feat-auth", world_id]),
        "a fork of a fork names its parent then the root: {salut}"
    );
    let youpi = find_row(worlds, "youpi").unwrap_or_else(|| panic!("missing `youpi`: {reply}"));
    assert_eq!(youpi["state"], "stopped", "{youpi}");
    assert!(
        youpi["forks"]
            .as_array()
            .is_some_and(|rows| rows.is_empty()),
        "a stopped row nests zero forks: {youpi}"
    );
    assert!(
        youpi["services"]
            .as_array()
            .is_some_and(|rows| rows.iter().all(|row| row["running"] == false)),
        "a stopped row renders zero running sub-rows: {youpi}"
    );
    let position = |needle: &str| {
        human
            .lines()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("missing `{needle}`:\n{human}"))
    };
    assert!(
        position("● feat-auth") < position("● salut") && position("● salut") < position("○ youpi"),
        "live forks render before the stopped sibling:\n{human}"
    );
    let coloured = run_pty(&project, &env, &["ps"], &[], None);
    assert!(
        coloured
            .output
            .contains(&format!("\u{1b}[38;5;244m← feat-auth ← {world_id}")),
        "a fork of a fork renders the grey (`meta`) `← parent ← root` lineage: {:?}",
        coloured.output
    );
    // A stopped header owns a literal `stopped` column, and the live fork still carries its
    // domain and service rows from the fixture.
    let stopped_header = human
        .lines()
        .find(|line| line.starts_with("○ ") && line.contains(&world_id))
        .unwrap_or_else(|| panic!("no stopped root header:\n{human}"));
    assert!(
        stopped_header.trim_end().ends_with("stopped"),
        "the stopped column must be literal: {stopped_header:?}"
    );
    assert!(
        human.contains(&format!("http://feat-auth--{world_id}.localhost")),
        "the live fork keeps its domain:\n{human}"
    );
    assert!(
        human.contains("/alpha") && human.contains("running"),
        "the live fork keeps its service row:\n{human}"
    );

    // 2. A cwd inside the stopped fork scopes strictly to its one grey (`meta`) row.
    let human = String::from_utf8(run(&project.join(".forks/youpi"), &env, &["ps"]).stdout)
        .expect("ps is UTF-8");
    assert!(human.contains("○ youpi"), "{human}");
    assert!(
        !human.contains("feat-auth") && !human.contains(&format!("○ {world_id}")),
        "a stopped fork scope never leaks its siblings:\n{human}"
    );

    // 3. A cwd inside the running fork scopes strictly to that live row.
    let human = String::from_utf8(run(&project.join(".forks/feat-auth"), &env, &["ps"]).stdout)
        .expect("ps is UTF-8");
    assert!(human.contains("● feat-auth"), "{human}");
    assert!(
        !human.contains("youpi") && !human.contains(&format!("○ {world_id}")),
        "a running fork scope never leaks its parent or siblings:\n{human}"
    );

    // 4. Bare unscoped `status` from an unrelated cwd shows the same set exactly once.
    let elsewhere = root.join(format!("elsewhere-{suffix}"));
    fs::create_dir_all(&elsewhere).expect("create an unrelated directory");
    let human =
        String::from_utf8(run(&elsewhere, &env, &["status"]).stdout).expect("status is UTF-8");
    for row in [
        format!("○ {world_id}"),
        "○ youpi".to_owned(),
        "● feat-auth".to_owned(),
    ] {
        assert_eq!(
            human.matches(&row).count(),
            1,
            "unscoped status must not duplicate `{row}`:\n{human}"
        );
    }

    // 5. Dropping the last live fork leaves only grey `stopped` rows: no world and no `-pgid`
    // process group survives.
    let down = run(&project, &env, &["down", "salut"]);
    assert!(
        down.status.success(),
        "`down salut` failed:\n{}",
        failure_detail(&env, &down)
    );
    let down = run(&project, &env, &["down", "feat-auth"]);
    assert!(
        down.status.success(),
        "`down feat-auth` failed:\n{}",
        failure_detail(&env, &down)
    );
    // The root world already reported `stopped` above; `down` is a stop verb, not a
    // registry delete, so the journey proves the stopped state through `ps` below.
    wait_until_or_panic(
        "every world to report stopped",
        Duration::from_secs(60),
        || {
            let ps = run(&project, &env, &["ps", "--json"]);
            let text = String::from_utf8_lossy(&ps.stdout).into_owned();
            ps.status.success()
                && text.contains("\"state\":\"stopped\"")
                && !text.contains("\"state\":\"live\"")
        },
    );
    let human = String::from_utf8(run(&project, &env, &["ps"]).stdout).expect("ps is UTF-8");
    assert!(
        !human.lines().any(|line| line.starts_with('●')),
        "no world may stay live:\n{human}"
    );
    for row in [
        format!("○ {world_id}"),
        "○ feat-auth".to_owned(),
        "○ salut".to_owned(),
        "○ youpi".to_owned(),
    ] {
        assert!(human.contains(&row), "missing `{row}`:\n{human}");
    }
    assert!(
        human
            .lines()
            .filter(|line| line.starts_with('○'))
            .all(|line| line.contains(" stopped")),
        "every remaining header is a stopped row:\n{human}"
    );
    assert_stopped_rows_have_no_sub_rows(&human);
    assert!(
        !human.contains("\"state\""),
        "the human tree never prints wire keys:\n{human}"
    );
    assert!(!human.contains('\u{1b}'), "{human}");
    fs::remove_dir_all(&elsewhere).expect("remove the unrelated directory");
}
