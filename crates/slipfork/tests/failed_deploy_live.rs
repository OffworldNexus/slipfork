//! Live (real Btrfs, real `crun` pods, real registry pull) proof of `failed-deploy`: a failed boot runs
//! its hook once, `up` still reports the original pre-deploy failure, and a failing hook adds one line
//! naming the hook and its run without replacing that failure.
//!
//! One journey, in this order: (a) a `pre-deploy` that exits 1 fails the boot, and the passing hook
//! appends one line to its marker; (c) the same failing `pre-deploy` with a failing hook keeps the
//! original exit code, adds its one line with a `next:` remedy, and its unnumbered row carries no
//! `[i/n]`; (b) a seeded checkout boots clean with the hook silent. The order matters: a successful
//! boot records the `pre-deploy` stamp, and a later failing boot would then report that `pre-deploy`
//! as up to date and never fail.
//!
//! Nothing is mocked. Every missing host capability fails closed with a remedy instead of skipping.

#![cfg(feature = "live")]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

use lab_daemons::LabDaemons;
use live_lab::{
    assert_ready, expected_store_root, init_git, live_run_root, nanos, require_registry_egress,
    require_tmpfs_runtime_dir, require_tool, require_userns, stderr, stdout,
};
use slipfork_world::{BtrfsEngine, StoreLayout, WorldEngine, WorldName};

const WORLD: &str = "faildeploy";
const DOCKERFILE: &str = "FROM python:3.13-slim\nWORKDIR /project\n";
/// The hook's marker, appended one line per run, inside the checkout's bookkeeping directory.
const MARKER: &str = ".slipfork/failed-marker";
/// Present: the `pre-deploy` passes. Absent: it exits 1.
const SEEDED: &str = ".slipfork/seeded";
/// Present: the `failed-deploy` exits 3, after it appends its marker line.
const HOOK_FAILS: &str = ".slipfork/hook-fails";

const FORKFILE: &str = r#"# forkfile: 0.1
image app . {
  dockerfile Dockerfile
  pre-deploy {
    sh -c "test -f /project/.slipfork/seeded || exit 1"
  }
  failed-deploy {
    sh -c "echo ran >> /project/.slipfork/failed-marker; if test -f /project/.slipfork/hook-fails; then exit 3; fi"
  }
  service web {
    port 8000
    run: python3 -m http.server $port --bind 127.0.0.1
  }
}
"#;

/// The scratch root plus its project. `teardown` runs from both the journey and `Drop`.
///
/// Drop order: the `RunRoot` is the last field, so the daemons stop before its directory is reaped.
struct Run {
    project: PathBuf,
    runtime: PathBuf,
    data_home: PathBuf,
    store_root: PathBuf,
    daemons: LabDaemons,
    root: live_lab::RunRoot,
}

impl Run {
    fn new() -> Self {
        let mut root = live_run_root("faildeploy");
        let data_home = root.join("data");
        let store_root = expected_store_root(&root, &data_home);
        let project = root.join(WORLD);
        fs::create_dir_all(&project).expect("create project directory");
        let runtime =
            require_tmpfs_runtime_dir(&format!("fd-{}-{}", std::process::id(), nanos()), None);
        root.adopt(runtime.clone());
        let daemons = LabDaemons::new(&runtime, &root.join("state"));
        Self {
            project,
            runtime,
            data_home,
            store_root,
            daemons,
            root,
        }
    }

    /// Writes the project and commits it, so the checkout is a git repository like every live fixture.
    fn write_project(&self) {
        fs::write(self.project.join("Forkfile"), FORKFILE).expect("write Forkfile");
        fs::write(self.project.join("Dockerfile"), DOCKERFILE).expect("write Dockerfile");
        fs::create_dir_all(self.project.join(".slipfork")).expect("create .slipfork");
        init_git(&self.project);
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_slipfork"));
        command
            .args(args)
            .current_dir(&self.project)
            .env("NO_COLOR", "1")
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_DATA_HOME", &self.data_home);
        command
    }

    fn slipfork(&self, args: &[&str]) -> Output {
        self.command(args)
            .output()
            .expect("the slipfork binary must be runnable")
    }

    /// Sets or clears one switch file the hooks read from the checkout.
    fn set_switch(&self, name: &str, on: bool) {
        let path = self.project.join(name);
        if on {
            fs::write(&path, b"").expect("set the switch");
        } else {
            let _ = fs::remove_file(&path);
        }
    }

    fn clear_marker(&self) {
        let _ = fs::remove_file(self.project.join(MARKER));
    }

    fn marker_exists(&self) -> bool {
        self.project.join(MARKER).exists()
    }

    /// How many runs of the hook the marker records: one line per run.
    fn marker_lines(&self) -> usize {
        fs::read_to_string(self.project.join(MARKER)).map_or(0, |text| text.lines().count())
    }

    /// Stops the world through the CLI, drops its store entry, then stops the daemons. Every step is
    /// isolated: `Drop` calls this again after the journey's own teardown.
    fn teardown(&self) {
        if self.runtime.join("daemon.sock").exists() {
            let _ = self.command(&["down"]).output();
        }
        if let Ok(world) = WorldName::parse(WORLD) {
            let _ = BtrfsEngine::new(StoreLayout::at(&self.store_root)).drop_world(&world);
        }
        self.daemons.stop();
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.teardown();
    }
}

/// One output's stdout and stderr, as the user reads them.
fn text(output: &Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

#[test]
fn a_failed_deploy_hook_runs_once_and_the_original_failure_still_decides_up() {
    require_tool("crun");
    let unshare = require_tool("unshare");
    require_userns(&unshare);
    require_registry_egress();

    let run = Run::new();
    run.write_project();

    // (a) The pre-deploy exits 1, so the boot fails. `up` names that failure and nothing about the
    // hook, and the hook ran exactly once and appended one marker line.
    run.set_switch(SEEDED, false);
    run.set_switch(HOOK_FAILS, false);
    run.clear_marker();
    let failed = run.slipfork(&["up"]);
    let first = text(&failed);
    eprintln!("--- (a) `up` output, failing pre-deploy, passing failed-deploy ---\n{first}");
    assert!(
        !failed.status.success(),
        "a failing pre-deploy must fail `up`:\n{first}"
    );
    assert!(
        first.contains("exited with 1"),
        "`up` must report the pre-deploy's exit 1:\n{first}"
    );
    assert!(
        !first.contains("failed-deploy hook"),
        "a passing failed-deploy hook must add no line:\n{first}"
    );
    assert_eq!(
        run.marker_lines(),
        1,
        "the failed-deploy hook must run exactly once after the failed boot:\n{first}"
    );
    let original_code = failed.status.code();

    // (c) The same failing pre-deploy, now with a failing hook: the original exit code and error
    // stay, one extra line names the hook and its run, and the hook's row carries no `[i/n]`. The
    // pre-deploy never passed in this journey, so no stamp says it is up to date.
    run.set_switch(SEEDED, false);
    run.set_switch(HOOK_FAILS, true);
    run.clear_marker();
    let both = run.slipfork(&["up"]);
    let combined = text(&both);
    eprintln!("--- (c) `up` output, failing pre-deploy, failing failed-deploy ---\n{combined}");
    assert_eq!(
        both.status.code(),
        original_code,
        "a failing failed-deploy hook must keep the original exit code:\n{combined}"
    );
    assert!(
        combined.contains("exited with 1"),
        "the original pre-deploy failure must still be reported:\n{combined}"
    );
    assert!(
        combined.contains("failed-deploy hook app failed (exit 3)"),
        "the failing hook must add its one line:\n{combined}"
    );
    assert!(
        combined.contains("next: slipfork logs -r"),
        "the hook line must name its run:\n{combined}"
    );
    assert_eq!(
        run.marker_lines(),
        1,
        "the failing hook runs exactly once and appends one marker line:\n{combined}"
    );
    let hook_rows: Vec<&str> = combined
        .lines()
        .filter(|line| line.contains("app:failed-deploy"))
        .collect();
    assert!(
        !hook_rows.is_empty(),
        "the hook must print its own `app:failed-deploy` row:\n{combined}"
    );
    assert!(
        hook_rows.iter().all(|line| !line.contains('[')),
        "the failed-deploy row is unnumbered, so it carries no `[i/n]`:\n{combined}"
    );
    assert!(
        !combined.contains("[4/4]"),
        "a failed-deploy hook must never take a plan counter:\n{combined}"
    );
    assert!(
        !combined.contains('\x1b'),
        "a `NO_COLOR` pipe must carry no terminal escapes:\n{combined}"
    );

    // (b) The seeded checkout boots clean, and the hook stays silent.
    run.set_switch(SEEDED, true);
    run.set_switch(HOOK_FAILS, false);
    run.clear_marker();
    let booted = run.slipfork(&["up"]);
    assert_ready(&booted);
    assert!(
        !run.marker_exists(),
        "the failed-deploy hook must never run on a successful boot"
    );
    let down = run.slipfork(&["down"]);
    assert!(
        down.status.success(),
        "`down` must stop the booted world:\n{}",
        text(&down)
    );

    run.teardown();
    run.daemons.assert_none_left();
}
