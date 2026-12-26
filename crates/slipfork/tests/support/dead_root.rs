//! Shared fixtures for the dead-root suites: one private scratch root per test, the real
//! `slipfork` binary, and real ledger rows on disk. Nothing here is a mock.
#![allow(dead_code)]

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::cmp::Reverse;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use slipfork_world::ledger::{ForkLedger, RootRequest, StatePaths};
use slipfork_world::{LedgerRows, WorldName, is_btrfs_path, is_subvolume_path};

pub const NOW: i64 = 1_700_000_000_000;

pub fn is_btrfs(path: &Path) -> bool {
    is_btrfs_path(path).is_ok_and(|btrfs| btrfs)
}

/// Where the non-Btrfs suites keep their disk: `/var/tmp`, or `/dev/shm` if that is Btrfs.
pub fn plain_base() -> PathBuf {
    let disk = PathBuf::from("/var/tmp");
    if is_btrfs(&disk) {
        PathBuf::from("/dev/shm")
    } else {
        disk
    }
}

/// Owns one scratch root and everything under it: stops its daemon, deletes the Btrfs subvolumes
/// below it, and removes its folders, even when an assertion fails first.
pub struct Scratch {
    root: PathBuf,
    nonce: u128,
}

impl Scratch {
    pub fn new(base: &Path) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock reads after the epoch")
            .as_nanos();
        // Short on purpose: the runtime folder shares this name and must keep its control sockets
        // (`<runtime>/slipfork/pods/<world>/control.sock`) under the 108-byte AF_UNIX limit.
        let root = base.join(format!(
            "sf{:x}-{:x}",
            std::process::id(),
            nonce & 0xffff_ffff
        ));
        fs::create_dir_all(&root).expect("create the scratch root");
        fs::create_dir_all(runtime_of(&root)).expect("create the runtime folder");
        Self { root, nonce }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn state(&self) -> StatePaths {
        StatePaths::new(self.root.join("state/slipfork"))
    }

    /// A world name unique to this scratch root, so no other world on a host can collide.
    pub fn world_name(&self) -> String {
        format!("sf{:x}", self.nonce & 0xffff_ffff)
    }

    /// Makes `folder` (inside the scratch root) unreadable to this user; `Drop` restores it.
    pub fn lock(&self, folder: &Path) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o000)).expect("lock the folder");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let locked = self.root.join("locked");
        if locked.is_dir() {
            let _ = fs::set_permissions(&locked, fs::Permissions::from_mode(0o755));
        }
        let left = crate::daemon_reap::reap(
            &runtime_of(&self.root),
            &self.root.join("state"),
            &self.root.join("data"),
        );
        let mut subvolumes = Vec::new();
        subvolumes_below(&self.root, &mut subvolumes);
        subvolumes.sort_by_key(|path| Reverse(path.components().count()));
        for subvolume in subvolumes {
            destroy_subvolume(&subvolume);
        }
        let _ = fs::remove_dir_all(runtime_of(&self.root));
        let _ = fs::remove_dir_all(&self.root);
        if !std::thread::panicking() {
            assert!(
                left.is_empty(),
                "the scratch root's daemon or worlds {left:?} survived teardown"
            );
        }
    }
}

/// Every subvolume strictly below `dir`, found by walking real folders only (no symlinks).
fn subvolumes_below(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_dir() {
            continue;
        }
        let path = entry.path();
        subvolumes_below(&path, found);
        if is_subvolume_path(&path).unwrap_or(false) {
            found.push(path);
        }
    }
}

/// Deletes one subvolume this test created: clear read-only, then `btrfs subvolume delete`.
fn destroy_subvolume(path: &Path) {
    let set = Command::new("btrfs")
        .args(["property", "set", "-ts"])
        .arg(path)
        .args(["ro", "false"])
        .status();
    if !set.is_ok_and(|status| status.success()) {
        eprintln!("could not clear read-only on `{}`", path.display());
    }
    let delete = Command::new("btrfs")
        .args(["subvolume", "delete"])
        .arg(path)
        .output();
    if !delete.is_ok_and(|output| output.status.success()) {
        eprintln!("could not delete subvolume `{}`", path.display());
    }
}

/// The runtime folder of a scratch root: tmpfs, so pod secrets never reach disk.
pub fn runtime_of(root: &Path) -> PathBuf {
    PathBuf::from("/dev/shm").join(root.file_name().unwrap_or_default())
}

pub fn run(root: &Path, cwd: &Path, args: &[&str]) -> Output {
    run_with_env(root, cwd, args, &[])
}

/// `run` with extra environment variables, such as a lab crash point armed for one command. A
/// daemon the command spawns inherits them, so it must be the first daemon the scratch root starts.
pub fn run_with_env(root: &Path, cwd: &Path, args: &[&str], extra: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .args(args)
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .env("XDG_RUNTIME_DIR", runtime_of(root))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .envs(extra.iter().copied())
        .output_explained(SLIPFORK_HINT)
}

pub fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

pub fn shutdown(root: &Path) {
    let socket = runtime_of(root).join("daemon.sock");
    if let Ok(mut stream) = UnixStream::connect(socket) {
        let _ = stream.write_all(b"{\"v\":1,\"id\":\"bye\",\"method\":\"shutdown\"}\n");
        let mut reply = [0_u8; 256];
        let _ = stream.read(&mut reply);
    }
}

pub fn checkout(path: &Path) {
    fs::create_dir_all(path).expect("create the checkout");
    fs::write(path.join("Forkfile"), "# forkfile: 0.1\n").expect("write the Forkfile");
}

/// A checkout that is also a git repository with one commit, as a fork needs a branch to switch.
pub fn git_checkout(path: &Path) {
    checkout(path);
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(path)
            .env("GIT_AUTHOR_NAME", "slipfork test")
            .env("GIT_AUTHOR_EMAIL", "test@slipfork.invalid")
            .env("GIT_COMMITTER_NAME", "slipfork test")
            .env("GIT_COMMITTER_EMAIL", "test@slipfork.invalid")
            .status()
            .expect("git must be runnable");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);
}

/// A fork of a git root, made the way the daemon makes one: the root's repository and its Forkfile
/// are copied, so every commit the fork holds is already in its root.
pub fn git_fork(root: &Path, fork: &Path) {
    fs::create_dir_all(fork).expect("create the fork checkout");
    fs::copy(root.join("Forkfile"), fork.join("Forkfile")).expect("copy the Forkfile");
    let status = Command::new("cp")
        .arg("-a")
        .arg(root.join(".git"))
        .arg(fork.join(".git"))
        .status()
        .expect("cp must run");
    assert!(status.success(), "cp -a of the root's .git failed");
}

pub fn writer(state: &StatePaths) -> ForkLedger {
    fs::create_dir_all(&state.state_dir).expect("state dir");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(state.state_dir.join("daemon.lock"))
        .expect("daemon lock");
    ForkLedger::open_writer(state.clone(), lock).expect("writer")
}

pub fn rows(state: &StatePaths) -> LedgerRows {
    ForkLedger::open_reader(state.state_dir.clone())
        .expect("reader")
        .list()
        .expect("rows")
}

/// The rows named `name`: each one's checkout path and store.
pub fn named_rows(state: &StatePaths, name: &str) -> Vec<(String, PathBuf)> {
    rows(state)
        .worlds
        .into_iter()
        .filter(|row| row.world_name == name)
        .map(|row| {
            (
                row.checkout_path.display().to_string(),
                row.store_root.clone(),
            )
        })
        .collect()
}

/// Registers a root named `name` whose checkout is `checkout` and whose store is `store`.
pub fn register(state: &StatePaths, name: &str, checkout: &Path, store: &Path) {
    writer(state)
        .register_root(RootRequest {
            name: WorldName::parse(name).expect("valid name"),
            checkout_path: checkout.to_path_buf(),
            store_root: store.to_path_buf(),
            now_ms: NOW,
        })
        .expect("register the root");
}

/// A dead `hello` row: its checkout vanishes and its store is never created.
pub fn dead_hello(scratch: &Scratch) -> PathBuf {
    let old = scratch.root().join("a/hello");
    checkout(&old);
    let store = scratch.root().join("gone/.slipfork-store");
    register(&scratch.state(), "hello", &old, &store);
    fs::remove_dir_all(&old).expect("the old checkout vanishes");
    store
}

/// The `name` entry of `status --json`.
pub fn status_world(root: &Path, name: &str) -> Value {
    let status = run(root, root, &["status", "--json"]);
    let json: Value = serde_json::from_slice(&status.stdout).expect("status --json");
    json["worlds"]
        .as_array()
        .and_then(|worlds| worlds.iter().find(|world| world["world"] == name))
        .cloned()
        .unwrap_or_else(|| panic!("`{name}` is listed: {json}"))
}

/// Whether the process `pid` still runs, judged by every task in its thread group, not its leader.
/// The leader can read `Z` while a sibling thread still holds the listener fd: a `connect` then
/// queues and is reset. A process is gone once no task is running; an unreadable task is not running.
pub fn process_runs(pid: u32) -> bool {
    let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
        return false;
    };
    tasks.flatten().any(|task| {
        fs::read_to_string(task.path().join("stat")).is_ok_and(|stat| {
            !matches!(
                stat.rsplit(')')
                    .next()
                    .and_then(|rest| rest.trim_start().chars().next()),
                Some('Z' | 'X')
            )
        })
    })
}

/// Whether an I/O error means the daemon is already going away: its socket was reset under the call.
fn going_away(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::ConnectionReset | ErrorKind::BrokenPipe
    )
}

/// Waits (bounded, 20s) until nothing listens on `socket`: a `connect` is refused or the path is gone.
/// The listener of a SIGKILLed daemon can outlive its last task reading `Z` by a few ms under load,
/// while a process still holds the listener fd; a `connect` then queues and is reset. A listener that
/// still answers after 20s is a real leak, so it fails the test and is never hidden.
pub fn wait_socket_dead(socket: &Path) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let last = UnixStream::connect(socket).map(|_| ());
        if let Err(error) = &last {
            if matches!(
                error.kind(),
                ErrorKind::ConnectionRefused | ErrorKind::NotFound
            ) {
                return;
            }
        }
        if Instant::now() >= deadline {
            let outcome = match last {
                Ok(()) => "still answers".to_owned(),
                Err(error) => format!("kept failing with {:?}", error.kind()),
            };
            panic!(
                "daemon.sock of `{}` {outcome} 20s after its daemon died: a process still holds the listener\nnext: find the process that holds `{}` open (`/proc/*/fd` names `socket:[inode]`)",
                socket.display(),
                socket.display()
            );
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Whether a process still holds the daemon's runtime lock `slipfork-daemon.lock` in `runtime`.
/// `serving.rs` takes that lock and the ledger writer keeps the same descriptor for the daemon's
/// whole life, so a daemon's exit releases it. A child that inherited the descriptor keeps the
/// `flock` too, so a held lock covers a leaked child as well. A missing file is free.
fn daemon_lock_held(runtime: &Path) -> bool {
    let Ok(file) = fs::File::open(runtime.join("slipfork-daemon.lock")) else {
        return false;
    };
    // SAFETY: `flock` only locks the live descriptor; no memory is shared.
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    locked != 0
}

/// Waits (bounded, 20s) until no process holds the daemon's runtime lock (see [`daemon_lock_held`]).
/// This is the going-away proof of [`stop_daemon`], which has no pid to poll. A held lock fails.
pub fn wait_daemon_lock_free(runtime: &Path) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while daemon_lock_held(runtime) {
        assert!(
            Instant::now() < deadline,
            "daemon of `{}` still holds the state lock 20s after its socket died\nnext: find the process that holds `{}` open",
            runtime.display(),
            runtime.join("slipfork-daemon.lock").display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Stops the daemon `run()` left on `scratch`, then waits (bounded, 20s) until its whole process
/// has exited (see [`process_runs`]), which releases the state lock. A daemon that will not exit
/// fails the test; no retry. A ping that is reset, or that closes with no reply, means the daemon is
/// already going away: the call then waits for its socket to stop answering (see
/// [`wait_socket_dead`]) and for its runtime lock to be free (see [`wait_daemon_lock_free`]), since
/// it has no pid to poll.
pub fn stop_daemon(scratch: &Scratch) {
    let runtime = runtime_of(scratch.root());
    let socket = runtime.join("daemon.sock");
    let Ok(mut stream) = UnixStream::connect(&socket) else {
        return;
    };
    let mut line = String::new();
    let exchange = stream
        .write_all(b"{\"v\":1,\"id\":\"pid\",\"method\":\"ping\"}\n")
        .and_then(|()| BufReader::new(&stream).read_line(&mut line));
    let going_away_now = match &exchange {
        Err(error) => going_away(error),
        Ok(_) => line.is_empty(),
    };
    if going_away_now {
        wait_socket_dead(&socket);
        wait_daemon_lock_free(&runtime);
        return;
    }
    exchange.expect("ping the daemon and read its reply");
    let pid = serde_json::from_str::<Value>(&line).expect("the ping reply is JSON")["ok"]["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .expect("the daemon reports its pid");
    shutdown(scratch.root());
    let deadline = Instant::now() + Duration::from_secs(20);
    while process_runs(pid) {
        assert!(
            Instant::now() < deadline,
            "daemon {pid} of `{}` did not exit 20s after shutdown",
            scratch.root().display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The ledger writer for `scratch`, opened only after the daemon `run()` started has exited.
pub fn ledger(scratch: &Scratch) -> ForkLedger {
    stop_daemon(scratch);
    writer(&scratch.state())
}

/// `register` on `scratch`, after the same daemon stop as [`ledger`].
pub fn register_root_at(scratch: &Scratch, name: &str, checkout: &Path, store: &Path) {
    stop_daemon(scratch);
    register(&scratch.state(), name, checkout, store);
}

/// One lab test at a time: a `writer()` must never race a child another test thread forks, since
/// that child holds a copy of the `daemon.lock` descriptor until it execs.
static LAB: Mutex<()> = Mutex::new(());

/// Holds the lab for one test; a lock poisoned by an earlier failure is still usable.
pub fn lab() -> MutexGuard<'static, ()> {
    LAB.lock().unwrap_or_else(PoisonError::into_inner)
}
