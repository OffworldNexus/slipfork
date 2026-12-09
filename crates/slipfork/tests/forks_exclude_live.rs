//! Live (real Btrfs, real daemon, real `crun` pod, real git) proof that `up` keeps `.slipfork/` and
//! `.forks/` out of `git status`, writes each exclude line once, and survives an exclude file it
//! cannot write.
//!
//! The project is a fresh git repository with a `valkey cache` Forkfile, booted through the real
//! `slipfork up` binary. Nothing is mocked. Every missing host capability fails closed with a remedy.
//! `SLIPFORK_TEST_ROOT` must be the Btrfs mount root, which `make live-test` enforces.

#![cfg(feature = "live")]

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::fs::{self, OpenOptions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use lab_daemons::{LabDaemons, StopOnDrop};
use live_lab::{init_git, live_run_root, require_tmpfs_runtime_dir, require_tool, stderr, stdout};
use slipfork_world::{BtrfsEngine, StoreLayout, WorldEngine, WorldName};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;
#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

const FORKFILE: &str = "# forkfile: 0.1\n\nvalkey cache\n";
const EXCLUDE: &str = ".git/info/exclude";

/// One scratch project on Btrfs plus its daemons: `Drop` tears the world down and removes the run.
///
/// Drop order: the `RunRoot` is the last field, so the guards above stop before its directory is reaped.
struct Run {
    scratch: PathBuf,
    project: PathBuf,
    runtime: PathBuf,
    data_home: PathBuf,
    world: WorldName,
    daemons: StopOnDrop,
    root: live_lab::RunRoot,
}

impl Run {
    fn new(world: &str) -> Self {
        let mut root = live_run_root("forks-exclude");
        let scratch = root
            .parent()
            .expect("the run root sits under the scratch root")
            .to_path_buf();
        let project = root.join(world);
        fs::create_dir_all(&project).expect("create project directory");
        let runtime = require_tmpfs_runtime_dir(&format!("forks-exclude-{world}"), None);
        root.adopt(runtime.clone());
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
        init_git(&self.project);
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
            .output_explained(SLIPFORK_HINT)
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
