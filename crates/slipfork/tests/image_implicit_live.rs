//! Live (real Btrfs, real `crun` pods, real image build) proof of the implicit `image api { ... }`
//! form: with no folder named, `api` builds `./api`, its service answers on its port from its own
//! pod, and the pod's `/project` is `./api`'s context. The same project first declares
//! `image ghost { ... }` with no `./ghost`: `up` refuses on the id token (`Forkfile:L:C` with one
//! `next:`) before any pod starts, and deleting that block boots the project.
//!
//! Feature `live` only (`make live-test`, which provisions `SLIPFORK_TEST_ROOT` on a Btrfs mount,
//! with registry egress for `python:3.13-slim`). Every missing capability fails closed.

#![cfg(feature = "live")]

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::Duration;

use lab_daemons::{LabDaemons, StopOnDrop};
use live_lab::{
    expected_store_root, init_git, live_run_root, require_registry_egress,
    require_tmpfs_runtime_dir, stderr, stdout, wait_until,
};
use slipfork_world::{BtrfsEngine, StoreLayout, WorldEngine, WorldName};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

const WORLD: &str = "implicit";
const API: &str = "api";

// The build context is `./api`: `image api { ... }` names no folder.
const API_DOCKERFILE: &str = "FROM python:3.13-slim\nWORKDIR /project\n";

const API_BLOCK: &str = "image api {\n  service api {\n    port 8000\n    run: python3 -m http.server $port --bind 127.0.0.1\n  }\n}\n";
// No `./ghost` exists, so this block is refused before any pod starts.
const GHOST_BLOCK: &str =
    "image ghost {\n  service ghost {\n    run: sh -c 'exec sleep 600'\n  }\n}\n";

// Answers only when the api service serves `/` on its own port inside its pod.
const PROBE: &str =
    "import urllib.request; urllib.request.urlopen('http://127.0.0.1:8000/', timeout=5)";

/// The scratch root plus its project: `Drop` always tears the world down and removes the run.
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
        let mut root = live_run_root("implicit");
        let data_home = root.join("data");
        let store_root = expected_store_root(&root, &data_home);
        let project = root.join(WORLD);
        fs::create_dir_all(&project).expect("create project directory");
        let runtime = require_tmpfs_runtime_dir(
            &format!("im-{}", std::process::id()),
            Some(format!("slipfork/pods/{WORLD}--{API}/control.sock").as_str()),
        );
        root.adopt(runtime.clone());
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

    /// Writes the api build context and the first Forkfile, then commits the checkout as the seed.
    fn write_project(&self, forkfile: &str) {
        let api = self.project.join(API);
        fs::create_dir_all(&api).expect("create the api build context");
        fs::write(api.join("Dockerfile"), API_DOCKERFILE).expect("write the api Dockerfile");
        self.set_forkfile(forkfile);
        init_git(&self.project);
    }

    fn set_forkfile(&self, forkfile: &str) {
        fs::write(self.project.join("Forkfile"), forkfile).expect("write Forkfile");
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

fn assert_ready(up: &Output) {
    assert!(
        up.status.success() && stdout(up).contains("Ready"),
        "`slipfork up` must reach Ready for the implicit image:\n{}{}",
        stdout(up),
        stderr(up)
    );
}

/// `up` refuses a missing `./ghost` on its id token before any pod starts, then the same project
/// without that block boots, and the implicit `api` image builds `./api` and answers on its port.
#[test]
fn an_implicit_image_builds_its_folder_and_a_missing_one_refuses_before_any_pod() {
    require_registry_egress();
    let run = Run::new();
    let with_ghost = format!("# forkfile: 0.1\n\n{API_BLOCK}\n{GHOST_BLOCK}");
    run.write_project(&with_ghost);

    let refused = run.slipfork(&["up"]);
    let err = stderr(&refused);
    let line = with_ghost
        .lines()
        .position(|text| text == "image ghost {")
        .expect("the ghost header is in the fixture")
        + 1;
    assert!(
        !refused.status.success(),
        "`slipfork up` must refuse a missing ./ghost:\n{}{err}",
        stdout(&refused)
    );
    assert!(
        err.contains(&format!("Forkfile:{line}:7")),
        "the refusal must name the `ghost` id token:\n{err}"
    );
    assert!(
        err.contains("next: create ./ghost, or name the folder: image ghost <dir> {"),
        "the refusal must carry its one next: line:\n{err}"
    );
    assert!(
        !run.runtime
            .join(format!("slipfork/pods/{WORLD}--{API}/control.sock"))
            .exists(),
        "no api pod may start before the refusal"
    );
    let started: Vec<String> = fs::read_dir(run.runtime.join("slipfork/pods"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(&format!("{WORLD}--")))
                .collect()
        })
        .unwrap_or_default();
    assert!(
        started.is_empty(),
        "no implicit pod may exist before the refusal is cleared: {started:?}"
    );

    run.set_forkfile(&format!("# forkfile: 0.1\n\n{API_BLOCK}"));
    let up = run.slipfork(&["up"]);
    assert_ready(&up);

    let answered = wait_until(
        || {
            run.slipfork(&["exec", API, "--", "python3", "-c", PROBE])
                .status
                .success()
        },
        Duration::from_secs(90),
    );
    assert!(
        answered,
        "the implicit api service must answer on its port inside its pod:\n{}{}",
        stdout(&up),
        stderr(&up)
    );

    let overlay = run.slipfork(&["exec", API, "--", "sh", "-c", "test -f /project/Dockerfile"]);
    assert!(
        overlay.status.success(),
        "the api pod's /project must be ./api's build context:\n{}{}",
        stdout(&overlay),
        stderr(&overlay)
    );
    run.daemons.0.assert_none_left();
}
