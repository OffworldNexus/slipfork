#![cfg(feature = "live")]
//! Live lab journey: a moved checkout is proven usable before `up` adopts it.
//!
//! A world boots from checkout A on Btrfs. A is deleted and B is created on a non-Btrfs disk
//! directory: `up` at B must exit `1` with one `… is not on Btrfs` line and one `next:` remedy, and
//! it must never reach adoption, an image build, or a supervisor (no broken pipe, no daemon-restart
//! remedy). The registry must still own A, and the daemon's own `ps` must name the gone checkout
//! with its `slipfork drop` remedy. Then the same world moved onto Btrfs at C is adopted once and
//! its supervisor answers. The lab is fail-closed: `SLIPFORK_TEST_ROOT` must be a Btrfs mount root
//! (the `make live-test` recipe), and `/var/tmp` must be a non-Btrfs disk.

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use slipfork_world::{
    BtrfsEngine, Dirtiness, ForkLedger, STORE_DIR, StoreLayout, WorldEngine, WorldName, WorldRow,
    is_btrfs_path,
};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;
use lab_daemons::LabDaemons;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;
use live_lab::RunRoot;

#[path = "support/store_journey.rs"]
mod store_journey;

const FORKFILE: &str = "# forkfile: 0.1\n\
image box from python:3.13-slim {\n\
\x20 service web {\n    port 8101\n    route /\n    run: python3 -m http.server 8101\n  }\n}\n";

/// The Btrfs scratch root the `make live-test` recipe mounts at `SLIPFORK_TEST_ROOT`.
fn btrfs_root() -> PathBuf {
    let Some(root) = std::env::var_os("SLIPFORK_TEST_ROOT").filter(|root| !root.is_empty()) else {
        panic!(
            "SLIPFORK_TEST_ROOT is unset or empty\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test"
        )
    };
    let root = PathBuf::from(root);
    fs::create_dir_all(&root).expect("create the Btrfs scratch root");
    let root = fs::canonicalize(&root).unwrap_or(root);
    assert!(
        is_btrfs_path(&root).unwrap_or(false),
        "fail closed: `{}` is not on Btrfs.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test",
        root.display()
    );
    root
}

/// A disk directory that is not Btrfs: the refused checkout lands here.
fn disk_dir(suffix: &str) -> PathBuf {
    let disk = PathBuf::from("/var/tmp");
    assert!(
        !is_btrfs_path(&disk).unwrap_or(true),
        "fail closed: `/var/tmp` is on Btrfs, so it cannot host the non-Btrfs checkout.\nnext: run the lab on a host whose /var/tmp is ext4 or xfs"
    );
    disk.join(format!("slipfork-root-adopt-{suffix}"))
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock reads after the epoch")
        .as_nanos();
    format!("{}-{:08x}", std::process::id(), nanos as u32)
}

/// Isolated daemon runtime (tmpfs, short `AF_UNIX` path) and state home, never the host user's.
#[derive(Clone)]
struct LabEnv {
    runtime: PathBuf,
    state: PathBuf,
}

impl LabEnv {
    fn isolated(run: &mut RunRoot, suffix: &str) -> Self {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/dev/shm/slipfork-live-runtime"));
        fs::create_dir_all(&base).expect("create the live runtime base");
        let runtime = base.join(format!("ra-{suffix}"));
        let state = run.join("state");
        fs::create_dir_all(&runtime).expect("create the isolated runtime directory");
        fs::create_dir_all(&state).expect("create the isolated state directory");
        run.adopt(runtime.clone());
        Self { runtime, state }
    }
}

fn run(cwd: &Path, env: &LabEnv, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .args(args)
        .current_dir(cwd)
        .env("XDG_RUNTIME_DIR", &env.runtime)
        .env("XDG_STATE_HOME", &env.state)
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .output_explained(SLIPFORK_HINT)
}

fn text(output: &Output) -> String {
    format!(
        "status: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn write_project(dir: &Path) {
    fs::create_dir_all(dir).expect("create the checkout");
    fs::write(dir.join("Forkfile"), FORKFILE).expect("write the Forkfile");
}

/// The ledger row for `world`, read through the lab's own state home.
fn row(env: &LabEnv, world: &str) -> Option<WorldRow> {
    ForkLedger::open_reader(env.state.join("slipfork"))
        .ok()?
        .list()
        .ok()?
        .worlds
        .into_iter()
        .find(|row| row.world_name == world)
}

/// The daemon's unscoped `ps` reply, the same RPC the CLI forwards before it applies cwd scope.
fn daemon_ps(env: &LabEnv) -> Value {
    let mut stream = UnixStream::connect(env.runtime.join("daemon.sock")).expect("daemon.sock");
    stream
        .write_all(b"{\"v\":1,\"id\":\"root-adopt-ps\",\"method\":\"ps\",\"params\":{}}\n")
        .expect("write the ps request");
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .expect("read the ps reply");
    let reply: Value = serde_json::from_str(line.trim()).expect("ps reply is JSON");
    reply["ok"].clone()
}

/// Depth-first lookup of a `ps` world row by its world name.
fn find_world<'a>(worlds: &'a [Value], name: &str) -> Option<&'a Value> {
    worlds.iter().find_map(|world| {
        if world["world"] == name {
            return Some(world);
        }
        world["forks"]
            .as_array()
            .and_then(|children| find_world(children, name))
    })
}

/// Tears the lab down on every exit path: its daemon, its worlds, then its directories.
struct Lab {
    env: LabEnv,
    store: PathBuf,
    world: String,
    checkouts: Vec<PathBuf>,
    /// Declared last: the run's directories (disk checkout, runtime, state) go after the above.
    _run: RunRoot,
}

impl Drop for Lab {
    fn drop(&mut self) {
        if let Some(live) = self.checkouts.iter().find(|dir| dir.is_dir()) {
            let _ = run(live, &self.env, &["down"]);
        }
        LabDaemons::new(&self.env.runtime, &self.env.state).stop();
        let engine = BtrfsEngine::new(StoreLayout::at(&self.store));
        if let Ok(world) = WorldName::parse(&self.world) {
            let _ = engine.drop_world(&world);
        }
        for dir in &self.checkouts {
            let _ = engine.destroy(dir, Dirtiness::Clean, true);
        }
        // `_run` reaps the disk checkout, the runtime dir and the state dir after this body.
    }
}

#[test]
fn a_moved_checkout_is_refused_off_btrfs_before_adoption_and_adopted_once_on_btrfs() {
    let root = btrfs_root();
    let suffix = unique_suffix();
    let world = format!("ra-{suffix}");
    let mut sandbox = RunRoot::create_at(root.clone(), "ra");
    let env = LabEnv::isolated(&mut sandbox, &suffix);
    let disk = disk_dir(&suffix);
    sandbox.adopt(disk.clone());
    let a = sandbox.join("a").join(&world);
    let b = disk.join("moved").join(&world);
    let c = sandbox.join("c").join(&world);
    let _lab = Lab {
        env: env.clone(),
        store: root.join(STORE_DIR),
        world: world.clone(),
        checkouts: vec![a.clone(), c.clone()],
        _run: sandbox,
    };

    // 1. Boot at A on Btrfs and remember the row the registry owns.
    write_project(&a);
    let boot = run(&a, &env, &["up", "--json"]);
    assert!(boot.status.success(), "up at A failed:\n{}", text(&boot));
    let before = row(&env, &world).expect("the booted world has a row");
    assert_eq!(
        before.checkout_path, a,
        "the row points at A before the move"
    );

    // 2. Delete A, then recreate the project on the non-Btrfs disk as B.
    fs::remove_dir_all(a.parent().expect("A's parent")).expect("delete checkout A");
    write_project(&b);

    // 3. `up` at B refuses with one cause and one remedy, before any adoption or image build.
    let refused = run(&b, &env, &["up"]);
    let stderr = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert_eq!(refused.status.code(), Some(1), "{}", text(&refused));
    let cause = format!("`{}` is not on Btrfs", b.display());
    assert_eq!(
        stderr
            .lines()
            .filter(|line| line.contains("is not on Btrfs"))
            .count(),
        1,
        "exactly one Btrfs cause line: {stderr}"
    );
    assert!(
        stderr.lines().any(|line| line.ends_with(&cause)),
        "the cause names the checkout: {stderr}"
    );
    assert_eq!(stderr.matches("next:").count(), 1, "one remedy: {stderr}");
    for banned in [
        "Broken pipe",
        "supervisor exited",
        "restart the daemon",
        "systemctl --user restart",
    ] {
        assert!(!stderr.contains(banned), "`{banned}` leaked: {stderr}");
    }
    assert!(
        !stderr.contains('\u{1b}'),
        "piped errors stay plain: {stderr}"
    );
    assert!(
        !String::from_utf8_lossy(&refused.stdout).contains("adopted world"),
        "a refused checkout adopts nothing: {}",
        text(&refused)
    );

    // The registry is untouched: the same row, the same supervisor, still pointing at A.
    let after = row(&env, &world).expect("the row survives the refusal");
    assert_eq!(after.id, before.id, "no second row for the world");
    assert_eq!(after.checkout_path, a, "the registry still points at A");
    assert_eq!(after.supervisor_pid, before.supervisor_pid);

    // The daemon's own `ps` names the gone checkout with its drop and gc remedies.
    let ps = daemon_ps(&env);
    let worlds = ps["worlds"].as_array().cloned().unwrap_or_default();
    let gone =
        find_world(&worlds, &world).unwrap_or_else(|| panic!("ps must still list `{world}`: {ps}"));
    let problem = gone["problem"].as_str().unwrap_or_default();
    assert!(
        problem.contains("checkout missing")
            && problem.contains(&format!("slipfork drop {world}"))
            && problem.contains("slipfork gc"),
        "ps names the gone checkout and its drop and gc remedies: {problem:?}"
    );

    // 4. Move the same world onto Btrfs at C: `up` adopts it once and its supervisor serves.
    fs::remove_dir_all(disk.join("moved")).expect("remove the refused checkout");
    write_project(&c);
    let adopted = run(&c, &env, &["up", "--json"]);
    assert!(
        adopted.status.success(),
        "up at C failed:\n{}",
        text(&adopted)
    );
    let frames: Vec<Value> = String::from_utf8_lossy(&adopted.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let note = frames
        .iter()
        .find(|frame| frame["kind"] == "adoption")
        .and_then(|frame| frame["text"].as_str())
        .unwrap_or_default()
        .to_owned();
    assert!(
        note.contains(&format!("adopted world `{world}`"))
            && note.contains(&c.display().to_string()),
        "the adoption line names the world and its Btrfs checkout: {note:?}"
    );
    let moved = row(&env, &world).expect("the adopted row");
    assert_eq!(moved.id, before.id, "adoption keeps the world id");
    assert_eq!(moved.checkout_path, c, "the row now points at C");

    let ps = daemon_ps(&env);
    let worlds = ps["worlds"].as_array().cloned().unwrap_or_default();
    let served = find_world(&worlds, &world)
        .unwrap_or_else(|| panic!("ps must list the adopted `{world}`: {ps}"));
    assert_eq!(
        served["alive"], true,
        "the adopted supervisor answers: {served}"
    );
    assert!(
        served["problem"].is_null(),
        "the adopted world has no checkout problem: {served}"
    );
}

/// A Btrfs mount made after the daemon started is seen by the next `up` and `doctor`, and a stuck
/// store row is re-homed or refused as the store journey module pins.
#[test]
fn a_btrfs_mount_made_after_the_daemon_started_is_seen_and_a_stuck_store_row_is_repaired_or_refused()
 {
    store_journey::run();
}
