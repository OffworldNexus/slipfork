//! A checkout that moves to a second path is adopted once; `ps` never lies.

use super::*;

pub(super) fn body() {
    let mut scratch = super::live_lab::RunRoot::create_at(test_root(), "status");
    let root = scratch.to_path_buf();
    let store_root = mount_store_for(&root);
    let env = LabEnv::isolated(&mut scratch);
    let suffix = unique_suffix();
    let world = format!("mv-{suffix}");
    let old_project = root.join(format!("mv-a-{suffix}")).join(&world);
    let new_project = root.join(format!("mv-b-{suffix}")).join(&world);
    prepare(&old_project, &store_root, &world, MOVED_FORKFILE);
    let mut guard = WorldGuard {
        run: scratch,
        project: old_project.clone(),
        env: env.clone(),
        store_root,
        world: world.clone(),
        keep: false,
    };

    let boot = run(&old_project, &env, &["up", "--json"]);
    assert!(
        boot.status.success(),
        "up at the original checkout failed: {}",
        failure_detail(&env, &boot)
    );

    // Anchor the regression: before the move the world serves with this pid and pod root.
    let row = || {
        ForkLedger::open_reader(env.state.join("slipfork"))
            .expect("open the ledger read-only")
            .list()
            .expect("list the ledger rows")
            .worlds
            .into_iter()
            .find(|row| row.world_name == world)
            .expect("the booted world must have a row")
    };
    let before_move = row();
    let pid = u32::try_from(
        before_move
            .supervisor_pid
            .expect("the live row records its pid"),
    )
    .expect("the supervisor pid fits");
    let pods_dir = before_move
        .pods_dir
        .clone()
        .expect("the live row records its pod root");

    // Move the checkout: a different parent, the same directory name, the old path gone.
    fs::create_dir_all(new_project.parent().expect("new parent")).expect("create the new parent");
    fs::rename(&old_project, &new_project).expect("move the checkout");
    fs::remove_dir_all(old_project.parent().expect("old parent")).expect("remove the old parent");
    guard.project = new_project.clone();

    let moved = run(&new_project, &env, &["up", "--json"]);
    assert!(
        moved.status.success(),
        "up at the moved checkout failed: {}",
        failure_detail(&env, &moved)
    );
    let frames: Vec<serde_json::Value> = String::from_utf8_lossy(&moved.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let adoption = frames
        .iter()
        .find(|frame| frame["kind"] == "adoption")
        .unwrap_or_else(|| panic!("the move must report one adoption line: {frames:?}"));
    let text = adoption["text"].as_str().unwrap_or_default();
    assert!(
        text.contains(&format!("adopted world `{world}`"))
            && text.contains(&new_project.display().to_string()),
        "the adoption line names the world and its new path: {text}"
    );

    // The M3.223 regression: `up`'s converge must adopt, not reap-and-reboot, the serving world.
    let moved_row = row();
    assert_eq!(
        moved_row.supervisor_pid,
        Some(i64::from(pid)),
        "the move must not reboot the world"
    );
    assert!(
        Path::new(&format!("/proc/{pid}")).exists(),
        "the supervisor must survive the move"
    );
    let socket = control::control_socket_path(&pods_dir).expect("control.sock path");
    assert!(
        UnixStream::connect(&socket).is_ok(),
        "the moved world's control socket at `{}` must still answer",
        socket.display()
    );

    // Zero-write observation: `ps`/`status` never converge, reap, or rewrite the row.
    let list = Request::List {
        v: PROTOCOL_VERSION,
        id: "moved-observe-list".to_owned(),
    };
    let ask = |label: &str| -> serde_json::Value {
        let socket = control::control_socket_path(&pods_dir)
            .unwrap_or_else(|error| panic!("{label}: control.sock path: {error}"));
        let mut stream = UnixStream::connect(&socket)
            .unwrap_or_else(|error| panic!("{label}: connect `{}`: {error}", socket.display()));
        stream
            .write_all(&control::encode(&list).expect("encode List"))
            .expect("send List");
        let mut line = String::new();
        BufReader::new(stream)
            .read_line(&mut line)
            .expect("read the List reply");
        match control::decode_init_frame(line.trim()).expect("decode the List reply") {
            InitFrame::Reply { ok, .. } => ok.expect("List answers with a payload"),
            other => panic!("{label}: unexpected frame: {other:?}"),
        }
    };
    assert!(
        ask("before")
            .get("pods")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|pods| !pods.is_empty()),
        "the moved world must report running pods before inspection"
    );
    for args in [
        &["ps"][..],
        &["ps", "--json"][..],
        &["status"][..],
        &["status", "--json"][..],
    ] {
        let out = run(&new_project, &env, args);
        assert!(
            out.status.success(),
            "`slipfork {args:?}` failed:\n{}",
            failure_detail(&env, &out)
        );
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !text.contains('\u{1b}'),
            "`{args:?}` emitted ANSI under NO_COLOR: {text}"
        );
        if args.contains(&"--json") {
            let reply: serde_json::Value = serde_json::from_str(&text).expect("a JSON reply");
            let world_row = find_row(reply["worlds"].as_array().expect("worlds"), &world)
                .unwrap_or_else(|| panic!("`{args:?}` lost the world: {reply}"));
            assert_eq!(world_row["state"], "live", "`{args:?}`: {reply}");
            assert_eq!(world_row["alive"], true, "`{args:?}`: {reply}");
            assert_eq!(world_row["supervisor_pid"], pid, "`{args:?}`: {reply}");
        } else {
            assert!(
                text.contains(&format!("● {world}")) && text.contains("running"),
                "`{args:?}` must render the world live and running: {text}"
            );
            assert!(
                !text.contains(&format!("○ {world}")),
                "`{args:?}` must not render the world stopped: {text}"
            );
        }
    }
    let after = row();
    assert_eq!(
        after.updated_at_ms, moved_row.updated_at_ms,
        "inspection must write zero rows"
    );
    assert_eq!(after.supervisor_pid, moved_row.supervisor_pid);
    assert_eq!(after.pods_dir, moved_row.pods_dir);
    assert!(
        Path::new(&format!("/proc/{pid}")).exists(),
        "the supervisor survives `ps`/`status`"
    );
    assert!(
        ask("after")
            .get("pods")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|pods| !pods.is_empty()),
        "the control socket still answers after inspection"
    );
    let response = moved_ingress(
        &env.runtime,
        &format!("GET / HTTP/1.1\r\nHost: {world}.localhost\r\nConnection: close\r\n\r\n"),
    );
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "the moved world must keep serving after `ps`/`status`: {response}"
    );

    // `ps` derives liveness from the daemon: the serving world is live, once, at its new path.
    let ps = run(&new_project, &env, &["ps", "--json"]);
    assert!(ps.status.success(), "{ps:?}");
    let reply: serde_json::Value = serde_json::from_slice(&ps.stdout).expect("ps --json");
    let rows: Vec<&serde_json::Value> = reply["worlds"]
        .as_array()
        .expect("worlds array")
        .iter()
        .filter(|row| row["world"] == world.as_str())
        .collect();
    assert_eq!(rows.len(), 1, "one world must render once: {reply}");
    assert_eq!(rows[0]["state"], "live", "{reply}");
    assert_eq!(rows[0]["alive"], true, "the daemon proves it: {reply}");
    assert_eq!(
        rows[0]["path"],
        new_project.display().to_string(),
        "the live row reports the adopted path: {reply}"
    );
    let human = run(&new_project, &env, &["ps"]);
    let human = String::from_utf8(human.stdout).expect("ps is UTF-8");
    assert_eq!(
        human.matches(&format!("● {world}")).count(),
        1,
        "a serving world renders one `●` header: {human}"
    );
    assert!(
        !human.contains(&format!("○ {world}")) && !human.contains("checkout missing"),
        "a serving world can never render stopped or missing: {human}"
    );
    let status = run(&new_project, &env, &["status", "--json"]);
    let status_json: serde_json::Value =
        serde_json::from_slice(&status.stdout).expect("status --json");
    assert_eq!(
        status_json["worlds"]
            .as_array()
            .expect("worlds")
            .iter()
            .filter(|row| row["world"] == world.as_str() || row["fork"] == world.as_str())
            .count(),
        1,
        "status has exactly one entry for the moved world: {status_json}"
    );

    // The adopted world still serves its URL through the real ingress.
    let response = moved_ingress(
        &env.runtime,
        &format!("GET / HTTP/1.1\r\nHost: {world}.localhost\r\nConnection: close\r\n\r\n"),
    );
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "the moved world's URL must answer: {response}"
    );

    // `shell` without a target picks by the cwd: the moved checkout's `from` image covers no folder,
    // so it refuses with one remedy naming the valid targets (the checkout's own services).
    let shell = run(&new_project, &env, &["shell"]);
    assert_eq!(shell.status.code(), Some(1), "{shell:?}");
    let stderr = String::from_utf8_lossy(&shell.stderr);
    assert!(
        stderr.contains("no image's build context holds the project root"),
        "the refusal names the uncovered checkout: {stderr}"
    );
    assert!(
        stderr.contains("\nnext: run `slipfork shell <target>` with one of: web, box"),
        "the refusal names the valid shell targets: {stderr}"
    );
    assert_eq!(
        stderr.matches("next:").count(),
        1,
        "one line, one remedy: {stderr}"
    );

    // Remove the checkout while it serves: exactly one broken row with one working remedy.
    fs::remove_dir_all(&new_project).expect("remove the moved checkout");

    // The M3.223 killer: a scoped CLI `ps` cannot resolve a deleted checkout, so the regression
    // drives the daemon's own unscoped `ps` RPC (the exact handler that used to converge) plus
    // `status`. The world must still serve after both.
    let broken_reply = daemon_ps(&env);
    let alive_row = find_row(broken_reply["worlds"].as_array().expect("worlds"), &world)
        .unwrap_or_else(|| panic!("inspection lost the broken world: {broken_reply}"));
    assert_eq!(alive_row["state"], "broken", "{broken_reply}");
    let problem = alive_row["problem"].as_str().unwrap_or_default();
    let expected = format!(
        "restore it, run `slipfork drop {world}`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)"
    );
    assert_eq!(
        problem.rsplit_once(" — ").map(|(_, remedy)| remedy),
        Some(expected.as_str()),
        "the broken row ends with the exact drop and gc remedy: {problem}"
    );
    assert!(
        problem.contains("checkout")
            && problem.matches("slipfork drop ").count() == 1
            && problem.matches("slipfork gc").count() == 1
            && problem.matches("slipfork ").count() == 2,
        "the broken row names one drop and one gc remedy and nothing else: {problem}"
    );
    let broken_human = run(&root, &env, &["status"]);
    let broken_human = String::from_utf8(broken_human.stdout).expect("status is UTF-8");
    assert!(
        broken_human.contains(&format!("✗ {world}")),
        "the missing checkout must render a broken row: {broken_human}"
    );
    assert_eq!(
        broken_human
            .lines()
            .filter(|line| line.trim_start().starts_with("! "))
            .count(),
        1,
        "exactly one `!` remedy: {broken_human}"
    );
    assert!(
        Path::new(&format!("/proc/{pid}")).exists(),
        "inspection must not reap the supervisor"
    );
    assert!(
        UnixStream::connect(&socket).is_ok(),
        "inspection must not sweep the control socket"
    );
    let response = moved_ingress(
        &env.runtime,
        &format!("GET / HTTP/1.1\r\nHost: {world}.localhost\r\nConnection: close\r\n\r\n"),
    );
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "the world must keep serving with its checkout missing: {response}"
    );

    let broken = run(&root, &env, &["status", "--json"]);
    let broken_json: serde_json::Value =
        serde_json::from_slice(&broken.stdout).expect("status --json");
    let rows: Vec<&serde_json::Value> = broken_json["worlds"]
        .as_array()
        .expect("worlds")
        .iter()
        .filter(|row| row["world"] == world.as_str())
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "one broken row, never a duplicate: {broken_json}"
    );
    assert_eq!(rows[0]["state"], "broken", "{broken_json}");
    let problem = rows[0]["problem"]
        .as_str()
        .unwrap_or_else(|| panic!("a broken row names its problem: {broken_json}"));
    let expected = format!(
        "restore it, run `slipfork drop {world}`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)"
    );
    assert_eq!(
        problem.rsplit_once(" — ").map(|(_, remedy)| remedy),
        Some(expected.as_str()),
        "the broken row ends with the exact drop and gc remedy: {problem}"
    );
    assert!(
        problem.contains("checkout")
            && problem.matches("slipfork drop ").count() == 1
            && problem.matches("slipfork gc").count() == 1
            && problem.matches("slipfork ").count() == 2,
        "the broken row names one drop and one gc remedy and nothing else: {problem}"
    );

    // M3.227: `down` never destroys data. It stops the root, keeps its row as one grey `stopped`
    // entry with no convergence problem, and names `slipfork drop <world>` as the only remedy.
    let down = run(&root, &env, &["down", &world]);
    assert!(
        down.status.success(),
        "`down` on a checkout-missing root stops it: {}",
        failure_detail(&env, &down)
    );
    let down_text = format!(
        "{}{}",
        String::from_utf8_lossy(&down.stdout),
        String::from_utf8_lossy(&down.stderr)
    );
    assert!(
        down_text.contains(&format!("slipfork drop {world}")),
        "`down` names the `drop` remedy that deletes the kept data: {down_text}"
    );
    let stopped = run(&root, &env, &["status", "--json"]);
    let stopped_json: serde_json::Value =
        serde_json::from_slice(&stopped.stdout).expect("status --json");
    let rows: Vec<&serde_json::Value> = stopped_json["worlds"]
        .as_array()
        .expect("worlds")
        .iter()
        .filter(|row| row["world"] == world.as_str())
        .collect();
    assert_eq!(rows.len(), 1, "one entry after `down`: {stopped_json}");
    assert_eq!(rows[0]["state"], "stopped", "{stopped_json}");
    assert!(
        rows[0].get("problem").is_none(),
        "a stopped row carries no convergence problem: {stopped_json}"
    );
    let stopped_human = run(&root, &env, &["status"]);
    let stopped_human = String::from_utf8(stopped_human.stdout).expect("status is UTF-8");
    assert!(
        !stopped_human.contains(&format!("✗ {world}"))
            && !stopped_human
                .lines()
                .any(|line| line.trim_start().starts_with("! ")),
        "the stopped root leaves no `✗` or `!` behind: {stopped_human}"
    );

    // `drop` is the one remedy that deletes the kept data: the row and `worlds/<world>` go.
    let dropped = run(&root, &env, &["drop", &world]);
    assert!(
        dropped.status.success(),
        "`drop <world>` deletes the stopped root: {}",
        failure_detail(&env, &dropped)
    );
    let gone = run(&root, &env, &["status", "--json"]);
    let gone_json: serde_json::Value = serde_json::from_slice(&gone.stdout).expect("status --json");
    assert!(
        gone_json["worlds"]
            .as_array()
            .expect("worlds")
            .iter()
            .all(|row| row["world"] != world.as_str()),
        "the dropped root leaves no row behind: {gone_json}"
    );
    let data = StoreLayout::at(mount_store_for(&root))
        .world(&WorldName::parse(&world).expect("the world name is valid"));
    assert!(
        !data.exists(),
        "`drop` deletes the world's data: {}",
        data.display()
    );
    let gone_human = String::from_utf8(run(&root, &env, &["status"]).stdout).expect("UTF-8");
    assert!(
        !gone_human.contains(&world),
        "the dropped root leaves no status line: {gone_human}"
    );
}
