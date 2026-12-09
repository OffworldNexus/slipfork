//! Live (real Btrfs, real `crun` pods, real registry pull) proof that a dev world's plain `uv run`
//! never writes the host checkout's `.venv`. The Forkfile has no `@uv` prequel: the world-owned
//! `envs/<world>/<image>` venv and the owner's `UV_*` pins come from the `dev` feature alone.
//!
//! Nothing is mocked. Every missing host capability fails closed with a remedy instead of skipping.

#![cfg(feature = "live")]

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::{Command, Output};

use lab_daemons::{LabDaemons, StopOnDrop};
use slipfork_world::{BtrfsEngine, StoreLayout, WorldEngine, WorldName};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

use live_lab::{
    expected_store_root, live_run_root, nanos, require_tmpfs_runtime_dir, require_tool, stderr,
    stdout,
};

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
///
/// Drop order: the `RunRoot` is the last field, so the guards above stop before its directory is reaped.
struct Run {
    project: PathBuf,
    runtime: PathBuf,
    data_home: PathBuf,
    store_root: PathBuf,
    daemons: StopOnDrop,
    root: live_lab::RunRoot,
}

impl Run {
    fn new() -> Self {
        let mut root = live_run_root("uvdev");
        let data_home = root.join("data");
        let store_root = expected_store_root(&root, &data_home);
        let project = root.join(WORLD);
        fs::create_dir_all(&project).expect("create project directory");
        let runtime =
            require_tmpfs_runtime_dir(&format!("uvdev-{}-{}", std::process::id(), nanos()), None);
        root.adopt(runtime.clone());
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
            .output_explained(SLIPFORK_HINT)
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.slipfork(&["down"]);
        if let Ok(world) = WorldName::parse(WORLD) {
            let _ = BtrfsEngine::new(StoreLayout::at(&self.store_root)).drop_world(&world);
        }
        self.daemons.0.stop();
    }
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
