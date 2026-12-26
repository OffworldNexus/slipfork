//! Lab fixtures the gc and drop journeys share: the scratch base, a git-backed image project, and the
//! shared-store worlds a journey deletes when it ends. Each live test file includes this module.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::daemon_reap;
use crate::dead_root::runtime_of;
const FORKFILE: &str = "# forkfile: 0.1\nimage app . {\n  dockerfile Dockerfile\n  service web {\n    run: sh -c 'exec sleep 600'\n  }\n}\n";

/// Holds the checkout's next boot in a new `before-start` hook, so the hook's stamp is stale and it
/// runs. The hook marks `.git/slipfork-started` and waits until the journey removes the hold file
/// `.git/slipfork-hold`: the boot is then held after its images are sealed and before its lease is
/// written. `.git` is never part of a build context.
pub fn hold_next_boot(dir: &Path) {
    const HOOK: &str = "    before-start: sh -c 'if [ -e /project/.git/slipfork-hold ]; then touch /project/.git/slipfork-started; while [ -e /project/.git/slipfork-hold ]; do sleep 0.1; done; fi'\n";
    let path = dir.join("Forkfile");
    let forkfile = fs::read_to_string(&path).expect("read the Forkfile");
    let held = forkfile.replacen("    run: ", &format!("{HOOK}    run: "), 1);
    assert_ne!(
        held, forkfile,
        "the Forkfile has a service `run:` to hold before"
    );
    fs::write(&path, held).expect("write the held Forkfile");
}

/// The Btrfs scratch base: `SLIPFORK_TEST_ROOT`, else `/var/tmp`. Read here, once per test file.
pub fn scratch_base() -> PathBuf {
    std::env::var_os("SLIPFORK_TEST_ROOT").map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from)
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "slipfork test")
        .env("GIT_AUTHOR_EMAIL", "test@slipfork.invalid")
        .env("GIT_COMMITTER_NAME", "slipfork test")
        .env("GIT_COMMITTER_EMAIL", "test@slipfork.invalid")
        .status()
        .expect("git must be runnable");
    assert!(status.success(), "git {args:?} failed");
}

/// A git checkout of one image project whose `RUN` step is unique to `tag`, so its image nodes are
/// its own and no other world in the store shares them.
pub fn project(dir: &Path, tag: &str) {
    fs::create_dir_all(dir).expect("create the checkout");
    fs::write(dir.join("Forkfile"), FORKFILE).expect("write the Forkfile");
    fs::write(
        dir.join("Dockerfile"),
        format!("FROM python:3.13-slim\nWORKDIR /project\nRUN echo {tag} > /gc-tag\n"),
    )
    .expect("write the Dockerfile");
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "init"]);
}

/// The shared-store worlds this journey creates, deleted when the journey ends, pass or fail.
/// `Scratch` removes only its own folder, so the guard reaps the daemon and its worlds first (their
/// data is live until then), then deletes each subvolume: made writable, then removed.
pub struct SharedWorlds {
    pub root: PathBuf,
    pub store: PathBuf,
    pub names: Vec<String>,
}

impl Drop for SharedWorlds {
    fn drop(&mut self) {
        let _ = daemon_reap::reap(
            &runtime_of(&self.root),
            &self.root.join("state"),
            &self.root.join("data"),
        );
        for name in &self.names {
            let path = self.store.join("worlds").join(name);
            if !path.exists() {
                continue;
            }
            let _ = Command::new("btrfs")
                .args(["property", "set", "-ts"])
                .arg(&path)
                .args(["ro", "false"])
                .status();
            match Command::new("btrfs")
                .args(["subvolume", "delete"])
                .arg(&path)
                .output()
            {
                Ok(output) if output.status.success() => {}
                _ => eprintln!(
                    "could not delete the shared-store world `{name}` at `{}`",
                    path.display()
                ),
            }
        }
    }
}
