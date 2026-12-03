//! Live proof that a long project and branch name fork, boot, list, and stop by name, with every
//! control socket short enough for `AF_UNIX`.
//!
//! The project name is 18 bytes and the branch 40, so the fork world is 60 bytes. Before M3.243 its
//! `<runtime>/slipfork/pods/<world>/control.sock` was over 100 bytes on this runtime and `fork`
//! refused. One cohesive journey on a real Btrfs store with real namespaces and `crun`: register,
//! fork, `up`, `ps`, connect, `down`, purge. It fails closed without Btrfs or the tools instead of
//! skipping, because a skipped socket check hides a refused fork forever.

#![cfg(feature = "live")]

use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use slipfork_world::control::control_socket_path;
use slipfork_world::{
    BtrfsEngine, ForkLedger, ForkName, ForkRequest, RootRequest, RuntimePods, StatePaths,
    StoreLayout, WorldEngine, WorldHost, WorldName, WorldSupervisor, WorldTools, is_btrfs_path,
    list_pods,
};

/// Exactly 18 bytes: the project name from the M3.243 report.
const PROJECT: &str = "lab-project-name18";
/// Exactly 40 bytes: the branch name a developer types.
const BRANCH: &str = "feature-abcdefghijklmnopqrstuvwxyz012345";
/// `sun_path` budget a socket path must stay under (108 with the trailing NUL).
const SUN_PATH_BUDGET: usize = 100;
const MOUNT_REMEDY: &str = "mount -o user_subvol_rm_allowed,noatime <device> <mount>";

fn fail_closed(message: &str) -> ! {
    panic!("fail closed: {message}")
}

fn stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos())
}

fn scratch_root() -> PathBuf {
    if let Some(root) = std::env::var_os("SLIPFORK_TEST_ROOT") {
        return PathBuf::from(root);
    }
    let home = std::env::var_os("HOME")
        .unwrap_or_else(|| fail_closed("HOME is unset; export SLIPFORK_TEST_ROOT=<btrfs dir>"));
    PathBuf::from(home).join(".cache/slipfork/tests")
}

/// A fresh run directory on the Btrfs scratch root; refuses RAM-backed `/tmp` and non-Btrfs.
fn live_run_root() -> PathBuf {
    let scratch = scratch_root();
    assert!(
        !scratch.starts_with("/tmp"),
        "fail closed: `{}` is RAM-backed tmpfs and has no Btrfs ioctls.\nnext: set SLIPFORK_TEST_ROOT to a Btrfs directory",
        scratch.display()
    );
    fs::create_dir_all(&scratch).expect("create the Btrfs scratch root");
    match is_btrfs_path(&scratch) {
        Ok(true) => {}
        Ok(false) => fail_closed(&format!(
            "`{}` is not on Btrfs.\nnext: export SLIPFORK_TEST_ROOT=<btrfs dir>; {MOUNT_REMEDY}",
            scratch.display()
        )),
        Err(error) => fail_closed(&format!(
            "probing `{}` failed: {error}\nnext: {MOUNT_REMEDY}",
            scratch.display()
        )),
    }
    let run = scratch.join(format!("sock-{}-{}", std::process::id(), stamp()));
    fs::create_dir_all(&run).expect("create the run root");
    run
}

/// The runtime dir: a fresh tmpfs directory, so `RuntimePods` accepts it and secrets stay in RAM.
fn runtime_dir() -> PathBuf {
    let dir = PathBuf::from("/dev/shm").join(format!("sfs-{}-{}", std::process::id(), stamp()));
    fs::create_dir_all(&dir).expect("create the tmpfs runtime dir");
    dir
}

fn require_tool(name: &str) -> PathBuf {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| {
            fail_closed(&format!(
                "`{name}` is not on PATH.\nnext: install {name} (crun, util-linux, slirp4netns) and re-run"
            ))
        })
}

/// Polls until `socket` refuses connections or the budget runs out.
fn wait_until_refused(socket: &Path, budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    while UnixStream::connect(socket).is_ok() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

#[test]
fn a_long_project_and_branch_fork_boot_list_and_stop_by_name() {
    assert_eq!(PROJECT.len(), 18, "the project is the 18-byte case");
    assert_eq!(BRANCH.len(), 40, "the branch is the 40-byte case");

    let run = live_run_root();
    let store = run.join(".slipfork-store");
    let engine = BtrfsEngine::new(StoreLayout::at(store.clone()));
    engine.ensure_store().expect("create .slipfork-store");

    // Root: a real subvolume with a project tree, registered in the ledger.
    let project = run.join(PROJECT);
    engine
        .create_subvolume(&project)
        .expect("create the project subvolume");
    fs::write(project.join("Forkfile"), "# forkfile: 0.1\n").expect("seed the Forkfile");
    let root = WorldName::parse_root(PROJECT).expect("valid root world");
    engine.create_world(&root).expect("create the root world");

    let state = StatePaths::new(run.join("state"));
    fs::create_dir_all(&state.state_dir).expect("create the state dir");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(state.state_dir.join("daemon.lock"))
        .expect("open the daemon lock");
    let ledger = ForkLedger::open_writer(state, lock).expect("open the ledger writer");
    let root_row = ledger
        .register_root(RootRequest {
            name: root.clone(),
            checkout_path: project.clone(),
            store_root: store.clone(),
            now_ms: 1,
        })
        .expect("register the root");

    // Fork: the ledger proves the 60-byte world's control socket fits before any snapshot lands.
    let runtime = runtime_dir();
    let branch = ForkName::parse(BRANCH).expect("valid branch name");
    let fork_row = ledger
        .begin_fork(ForkRequest {
            root_id: root_row.id,
            name: branch.clone(),
            parent_id: root_row.id,
            runtime_dir: runtime.clone(),
            branch: BRANCH.to_owned(),
            now_ms: 2,
        })
        .expect("begin the 40-byte branch under an 18-byte project");
    let paths = engine
        .fork(&project, &root, &branch)
        .expect("fork the long branch from the root");
    let world = WorldName::parse(&format!("{BRANCH}--{PROJECT}")).expect("valid fork world");
    assert_eq!(paths.world, store.join("worlds").join(world.as_str()));
    assert!(
        ledger
            .list()
            .expect("list the ledger")
            .forks
            .iter()
            .any(|row| row.name == BRANCH && row.world_id == fork_row.world_id),
        "the fork is registered under its branch name"
    );

    // Up: boot the forked world for real, then prove its socket is short and answers.
    // SAFETY: geteuid/getegid are pure identity reads.
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    let host = WorldHost::new(
        WorldTools {
            crun: require_tool("crun"),
            unshare: require_tool("unshare"),
            slirp4netns: require_tool("slirp4netns"),
            world_init: PathBuf::from(env!("CARGO_BIN_EXE_slipfork-world-init")),
        },
        runtime.clone(),
        StoreLayout::at(store.clone()).logs_root(),
        uid,
        gid,
        None,
    );
    let supervisor = WorldSupervisor::boot(host, &world).expect("up: boot the forked world");
    let pods_root = supervisor.pods_dir().to_path_buf();
    assert_eq!(pods_root, RuntimePods::world_root(&runtime, &world));

    let naive = pods_root.join("control.sock");
    assert!(
        naive.as_os_str().len() >= SUN_PATH_BUDGET,
        "the scenario must overflow the retired path: {}",
        naive.display()
    );
    let socket = control_socket_path(&pods_root).expect("the control socket fits sun_path");
    assert!(
        socket.as_os_str().len() < SUN_PATH_BUDGET,
        "the live socket path stays short: {}",
        socket.display()
    );
    UnixStream::connect(&socket).expect("connect to the live world's control socket");

    // Ps: the world answers `List` over the short socket.
    list_pods(&pods_root).expect("ps: list the world's pods over its control socket");

    // Down: stopping the supervisor reaps the world; its socket then refuses connections.
    drop(supervisor);
    assert!(
        wait_until_refused(&socket, Duration::from_secs(30)),
        "down must stop the world's control socket"
    );
    ledger
        .mark_stopped(fork_row.world_id, 3)
        .expect("record the stop");

    // Purge: the world's pod root and its short socket files are both gone afterwards.
    RuntimePods::purge(&runtime, &world).expect("purge the stopped world");
    assert!(!socket.exists(), "purge removes the world's short socket");
    assert!(!pods_root.exists(), "purge removes the world's pod root");
    fs::remove_dir_all(&runtime).expect("remove the tmpfs runtime dir");
}
