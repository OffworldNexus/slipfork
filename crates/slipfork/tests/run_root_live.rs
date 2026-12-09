#![cfg(feature = "live")]
//! Live proof that a `RunRoot` leaves nothing behind when a test panics while holding it.
//!
//! The run holds a real Btrfs subvolume, a read-only snapshot of it, a mode-000 directory with a
//! file inside, and a plain file. The panic unwinds through `catch_unwind`, which drops the run
//! while it unwinds; the directory must be gone afterwards. Real `btrfs` on a real disk, no mocks.
//! Opt-in: `make live-test` provisions `SLIPFORK_TEST_ROOT` on a Btrfs mount.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::process::Command;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;
use live_lab::live_run_root;

fn text(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 scratch path")
}

fn btrfs(args: &[&str]) {
    let status = Command::new("btrfs")
        .args(args)
        .status()
        .expect("run btrfs");
    assert!(status.success(), "btrfs {args:?} failed");
}

#[test]
fn a_panic_while_holding_a_run_root_leaves_no_directory_behind() {
    let run = live_run_root("run-root-panic");
    let root = run.to_path_buf();
    let outcome = panic::catch_unwind(AssertUnwindSafe(move || {
        let sub = run.join("sub");
        btrfs(&["subvolume", "create", text(&sub)]);
        fs::write(sub.join("data"), "subvolume data").expect("write into the subvolume");
        let snap = run.join("snap");
        btrfs(&["subvolume", "snapshot", "-r", text(&sub), text(&snap)]);
        assert!(
            snap.join("data").is_file(),
            "the read-only snapshot holds the data"
        );
        let locked = run.join("locked");
        fs::create_dir(&locked).expect("create the locked directory");
        fs::write(locked.join("file"), "behind mode 000").expect("write behind the lock");
        fs::write(run.join("plain"), "a plain file").expect("write a plain file");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))
            .expect("lock the directory");
        panic!("the test fails while the run holds subvolumes, a snapshot and a locked directory");
    }));
    assert!(outcome.is_err(), "the closure must panic");
    assert!(!root.exists(), "the panic left `{}` behind", root.display());
}
