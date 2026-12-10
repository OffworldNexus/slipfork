//! `@bun` installs from the lockfile bun writes, so a project whose `@bun` image folder has neither
//! `bun.lock` nor `bun.lockb` in it or above it is refused at check time. The refusal sits on the
//! `@bun` command's own span, with one cause line and one `next:` remedy. Real disk under `/var/tmp`
//! and the real binary through `features`, the verb that compiles a project's Forkfile with its root;
//! no daemon boots.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

/// `@bun` sits on line 6 in a service's `pre-deploy`, and the image folder `./app` is present.
const BUN_FOREKFILE: &str = "# forkfile: 0.1\n\nimage app ./app {\n    service app-web {\n        port 8000\n        pre-deploy: @bun install\n        run: node server.js\n    }\n}\n";

/// Runs `slipfork features` in `project` with every XDG and HOME path under `home`.
fn features(project: &Path, home: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .arg("features")
        .current_dir(project)
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .output()
        .expect("run `slipfork features`")
}

/// Both streams, so the assertion sees the refusal wherever the verb writes it.
fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// A fresh scratch root under `/var/tmp` holding `app/` (the image folder), with `forkfile` written
/// as the project's `Forkfile`. `lockfiles` are created at the given root-relative paths.
fn project(forkfile: &str, lockfiles: &[&str]) -> tempfile::TempDir {
    let root = tempfile::Builder::new()
        .prefix("bun-lockfile-refusal-")
        .tempdir_in("/var/tmp")
        .expect("create a disk temp directory");
    let project = root.path().join("project");
    fs::create_dir_all(project.join("app")).expect("create the image folder");
    fs::write(project.join("Forkfile"), forkfile).expect("write the Forkfile");
    for lockfile in lockfiles {
        let path = project.join(lockfile);
        fs::create_dir_all(path.parent().expect("a lockfile has a folder")).expect("its folder");
        fs::write(path, b"lock").expect("write the lockfile");
    }
    root
}

#[test]
fn bun_without_a_lockfile_is_refused_on_the_bun_command() {
    let root = project(BUN_FOREKFILE, &[]);
    let project = root.path().join("project");

    let refused = features(&project, root.path());
    let refused_text = text(&refused);
    assert!(!refused.status.success(), "{refused_text}");
    assert!(
        refused_text.contains(
            "Forkfile:6:21: `@bun` needs `bun.lock` or `bun.lockb` in ./app or a folder above it"
        ),
        "{refused_text}"
    );
    assert!(
        refused_text
            .contains("next: run `bun install` once in ./app and commit the lockfile it writes"),
        "{refused_text}"
    );
    assert_eq!(
        refused_text
            .lines()
            .filter(|line| line.starts_with("next:"))
            .count(),
        1,
        "{refused_text}"
    );
    assert!(!refused_text.contains("\u{1b}["), "{refused_text}");
}

#[test]
fn bun_with_a_lockfile_in_its_folder_or_above_passes_the_check() {
    for lockfiles in [
        &["app/bun.lock"][..],
        &["app/bun.lockb"][..],
        &["bun.lock"][..],
    ] {
        let root = project(BUN_FOREKFILE, lockfiles);
        let project = root.path().join("project");
        let checked = features(&project, root.path());
        let checked_text = text(&checked);
        assert!(
            checked.status.success(),
            "{lockfiles:?} must pass the check with exit success: {checked_text}"
        );
        assert!(
            !checked_text.contains("needs `bun.lock`"),
            "{lockfiles:?} must pass the check: {checked_text}"
        );
    }
}
