use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{Exit, UnitState, WorldLoad, await_gone, plan, worlds_in};
use crate::daemon::lock;

fn live(world: &str) -> WorldLoad {
    WorldLoad {
        world: world.to_owned(),
        alive: true,
        booting: false,
    }
}

const NO_UNIT: UnitState = UnitState {
    owns_daemon: false,
    kill_mode_process: false,
};

const PACKAGED: UnitState = UnitState {
    owns_daemon: true,
    kill_mode_process: true,
};

/// A daemon that owns no live world can be asked to shut down: nothing it keeps is stopped.
#[test]
fn an_empty_daemon_is_handed_over_by_its_typed_shutdown() {
    assert_eq!(plan("0.1.0", &[], NO_UNIT), Ok(Exit::Typed));
}

/// The typed handover waits for the old daemon's runtime lock, not only its socket: the socket is
/// unlinked before the old process exits, and a successor spawned earlier would find the lock held.
/// It is a deliberate unit-level regression test, because the lab journeys hit this race only
/// ~1 in 24 runs under load.
#[test]
fn the_typed_handover_waits_for_the_runtime_lock_after_the_socket_is_gone() {
    let dir = tempfile::tempdir_in("/var/tmp").expect("disk tempdir");
    let held = lock::acquire(dir.path(), lock::RUNTIME)
        .expect("lock io")
        .expect("a fresh runtime lock is free");
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        drop(held);
    });
    let started = Instant::now();
    await_gone(&dir.path().join("daemon.sock"), 1, dir.path())
        .expect("the typed handover proceeds once the lock is released");
    assert!(
        started.elapsed() >= Duration::from_millis(250),
        "returned before the runtime lock was released: {:?}",
        started.elapsed()
    );
    releaser.join().expect("releaser thread");
}

/// Live worlds are signalled, never shut down: their supervisors survive for adoption.
#[test]
fn live_worlds_are_handed_over_by_signal_and_keep_serving() {
    assert_eq!(plan("0.1.0", &[live("demo")], NO_UNIT), Ok(Exit::Signal));
}

/// A world still booting is never handed over; the one refusal names the wait command.
#[test]
fn a_booting_world_refuses_with_one_next_line() {
    let booting = WorldLoad {
        world: "demo".to_owned(),
        alive: false,
        booting: true,
    };
    let error = plan("0.1.0", &[live("api"), booting], NO_UNIT)
        .expect_err("a booting world must refuse the handover");
    assert_eq!(error.code, "daemon-handover");
    assert!(
        error.message.contains("world `demo` is still booting"),
        "{}",
        error.message
    );
    let nexts: Vec<&str> = error
        .message
        .lines()
        .filter(|line| line.starts_with("next: "))
        .collect();
    assert_eq!(
        nexts,
        ["next: wait for `slipfork status` to show it ready, then run `slipfork up`"]
    );
}

/// Under the packaged unit, a restart is the handover, and it is safe with `KillMode=process`.
#[test]
fn the_packaged_unit_restarts_when_it_keeps_the_supervisors() {
    assert_eq!(plan("0.1.0", &[live("demo")], PACKAGED), Ok(Exit::Unit));
    assert_eq!(plan("0.1.0", &[], PACKAGED), Ok(Exit::Unit));
}

/// A unit whose restart would reap live supervisors is refused, with the refresh command.
#[test]
fn a_unit_without_kill_mode_process_refuses_live_worlds() {
    let unit = UnitState {
        owns_daemon: true,
        kill_mode_process: false,
    };
    let error = plan("0.1.0", &[live("demo")], unit).expect_err("the restart would reap");
    assert!(
        error.message.contains("KillMode is not `process`"),
        "{}",
        error.message
    );
    assert!(
        error.message.ends_with(
            "next: run `docs/install.sh` to refresh the user unit, then run `slipfork up`"
        ),
        "{}",
        error.message
    );
}

/// Without live worlds nothing can be reaped, so the unit restarts whatever its KillMode.
#[test]
fn a_unit_restart_without_worlds_ignores_kill_mode() {
    let unit = UnitState {
        owns_daemon: true,
        kill_mode_process: false,
    };
    assert_eq!(plan("0.1.0", &[], unit), Ok(Exit::Unit));
}

/// Forks nest under their world in `ps`; an unknown flag fails closed (alive, booting).
#[test]
fn worlds_in_walks_forks_and_fails_closed_on_unknown_flags() {
    let reply = json!({
        "worlds": [{
            "world": "demo",
            "alive": false,
            "booting": false,
            "forks": [{ "world": "demo--fix" }]
        }]
    });
    let worlds = worlds_in(&reply);
    assert_eq!(worlds.len(), 2);
    assert_eq!(worlds[0].world, "demo");
    assert!(!worlds[0].alive && !worlds[0].booting);
    assert_eq!(worlds[1].world, "demo--fix");
    assert!(
        worlds[1].alive && worlds[1].booting,
        "unknown flags fail closed"
    );
    assert_eq!(
        plan("0.1.0", &worlds, NO_UNIT).map_err(|error| error.code),
        Err("daemon-handover".to_owned())
    );
}
