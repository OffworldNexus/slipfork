//! Live (real Btrfs, real `crun` pods, real uv and pnpm) proof that a subfolder build context is the
//! pod's `/project`. `image api ./api` and `image front ./front` both declare `WORKDIR /project`, so
//! each pod shows its own context there: `api/`'s `pyproject.toml` for `uv sync`, `front/`'s
//! `package.json` for `pnpm install`. Before the overlay, `/project` was the whole checkout, which has
//! no manifest at its root, so both installs failed.
//!
//! The host's `front/node_modules` and `api/.venv` must come through `up` exactly as they were found.
//!
//! Nothing is mocked. Every missing host capability fails closed with a remedy instead of skipping.

#![cfg(feature = "live")]

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use lab_daemons::{LabDaemons, StopOnDrop};
use live_lab::{
    assert_ready_when, expected_store_root, init_git, live_run_root, require_tmpfs_runtime_dir,
    require_tool, stderr, stdout,
};
use slipfork_forkfile::node_env_name;
use slipfork_world::{BtrfsEngine, StoreLayout, WorldEngine, WorldName};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

const WORLD: &str = "ctxoverlay";
const API: &str = "api";
const FRONT: &str = "front";

// `WORKDIR /project` is the overlay target; uv comes from pip, as in `uv_dev_live`.
const API_DOCKERFILE: &str = "FROM python:3.14-slim\n\nRUN pip install uv\n\nWORKDIR /project\n";
// corepack provides the pnpm the lockfile names.
const FRONT_DOCKERFILE: &str = "FROM node:22-slim\n\nRUN corepack enable\n\nWORKDIR /project\n";

// The api service is portless: its `@uv run` setup is the `uv sync` that must find
// `/project/pyproject.toml`. The front service is the tutorial's frontend.
const FORKFILE: &str = "# forkfile: 0.1\n\nimage api ./api {\n    service api {\n        run: @uv run python -m http.server 8000 --bind 127.0.0.1\n    }\n}\n\nimage front ./front {\n    service front {\n        port 5173\n        route /\n\n        run: @pnpm exec vite dev --host 0.0.0.0 --port $port\n    }\n}\n";

const PYPROJECT: &str = "[project]\nname = \"api\"\nversion = \"0.1.0\"\nrequires-python = \">=3.12\"\ndependencies = []\n";
const UV_LOCK: &str = "version = 1\nrevision = 5\nrequires-python = \">=3.12\"\n\n[[package]]\nname = \"api\"\nversion = \"0.1.0\"\nsource = { virtual = \".\" }\n";

// pnpm 12 blocks a dependency's install script (vite's esbuild) until the workspace allows it.
const PNPM_WORKSPACE: &str = "allowBuilds:\n  esbuild: true\n";

const INDEX_HTML: &str = "<!doctype html>\n<title>slipfork context overlay</title>\n";

/// The `front/package.json`. Its `packageManager` pin names the host's pnpm, so the pod's corepack
/// installs the same pnpm that wrote the lockfile.
fn front_manifest(pnpm_version: &str) -> String {
    format!(
        "{{\n  \"name\": \"front\",\n  \"private\": true,\n  \"type\": \"module\",\n  \"packageManager\": \"pnpm@{pnpm_version}\",\n  \"scripts\": {{ \"dev\": \"vite dev\" }},\n  \"devDependencies\": {{ \"vite\": \"^6.0.0\" }}\n}}\n"
    )
}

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
        let mut root = live_run_root("ctxoverlay");
        let data_home = root.join("data");
        let store_root = expected_store_root(&root, &data_home);
        let project = root.join(WORLD);
        fs::create_dir_all(&project).expect("create project directory");
        let runtime = require_tmpfs_runtime_dir(
            &format!("co-{}", std::process::id()),
            Some(format!("slipfork/pods/{WORLD}--{API}/control.sock").as_str()),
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

    /// Writes the two subfolder projects under one root Forkfile, then commits them as the seed.
    fn write_project(&self, pnpm_version: &str) {
        let api = self.project.join(API);
        let front = self.project.join(FRONT);
        fs::create_dir_all(&api).expect("create api directory");
        fs::create_dir_all(&front).expect("create front directory");
        fs::write(self.project.join("Forkfile"), FORKFILE).expect("write Forkfile");
        fs::write(api.join("Dockerfile"), API_DOCKERFILE).expect("write api Dockerfile");
        fs::write(api.join("pyproject.toml"), PYPROJECT).expect("write pyproject.toml");
        fs::write(api.join("uv.lock"), UV_LOCK).expect("write uv.lock");
        fs::write(front.join("Dockerfile"), FRONT_DOCKERFILE).expect("write front Dockerfile");
        fs::write(front.join("index.html"), INDEX_HTML).expect("write index.html");
        fs::write(front.join("pnpm-workspace.yaml"), PNPM_WORKSPACE)
            .expect("write pnpm-workspace.yaml");
        fs::write(front.join("package.json"), front_manifest(pnpm_version))
            .expect("write package.json");
        init_git(&self.project);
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

/// Runs the host's pnpm in `dir`; a failed host command fails the test with its output.
fn host_pnpm(pnpm: &Path, dir: &Path, args: &[&str]) -> Output {
    let output = Command::new(pnpm)
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .output()
        .expect("run the host pnpm");
    assert!(
        output.status.success(),
        "fail closed: host `pnpm {}` failed.\n{}{}\nnext: fix the host install and re-run",
        args.join(" "),
        stdout(&output),
        stderr(&output)
    );
    output
}

/// The entries of `/project` as one pod of `image` sees it.
fn project_entries(run: &Run, image: &str) -> Vec<String> {
    let output = run.slipfork(&["exec", image, "--", "sh", "-c", "ls -a /project"]);
    assert!(
        output.status.success(),
        "`slipfork exec {image}` must list /project:\n{}{}",
        stdout(&output),
        stderr(&output)
    );
    stdout(&output)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn lists(entries: &[String], name: &str) -> bool {
    entries.iter().any(|entry| entry == name)
}

/// The `status --json` row of one service of the world.
fn service_json(run: &Run, id: &str) -> serde_json::Value {
    let output = run.slipfork(&["status", "--json"]);
    assert!(
        output.status.success(),
        "`slipfork status --json` must answer:\n{}{}",
        stdout(&output),
        stderr(&output)
    );
    let status: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("status --json parses");
    status["worlds"][0]["services"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["id"] == id)
        .cloned()
        .unwrap_or_else(|| panic!("no `{id}` service row in {status}"))
}

/// `up` boots both subfolder contexts. Each pod's `/project` is its own context: the uv pod syncs
/// `api/pyproject.toml` into the world-owned venv, and the pnpm pod installs `front/package.json`
/// into the world-owned `node_modules`, while the host's `front/node_modules` and `api/.venv` keep
/// their inodes and files.
#[test]
fn a_subfolder_context_is_the_pod_project_for_uv_and_pnpm() {
    let run = Run::new();
    let pnpm = require_tool("pnpm");
    let uv = require_tool("uv");
    let version = String::from_utf8_lossy(&host_pnpm(&pnpm, &run.project, &["--version"]).stdout)
        .trim()
        .to_owned();
    run.write_project(&version);

    // The host's own installs, which `up` must leave alone.
    let front = run.project.join(FRONT);
    host_pnpm(&pnpm, &front, &["install"]);
    let host_modules = front.join("node_modules");
    let host_marker = host_modules.join(".modules.yaml");
    assert!(
        host_marker.is_file(),
        "the host install must leave `front/node_modules` with pnpm's marker"
    );
    let modules_inode = fs::metadata(&host_modules)
        .expect("stat host node_modules")
        .ino();
    let marker_mtime = fs::metadata(&host_marker)
        .and_then(|meta| meta.modified())
        .expect("stat the host marker");

    let api = run.project.join(API);
    let create = Command::new(&uv)
        .args(["venv", ".venv"])
        .current_dir(&api)
        .env("NO_COLOR", "1")
        .output()
        .expect("run host uv venv");
    assert!(
        create.status.success(),
        "fail closed: host `uv venv .venv` failed.\n{}{}\nnext: install a host Python for uv and re-run",
        stdout(&create),
        stderr(&create)
    );
    let venv = api.join(".venv");
    fs::write(venv.join("slipfork-sentinel"), b"host\n").expect("write sentinel");
    let venv_inode = fs::metadata(&venv).expect("stat .venv").ino();

    let up = run.slipfork(&["up"]);
    assert_ready_when(&up, "with two subfolder contexts");

    // Each pod's `/project` is its own context, not the whole checkout.
    let api_entries = project_entries(&run, API);
    for own in ["pyproject.toml", "uv.lock", "Dockerfile"] {
        assert!(
            lists(&api_entries, own),
            "the api pod's /project must hold `{own}`; saw {api_entries:?}"
        );
    }
    for foreign in [FRONT, "Forkfile", "package.json"] {
        assert!(
            !lists(&api_entries, foreign),
            "the api pod's /project must not show `{foreign}`; saw {api_entries:?}"
        );
    }
    // The pod's `/project/.venv` is the world-owned env, never the host's interpreter: the host's
    // sentinel is invisible, and a write from the pod lands in the env while the host's is untouched.
    let venv_probe = run.slipfork(&[
        "exec",
        API,
        "--",
        "sh",
        "-c",
        "ls -a /project/.venv; touch /project/.venv/pod-probe && echo wrote-pod-probe",
    ]);
    let seen = stdout(&venv_probe);
    assert!(
        venv_probe.status.success() && seen.contains("wrote-pod-probe"),
        "the api pod could not list or write /project/.venv:\n{seen}{}",
        stderr(&venv_probe)
    );
    assert!(
        !seen.contains("slipfork-sentinel"),
        "the api pod reads the host's api/.venv at /project/.venv:\n{seen}{}",
        stderr(&venv_probe)
    );
    assert!(
        !venv.join("pod-probe").exists(),
        "the api pod wrote the host's api/.venv through /project/.venv:\n{seen}{}",
        stderr(&venv_probe)
    );
    let layout = StoreLayout::at(&run.store_root);
    let world = WorldName::parse(WORLD).expect("world name");
    assert!(
        layout.world_env(&world, API).join("pod-probe").exists(),
        "a pod write to /project/.venv must land in the world-owned env:\n{seen}{}",
        stderr(&venv_probe)
    );

    let front_entries = project_entries(&run, FRONT);
    for own in ["package.json", "pnpm-lock.yaml", "index.html"] {
        assert!(
            lists(&front_entries, own),
            "the front pod's /project must hold `{own}`; saw {front_entries:?}"
        );
    }
    for foreign in [API, "Forkfile", "pyproject.toml"] {
        assert!(
            !lists(&front_entries, foreign),
            "the front pod's /project must not show `{foreign}`; saw {front_entries:?}"
        );
    }

    // The installs ran in the pods against their own context, into the world-owned envs.
    let uv_env = layout.world_env(&world, API);
    assert!(
        fs::symlink_metadata(uv_env.join("bin/python")).is_ok(),
        "`uv sync` must build the venv `{}` from /project/pyproject.toml.\n{}{}",
        uv_env.display(),
        stdout(&up),
        stderr(&up)
    );
    let node_env = layout.world_env(&world, &node_env_name(FRONT, FRONT));
    assert!(
        node_env.join(".modules.yaml").is_file(),
        "`pnpm install` must install into `{}` from /project/package.json.\n{}{}",
        node_env.display(),
        stdout(&up),
        stderr(&up)
    );
    let pod_modules = run.slipfork(&[
        "exec",
        FRONT,
        "--",
        "sh",
        "-c",
        "test -f /project/node_modules/.modules.yaml",
    ]);
    assert!(
        pod_modules.status.success(),
        "the front pod must see its own node_modules at /project/node_modules:\n{}{}",
        stdout(&pod_modules),
        stderr(&pod_modules)
    );

    // The host's directories are exactly as the host left them.
    assert_eq!(
        fs::metadata(&host_modules)
            .expect("stat host node_modules after up")
            .ino(),
        modules_inode,
        "a pod replaced the host's `front/node_modules`"
    );
    assert_eq!(
        fs::metadata(&host_marker)
            .and_then(|meta| meta.modified())
            .expect("stat the host marker after up"),
        marker_mtime,
        "a pod rewrote the host's `front/node_modules/.modules.yaml`"
    );
    assert_eq!(
        fs::metadata(&venv).expect("stat .venv after up").ino(),
        venv_inode,
        "a pod re-created the host's `api/.venv`"
    );
    assert!(
        venv.join("slipfork-sentinel").is_file(),
        "a pod removed files from the host's `api/.venv`"
    );

    // Regression check: `restart` binds the context folder that is there now. The `api` folder is
    // replaced by a new folder with the same project files and a marker, and the relaunched pod must
    // see the marker. A bind by path would pass this too, so it does not prove the pin itself.
    let api_first = run.root.join("api-first");
    fs::rename(&api, &api_first).expect("move the api context aside");
    fs::create_dir(&api).expect("recreate the api context");
    for name in ["pyproject.toml", "uv.lock", "Dockerfile"] {
        fs::copy(api_first.join(name), api.join(name)).expect("copy an api project file");
    }
    fs::write(api.join("slipfork-marker"), b"recreated\n").expect("write the marker");
    let relaunched = run.slipfork(&["restart"]);
    assert!(
        relaunched.status.success(),
        "restart after the context folder was recreated must relaunch the pods:\n{}{}",
        stdout(&relaunched),
        stderr(&relaunched)
    );
    let marker = run.slipfork(&[
        "exec",
        API,
        "--",
        "sh",
        "-c",
        "cat /project/slipfork-marker",
    ]);
    assert!(
        marker.status.success() && stdout(&marker).contains("recreated"),
        "a relaunch after the context folder was recreated must bind the new folder:\n{}{}",
        stdout(&marker),
        stderr(&marker)
    );

    // `status --json` says where each service starts and what changed since it started. The api
    // server does not reload, so its code answer counts; the front `vite dev` reloads on its own, so
    // its code answer stays null while its config still counts.
    let null = serde_json::Value::Null;
    let api_row = service_json(&run, API);
    assert_eq!(api_row["folder"], API, "{api_row}");
    assert_eq!(api_row["workdir"], "/project", "{api_row}");
    assert_eq!(api_row["running"], true, "{api_row}");
    assert_eq!(
        api_row["url"], null,
        "a service without a route has no URL: {api_row}"
    );
    assert_eq!(
        api_row["changed_since_start"], null,
        "the restart relaunched the api pod after its folder was rewritten: {api_row}"
    );
    assert_eq!(
        api_row["config_changed_since_up"], "api/Dockerfile",
        "the test rewrote the api Dockerfile after the last `up`, so it is the newest config: {api_row}"
    );
    let started = api_row["started_at_ms"]
        .as_u64()
        .expect("a running service reports its launch time");

    // Test runs write caches into the checkout. Slipfork never counts them.
    let caches = run.slipfork(&[
        "exec",
        API,
        "--",
        "sh",
        "-c",
        "mkdir -p /project/.pytest_cache /project/__pycache__ && touch /project/.pytest_cache/v /project/__pycache__/x.pyc",
    ]);
    assert!(
        caches.status.success(),
        "the api pod must write its caches:\n{}{}",
        stdout(&caches),
        stderr(&caches)
    );
    assert_eq!(
        service_json(&run, API)["changed_since_start"],
        null,
        "a cache write is not an edit"
    );

    // A reloading server never reports a code edit.
    fs::write(
        front.join("index.html"),
        "<!doctype html>\n<title>edited</title>\n",
    )
    .expect("edit the front source");
    let front_row = service_json(&run, FRONT);
    assert_eq!(front_row["folder"], FRONT, "{front_row}");
    assert_eq!(front_row["workdir"], "/project", "{front_row}");
    assert_eq!(
        front_row["url"],
        format!("http://{WORLD}.localhost"),
        "the front route `/` is the world URL: {front_row}"
    );
    assert_eq!(
        front_row["changed_since_start"], null,
        "a `vite dev` edit is picked up by the reloader, never reported: {front_row}"
    );

    // A code edit under a service that does not reload is reported by path, from the checkout root.
    fs::write(api.join("app.py"), "print('edited')\n").expect("write app.py");
    assert_eq!(
        service_json(&run, API)["changed_since_start"],
        "api/app.py",
        "the newest code file since the api pod started"
    );

    // A relaunch moves the launch time and clears the answer.
    let restarted = run.slipfork(&["restart", "-s", API]);
    assert!(
        restarted.status.success(),
        "`restart -s {API}` must relaunch the pod:\n{}{}",
        stdout(&restarted),
        stderr(&restarted)
    );
    let after = service_json(&run, API);
    assert_eq!(after["changed_since_start"], null, "{after}");
    let relaunched_at = after["started_at_ms"]
        .as_u64()
        .expect("a running service reports its launch time");
    assert!(
        relaunched_at > started,
        "a relaunch must move the launch time: {started} -> {relaunched_at}"
    );

    // The Forkfile and a Dockerfile are compared with the last `up`, not with the service's start.
    fs::write(run.project.join("Forkfile"), FORKFILE).expect("touch the Forkfile");
    assert_eq!(
        service_json(&run, API)["config_changed_since_up"],
        "Forkfile",
        "an edit that `up` has not applied is reported"
    );
    assert_eq!(
        service_json(&run, FRONT)["config_changed_since_up"],
        "Forkfile",
        "every service sees the root Forkfile"
    );
    // The same Forkfile leaves the head unchanged, so this `up` is Idle and still counts as applied.
    let reup = run.slipfork(&["up"]);
    assert_ready_when(&reup, "after the Forkfile touch");
    assert_eq!(
        service_json(&run, API)["config_changed_since_up"],
        null,
        "`up` clears the config answer"
    );
    assert_eq!(service_json(&run, FRONT)["config_changed_since_up"], null);
    println!("STATUS_JSON_SERVICE {}", service_json(&run, API));

    // A context that resolves outside the project refuses the next boot. The `front` folder is
    // replaced by a link to a folder beside the project: the restart must refuse and name the context
    // with a `next:` line.
    let outside = run.root.join("outside-context");
    fs::create_dir_all(&outside).expect("create the folder outside the project");
    fs::write(outside.join("slipfork-sentinel"), b"outside-only-marker\n")
        .expect("write the sentinel");
    fs::rename(&front, run.root.join("front-moved")).expect("move the front context aside");
    // The folder beside the project is a complete copy of the context, so the only thing that can
    // refuse the boot is the link itself, not a missing `Dockerfile`.
    for entry in fs::read_dir(run.root.join("front-moved")).expect("list the front context") {
        let entry = entry.expect("read a front context entry");
        if entry
            .file_type()
            .expect("type a front context entry")
            .is_file()
        {
            fs::copy(entry.path(), outside.join(entry.file_name())).expect("copy a front file");
        }
    }
    std::os::unix::fs::symlink(&outside, &front).expect("link the front context outside");
    let refused = run.slipfork(&["restart"]);
    let text = format!("{}{}", stdout(&refused), stderr(&refused));
    assert!(
        !refused.status.success(),
        "a context that resolves outside the project must refuse the boot:\n{text}"
    );
    assert!(
        text.lines().any(|line| line.starts_with("next: ")),
        "the refusal must end with one `next:` line:\n{text}"
    );
    // Nothing from the folder outside the project reached the store: a refused restart copies, hashes
    // and reads no byte of it, so the marker written only there is found nowhere under the store.
    if run.store_root.exists() {
        let found = std::process::Command::new("grep")
            .args(["-rlF", "outside-only-marker"])
            .arg(&run.store_root)
            .output()
            .expect("search the store");
        assert_eq!(
            found.status.code(),
            Some(1),
            "a refused restart left outside bytes in the store:\n{}",
            stdout(&found)
        );
    }
    run.daemons.0.assert_none_left();
}
