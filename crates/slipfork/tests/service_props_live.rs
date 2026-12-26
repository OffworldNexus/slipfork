//! Live (real Btrfs, real `crun` pods, real registry pull) proof that a service's loopback address
//! reaches `env` as `web.private_url`. The `front` pod reads `$API_URL`, fetches the `web` service through
//! it, and answers through the ingress with the fetched body. A fork resolves its own world's copy
//! of the same literal: `http://127.0.0.1:8000` is the same string in both worlds, and each world's
//! pods share that world's network namespace, so the stamp the fork's front fetches comes from the
//! fork's own API process.
//!
//! Nothing is mocked. Every missing host capability fails closed with a remedy instead of skipping.

#![cfg(feature = "live")]

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use ingress_probe::ingress_exchange;
use lab_daemons::LabDaemons;
use slipfork_world::{BtrfsEngine, StoreLayout, WorldEngine, WorldName, fork_world_id};

#[path = "support/ingress_probe.rs"]
#[allow(dead_code)]
mod ingress_probe;

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

use live_lab::{
    expected_store_root, live_run_root, nanos, require_registry_egress, require_tmpfs_runtime_dir,
    require_tool, require_userns, wait_until_every,
};

const WORLD: &str = "svcprops";
const FORK: &str = "replica";
const UNSET_WORLD: &str = "svcprops-unset";
const SERVICE_URL: &str = "http://127.0.0.1:8000";

const DOCKERFILE: &str = "FROM python:3.13-slim\nWORKDIR /project\n";

// `web` is the API; `front` reads its address from `$API_URL`, which the image-level `env` entry
// defines as `web.private_url`. Both services are in one image, so both pods get the same literal.
const FORKFILE: &str = r#"# forkfile: 0.1
image app . {
  dockerfile Dockerfile
  env {
    API_URL = web.private_url
  }
  service web {
    port 8000
    run: python3 api.py
  }
  service front {
    port 3000
    route /
    run: sh -c 'exec python3 front.py "$API_URL"'
  }
}
"#;

// A `$env.KEY` read in a hook is refused before any pod starts when the host does not set it.
const UNSET_FORKFILE: &str = r#"# forkfile: 0.1
image app . {
  dockerfile Dockerfile
  env {
    API_URL = web.private_url
  }
  before-start: printf %s $env.SVCPROPS_MISSING > hook.txt
  service web {
    port 8000
    run: python3 api.py
  }
}
"#;

// Every boot answers with a stamp taken at process start, so two worlds' APIs never look alike.
const API_PY: &str = r#"import time
from http.server import BaseHTTPRequestHandler, HTTPServer

STAMP = time.time_ns()

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        body = f"api-stamp={STAMP}\n".encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass

print("api ready", flush=True)
HTTPServer(("127.0.0.1", 8000), Handler).serve_forever()
"#;

// The front fetches the API at request time, never at startup: the boot DAG has no readiness wait
// for `web.private_url`, so an API that is not up yet answers 503 instead of crashing the front.
const FRONT_PY: &str = r#"import sys
import urllib.request
from http.server import BaseHTTPRequestHandler, HTTPServer

API_URL = sys.argv[1]

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        try:
            with urllib.request.urlopen(API_URL + "/", timeout=5) as reply:
                upstream = reply.read().decode()
            status = 200
        except OSError as error:
            upstream = f"api-unavailable: {error}\n"
            status = 503
        body = f"API_URL={API_URL}\n{upstream}".encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass

print("front ready", flush=True)
HTTPServer(("127.0.0.1", 3000), Handler).serve_forever()
"#;

/// Git identity pinned on every internal `git` call, so the host's own config never decides a commit.
const GIT_IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "Slipfork Test"),
    ("GIT_AUTHOR_EMAIL", "test@slipfork.local"),
    ("GIT_COMMITTER_NAME", "Slipfork Test"),
    ("GIT_COMMITTER_EMAIL", "test@slipfork.local"),
];

/// The scratch root plus its projects. `teardown` runs from both the normal path and `Drop`, and
/// nothing in it may panic: a panic during unwinding aborts the process and hides the real failure.
///
/// Drop order: the `RunRoot` is the last field, so the guards above stop before its directory is reaped.
struct Run {
    runtime: PathBuf,
    data_home: PathBuf,
    store_root: PathBuf,
    salt: u128,
    daemons: LabDaemons,
    root: live_lab::RunRoot,
}

impl Run {
    fn new() -> Self {
        let salt = nanos();
        let mut root = live_run_root("svcprops");
        let data_home = root.join("data");
        let store_root = expected_store_root(&root, &data_home);
        let runtime = require_tmpfs_runtime_dir(
            &format!("svcprops-{}-{}", std::process::id(), nanos()),
            None,
        );
        root.adopt(runtime.clone());
        let daemons = LabDaemons::new(&runtime, &root.join("state"));
        Self {
            root,
            runtime,
            data_home,
            store_root,
            salt,
            daemons,
        }
    }

    /// One project directory named after its world. The `RUN echo` line salts the image so no
    /// earlier run's sealed image answers this one. The world project is a git repo with one seed
    /// commit: `fork` switches the copy to a branch, which needs a repository.
    fn project(&self, name: &str, forkfile: &str) -> PathBuf {
        let dir = self.root.join(name);
        fs::create_dir_all(&dir).expect("create project directory");
        let dockerfile = DOCKERFILE.replace(
            "WORKDIR /project",
            &format!("RUN echo svcprops-{}-{name}\nWORKDIR /project", self.salt),
        );
        fs::write(dir.join("Dockerfile"), dockerfile).expect("write Dockerfile");
        fs::write(dir.join("Forkfile"), forkfile).expect("write Forkfile");
        fs::write(dir.join("api.py"), API_PY).expect("write api.py");
        fs::write(dir.join("front.py"), FRONT_PY).expect("write front.py");
        if name == WORLD {
            git(&dir, &["init", "-q"]);
            git(&dir, &["config", "user.email", "test@slipfork.local"]);
            git(&dir, &["config", "user.name", "Slipfork Test"]);
            git(&dir, &["config", "commit.gpgsign", "false"]);
            git(&dir, &["add", "-A"]);
            git(&dir, &["commit", "-q", "-m", "seed"]);
        }
        dir
    }

    fn command(&self, dir: &Path, args: &[&str]) -> Command {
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

    /// A verb of the journey itself: a spawn failure here is a real failure, so it panics.
    fn slipfork(&self, dir: &Path, args: &[&str]) -> Output {
        self.command(dir, args).output_explained(SLIPFORK_HINT)
    }

    /// A cleanup verb: a missing directory or a failed spawn is skipped, never a panic.
    fn quiet(&self, dir: &Path, args: &[&str]) {
        if dir.is_dir() {
            let _ = self.command(dir, args).output();
        }
    }

    /// Drops every world this run may have created, straight from the store.
    fn drop_worlds(&self) {
        let engine = BtrfsEngine::new(StoreLayout::at(&self.store_root));
        let names = [
            Some(WORLD.to_owned()),
            fork_id(),
            Some(UNSET_WORLD.to_owned()),
        ];
        for name in names.into_iter().flatten() {
            if let Ok(world) = WorldName::parse(&name) {
                let _ = engine.drop_world(&world);
            }
        }
    }

    /// Stops the journey's worlds through the CLI while the daemon answers, drops their store
    /// entries, then stops the daemons. Every step is isolated so none can unwind out of `Drop`.
    fn teardown(&self) {
        if self.runtime.join("daemon.sock").exists() {
            let project = self.root.join(WORLD);
            cleanup("drop the fork", || {
                self.quiet(&project, &["drop", FORK, "-f"]);
            });
            for name in [WORLD, UNSET_WORLD] {
                let dir = self.root.join(name);
                cleanup("down", || self.quiet(&dir, &["down"]));
            }
        }
        cleanup("drop the worlds", || self.drop_worlds());
        cleanup("stop the daemons", || self.daemons.stop());
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.teardown();
    }
}

#[test]
fn service_url_reaches_the_api_in_its_own_world_and_in_a_fork() {
    require_tool("crun");
    let unshare = require_tool("unshare");
    require_userns(&unshare);
    require_registry_egress();

    let run = Run::new();
    let project = run.project(WORLD, FORKFILE);

    let up = run.slipfork(&project, &["up"]);
    assert!(up.status.success(), "`up` failed:\n{}", text(&up));
    let root = await_api(&run.runtime, WORLD);
    assert!(
        root.contains(&format!("API_URL={SERVICE_URL}\n")),
        "the front pod must see `API_URL` = `web.private_url`:\n{root}"
    );
    let root_stamp = stamp_of(&root);

    // `fork` switches the copy to a branch of the same name, which must exist at HEAD first.
    git(&project, &["branch", "-f", FORK]);
    let fork = run.slipfork(&project, &["fork", FORK]);
    assert!(fork.status.success(), "`fork` failed:\n{}", text(&fork));
    let fork_world = fork_id().expect("valid world and fork names");
    let forked = await_api(&run.runtime, &fork_world);
    assert!(
        forked.contains(&format!("API_URL={SERVICE_URL}\n")),
        "the fork's front pod must see the same `API_URL` literal:\n{forked}"
    );
    assert_ne!(
        stamp_of(&forked),
        root_stamp,
        "the fork's front must reach its own API, not the root's:\nroot: {root}\nfork: {forked}"
    );

    // An unset `$env.KEY` still refuses the boot before anything starts, with `web.private_url` in `env`.
    let unset = run.project(UNSET_WORLD, UNSET_FORKFILE);
    let refused = run
        .command(&unset, &["up"])
        .env_remove("SVCPROPS_MISSING")
        .output_explained(SLIPFORK_HINT);
    let refusal = text(&refused);
    assert!(
        !refused.status.success(),
        "`up` must refuse an unset `$env.SVCPROPS_MISSING`:\n{refusal}"
    );
    assert!(
        refusal.contains("`$env.SVCPROPS_MISSING` is not set in the host environment"),
        "the refusal must name the key:\n{refusal}"
    );
    assert!(
        refusal.contains("next: export SVCPROPS_MISSING"),
        "the refusal must carry the export remedy:\n{refusal}"
    );
    assert!(
        !unset.join("hook.txt").exists(),
        "the refused hook must never have run"
    );

    // The normal path tears down first, then fails the test if any of the lab's processes survive.
    run.teardown();
    run.daemons.assert_none_left();
}

/// Polls the front through the ingress until it has fetched a live API answer, then returns the
/// whole HTTP response. Bounded: a front that never reaches its API fails with its last reply.
fn await_api(runtime: &Path, world: &str) -> String {
    let mut last = String::new();
    let ready = wait_until_every(
        || {
            last = ingress_exchange(
                runtime,
                &format!("GET / HTTP/1.1\r\nHost: {world}.localhost\r\nConnection: close\r\n\r\n"),
            )
            .unwrap_or_else(|error| format!("ingress: {error}"));
            last.starts_with("HTTP/1.1 200") && last.contains("api-stamp=")
        },
        Duration::from_secs(120),
        Duration::from_millis(100),
    );
    assert!(
        ready,
        "`{world}`'s front never fetched its API through `$API_URL`:\n{last}"
    );
    last
}

/// The `api-stamp=` the front fetched in one response.
fn stamp_of(response: &str) -> String {
    response
        .split("api-stamp=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .expect("the response carries an api-stamp")
        .to_owned()
}

/// The world id the fork boots under, `<fork>--<world>`, which its ingress host names.
fn fork_id() -> Option<String> {
    fork_world_id(WORLD, FORK).map(|world| world.as_str().to_owned())
}

/// Runs one cleanup step. A panic inside it is reported and contained, so nothing unwinds out of
/// `Drop`: a panic during unwinding aborts the process and hides the journey's real failure.
fn cleanup(label: &str, step: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(step)).is_err() {
        eprintln!("journey cleanup: {label} panicked; continuing");
    }
}

/// One `git` call in `dir` with the identity pinned, so the host's own config never decides a commit.
fn git(dir: &Path, args: &[&str]) {
    let status = Command::new(require_tool("git"))
        .arg("-C")
        .arg(dir)
        .args(args)
        .envs(GIT_IDENTITY)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
