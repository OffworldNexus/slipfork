//! Live lab journey: a daemon upgrade hands over to the new build and the worlds keep serving.
//!
//! Build A is the shipped `slipfork`, installed at one path and started as the running daemon that
//! serves a real Btrfs world. Build B is installed over that same path with one rename, the way
//! `make install` replaces a binary under a live daemon. B is A's bytes with the compiled
//! `CARGO_PKG_VERSION` literal changed to another version of the same length (`0.2.0` → `0.2.1`), so
//! B's own `version` and `ping` report a version that differs from A's, and the test asserts it.
//! Nothing here is mocked: both builds are real processes, and the daemon, supervisor, and world are
//! the shipped ones.
//!
//! The first journey upgrades while the world serves: a probe polls its URL every 10 ms throughout,
//! and the zero-gap rule holds: no connect is refused and no probe answers other than `200`. A
//! `ping` is half sent to the old daemon before the upgrade and finished after it, and the draining
//! old daemon answers it: that proves the graceful SIGTERM drain, not a kill. The second journey
//! upgrades an empty daemon, which is shut down over its socket. The lab is opt-in: without
//! `SLIPFORK_TEST_ROOT` on Btrfs the test fails closed with the exact remedy.

#[allow(dead_code)]
#[path = "support/lab_daemons.rs"]
mod lab_daemons;
#[path = "support/spawn.rs"]
mod spawn;

#[allow(dead_code)]
#[path = "support/ingress_probe.rs"]
mod ingress_probe;

#[allow(dead_code)]
#[path = "support/handover_lab.rs"]
mod handover_lab;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

#[path = "support/daemon_reap.rs"]
#[allow(dead_code)]
mod daemon_reap;
#[path = "support/dead_root.rs"]
mod dead_root;
use dead_root::process_runs;
use handover_lab::{
    Builds, Guard, HeldRequest, LabEnv, RunRoot, await_draining, daemon_pid, daemon_request,
    failure_detail, handover_lines, install, log_len, prepare, run_as, socket_inode, spawn_as,
    test_root, unique_suffix, wait_until, world_row,
};
use live_lab::mount_store_for;

#[allow(dead_code)]
#[path = "support/swap_probe.rs"]
mod swap_probe;
use std::fs;
use std::time::{Duration, Instant, SystemTime};
use swap_probe::{Probe, Prober, require_clean, wait_for_200};

const HANDOVER_FORKFILE: &str = r#"# forkfile: 0.1
image box from python:3.13-slim {
  service web {
    port 8131
    route /
    run: python3 -m http.server 8131
  }
}
"#;

#[test]
fn an_upgrade_hands_the_daemon_over_and_the_world_keeps_serving() {
    // Declared before `_guard`: the guard stops the world and daemon first, then this reaps the lot.
    let mut root = RunRoot::create_at(test_root(), "handover");
    let store_root = mount_store_for(&root);
    let env = LabEnv::isolated(&mut root);
    let suffix = unique_suffix();
    let world = format!("handover-{suffix}");
    let project = root.join(format!("handover-{suffix}")).join(&world);
    prepare(&project, &store_root, &world, HANDOVER_FORKFILE);
    let install_dir = root.join(format!("handover-install-{suffix}"));
    fs::create_dir_all(&install_dir).expect("create the install directory");
    let installed = install_dir.join("slipfork");
    let builds = Builds::read();
    install(&installed, &builds.a, builds.a_mtime);
    let _guard = Guard {
        exe: installed.clone(),
        project: project.clone(),
        env: env.clone(),
        store_root,
        world: world.clone(),
    };

    // Build A starts the daemon and boots the world it serves.
    let boot = run_as(&installed, &project, &env, &["up"]);
    assert!(
        boot.status.success(),
        "build A boots the world: {}",
        failure_detail(&env, &boot)
    );
    let daemon_a = daemon_pid(&env);
    assert_eq!(
        daemon_request(&env, "ping")["version"],
        builds.version_a,
        "the running daemon is build A"
    );
    let row_a = world_row(&env, &world);
    let supervisor = u32::try_from(
        row_a["supervisor_pid"]
            .as_u64()
            .expect("a live world names its supervisor pid"),
    )
    .expect("the supervisor pid fits");
    assert_eq!(row_a["alive"], true, "the world serves before the upgrade");
    let before = wait_for_200(&env, &world, Duration::from_secs(30));
    assert_eq!(
        before,
        Probe::Ok200,
        "the world answers 200 before the upgrade"
    );

    // Build B replaces A under the same path, and reports its own, different version.
    install(&installed, &builds.b, SystemTime::now());
    let version = run_as(&installed, &project, &env, &["version"]);
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        format!("slipfork {}", builds.version_b),
        "build B reports its own version"
    );
    assert_ne!(
        builds.version_a, builds.version_b,
        "the two builds must report different versions"
    );

    // A `ping` is half sent to the old daemon before the upgrade: it is admitted and in flight.
    let held = HeldRequest::open(&env, "ping");

    // The upgrade: `up` hands the daemon over while a probe polls the world's URL.
    // The handover's start is the epoch: every probe offset counts from just before `up` launches.
    let epoch = Instant::now();
    let probe = Prober::start(&env, &world, epoch);
    let rename_from =
        socket_inode(&env).expect("daemon.sock names the running daemon before the upgrade");
    let log_from = log_len(&env);
    let upgrade = spawn_as(&installed, &project, &env, &["up"]);
    // The held ping is finished only once the old daemon is observably draining with it in flight:
    // the successor has published its listener, and the old daemon logged its drain.
    let in_flight = await_draining(
        &env,
        rename_from,
        daemon_a,
        log_from,
        Duration::from_secs(10),
    )
    .unwrap_or_else(|error| panic!("the handover never reached the old daemon's drain: {error}"));
    eprintln!("old daemon draining with {in_flight} connection(s) in flight");
    let drained = held.finish();
    assert_eq!(
        drained["version"], builds.version_a,
        "the draining old daemon answers the held ping"
    );
    assert_eq!(
        drained["pid"].as_u64(),
        Some(u64::from(daemon_a)),
        "the held ping is answered by the old daemon pid {daemon_a}"
    );
    let upgrade = upgrade.wait();
    let verdict = probe.finish();
    assert!(
        upgrade.status.success(),
        "`up` hands the old daemon over and succeeds: {}",
        failure_detail(&env, &upgrade)
    );
    let line = format!(
        "upgraded daemon {} -> {}",
        builds.version_a, builds.version_b
    );
    assert_eq!(
        handover_lines(&upgrade),
        vec![line.clone()],
        "exactly one handover line: {}",
        String::from_utf8_lossy(&upgrade.stderr)
    );
    // The zero-gap rule: the front door never refuses a connect, and every probe through the swap
    // answers 200.
    require_clean(&verdict.samples)
        .unwrap_or_else(|error| panic!("the front door broke the zero-gap rule: {error}"));
    eprintln!(
        "front door: {} probes through the swap, zero refused, zero non-200",
        verdict.samples.len()
    );

    // The new daemon is build B, the old one is gone, and the world kept its supervisor.
    assert_eq!(
        daemon_request(&env, "ping")["version"],
        builds.version_b,
        "the daemon is build B after the upgrade"
    );
    let daemon_b = daemon_pid(&env);
    assert_ne!(
        daemon_b, daemon_a,
        "a new daemon process replaced the old one"
    );
    assert!(
        wait_until(|| !process_runs(daemon_a), Duration::from_secs(10)),
        "the old daemon (pid {daemon_a}) exited"
    );
    assert_eq!(
        world_row(&env, &world)["supervisor_pid"],
        row_a["supervisor_pid"],
        "the world keeps its supervisor pid through the upgrade"
    );
    assert!(
        process_runs(supervisor),
        "the world's supervisor is still running"
    );
    let after = wait_for_200(&env, &world, Duration::from_secs(30));
    assert_eq!(
        after,
        Probe::Ok200,
        "the world answers 200 after the upgrade"
    );

    // Second journey: the daemon owns no world now. Stop it, install A again, and the empty
    // daemon is shut down over its socket by the same handover.
    let down = run_as(&installed, &project, &env, &["down"]);
    assert!(
        down.status.success(),
        "down stops the world: {}",
        failure_detail(&env, &down)
    );
    assert!(
        wait_until(|| !process_runs(supervisor), Duration::from_secs(15)),
        "the world's supervisor (pid {supervisor}) exits on down"
    );
    install(&installed, &builds.a, builds.a_mtime);
    let rollback = run_as(&installed, &project, &env, &["down"]);
    let rollback_line = format!(
        "upgraded daemon {} -> {}",
        builds.version_b, builds.version_a
    );
    assert_eq!(
        handover_lines(&rollback),
        vec![rollback_line],
        "the empty daemon hands over with one line: {}",
        String::from_utf8_lossy(&rollback.stderr)
    );
    assert_eq!(
        daemon_request(&env, "ping")["version"],
        builds.version_a,
        "the daemon is build A after the second handover"
    );
    assert!(
        wait_until(|| !process_runs(daemon_b), Duration::from_secs(10)),
        "the empty build-B daemon (pid {daemon_b}) exited"
    );
}
