//! Live (real Btrfs, real `crun` pods, real registry pull) proof that a dev world's plain `uv run`
//! never writes the host checkout's `.venv`. The Forkfile has no `@uv` prequel: the world-owned
//! `envs/<world>/<image>` venv and the owner's `UV_*` pins come from the `dev` feature alone.
//!
//! Nothing is mocked. Every missing host capability fails closed with a remedy instead of skipping.

#![cfg(feature = "live")]

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use lab_daemons::{LabDaemons, StopOnDrop};
use slipfork_world::{BtrfsEngine, LogStore, StoreLayout, WorldEngine, WorldName, is_btrfs_path};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

const MOUNT_REMEDY: &str = "mount -o user_subvol_rm_allowed,noatime <device> <mount>";
const WORLD: &str = "uvdev";
const IMAGE: &str = "app";

const DOCKERFILE: &str = "\
FROM python:3.14-slim AS dev
RUN pip install uv
WORKDIR /project
";

// A real `uv` project, so a verbatim `uv run` in `/project` would sync `/project/.venv` without
// the world-owned venv pin.
const PYPROJECT: &str = "[project]\nname = \"uvdev\"\nversion = \"0.1.0\"\nrequires-python = \">=3.12\"\ndependencies = []\n";
const UV_LOCK: &str = "version = 1\nrevision = 5\nrequires-python = \">=3.12\"\n\n[[package]]\nname = \"uvdev\"\nversion = \"0.1.0\"\nsource = { virtual = \".\" }\n";

const FORKFILE: &str = r#"# forkfile: 0.1
image app . {
  dockerfile Dockerfile
  service web {
    port 8000
    route /
    run: uv run python -m http.server $port --bind 127.0.0.1
  }
}
"#;

/// The scratch root plus its projects: `Drop` always tears the world down and removes the run.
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
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let root = scratch.join(format!("uvdev-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).expect("create run root");
        let data_home = root.join("data");
        let store_root = expected_store_root(&root, &data_home);
        let project = root.join(WORLD);
        fs::create_dir_all(&project).expect("create project directory");
        let runtime = require_tmpfs_runtime_dir();
        let daemons = StopOnDrop(LabDaemons::new(&runtime, &root.join("state")));
        Self {
            runtime,
            root,
            project,
            data_home,
            store_root,
            daemons,
        }
    }

    fn write_project(&self) {
        fs::write(self.project.join("Dockerfile"), DOCKERFILE).expect("write Dockerfile");
        fs::write(self.project.join("Forkfile"), FORKFILE).expect("write Forkfile");
        fs::write(self.project.join("pyproject.toml"), PYPROJECT).expect("write pyproject.toml");
        fs::write(self.project.join("uv.lock"), UV_LOCK).expect("write uv.lock");
    }

    fn slipfork(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_slipfork"))
            .args(args)
            .current_dir(&self.project)
            .env("NO_COLOR", "1")
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_DATA_HOME", &self.data_home)
            .output()
            .expect("the slipfork binary must be runnable")
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.slipfork(&["down"]);
        if let Ok(world) = WorldName::parse(WORLD) {
            let _ = BtrfsEngine::new(StoreLayout::at(&self.store_root)).drop_world(&world);
        }
        self.daemons.0.stop();
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.runtime);
    }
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
    // A private runtime per run: a shared base would let one lab's `daemon.sock` answer another.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch")
        .as_nanos();
    let private = dir.join(format!("uvdev-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&private).expect("create the private runtime dir");
    fs::set_permissions(
        &private,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .expect("chmod the private runtime dir");
    private
}

const TMPFS_MAGIC: u64 = 0x0102_1994;

fn fs_magic(path: &Path) -> u64 {
    let Ok(file) = fs::File::open(path) else {
        return 0;
    };
    // SAFETY: `statfs` is plain-old-data and the descriptor stays live across the call.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: the kernel writes one `statfs` through the valid pointer.
    let ret = unsafe { libc::fstatfs(std::os::fd::AsRawFd::as_raw_fd(&file), &mut stat) };
    if ret == 0 { stat.f_type as u64 } else { 0 }
}

/// The store root the CLI resolves for `run`: `<mount>/.slipfork-store` on a writable non-`/`
/// mount, else `$XDG_DATA_HOME/slipfork/store`, the same `LogStore::root_for` rule the journeys use.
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

fn require_tool(name: &str) -> PathBuf {
    for directory in std::env::var_os("PATH")
        .unwrap_or_default()
        .to_string_lossy()
        .split(':')
        .filter(|directory| !directory.is_empty())
    {
        let candidate = Path::new(directory).join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("fail closed: `{name}` is not on PATH.\nnext: install {name} and re-run")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// `up` must leave the checkout's own `.venv` exactly as it found it: same directory inode, same
/// interpreter symlink target, and the sentinel file still inside it. A `uv run` that resolved
/// `UV_PROJECT_ENVIRONMENT` to `/project/.venv` would re-create that venv and fail one of these.
#[test]
fn dev_world_uv_run_without_prequel_leaves_the_checkout_venv_alone() {
    let run = Run::new();
    let uv = require_tool("uv");
    run.write_project();

    // A real host venv in the checkout, with a sentinel that any re-creation would delete.
    let create = Command::new(&uv)
        .args(["venv", ".venv"])
        .current_dir(&run.project)
        .output()
        .expect("run host uv venv");
    assert!(
        create.status.success(),
        "fail closed: host `uv venv .venv` failed.\n{}{}\nnext: install a host Python for uv and re-run",
        stdout(&create),
        stderr(&create)
    );
    let venv = run.project.join(".venv");
    fs::write(venv.join("slipfork-sentinel"), b"host\n").expect("write sentinel");
    let inode_before = fs::metadata(&venv).expect("stat .venv").ino();
    let link_before = fs::read_link(venv.join("bin/python")).expect("host bin/python symlink");

    let up = run.slipfork(&["up"]);
    assert!(
        up.status.success(),
        "`slipfork up` must boot the dev world:\n{}{}",
        stdout(&up),
        stderr(&up)
    );

    // The host checkout's venv is untouched by the pod's `uv run`.
    assert_eq!(
        fs::metadata(&venv).expect("stat .venv after up").ino(),
        inode_before,
        ".venv was re-created by a pod's uv run"
    );
    assert_eq!(
        fs::read_link(venv.join("bin/python")).expect("bin/python after up"),
        link_before,
        ".venv/bin/python was re-pointed by a pod's uv run"
    );
    assert!(
        venv.join("slipfork-sentinel").is_file(),
        "a pod's uv run removed files from the checkout .venv"
    );

    // The pod used the world-owned env instead: `envs/<world>/<image>` holds a real interpreter.
    let env = StoreLayout::at(&run.store_root)
        .world_env(&WorldName::parse(WORLD).expect("world name"), IMAGE);
    assert!(
        fs::symlink_metadata(env.join("bin/python")).is_ok(),
        "the world-owned venv `{}` has no bin/python: the pod did not use it.\n{}{}",
        env.display(),
        stdout(&up),
        stderr(&up)
    );
    run.daemons.0.assert_none_left();
}
