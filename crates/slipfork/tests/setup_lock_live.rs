//! Live (real Btrfs, real `crun` pods, real pnpm, real registry) proof that a setup step's own
//! lockfile write does not fail the boot it runs in, and that a real edit during a boot still does.
//!
//! The project starts with no `pnpm-lock.yaml`: the world's `pnpm install` creates it inside the
//! checkout. The first `up` must reach `✓ Ready`; a second `up` and a `fork` must re-run no setup
//! step; and a `package.json` edit made while the service's `before-start` hook runs must refuse
//! with `checkout-drift`, after which a retry boots.
//!
//! Nothing is mocked. Every missing host capability fails closed with a remedy instead of skipping.

#![cfg(feature = "live")]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lab_daemons::{LabDaemons, StopOnDrop};
use slipfork_world::{
    BtrfsEngine, LEASE_FILE, LogStore, StoreLayout, WorldEngine, WorldName, is_btrfs_path,
};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

const MOUNT_REMEDY: &str = "mount -o user_subvol_rm_allowed,noatime <device> <mount>";
const WORLD: &str = "setuplock";
/// The fork the journey takes: its checkout is `<project>/.forks/<FORK>`.
const FORK: &str = "feat";
const FRONT: &str = "front";
/// The lockfile the world's own `pnpm install` writes into the checkout.
const LOCKFILE: &str = "front/pnpm-lock.yaml";
/// The marker the `before-start` hook creates inside the checkout's bookkeeping directory.
const HOOK_MARKER: &str = ".slipfork/hook-started";
const DRIFT: &str = "the checkout changed while the world was booting";
const TMPFS_MAGIC: u64 = 0x0102_1994;

// The `front` block's Dockerfile: corepack provides the pnpm the install runs. It never COPYs the
// lockfile, so the lockfile exists only because the world's install wrote it.
const DOCKERFILE: &str = "FROM node:22-slim\n\nRUN corepack enable\n\n# `front` is mounted here\nWORKDIR /project/front\n";

// The hook is the window: it runs after the install and before the service, and it sleeps long
// enough for the test to edit the checkout while it runs. `when changed(package.json)` makes it run
// again on every manifest edit; an unconditional hook would skip on a warm epoch.
const FORKFILE: &str = "# forkfile: 0.1\n\nimage frontend ./front {\n    service front {\n        port 5173\n        route /\n        before-start when changed(package.json) {\n            sh -c \"touch /project/.slipfork/hook-started; echo generated > /project/front/generated.txt; sleep 8\"\n        }\n        run: @pnpm exec vite dev --host 0.0.0.0 --port $port\n    }\n}\n";

// pnpm 12 blocks a dependency's install script (vite's esbuild) until the workspace allows it.
const PNPM_WORKSPACE: &str = "allowBuilds:\n  esbuild: true\n";

const INDEX_HTML: &str = "<!doctype html>\n<title>slipfork setup lock</title>\n<p>served</p>\n";

/// The scratch root plus its projects: `Drop` always tears the worlds down and removes the run.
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
        let root = scratch.join(format!("setuplock-{}-{}", std::process::id(), nanos()));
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

    /// Writes the project with no lockfile, then commits it so `fork` has a branch to switch to.
    fn write_project(&self) {
        let front = self.project.join(FRONT);
        fs::create_dir_all(&front).expect("create front directory");
        fs::write(self.project.join("Forkfile"), FORKFILE).expect("write Forkfile");
        fs::write(front.join("Dockerfile"), DOCKERFILE).expect("write front Dockerfile");
        fs::write(front.join("index.html"), INDEX_HTML).expect("write index.html");
        fs::write(front.join("pnpm-workspace.yaml"), PNPM_WORKSPACE)
            .expect("write pnpm-workspace.yaml");
        self.write_manifest("0.0.1");
        self.init_git();
    }

    fn write_manifest(&self, version: &str) {
        fs::write(
            self.project.join(FRONT).join("package.json"),
            manifest(version),
        )
        .expect("write package.json");
    }

    fn init_git(&self) {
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
                .arg(&self.project)
                .args(args)
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?} failed");
        }
    }

    /// Creates `name` at the project's HEAD, the branch `slipfork fork <name>` switches the copy to.
    fn branch(&self, name: &str) {
        let status = Command::new(require_tool("git"))
            .arg("-C")
            .arg(&self.project)
            .args(["branch", "-f", name])
            .status()
            .expect("create the fork branch");
        assert!(status.success(), "git branch {name} failed");
    }

    fn slipfork(&self, args: &[&str]) -> Output {
        self.slipfork_in(&self.project, args)
    }

    fn slipfork_in(&self, dir: &Path, args: &[&str]) -> Output {
        self.command_in(dir, args)
            .output()
            .expect("the slipfork binary must be runnable")
    }

    fn spawn_in(&self, dir: &Path, args: &[&str]) -> Child {
        self.command_in(dir, args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the slipfork binary must be runnable")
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
        let _ = fs::remove_dir_all(&self.root);
        let _ = fs::remove_dir_all(&self.runtime);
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

fn nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch")
        .as_nanos()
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
    // A private runtime per run, short enough for the fork's AF_UNIX control socket.
    let private = dir.join(format!("sl-{}", std::process::id()));
    let _ = fs::remove_dir_all(&private);
    fs::create_dir_all(&private).expect("create the private runtime dir");
    let longest_socket = private.join(format!("slipfork/pods/{FORK}--{WORLD}/control.sock"));
    assert!(
        longest_socket.as_os_str().len() < 108,
        "fail closed: `{}` is {} bytes, over the 108-byte AF_UNIX limit.\nnext: export XDG_RUNTIME_DIR=/dev/shm/sf-live-runtime (a short tmpfs path)",
        longest_socket.display(),
        longest_socket.as_os_str().len()
    );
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
    let ret = unsafe { libc::fstatfs(std::os::fd::AsRawFd::as_raw_fd(&file), &mut stat) };
    if ret == 0 { stat.f_type as u64 } else { 0 }
}

/// The store root the CLI resolves for `run`, the same `LogStore::root_for` rule the journeys use.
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

fn assert_ready(up: &Output, when: &str) {
    assert!(
        up.status.success() && stdout(up).contains("Ready"),
        "`slipfork up` {when} must reach Ready:\n{}{}",
        stdout(up),
        stderr(up)
    );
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
    assert_ready(&first, "on the first boot");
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
    assert_ready(&second, "on the second boot");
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
    run.branch(FORK);
    let forked = run.slipfork(&["fork", FORK]);
    assert!(
        forked.status.success(),
        "`slipfork fork {FORK}` must succeed:\n{}{}",
        stdout(&forked),
        stderr(&forked)
    );
    let fork_dir = run.project.join(".forks").join(FORK);
    let fork_up = run.slipfork_in(&fork_dir, &["up"]);
    assert_ready(&fork_up, "on the fork");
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
    run.write_manifest("0.0.3");
    let drifted = child.wait_with_output().expect("wait for the drifted `up`");
    let text = format!("{}{}", stdout(&drifted), stderr(&drifted));
    assert!(
        !drifted.status.success() && text.contains(DRIFT),
        "an edit during a boot must refuse with `{DRIFT}`:\n{text}"
    );

    // The refusal leaves a retry that boots from the edited checkout.
    let retry = run.slipfork(&["up"]);
    assert_ready(&retry, "on the retry after the refusal");
    run.daemons.0.assert_none_left();
}
