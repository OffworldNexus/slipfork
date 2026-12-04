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
//! The first journey upgrades while the world serves: a probe polls its URL throughout, the world's
//! supervisor pid must not change, and `up` prints one `upgraded daemon <A> -> <B>` line. The second
//! journey upgrades an empty daemon, which is shut down over its socket. The lab is opt-in: without
//! `SLIPFORK_TEST_ROOT` on Btrfs the test fails closed with the exact remedy.

#[allow(dead_code)]
#[path = "support/lab_daemons.rs"]
mod lab_daemons;

#[allow(dead_code)]
#[path = "support/ingress_probe.rs"]
mod ingress_probe;

#[allow(dead_code)]
#[path = "support/handover_lab.rs"]
mod handover_lab;
use handover_lab::{
    Builds, Guard, LabEnv, daemon_pid, daemon_request, failure_detail, handover_lines, install,
    prepare, run_as, running, store_for, test_root, unique_suffix, wait_until, world_row,
};

#[allow(dead_code)]
#[path = "support/swap_probe.rs"]
mod swap_probe;
use std::fs;
use std::time::{Duration, Instant, SystemTime};
use swap_probe::{Probe, Prober, judge_window, wait_for_200};

/// The front door may refuse connects only inside the daemon swap window, and the window may last
/// at most this long (the lead's bound for M3.235; the zero-gap design is M3.246).
const SWAP_WINDOW_BOUND_MS: u64 = 2_000;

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
    let root = test_root();
    let store_root = store_for(&root);
    let env = LabEnv::isolated(&root);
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

    // The upgrade: `up` hands the daemon over while a probe polls the world's URL.
    // The handover's start is the epoch: every probe offset counts from just before `up` launches.
    let epoch = Instant::now();
    let probe = Prober::start(&env, &world, epoch);
    let upgrade = run_as(&installed, &project, &env, &["up"]);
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
    // The swap window: front-door refusals are allowed only before the first 200 after them, that
    // end must come within the bound, and every probe after it must be 200.
    let window = match judge_window(&verdict.samples, SWAP_WINDOW_BOUND_MS) {
        Ok(window) => window,
        Err(error) => panic!(
            "the swap window broke the rule: {error}; {} probes, first ten: {:?}",
            verdict.samples.len(),
            verdict.samples.iter().take(10).collect::<Vec<_>>()
        ),
    };
    eprintln!(
        "swap window: start 0 ms, first front-door refusal {}, window end {} ms, width {} ms, \
         {} refused probe(s) inside it, {} probes in all",
        window
            .first_refusal_ms
            .map_or_else(|| "none".to_owned(), |at| format!("{at} ms")),
        window.end_ms,
        window.end_ms,
        window.refused,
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
        wait_until(|| !running(daemon_a), Duration::from_secs(10)),
        "the old daemon (pid {daemon_a}) exited"
    );
    assert_eq!(
        world_row(&env, &world)["supervisor_pid"],
        row_a["supervisor_pid"],
        "the world keeps its supervisor pid through the upgrade"
    );
    assert!(
        running(supervisor),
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
        wait_until(|| !running(supervisor), Duration::from_secs(15)),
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
        wait_until(|| !running(daemon_b), Duration::from_secs(10)),
        "the empty build-B daemon (pid {daemon_b}) exited"
    );
}

fn refused() -> Probe {
    Probe::FrontDoorRefused("connect daemon.sock: Connection refused".to_owned())
}

/// The window judge, proven on hand-made probe timelines: it runs without the droplet.
#[test]
fn a_run_without_refusals_has_no_window() {
    let samples = vec![(0, Probe::Ok200), (50, Probe::Ok200)];
    let window = judge_window(&samples, SWAP_WINDOW_BOUND_MS).expect("a clean run passes");
    assert_eq!(window.first_refusal_ms, None);
    assert_eq!(window.end_ms, 0);
    assert_eq!(window.refused, 0);
}

#[test]
fn refusals_inside_the_bound_then_200_pass_and_are_measured() {
    let samples = vec![
        (0, Probe::Ok200),
        (54, refused()),
        (105, refused()),
        (160, Probe::Ok200),
        (210, Probe::Ok200),
    ];
    let window =
        judge_window(&samples, SWAP_WINDOW_BOUND_MS).expect("refusals inside the window pass");
    assert_eq!(window.first_refusal_ms, Some(54));
    assert_eq!(window.end_ms, 160);
    assert_eq!(window.refused, 2);
}

#[test]
fn a_window_longer_than_the_bound_fails() {
    let samples = vec![(0, Probe::Ok200), (60, refused()), (2_500, Probe::Ok200)];
    let error = judge_window(&samples, SWAP_WINDOW_BOUND_MS).expect_err("over the bound");
    assert!(error.contains("over the 2000 ms bound"), "{error}");
}

#[test]
fn a_refusal_after_the_window_fails() {
    // The first 200 after the first refusal ends the window at 110 ms; a later refusal is a failure.
    let samples = vec![
        (0, Probe::Ok200),
        (60, refused()),
        (110, Probe::Ok200),
        (160, refused()),
        (210, Probe::Ok200),
    ];
    let error = judge_window(&samples, SWAP_WINDOW_BOUND_MS).expect_err("after the window");
    assert!(error.contains("is after the window"), "{error}");
}

#[test]
fn any_other_failure_fails_even_inside_the_window() {
    let samples = vec![
        (0, Probe::Ok200),
        (60, refused()),
        (110, Probe::Failed("answered \"HTTP/1.1 502\"".to_owned())),
        (160, Probe::Ok200),
    ];
    let error =
        judge_window(&samples, SWAP_WINDOW_BOUND_MS).expect_err("a 502 is never the window");
    assert!(error.contains("failed outside the window rule"), "{error}");
}

#[test]
fn a_front_door_that_never_answers_200_again_fails() {
    let samples = vec![(0, Probe::Ok200), (60, refused())];
    let error = judge_window(&samples, SWAP_WINDOW_BOUND_MS).expect_err("no end");
    assert!(error.contains("never answered 200"), "{error}");
}
