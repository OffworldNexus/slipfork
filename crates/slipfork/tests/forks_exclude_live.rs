//! Live (real Btrfs, real daemon, real `crun` pod, real git) proof that `up` keeps `.slipfork/` and
//! `.forks/` out of `git status`, writes each exclude line once, and survives an exclude file it
//! cannot write.
//!
//! The project is a fresh git repository with a `valkey cache` Forkfile, booted through the real
//! `slipfork up` binary. Nothing is mocked. Every missing host capability fails closed with a remedy.
//! `SLIPFORK_TEST_ROOT` must be the Btrfs mount root, which `make live-test` enforces.

#![cfg(feature = "live")]

use std::fs::{self, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use lab_daemons::{LabDaemons, StopOnDrop};
use slipfork_world::{BtrfsEngine, StoreLayout, WorldEngine, WorldName, is_btrfs_path};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

const MOUNT_REMEDY: &str = "mount -o user_subvol_rm_allowed,noatime <device> <mount>";
const FORKFILE: &str = "# forkfile: 0.1\n\nvalkey cache\n";
const EXCLUDE: &str = ".git/info/exclude";
const TMPFS_MAGIC: u64 = 0x0102_1994;

/// One scratch project on Btrfs plus its daemons: `Drop` tears the world down and removes the run.
struct Run {
    scratch: PathBuf,
    root: PathBuf,
    project: PathBuf,
    runtime: PathBuf,
    data_home: PathBuf,
    world: WorldName,
    daemons: StopOnDrop,
}

impl Run {
    fn new(world: &str) -> Self {
        let scratch = scratch_root();
        fs::create_dir_all(&scratch).expect("create Btrfs scratch root");
        assert!(
            matches!(is_btrfs_path(&scratch), Ok(true)),
            "fail closed: `{}` is not on Btrfs.\nnext: run on a Btrfs host or export SLIPFORK_TEST_ROOT=<btrfs dir>; {MOUNT_REMEDY}",
            scratch.display()
        );
        let root = scratch.join(format!("forks-exclude-{}-{}", std::process::id(), nanos()));
        let project = root.join(world);
        fs::create_dir_all(&project).expect("create project directory");
        let runtime = require_tmpfs_runtime_dir();
        let daemons = StopOnDrop(LabDaemons::new(&runtime, &root.join("state")));
        Self {
            scratch,
            data_home: root.join("data"),
            root,
            project,
            runtime,
            world: WorldName::parse(world).expect("a valid world name"),
            daemons,
        }
    }

    /// Seals the checkout as a git repository with the Forkfile committed, as `fork` requires.
    fn init_repo(&self) {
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

    /// `git status --porcelain` of the project, as git prints it.
    fn git_status(&self) -> String {
        let output = Command::new(require_tool("git"))
            .arg("-C")
            .arg(&self.project)
            .args(["status", "--porcelain"])
            .output()
            .expect("run git status");
        assert!(
            output.status.success(),
            "git status failed: {}",
            stderr(&output)
        );
        stdout(&output)
    }

    /// Whether git ignores the project-relative path, as `git check-ignore` reports it.
    fn is_ignored(&self, relative: &str) -> bool {
        Command::new(require_tool("git"))
            .arg("-C")
            .arg(&self.project)
            .args(["check-ignore", "-q", relative])
            .status()
            .expect("run git check-ignore")
            .success()
    }

    /// The patterns in the project's exclude file, with git's default comment header skipped.
    fn exclude_entries(&self) -> Vec<String> {
        fs::read_to_string(self.project.join(EXCLUDE))
            .expect("the exclude file")
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
            .map(str::to_owned)
            .collect()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.slipfork(&self.project, &["down"]);
        let engine = BtrfsEngine::new(StoreLayout::at(self.scratch.join(".slipfork-store")));
        let _ = engine.drop_world(&self.world);
        self.daemons.0.stop();
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.runtime);
    }
}

/// Puts a file's mode back when the test ends, so the run can be removed like any other.
struct Restore {
    path: PathBuf,
    mode: u32,
}

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.mode));
    }
}

/// A fresh repository booted by `up` hides `.slipfork/` and `.forks/` from `git status`, and each
/// exclude line appears once however often `up` runs, including a boot after `down`.
#[test]
fn up_hides_its_dirs_from_git_status_and_writes_each_line_once() {
    let run = Run::new("excl-fresh");
    run.init_repo();

    let first = run.slipfork(&run.project, &["up"]);
    assert!(
        first.status.success(),
        "`slipfork up` must boot the fresh repo:\n{}{}",
        stdout(&first),
        stderr(&first)
    );
    // Plant a real file under each dir. `up` need not leave the dir behind, and git never lists an
    // empty dir, so a status check on its own would pass vacuously. The probe file is what git must
    // either report or ignore.
    let planted: Vec<(PathBuf, bool)> = [".slipfork", ".forks"]
        .into_iter()
        .map(|name| {
            let dir = run.project.join(name);
            let existed = dir.exists();
            fs::create_dir_all(&dir).expect("create the probe dir");
            fs::write(dir.join("probe"), "probe").expect("write the probe file");
            (dir, existed)
        })
        .collect();
    let status = run.git_status();
    assert!(
        status
            .lines()
            .all(|line| !line.contains(".slipfork") && !line.contains(".forks")),
        "git status must not list the state or fork dirs:\n{status}"
    );
    assert!(
        run.is_ignored(".slipfork/probe") && run.is_ignored(".forks/probe"),
        "git check-ignore must match the probe files under the state and fork dirs:\n{status}"
    );
    // The probes must not outlive the assertions: a `.forks/probe` file is not a fork.
    for (dir, existed) in planted {
        fs::remove_file(dir.join("probe")).expect("remove the probe file");
        if !existed {
            let _ = fs::remove_dir(&dir);
        }
    }
    assert_eq!(run.exclude_entries(), ["/.slipfork/", "/.forks/"]);

    let again = run.slipfork(&run.project, &["up"]);
    assert!(
        again.status.success(),
        "a second `up` succeeds:\n{}",
        stderr(&again)
    );
    assert_eq!(
        run.exclude_entries(),
        ["/.slipfork/", "/.forks/"],
        "a second up adds nothing"
    );

    let down = run.slipfork(&run.project, &["down"]);
    assert!(down.status.success(), "`slipfork down`:\n{}", stderr(&down));
    let rebooted = run.slipfork(&run.project, &["up"]);
    assert!(
        rebooted.status.success(),
        "a boot after down succeeds:\n{}",
        stderr(&rebooted)
    );
    assert_eq!(
        run.exclude_entries(),
        ["/.slipfork/", "/.forks/"],
        "a boot after down adds nothing"
    );

    let down = run.slipfork(&run.project, &["down"]);
    assert!(down.status.success(), "`slipfork down`:\n{}", stderr(&down));
    run.daemons.0.assert_none_left();
}

/// An exclude file the user made read-only does not fail `up`: the boot succeeds and its note names
/// the file and the one remedy.
#[test]
fn an_unwritable_exclude_file_never_fails_the_boot() {
    let run = Run::new("excl-readonly");
    run.init_repo();
    let exclude = run.project.join(EXCLUDE);
    let mode = fs::metadata(&exclude)
        .expect("the default exclude file")
        .permissions()
        .mode();
    fs::set_permissions(&exclude, fs::Permissions::from_mode(0o444))
        .expect("make the exclude file read-only");
    let _restore = Restore {
        path: exclude.clone(),
        mode: mode & 0o777,
    };
    assert!(
        OpenOptions::new().append(true).open(&exclude).is_err(),
        "fail closed: the exclude file is still writable, so this lab must not run as root"
    );

    let up = run.slipfork(&run.project, &["up"]);
    let output = format!("{}{}", stdout(&up), stderr(&up));
    assert!(
        up.status.success(),
        "a refused exclude file must never fail the boot:\n{output}"
    );
    assert!(
        output.contains(&exclude.display().to_string()),
        "the boot note names the exclude file:\n{output}"
    );
    assert!(
        output.contains("next: make `")
            && output.contains("writable, then run `slipfork down && slipfork up`"),
        "the boot note ends with one remedy line:\n{output}"
    );
    assert!(
        !output.contains("\u{1b}["),
        "the boot note is plain when the boot is not a terminal:\n{output:?}"
    );

    let down = run.slipfork(&run.project, &["down"]);
    assert!(down.status.success(), "`slipfork down`:\n{}", stderr(&down));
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
    // SAFETY: `geteuid` has no preconditions and only reads the process credentials.
    let uid = unsafe { libc::geteuid() };
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
    assert!(
        dir.is_dir() && fs_magic(&dir) == TMPFS_MAGIC,
        "fail closed: `{}` is not a tmpfs runtime directory.\nnext: export XDG_RUNTIME_DIR=/run/user/{uid} (a tmpfs)",
        dir.display()
    );
    let private = dir.join(format!("forks-exclude-{}-{}", std::process::id(), nanos()));
    fs::create_dir_all(&private).expect("create the private runtime dir");
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700))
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
