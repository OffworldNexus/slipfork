//! Shared lab plumbing for the live suites that boot real worlds: the Btrfs scratch root, the tmpfs
//! runtime directories, the store root the CLI resolves, the fail-closed host tool lookup, and the
//! registry, mount, wait and git helpers every live journey repeats.
//!
//! Nothing is mocked. Every missing host capability fails closed with a remedy instead of skipping.

use std::ffi::OsString;
use std::fs;
use std::net::{TcpStream, ToSocketAddrs};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use slipfork_world::{LogStore, STORE_DIR, is_btrfs_path};

pub const MOUNT_REMEDY: &str = "mount -o user_subvol_rm_allowed,noatime <device> <mount>";
pub const BTRFS_SUPER_MAGIC: u64 = 0x9123_683E;
pub const TMPFS_MAGIC: u64 = 0x0102_1994;

/// Aborts the test with a `fail closed:` line; every missing host capability goes through here.
pub fn fail_closed(message: &str) -> ! {
    panic!("fail closed: {message}");
}

/// A `{pid}-{nanos:08x}` suffix so two runs never share a project, world, or install path. It keeps
/// the clock's low 32 bits, so it is eight hex digits: short enough that a world name built from it
/// keeps its control socket under the 108-byte AF_UNIX limit. Two calls in one process collide only
/// when their clock reads differ by exactly 2^32 ns (about 4.3 s), which no lab produces.
pub fn unique_suffix() -> String {
    format!("{}-{:08x}", std::process::id(), nanos() as u32)
}

/// Nanoseconds since the epoch, for run names that never collide between parallel labs.
pub fn nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch")
        .as_nanos()
}

/// `SLIPFORK_TEST_ROOT`, the scratch root every live run lives under. Never RAM-backed `/tmp`.
pub fn scratch_root() -> PathBuf {
    let Some(root) = std::env::var_os("SLIPFORK_TEST_ROOT").filter(|root| !root.is_empty()) else {
        fail_closed(
            "SLIPFORK_TEST_ROOT is unset or empty.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test",
        )
    };
    let root = PathBuf::from(root);
    assert!(
        !root.starts_with("/tmp"),
        "fail closed: `{}` is RAM-backed tmpfs and has no Btrfs ioctls.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test",
        root.display()
    );
    root
}

/// `SLIPFORK_TEST_ROOT` when set (even empty), else `$HOME/.cache/slipfork/tests`: the registry
/// suite's scratch rule, which does not fail closed on an unset root.
pub fn scratch_root_or_home_cache() -> PathBuf {
    if let Some(root) = std::env::var_os("SLIPFORK_TEST_ROOT") {
        return PathBuf::from(root);
    }
    let home = std::env::var_os("HOME")
        .expect("fail closed: HOME is unset; export SLIPFORK_TEST_ROOT=<btrfs dir>");
    PathBuf::from(home).join(".cache/slipfork/tests")
}

/// Creates `dir` (and its parents), or fails closed with the `sudo chown` remedy.
pub fn create_dir_or_fail(dir: &Path) {
    if let Err(source) = fs::create_dir_all(dir) {
        fail_closed(&format!(
            "cannot create `{}`: {source}\nnext: sudo chown -R \"$(id -u):$(id -g)\" {}",
            dir.display(),
            dir.display()
        ));
    }
}

/// `root`, created and proven to be on Btrfs.
fn btrfs_checked(root: PathBuf) -> PathBuf {
    assert!(
        !root.starts_with("/tmp"),
        "fail closed: `{}` is RAM-backed tmpfs and has no Btrfs ioctls.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test",
        root.display()
    );
    create_dir_or_fail(&root);
    assert!(
        matches!(is_btrfs_path(&root), Ok(true)),
        "fail closed: `{}` is not on Btrfs.\nnext: run on a Btrfs host or export SLIPFORK_TEST_ROOT=<btrfs dir>; {MOUNT_REMEDY}",
        root.display()
    );
    root
}

/// `scratch_root`, created and proven to be on Btrfs.
pub fn btrfs_scratch() -> PathBuf {
    btrfs_checked(scratch_root())
}

/// A fresh `<prefix>-<pid>-<nanos>-<seq>` run directory under the Btrfs `scratch` root.
pub fn live_run_root_at(scratch: PathBuf, prefix: &str) -> RunRoot {
    RunRoot::create_at(scratch, prefix)
}

/// A fresh `<prefix>-<pid>-<nanos>-<seq>` run directory under `SLIPFORK_TEST_ROOT`.
pub fn live_run_root(prefix: &str) -> RunRoot {
    live_run_root_at(scratch_root(), prefix)
}

/// A fresh `<prefix>-<pid>-<nanos>-<seq>` run directory under `scratch_root_or_home_cache`.
pub fn live_run_root_or_home_cache(prefix: &str) -> RunRoot {
    live_run_root_at(scratch_root_or_home_cache(), prefix)
}

#[path = "run_root.rs"]
mod run_root;
pub use run_root::RunRoot;

/// A host (non-live) suite's scratch root `/var/tmp/slipfork-<prefix>-<pid>-<nanos>-<seq>`, with each
/// `subdirs` entry created under it. Reaped on drop, pass or fail: disk, never RAM `/tmp`.
pub fn host_scratch(prefix: &str, subdirs: &[&str]) -> RunRoot {
    let root = RunRoot::create_plain_at(PathBuf::from("/var/tmp"), &format!("slipfork-{prefix}"));
    for dir in subdirs {
        fs::create_dir_all(root.join(dir)).expect("create scratch directory");
    }
    root
}

/// The tmpfs runtime base: `XDG_RUNTIME_DIR`, else `/run/user/<uid>`. Fails closed unless it is tmpfs.
pub fn require_tmpfs_base() -> PathBuf {
    let uid = unsafe { libc::geteuid() };
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
    assert!(
        dir.is_dir() && fs_magic(&dir) == TMPFS_MAGIC,
        "fail closed: `{}` is not a tmpfs runtime directory.\nnext: export XDG_RUNTIME_DIR=/run/user/{uid} (a tmpfs)",
        dir.display()
    );
    dir
}

/// A private mode-0700 runtime directory `<base>/<private_name>` for one run. Every run gets its
/// own, so no other lab's `daemon.sock` answers it. `socket_tail` is the longest control-socket path
/// under it; when given, it must stay under the 108-byte AF_UNIX limit.
pub fn require_tmpfs_runtime_dir(private_name: &str, socket_tail: Option<&str>) -> PathBuf {
    let private = require_tmpfs_base().join(private_name);
    let _ = fs::remove_dir_all(&private);
    fs::create_dir_all(&private).expect("create the private runtime dir");
    if let Some(tail) = socket_tail {
        let longest_socket = private.join(tail);
        assert!(
            longest_socket.as_os_str().len() < 108,
            "fail closed: `{}` is {} bytes, over the 108-byte AF_UNIX limit.\nnext: export XDG_RUNTIME_DIR=/dev/shm/sf-live-runtime (a short tmpfs path)",
            longest_socket.display(),
            longest_socket.as_os_str().len()
        );
    }
    fs::set_permissions(
        &private,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .expect("chmod the private runtime dir");
    private
}

/// The fork journeys' host: `test_root` is created and proven Btrfs, `XDG_RUNTIME_DIR` is tmpfs,
/// and `crun`, `unshare` and `git` are on `PATH`. Returns the runtime directory.
pub fn require_btrfs_and_tmpfs(test_root: &Path) -> PathBuf {
    create_dir_or_fail(test_root);
    assert_eq!(
        fs_magic(test_root),
        BTRFS_SUPER_MAGIC,
        "fail closed: `{}` is not Btrfs.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test",
        test_root.display()
    );
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else {
        fail_closed("XDG_RUNTIME_DIR is unset.\nnext: export XDG_RUNTIME_DIR=/run/user/<uid>");
    };
    assert_eq!(
        fs_magic(&runtime),
        TMPFS_MAGIC,
        "fail closed: `{}` is not tmpfs.\nnext: export XDG_RUNTIME_DIR=/run/user/<uid>",
        runtime.display()
    );
    for tool in ["crun", "unshare", "git"] {
        let _ = require_tool(tool);
    }
    runtime
}

pub fn fs_magic(path: &Path) -> u64 {
    let Ok(file) = fs::File::open(path) else {
        return 0;
    };
    // SAFETY: `statfs` is plain-old-data and the descriptor stays live across the call.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: the kernel writes one `statfs` through the valid pointer.
    let ret = unsafe { libc::fstatfs(file.as_raw_fd(), &mut stat) };
    if ret == 0 { stat.f_type as u64 } else { 0 }
}

/// The mount that holds `path`: the longest `/proc/self/mountinfo` mount point containing it.
pub fn mount_containing(path: &Path) -> PathBuf {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").expect("read /proc/self/mountinfo");
    let mut best: Option<(PathBuf, usize)> = None;
    for line in mountinfo.lines() {
        let Some((head, _)) = line.split_once(" - ") else {
            continue;
        };
        let Some(raw) = head.split_ascii_whitespace().nth(4) else {
            continue;
        };
        let mount = unescape_mountinfo(raw);
        if canonical.starts_with(&mount) {
            let depth = mount.components().count();
            if best.as_ref().is_none_or(|(_, prev)| depth >= *prev) {
                best = Some((mount, depth));
            }
        }
    }
    best.map_or_else(|| PathBuf::from("/"), |(mount, _)| mount)
}

/// The Btrfs store root a lab's `test_root` maps to: `<mount>/.slipfork-store`.
pub fn mount_store_for(path: &Path) -> PathBuf {
    mount_containing(path).join(STORE_DIR)
}

/// Decodes the `\NNN` octal escapes `/proc/self/mountinfo` uses for spaces and other bytes.
pub fn unescape_mountinfo(raw: &str) -> PathBuf {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1..=i + 3]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            out.push(
                ((bytes[i + 1] - b'0') << 6) | ((bytes[i + 2] - b'0') << 3) | (bytes[i + 3] - b'0'),
            );
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    PathBuf::from(OsString::from_vec(out))
}

/// The store root the CLI resolves for `run`: `<mount>/.slipfork-store` on a writable non-`/`
/// mount, else `$XDG_DATA_HOME/slipfork/store`, the same `LogStore::root_for` rule the journeys use.
pub fn expected_store_root(run: &Path, data_home: &Path) -> PathBuf {
    let mount = mount_containing(run);
    let probe = mount.join(format!(".slipfork-write-probe-{}", std::process::id()));
    let writable = fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    LogStore::root_for(std::slice::from_ref(&mount), run, data_home, writable)
}

/// The absolute path of `name` on `PATH`, or a fail-closed panic naming the install remedy.
pub fn require_tool(name: &str) -> PathBuf {
    require_tool_with(
        name,
        &format!("`{name}` is not on PATH.\nnext: install {name} and re-run"),
    )
}

/// [`require_tool`] with the caller's own `missing` text, a `what\nnext: remedy` line, for a tool
/// whose remedy names more than the install.
pub fn require_tool_with(name: &str, missing: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|directory| !directory.as_os_str().is_empty())
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| fail_closed(missing))
}

/// Unprivileged user namespaces must work: the pods run under `unshare --user`.
pub fn require_userns(unshare: &Path) {
    let status = Command::new(unshare)
        .args(["--user", "--map-current-user", "--", "true"])
        .status()
        .expect("fail closed: could not execute unshare");
    assert!(
        status.success(),
        "fail closed: unprivileged user namespaces are unavailable.\nnext: `sudo sysctl -w kernel.unprivileged_userns_clone=1`"
    );
}

/// The registry the pulls and pushes reach must resolve and accept a TCP connection.
pub fn require_registry_egress() {
    let address = ("registry-1.docker.io", 443)
        .to_socket_addrs()
        .ok()
        .and_then(|mut addresses| addresses.next());
    let Some(address) = address else {
        fail_closed(
            "docker.io does not resolve.\nnext: connect the host to the network, then retry",
        )
    };
    assert!(
        TcpStream::connect_timeout(&address, Duration::from_secs(5)).is_ok(),
        "fail closed: no registry egress to registry-1.docker.io:443.\nnext: connect the host to the network, then retry"
    );
}

/// Polls `done` every 50 ms until it holds or `limit` passes, re-checking once at the deadline.
pub fn wait_until(done: impl FnMut() -> bool, limit: Duration) -> bool {
    wait_until_every(done, limit, Duration::from_millis(50))
}

/// Polls `done` every `interval` until it holds or `limit` passes, re-checking once at the deadline.
pub fn wait_until_every(
    mut done: impl FnMut() -> bool,
    limit: Duration,
    interval: Duration,
) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(interval);
    }
    done()
}

/// [`wait_until`] for a wait that must succeed: a timeout fails the test, naming `what`.
pub fn wait_until_or_panic(what: &str, budget: Duration, check: impl FnMut() -> bool) {
    assert!(
        wait_until(check, budget),
        "timed out after {}s waiting for {what}",
        budget.as_secs()
    );
}

/// The longest a freshly spawned daemon may take to bind its control socket. It mirrors production's
/// `STARTUP_CEILING` (`crates/slipfork/src/daemon/client/mod.rs`): a live daemon that is slow under
/// load (its state ledger opens with `synchronous=FULL` before the bind) is not dead, so this bounds
/// only a daemon that is alive but hung.
pub const DAEMON_STARTUP_CEILING: Duration = Duration::from_secs(70);

/// Waits for the freshly spawned `daemon` to accept a connection on `socket`, polling the real
/// socket every 25 ms. A daemon that exits first fails at once with its `log`; one still alive at
/// [`DAEMON_STARTUP_CEILING`] fails with the same `log`.
pub fn wait_for_daemon_socket(socket: &Path, log: &Path, daemon: &mut Child) {
    let bound = wait_until_every(
        || {
            if UnixStream::connect(socket).is_ok() {
                return true;
            }
            if let Some(status) = daemon.try_wait().expect("poll the daemon") {
                let detail = fs::read_to_string(log).unwrap_or_default();
                panic!("the daemon exited with {status} before binding: {detail}");
            }
            false
        },
        DAEMON_STARTUP_CEILING,
        Duration::from_millis(25),
    );
    if !bound {
        let detail = fs::read_to_string(log).unwrap_or_default();
        panic!(
            "the daemon never bound `{}` within {}s: {detail}",
            socket.display(),
            DAEMON_STARTUP_CEILING.as_secs()
        );
    }
}

/// Creates `name` at `project`'s HEAD, the branch `slipfork fork <name>` switches the copy to.
pub fn create_fork_branch(project: &Path, name: &str) {
    let status = Command::new(require_tool("git"))
        .arg("-C")
        .arg(project)
        .args(["branch", "-f", name])
        .status()
        .expect("create the fork branch");
    assert!(status.success(), "git branch {name} failed");
}

/// Commits the fixture so the checkout is a git repository: `fork` switches the copy onto a branch,
/// which needs a repository. Run it before any host install so the seed holds only the fixture.
pub fn init_git(project: &Path) {
    let git = require_tool("git");
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "test@slipfork.local"][..],
        &["config", "user.name", "Slipfork Test"][..],
        &["add", "-A"][..],
        &["commit", "-q", "-m", "seed"][..],
    ] {
        let status = Command::new(&git)
            .arg("-C")
            .arg(project)
            .args(args)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// `slipfork up` must exit 0 and print `Ready`; a failure shows both streams.
pub fn assert_ready(up: &Output) {
    assert_ready_when(up, "");
}

/// [`assert_ready`] for the boot `when` names, such as `on the fork`: a failure says which boot
/// broke. An empty `when` names no boot.
pub fn assert_ready_when(up: &Output, when: &str) {
    let boot = if when.is_empty() {
        String::new()
    } else {
        format!(" {when}")
    };
    assert!(
        up.status.success() && stdout(up).contains("Ready"),
        "`slipfork up` must reach Ready{boot}:\n{}{}",
        stdout(up),
        stderr(up)
    );
}
