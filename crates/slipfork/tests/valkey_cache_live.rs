//! Live (real Btrfs, real `crun` pod, real `valkey/valkey` image pull) proof of the cache resource.
//!
//! A project whose Forkfile declares `valkey cache` boots one `valkey-server` pod. `exec` runs
//! `valkey-cli ping` inside that pod and gets `PONG`; a key written in the parent survives
//! `slipfork fork` and reads back from the forked world's own cache, because the AOF lives inside
//! the world subvolume that the fork snapshots.
//!
//! Nothing is mocked. Every missing host capability fails closed with a remedy instead of skipping.

#![cfg(feature = "live")]

use std::fs;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use lab_daemons::{LabDaemons, StopOnDrop};
use slipfork_world::{BtrfsEngine, LogStore, StoreLayout, WorldEngine, WorldName, is_btrfs_path};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

const MOUNT_REMEDY: &str = "mount -o user_subvol_rm_allowed,noatime <device> <mount>";
const WORLD: &str = "valkeylive";
const FORK: &str = "feat";
/// The Forkfile id of the cache: `exec <id>` targets its running pod.
const CACHE: &str = "cache";
const FORKFILE: &str = "# forkfile: 0.1\n\nvalkey cache\n";
const TMPFS_MAGIC: u64 = 0x0102_1994;

/// The scratch project plus its daemons: `Drop` always tears the worlds down and removes the run.
struct Run {
    root: PathBuf,
    project: PathBuf,
    runtime: PathBuf,
    data_home: PathBuf,
    store_root: PathBuf,
    daemons: StopOnDrop,
}

impl Run {
    fn new() -> Self {
        let scratch = scratch_root();
        fs::create_dir_all(&scratch).expect("create Btrfs scratch root");
        assert!(
            matches!(is_btrfs_path(&scratch), Ok(true)),
            "fail closed: `{}` is not on Btrfs.\nnext: run on a Btrfs host or export SLIPFORK_TEST_ROOT=<btrfs dir>; {MOUNT_REMEDY}",
            scratch.display()
        );
        let root = scratch.join(format!("valkey-{}-{}", std::process::id(), nanos()));
        let data_home = root.join("data");
        let store_root = expected_store_root(&root, &data_home);
        let project = root.join(WORLD);
        fs::create_dir_all(&project).expect("create project directory");
        let runtime = require_tmpfs_runtime_dir();
        let daemons = StopOnDrop(LabDaemons::new(&runtime, &root.join("state")));
        Self {
            root,
            project,
            runtime,
            data_home,
            store_root,
            daemons,
        }
    }

    /// Writes the Forkfile and seals the checkout as a git repository, as `fork` requires.
    fn write_project(&self) {
        fs::write(self.project.join("Forkfile"), FORKFILE).expect("write Forkfile");
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "test@slipfork.local"][..],
            &["config", "user.name", "Slipfork Test"][..],
            &["add", "-A"][..],
            &["commit", "-q", "-m", "seed"][..],
        ] {
            let status = Command::new(require_tool("git"))
                .arg("-C")
                .arg(&self.project)
                .args(args)
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?} failed");
        }
    }

    fn fork_project(&self) -> PathBuf {
        self.project.join(".forks").join(FORK)
    }

    fn slipfork(&self, directory: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_slipfork"))
            .args(args)
            .current_dir(directory)
            .env("NO_COLOR", "1")
            .env("TERM", "dumb")
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_DATA_HOME", &self.data_home)
            .output()
            .expect("the slipfork binary must be runnable")
    }

    /// Runs one command in the cache pod through the real `slipfork exec` path and returns stdout.
    fn valkey(&self, directory: &Path, argv: &[&str]) -> String {
        let mut args = vec!["exec", CACHE, "--"];
        args.extend_from_slice(argv);
        let output = self.slipfork(directory, &args);
        assert!(
            output.status.success(),
            "exec {CACHE} {argv:?} failed:\n{}{}",
            stdout(&output),
            stderr(&output)
        );
        stdout(&output).trim().to_owned()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.slipfork(&self.fork_project(), &["down"]);
        let _ = self.slipfork(&self.project, &["down"]);
        let engine = BtrfsEngine::new(StoreLayout::at(&self.store_root));
        for name in [WORLD.to_owned(), format!("{FORK}--{WORLD}")] {
            if let Ok(world) = WorldName::parse(&name) {
                let _ = engine.drop_world(&world);
            }
        }
        self.daemons.0.stop();
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.runtime);
    }
}

/// The live cache answers `PONG`, a parent key survives `fork`, and the fork's own cache reads it.
#[test]
fn valkey_cache_answers_and_a_key_survives_fork() {
    let run = Run::new();
    run.write_project();

    let up = run.slipfork(&run.project, &["up"]);
    assert!(
        up.status.success(),
        "`slipfork up` must boot the valkey cache:\n{}{}",
        stdout(&up),
        stderr(&up)
    );
    assert_eq!(run.valkey(&run.project, &["valkey-cli", "ping"]), "PONG");
    assert_eq!(
        run.valkey(&run.project, &["valkey-cli", "set", "k", "survived"]),
        "OK"
    );

    let fork = run.slipfork(&run.project, &["fork", FORK, "--json"]);
    assert!(
        fork.status.success(),
        "`slipfork fork {FORK}` must clone the world:\n{}{}",
        stdout(&fork),
        stderr(&fork)
    );
    assert_eq!(
        run.valkey(&run.fork_project(), &["valkey-cli", "get", "k"]),
        "survived",
        "the fork's valkey must read the parent's key from the forked AOF"
    );

    let down = run.slipfork(&run.fork_project(), &["down"]);
    assert!(
        down.status.success(),
        "`slipfork down` in the fork failed:\n{}{}",
        stdout(&down),
        stderr(&down)
    );
    run.daemons.0.assert_none_left();
}

fn nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch")
        .as_nanos()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn scratch_root() -> PathBuf {
    let Some(root) = std::env::var_os("SLIPFORK_TEST_ROOT").filter(|root| !root.is_empty()) else {
        panic!(
            "fail closed: SLIPFORK_TEST_ROOT is unset or empty.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test"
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

fn require_tool(name: &str) -> PathBuf {
    std::env::var_os("PATH")
        .unwrap_or_default()
        .to_string_lossy()
        .split(':')
        .filter(|directory| !directory.is_empty())
        .map(|directory| Path::new(directory).join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| {
            panic!("fail closed: `{name}` is not on PATH.\nnext: install {name} and re-run")
        })
}

/// A private `0700` runtime directory on tmpfs: a shared base would let one lab's socket answer another.
fn require_tmpfs_runtime_dir() -> PathBuf {
    let uid = unsafe { libc::geteuid() };
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
    assert!(
        dir.is_dir() && fs_magic(&dir) == TMPFS_MAGIC,
        "fail closed: `{}` is not a tmpfs runtime directory.\nnext: export XDG_RUNTIME_DIR=/run/user/{uid} (a tmpfs)",
        dir.display()
    );
    let private = dir.join(format!("valkey-{}-{}", std::process::id(), nanos()));
    fs::create_dir_all(&private).expect("create the private runtime dir");
    fs::set_permissions(
        &private,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .expect("chmod the private runtime dir");
    private
}

fn fs_magic(path: &Path) -> u64 {
    let Ok(file) = fs::File::open(path) else {
        return 0;
    };
    // SAFETY: `statfs` is plain-old-data and the descriptor stays live across the call.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: the kernel writes one `statfs` through the valid pointer.
    let ret = unsafe { libc::fstatfs(file.as_raw_fd(), &mut stat) };
    if ret == 0 { stat.f_type as u64 } else { 0 }
}

/// The store root the CLI resolves for `up`: `<mount>/.slipfork-store` on a writable non-`/` mount,
/// else `$XDG_DATA_HOME/slipfork/store`, the same `LogStore::root_for` rule the journeys use.
fn expected_store_root(run: &Path, data_home: &Path) -> PathBuf {
    let mount = fs::canonicalize(run).unwrap_or_else(|_| run.to_path_buf());
    let mount = longest_mount_containing(&mount);
    let probe = mount.join(format!(".slipfork-write-probe-{}", std::process::id()));
    let writable = fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    LogStore::root_for(std::slice::from_ref(&mount), run, data_home, writable)
}

fn longest_mount_containing(path: &Path) -> PathBuf {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").expect("read /proc/self/mountinfo");
    mountinfo
        .lines()
        .filter_map(|line| line.split_once(" - ").map(|(head, _)| head))
        .filter_map(|head| head.split_ascii_whitespace().nth(4))
        .map(|raw| PathBuf::from(raw.replace("\\040", " ")))
        .filter(|mount| path.starts_with(mount))
        .max_by_key(|mount| mount.components().count())
        .unwrap_or_else(|| PathBuf::from("/"))
}
