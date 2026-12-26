//! A real boot whose own spawn runs out of process slots, on a real Btrfs checkout.
//!
//! The supervisor's `WorldRuntime::new` spawns `unshare` before any step runs. Under a one-task
//! `RLIMIT_NPROC` that spawn is refused with `EAGAIN`. The limit is set by a `bash` that execs the
//! binary, so only the supervisor is limited. This proves the supervisor leaves the typed errno note
//! beside its host log and keeps the friendly line. The daemon's reading of that note, and its `-v`
//! row, are proven on disk by `daemon/boot/tests.rs`.
//!
//! Feature `live` only (`make live-test`). It needs `SLIPFORK_TEST_ROOT` on Btrfs, registry egress for
//! `python:3.13-slim`, and a non-root user, because root ignores `RLIMIT_NPROC`. Every missing
//! capability fails closed with a remedy.

#![cfg(feature = "live")]

#[path = "support/spawn.rs"]
mod spawn;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use lab_daemons::{LabDaemons, StopOnDrop};
use live_lab::{
    RunRoot, expected_store_root, init_git, live_run_root, require_tmpfs_runtime_dir, stderr,
    stdout,
};
use slipfork_world::{StoreLayout, WorldName};
use spawn::{SLIPFORK_HINT, SpawnExplained};

const DOCKERFILE: &str = "FROM python:3.13-slim\nWORKDIR /project\n";
const FORKFILE: &str = "# forkfile: 0.1\nimage app . {\n  dockerfile Dockerfile\n}\n";

/// One checkout, its daemons, and its scratch root. `Drop` runs `down` first, since a failed
/// assertion may leave the world up. The root is the last field, so it is reaped last.
struct Lab {
    project: PathBuf,
    runtime: PathBuf,
    data_home: PathBuf,
    store_root: PathBuf,
    daemons: StopOnDrop,
    root: RunRoot,
}

impl Lab {
    fn new() -> Self {
        let mut root = live_run_root("boot-slots");
        let data_home = root.join("data");
        let store_root = expected_store_root(&root, &data_home);
        let runtime = require_tmpfs_runtime_dir(&format!("bs-{}", std::process::id()), None);
        root.adopt(runtime.clone());
        let daemons = StopOnDrop(LabDaemons::new(&runtime, &root.join("state")));
        let project = root.join("app");
        fs::create_dir_all(&project).expect("create the checkout");
        fs::write(project.join("Dockerfile"), DOCKERFILE).expect("write the Dockerfile");
        fs::write(project.join("Forkfile"), FORKFILE).expect("write the Forkfile");
        init_git(&project);
        Self {
            project,
            runtime,
            data_home,
            store_root,
            daemons,
            root,
        }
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

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = self.slipfork(&["down"]);
        self.daemons.0.stop();
    }
}

/// The supervisor's own `unshare` spawn is refused for want of a slot: the friendly line stays, and
/// the typed errno note `host.boot.errno.json` sits beside the host boot log with `EAGAIN` in it.
#[test]
fn a_boot_out_of_slots_leaves_its_errno_note_beside_the_host_log() {
    // SAFETY: `geteuid(2)` only reads this process's credentials.
    assert!(
        unsafe { libc::geteuid() } != 0,
        "fail closed: root ignores RLIMIT_NPROC, so a one-task limit refuses nothing.\nnext: run `make live-test` as your user"
    );
    let lab = Lab::new();
    let up = lab.slipfork(&["up"]);
    assert!(
        up.status.success(),
        "the checkout must boot once, so its heads exist:\n{}{}",
        stdout(&up),
        stderr(&up)
    );

    // The first `up` seals the heads that name the world. Keep a copy, because `down` may remove them.
    let heads_dir = lab.runtime.join("slipfork/heads");
    let heads: Vec<PathBuf> = fs::read_dir(&heads_dir)
        .expect("the first `up` writes its heads")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    assert_eq!(heads.len(), 1, "one world's heads: {heads:?}");
    let world = heads[0]
        .file_stem()
        .and_then(|stem| stem.to_str())
        .expect("a UTF-8 world name")
        .to_owned();
    let saved = lab.root.join("heads.json");
    fs::copy(&heads[0], &saved).expect("keep the heads");
    let down = lab.slipfork(&["down"]);
    assert!(down.status.success(), "{}{}", stdout(&down), stderr(&down));

    // Only the supervisor runs under the limit: `bash` sets it, then execs the binary.
    let supervisor = Command::new("bash")
        .arg("-c")
        .arg("ulimit -u 1 && exec \"$0\" \"$@\"")
        .arg(env!("CARGO_BIN_EXE_slipfork"))
        .args(["__supervise", "--project"])
        .arg(&lab.project)
        .args(["--name", world.as_str(), "--heads"])
        .arg(&saved)
        .arg("--store")
        .arg(&lab.store_root)
        .env("NO_COLOR", "1")
        .env("XDG_RUNTIME_DIR", &lab.runtime)
        .env("XDG_STATE_HOME", lab.root.join("state"))
        .env("XDG_DATA_HOME", &lab.data_home)
        .stdin(Stdio::null())
        .output_explained("run the supervisor under a one-task limit");
    let seen = format!("{}{}", stdout(&supervisor), stderr(&supervisor));
    assert!(
        !supervisor.status.success(),
        "a one-task limit must refuse the boot's spawn:\n{seen}"
    );
    assert!(
        seen.contains("the host ran out of process slots"),
        "the friendly line stays:\n{seen}"
    );

    let world_name = WorldName::parse(&world).expect("the heads name a valid world");
    let note = StoreLayout::at(&lab.store_root).host_boot_errno(&world_name);
    let text = fs::read_to_string(&note).unwrap_or_else(|error| {
        panic!(
            "the supervisor must leave its errno note at `{}`: {error}\n{seen}",
            note.display()
        )
    });
    let value: serde_json::Value =
        serde_json::from_str(&text).expect("the note is one JSON object");
    assert_eq!(
        value["os_errno"],
        libc::EAGAIN,
        "the note carries the spawn's EAGAIN:\n{text}"
    );
}
