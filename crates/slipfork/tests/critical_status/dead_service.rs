//! A crashed long-lived service never yields `✓ Ready`.

use super::*;

pub(super) fn body() {
    let mut scratch = super::live_lab::RunRoot::create_at(test_root(), "status");
    let root = scratch.to_path_buf();
    let store_root = mount_store_for(&root);
    let env = LabEnv::isolated(&mut scratch);
    let suffix = unique_suffix();
    let project_name = format!("dead-{suffix}");
    let world_id = project_name.clone();
    let project = root.join(&project_name);
    prepare(&project, &store_root, &world_id, DEAD_SERVICE_FORKFILE);
    let _guard = WorldGuard {
        run: scratch,
        project: project.clone(),
        env: env.clone(),
        store_root,
        world: world_id.clone(),
        keep: false,
    };

    let boot = run(&project, &env, &["up"]);
    assert!(
        boot.status.success(),
        "the world must boot before its service dies:\n{}",
        failure_detail(&env, &boot)
    );

    // Reads the canonical `ps` row so `up`'s verdict is judged against the same health model.
    let web_running = |label: &str| -> bool {
        let ps = run(&project, &env, &["ps", "--json"]);
        let detail = failure_detail(&env, &ps);
        let reply: serde_json::Value = serde_json::from_slice(&ps.stdout)
            .unwrap_or_else(|error| panic!("{label}: ps --json does not parse: {error}\n{detail}"));
        let rows = reply["worlds"]
            .as_array()
            .and_then(|worlds| worlds.first())
            .map(services)
            .unwrap_or_default();
        let row = rows
            .iter()
            .find(|row| row["id"] == "web")
            .unwrap_or_else(|| panic!("{label}: the `web` row is missing: {reply}\n{detail}"));
        row["running"].as_bool().unwrap_or_else(|| {
            panic!("{label}: the `web` row has no boolean `running`: {row}\n{detail}")
        })
    };
    wait_until_or_panic("web to exit", Duration::from_secs(20), || {
        !web_running("waiting for web")
    });

    // The service dies immediately on every relaunch: `up` must fail, never print Ready.
    let again = run(&project, &env, &["up"]);
    let detail = failure_detail(&env, &again);
    let stdout = String::from_utf8_lossy(&again.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&again.stderr).into_owned();
    assert!(
        !again.status.success(),
        "a permanently dead service must fail `up`: {detail}"
    );
    assert!(
        stderr.contains("next: slipfork logs web"),
        "a down service must fail with the exact log remedy: {detail}"
    );
    assert!(
        !stdout.contains("✓ Ready") && !stdout.contains('✓'),
        "a failed `up` must not print a Ready check mark: {detail}"
    );

    let json = run(&project, &env, &["up", "--json"]);
    let detail = failure_detail(&env, &json);
    let stdout = String::from_utf8_lossy(&json.stdout);
    let verdict_line = stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_else(|| panic!("up --json printed no verdict: {stdout}\n{detail}"));
    let verdict: serde_json::Value = serde_json::from_str(verdict_line).unwrap_or_else(|error| {
        panic!("up --json verdict does not parse: {error}\n{stdout}\n{detail}")
    });
    assert!(
        !json.status.success(),
        "a permanently dead service must fail `up --json`: {verdict}\n{detail}"
    );
    assert_eq!(
        verdict["error"]["code"], "world-unhealthy",
        "the JSON verdict must carry the world failure code: {verdict}\n{detail}"
    );
    assert_eq!(
        verdict["error"]["next"], "slipfork logs web",
        "the JSON `next` must be the embedded log remedy, not a generic fallback: {verdict}\n{detail}"
    );
    assert!(
        verdict.get("url").is_none(),
        "an unhealthy world must carry no success `url`: {verdict}\n{detail}"
    );
    let message = verdict["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("web") && !message.contains("next:"),
        "the JSON message must name the dead service without a duplicate `next:` line: {verdict}\n{detail}"
    );
    assert!(
        !web_running("after up --json"),
        "the JSON verdict must match `ps`: web stays down\n{detail}"
    );
}
