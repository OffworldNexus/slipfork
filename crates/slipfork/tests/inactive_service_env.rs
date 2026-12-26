//! `slipfork env` refuses a runtime `env` read of a service that only an inactive `on` branch
//! declares, and resolves it once `-F +feature` enables that branch.
//!
//! Real binary, real `__daemon` spawned by the verb, real `/var/tmp` scratch project, no mocks and
//! no Btrfs lab: the verb only reads the Forkfile and the vault, so no world boots.

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::SpawnExplained;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "support/daemon_reap.rs"]
#[allow(dead_code)]
mod daemon_reap;
#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

use serde_json::Value;

/// `worker` is declared only under `on mail`, which is off until `-F +mail`.
const FORKFILE: &str = "# forkfile: 0.1\n\nfeatures {\n  mail\n}\n\nimage api . {\n  env {\n    API_URL = worker.private_url\n  }\n\n  on mail {\n    service worker {\n      port 9000\n      run: app\n    }\n  }\n}\n";

struct Lab {
    root: PathBuf,
    project: PathBuf,
}

impl Lab {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after the epoch")
            .as_nanos();
        let root = PathBuf::from("/var/tmp").join(format!(
            "slipfork-inactive-env-{}-{nanos}",
            std::process::id()
        ));
        let project = root.join("project");
        fs::create_dir_all(&project).expect("create project");
        fs::write(project.join("Forkfile"), FORKFILE).expect("write Forkfile");
        fs::create_dir_all(root.join("state")).expect("state root");
        fs::create_dir_all(root.join("run")).expect("run root");
        Self { root, project }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_slipfork"))
            .args(args)
            .current_dir(&self.project)
            .env("NO_COLOR", "1")
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("HOME", self.root.join("home"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("SSH_CONNECTION")
            .env_remove("SSH_TTY")
            .output_explained("run slipfork")
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let left = daemon_reap::reap(
            &self.root.join("run"),
            &self.root.join("state"),
            &self.root.join("data"),
        );
        if !thread::panicking() {
            assert!(
                left.is_empty(),
                "the lab's daemon or worlds {left:?} survived teardown"
            );
        }
        let _ = fs::remove_dir_all(Path::new(&self.root));
    }
}

fn text(output: &Output) -> String {
    format!(
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn env_refuses_an_inactive_service_read_and_resolves_it_once_the_branch_is_enabled() {
    let lab = Lab::new();

    let refused = lab.run(&["env"]);
    assert!(!refused.status.success(), "{}", text(&refused));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains(
            "Forkfile:9:15: `worker.private_url` points at service `worker`, which is not active on this branch"
        ),
        "{}",
        text(&refused)
    );
    assert_eq!(stderr.matches("next:").count(), 1, "{}", text(&refused));
    assert!(
        stderr.contains("next: declare 'worker' for the active features, or drop the value"),
        "{}",
        text(&refused)
    );

    let machine = lab.run(&["env", "--json"]);
    assert!(!machine.status.success(), "{}", text(&machine));
    let error: Value = serde_json::from_slice(&machine.stdout).expect("json error");
    assert_eq!(error["error"]["code"], "invalid-forkfile", "{error}");
    assert_eq!(
        error["error"]["message"],
        "Forkfile:9:15: `worker.private_url` points at service `worker`, which is not active on this branch"
    );
    assert_eq!(
        error["error"]["next"],
        "declare 'worker' for the active features, or drop the value"
    );

    let enabled = lab.run(&["env", "-F", "+mail", "--json"]);
    assert!(enabled.status.success(), "{}", text(&enabled));
    let value: Value = serde_json::from_slice(&enabled.stdout).expect("json env");
    assert_eq!(value["api"]["API_URL"], "http://127.0.0.1:9000", "{value}");
}
