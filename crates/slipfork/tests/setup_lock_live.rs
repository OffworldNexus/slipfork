//! Live (real Btrfs, real `crun` pods, real pnpm, real registry) proof that a setup step's own
//! lockfile write does not fail the boot it runs in, and that a real edit during a boot still does.
//!
//! The project starts with no `pnpm-lock.yaml`: the world's `pnpm install` creates it inside the
//! checkout. The first `up` must reach `✓ Ready`; a second `up` and a `fork` must re-run no setup
//! step; and a `package.json` edit made while the service's `before-start` hook runs must refuse
//! with `checkout-drift`, after which a retry boots. A host-`COPY`'d file edited during a boot refuses
//! the same way.
//!
//! Nothing is mocked. Every missing host capability fails closed with a remedy instead of skipping.

#![cfg(feature = "live")]

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use lab_daemons::{LabDaemons, StopOnDrop};
use slipfork_world::{BtrfsEngine, LEASE_FILE, StoreLayout, WorldEngine, WorldName};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

use live_lab::{
    assert_ready_when, create_fork_branch, expected_store_root, init_git, live_run_root,
    require_tmpfs_runtime_dir, stderr, stdout,
};

const WORLD: &str = "setuplock";
/// The fork the journey takes: its checkout is `<project>/.forks/<FORK>`.
const FORK: &str = "feat";
const FRONT: &str = "front";
/// The lockfile the world's own `pnpm install` writes into the checkout.
const LOCKFILE: &str = "front/pnpm-lock.yaml";
/// The marker the `before-start` hook creates inside the checkout's bookkeeping directory.
const HOOK_MARKER: &str = ".slipfork/hook-started";
const DRIFT: &str = "the checkout changed while the world was booting";

// The `front` block's Dockerfile: corepack provides the pnpm the install runs. It never COPYs the
// lockfile, so the lockfile exists only because the world's install wrote it. Its one host `COPY` is
// `config.txt`, which step (5) edits during a boot.
const DOCKERFILE: &str = "FROM node:22-slim\n\nRUN corepack enable\n\nCOPY config.txt /config.txt\n\n# `front` is mounted here\nWORKDIR /project/front\n";

// The hook is the window: it runs after the install and before the service, and it sleeps long
// enough for the test to edit the checkout while it runs. `when changed(package.json)` makes it run
// again on every manifest edit; an unconditional hook would skip on a warm epoch.
const FORKFILE: &str = "# forkfile: 0.1\n\nimage frontend ./front {\n    service front {\n        port 5173\n        route /\n        before-start when changed(package.json) {\n            sh -c \"touch /project/.slipfork/hook-started; echo generated > /project/front/generated.txt; sleep 8\"\n        }\n        run: @pnpm exec vite dev --host 0.0.0.0 --port $port\n    }\n}\n";

// pnpm 12 blocks a dependency's install script (vite's esbuild) until the workspace allows it.
const PNPM_WORKSPACE: &str = "allowBuilds:\n  esbuild: true\n";

const INDEX_HTML: &str = "<!doctype html>\n<title>slipfork setup lock</title>\n<p>served</p>\n";

/// The scratch root plus its projects: `Drop` always tears the worlds down and removes the run.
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
        let mut root = live_run_root("setuplock");
        let data_home = root.join("data");
        let store_root = expected_store_root(&root, &data_home);
        let project = root.join(WORLD);
        fs::create_dir_all(&project).expect("create project directory");
        let socket_tail = format!("slipfork/pods/{FORK}--{WORLD}/control.sock");
        let runtime = require_tmpfs_runtime_dir(
            &format!("sl-{}", std::process::id()),
            Some(socket_tail.as_str()),
        );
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

    /// Writes the project with no lockfile, then commits it so `fork` has a branch to switch to.
    fn write_project(&self) {
        let front = self.project.join(FRONT);
        fs::create_dir_all(&front).expect("create front directory");
        fs::write(self.project.join("Forkfile"), FORKFILE).expect("write Forkfile");
        fs::write(front.join("Dockerfile"), DOCKERFILE).expect("write front Dockerfile");
        fs::write(front.join("index.html"), INDEX_HTML).expect("write index.html");
        self.write_config("mode=dev\n");
        fs::write(front.join("pnpm-workspace.yaml"), PNPM_WORKSPACE)
            .expect("write pnpm-workspace.yaml");
        self.write_manifest("0.0.1");
        init_git(&self.project);
    }

    fn write_manifest(&self, version: &str) {
        fs::write(
            self.project.join(FRONT).join("package.json"),
            manifest(version),
        )
        .expect("write package.json");
    }

    /// Rewrites `config.txt`, the one file the `front` image copies from the checkout.
    fn write_config(&self, body: &str) {
        fs::write(self.project.join(FRONT).join("config.txt"), body).expect("write config.txt");
    }

    fn slipfork(&self, args: &[&str]) -> Output {
        self.slipfork_in(&self.project, args)
    }

    fn slipfork_in(&self, dir: &Path, args: &[&str]) -> Output {
        self.command_in(dir, args).output_explained(SLIPFORK_HINT)
    }

    fn spawn_in(&self, dir: &Path, args: &[&str]) -> Child {
        self.command_in(dir, args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn_explained(SLIPFORK_HINT)
    }

    fn command_in(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_slipfork"));
        command
            .args(args)
            .current_dir(dir)
            .env("NO_COLOR", "1")
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_DATA_HOME", &self.data_home);
        command
    }

    fn lease_bytes(&self) -> Vec<u8> {
        let world = WorldName::parse(WORLD).expect("world name");
        let lease = StoreLayout::at(&self.store_root)
            .world(&world)
            .join(LEASE_FILE);
        fs::read(&lease).expect("the ready world writes its lease")
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let fork_dir = self.project.join(".forks").join(FORK);
        if fork_dir.is_dir() {
            let _ = self.slipfork_in(&fork_dir, &["down"]);
        }
        let _ = self.slipfork(&["down"]);
        if let Ok(world) = WorldName::parse(WORLD) {
            let _ = BtrfsEngine::new(StoreLayout::at(&self.store_root)).drop_world(&world);
        }
        self.daemons.0.stop();
    }
}

fn manifest(version: &str) -> String {
    format!(
        "{{\n  \"name\": \"front\",\n  \"private\": true,\n  \"type\": \"module\",\n  \"version\": \"{version}\",\n  \"scripts\": {{ \"dev\": \"vite dev\" }},\n  \"devDependencies\": {{ \"vite\": \"^6.0.0\" }}\n}}\n"
    )
}

/// Every `setup-*.stamp` a checkout's `.slipfork/` holds, with its bytes.
fn setup_stamps(checkout: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut stamps = BTreeMap::new();
    let Ok(entries) = fs::read_dir(checkout.join(".slipfork")) else {
        return stamps;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("setup-") && name.ends_with(".stamp") {
            let bytes = fs::read(entry.path()).expect("read a setup stamp");
            stamps.insert(name, bytes);
        }
    }
    stamps
}

/// Polls for the hook's marker while `up` runs. An `up` that exits first names its own reason.
fn wait_for_marker(child: &mut Child, marker: &Path, within: Duration) -> Result<(), String> {
    let deadline = Instant::now() + within;
    loop {
        if marker.exists() {
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!(
                "`slipfork up` exited ({status}) before the hook started"
            ));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "the hook never started within {}s",
                within.as_secs()
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Starts an `up` whose `before-start` hook window is open, applies `edit` once the hook has started,
/// and returns the boot's output. A boot that exits before the hook names its own reason.
fn edit_during_boot(run: &Run, edit: impl FnOnce(&Run)) -> Output {
    let _ = fs::remove_file(run.project.join(HOOK_MARKER));
    let mut child = run.spawn_in(&run.project, &["up"]);
    if let Err(reason) = wait_for_marker(
        &mut child,
        &run.project.join(HOOK_MARKER),
        Duration::from_secs(240),
    ) {
        let _ = child.kill();
        let out = child.wait_with_output().expect("collect the up output");
        panic!(
            "no boot window to edit: {reason}\n{}{}",
            stdout(&out),
            stderr(&out)
        );
    }
    edit(run);
    child.wait_with_output().expect("wait for the drifted `up`")
}

/// Every setup row a boot printed is `cached` or `up to date`: no setup step, and no hook, re-ran.
fn assert_setup_rows_cached(up: &Output, when: &str) {
    let text = stdout(up);
    let setup_rows = text
        .lines()
        .filter(|line| line.split_whitespace().any(|word| word == "setup"));
    for row in setup_rows {
        assert!(
            row.contains("up to date") || row.contains("cached"),
            "a setup step re-ran {when}: `{row}`\n{text}"
        );
    }
}

/// A world's setup step writes its own lockfile: the first `up` boots, a second `up` and a `fork`
/// re-run no install, and a real edit during a boot still refuses with `checkout-drift`.
#[test]
fn a_setup_steps_own_lockfile_boots_once_and_a_real_edit_during_boot_still_fails() {
    let run = Run::new();
    run.write_project();
    let lock = run.project.join(LOCKFILE);
    assert!(!lock.exists(), "the fixture starts with no lockfile");

    // (1) The world's `pnpm install` writes the lockfile into the checkout, and the boot is Ready.
    let first = run.slipfork(&["up"]);
    assert_ready_when(&first, "on the first boot");
    assert!(
        lock.is_file(),
        "the world's `pnpm install` must write `{LOCKFILE}` into the checkout.\n{}{}",
        stdout(&first),
        stderr(&first)
    );
    // The hook wrote an unrelated file into the checkout during this boot. Nothing journals it and no
    // head part names it, so the boot still reaches Ready and the file stays.
    assert!(
        run.project.join(FRONT).join("generated.txt").is_file(),
        "the hook must have written its unrelated file into the checkout"
    );
    let ps = run.slipfork(&["ps"]);
    assert!(
        ps.status.success() && stdout(&ps).contains("running"),
        "`slipfork ps` must show the world running:\n{}{}",
        stdout(&ps),
        stderr(&ps)
    );
    let stamps = setup_stamps(&run.project);
    assert!(
        !stamps.is_empty(),
        "the install must record its stamp under `.slipfork/`"
    );
    let lease = run.lease_bytes();

    // (2) A second `up` runs no setup step: no install row, and the stamps and lease do not move.
    let second = run.slipfork(&["up"]);
    assert_ready_when(&second, "on the second boot");
    assert_setup_rows_cached(&second, "on the second boot");
    assert_eq!(
        setup_stamps(&run.project),
        stamps,
        "the second `up` moved a setup stamp"
    );
    assert_eq!(
        run.lease_bytes(),
        lease,
        "the second `up` rewrote the lease"
    );

    // (3) A fork cloned from that checkout re-runs no setup step either.
    create_fork_branch(&run.project, FORK);
    let forked = run.slipfork(&["fork", FORK]);
    assert!(
        forked.status.success(),
        "`slipfork fork {FORK}` must succeed:\n{}{}",
        stdout(&forked),
        stderr(&forked)
    );
    let fork_dir = run.project.join(".forks").join(FORK);
    let fork_up = run.slipfork_in(&fork_dir, &["up"]);
    assert_ready_when(&fork_up, "on the fork");
    assert_setup_rows_cached(&fork_up, "on the fork");
    assert_eq!(
        setup_stamps(&fork_dir),
        stamps,
        "the fork's install stamps differ from its parent's"
    );

    // (4) A real edit during a boot still fails closed. The manifest edit forces a boot; the test
    // edits the same manifest again once the hook has started, so the boot sees a change that no
    // setup step journaled.
    run.write_manifest("0.0.2");
    let drifted = edit_during_boot(&run, |run| run.write_manifest("0.0.3"));
    let text = format!("{}{}", stdout(&drifted), stderr(&drifted));
    assert!(
        !drifted.status.success() && text.contains(DRIFT),
        "an edit during a boot must refuse with `{DRIFT}`:\n{text}"
    );

    // The refusal leaves a retry that boots from the edited checkout.
    let retry = run.slipfork(&["up"]);
    assert_ready_when(&retry, "on the retry after the refusal");

    // (5) A host `COPY`'d file edited during a boot fails closed too. The image digest names only
    // `config.txt`, so the edit moves the head the boot planned, and the manifest edit opens the same
    // hook window as (4). The `generated.txt` the hook writes is not selected, so it never moves it.
    run.write_manifest("0.0.4");
    let copied = edit_during_boot(&run, |run| run.write_config("mode=prod\n"));
    let copied_text = format!("{}{}", stdout(&copied), stderr(&copied));
    assert!(
        !copied.status.success() && copied_text.contains(DRIFT),
        "an edit to a host-COPY'd file during a boot must refuse with `{DRIFT}`:\n{copied_text}"
    );
    let copied_retry = run.slipfork(&["up"]);
    assert_ready_when(
        &copied_retry,
        "on the retry after a COPY edit during a boot",
    );
    run.daemons.0.assert_none_left();
}
