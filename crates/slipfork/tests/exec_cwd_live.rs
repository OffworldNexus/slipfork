//! Live (real Btrfs, real `crun` pods, real image builds) proof that `exec` with no target picks
//! the image whose build context holds the cwd: the project root and `front/` each enter their
//! image's one service, a folder nested under `front/` still picks `front`, a folder whose image
//! declares no service runs a one-off pod of it, `exec web -- <cmd>` is unchanged, several
//! services and a tie refuse with one `next:` (and `--json` `{"error":{code,message,next}}`), and a
//! project whose images cover no folder refuses as `no-target`.
//!
//! Feature `live` only (`make live-test`, which provisions `SLIPFORK_TEST_ROOT` on a Btrfs mount,
//! with registry egress for `python:3.13-slim`). Every missing capability fails closed.

#![cfg(feature = "live")]

#[path = "support/daemon_reap.rs"]
#[allow(dead_code)]
mod daemon_reap;
#[path = "support/dead_root.rs"]
mod dead_root;
#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use dead_root::{Scratch, is_btrfs, run, runtime_of, text};
use serde_json::Value;

// `notes` builds from the root (`.`), so every folder without a deeper image picks it. `front`,
// `multi`, `tie`, and `jobs` are deeper folders: `multi` declares two services (written out of
// order, so the refusal must sort them), `left` and `right` share `tie`, and `jobs` declares none.
const NOTES: &str = r#"# forkfile: 0.1
image notes . {
  dockerfile Dockerfile
  service api {
    run: sh -c 'exec sleep 600'
  }
}
image front front {
  dockerfile Dockerfile
  service web {
    run: sh -c 'exec sleep 600'
  }
}
image multi multi {
  dockerfile Dockerfile
  service two {
    run: sh -c 'exec sleep 600'
  }
  service one {
    run: sh -c 'exec sleep 600'
  }
}
image left tie {
  dockerfile Dockerfile
}
image right tie {
  dockerfile Dockerfile
}
image jobs jobs {
  dockerfile Dockerfile
}
"#;

// Only `front` is declared, so the project root sits in no image's build context.
const FRONT_ONLY: &str = r#"# forkfile: 0.1
image front front {
  dockerfile Dockerfile
  service web {
    run: sh -c 'exec sleep 600'
  }
}
"#;

#[test]
fn exec_without_a_target_picks_the_image_the_cwd_is_in() {
    // The scratch base is read here, in the test; `support/` never reads the environment.
    let base = std::env::var_os("SLIPFORK_TEST_ROOT")
        .map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from);
    assert!(
        is_btrfs(&base),
        "the cwd-pick journey fails closed: set SLIPFORK_TEST_ROOT to a Btrfs scratch root \
         (next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test)"
    );
    let scratch = Scratch::new(&base);
    let root = scratch.root().to_path_buf();
    let notes = root.join("notes");
    let front = notes.join("front");
    let nested = front.join("src");
    let multi = notes.join("multi");
    let tie = notes.join("tie");
    let jobs = notes.join("jobs");
    fs::create_dir_all(&notes).expect("the project folder");
    fs::write(notes.join("Forkfile"), NOTES).expect("write the Forkfile");
    write_context(&notes, "/notes-work");
    write_context(&front, "/front-work");
    write_context(&multi, "/multi-work");
    write_context(&tie, "/tie-work");
    write_context(&jobs, "/jobs-work");
    fs::create_dir_all(&nested).expect("the folder nested under front");

    let up = run(&root, &notes, &["up"]);
    assert_eq!(up.status.code(), Some(0), "{}", text(&up));
    let listing = text(&run(&root, &notes, &["ps"]));
    for service in ["api", "web", "one", "two"] {
        assert!(
            listing
                .lines()
                .any(|line| line.contains(service) && line.contains("running")),
            "`{service}` must be running:\n{listing}"
        );
    }

    // The project root sits in `notes`' context, so its one service answers the command.
    let at_root = run(&root, &notes, &["exec", "--", "pwd"]);
    assert_eq!(at_root.status.code(), Some(0), "{}", text(&at_root));
    assert_eq!(stdout(&at_root).trim(), "/notes-work", "{}", text(&at_root));

    // `front/`, and a folder nested under it, pick `front`: its longer context beats the root's.
    for folder in [&front, &nested] {
        let picked = run(&root, folder, &["exec", "--", "pwd"]);
        assert_eq!(picked.status.code(), Some(0), "{}", text(&picked));
        assert_eq!(stdout(&picked).trim(), "/front-work", "{}", text(&picked));
    }

    // Naming a target is unchanged: `exec web` enters `front`'s service from the root as well.
    let named = run(&root, &notes, &["exec", "web", "--", "pwd"]);
    assert_eq!(named.status.code(), Some(0), "{}", text(&named));
    assert_eq!(stdout(&named).trim(), "/front-work", "{}", text(&named));

    // `jobs/` declares no service, so the command runs in a one-off pod of the `jobs` image.
    let one_off = run(&root, &jobs, &["exec", "--", "pwd"]);
    assert_eq!(one_off.status.code(), Some(0), "{}", text(&one_off));
    assert_eq!(stdout(&one_off).trim(), "/jobs-work", "{}", text(&one_off));
    assert!(
        String::from_utf8_lossy(&one_off.stderr).contains("running in a fresh pod of image jobs"),
        "{}",
        text(&one_off)
    );
    let leftover = leftover_oneoffs(&root)
        .into_iter()
        .chain(leftover_oneoffs(&runtime_of(&root)))
        .collect::<Vec<PathBuf>>();
    assert!(
        leftover.is_empty(),
        "one-off pods left behind: {leftover:?}"
    );

    // Two services on the picked image refuse, naming both in sorted order.
    assert_refusal(
        &run(&root, &multi, &["exec", "--", "pwd"]),
        "run `slipfork exec <service> -- …` with one of: one, two",
    );
    // Two images share `tie/` at the same context length: refuse, naming both in sorted order.
    assert_refusal(
        &run(&root, &tie, &["exec", "--", "pwd"]),
        "run `slipfork exec <image> -- …` with one of: left, right",
    );

    // `--json` carries the same refusal as one typed error object.
    let json = run(&root, &multi, &["exec", "--json", "--", "pwd"]);
    assert_eq!(json.status.code(), Some(1), "{}", text(&json));
    let body: Value = serde_json::from_slice(&json.stdout).expect("--json prints one JSON object");
    assert_eq!(body["error"]["code"], "ambiguous-target", "{body}");
    assert_eq!(
        body["error"]["next"], "run `slipfork exec <service> -- …` with one of: one, two",
        "{body}"
    );
    assert!(body["error"]["message"].is_string(), "{body}");

    let down = run(&root, &notes, &["down"]);
    assert_eq!(down.status.code(), Some(0), "{}", text(&down));

    // A project whose images cover no folder: the root names no target and lists the valid ones.
    let bare = root.join("front-only");
    fs::create_dir_all(&bare).expect("the second project folder");
    fs::write(bare.join("Forkfile"), FRONT_ONLY).expect("write the second Forkfile");
    write_context(&bare.join("front"), "/front-work");
    let bare_up = run(&root, &bare, &["up"]);
    assert_eq!(bare_up.status.code(), Some(0), "{}", text(&bare_up));
    assert_refusal(
        &run(&root, &bare, &["exec", "--", "pwd"]),
        "run `slipfork exec <target> -- …` with one of: web, front",
    );
    let bare_down = run(&root, &bare, &["down"]);
    assert_eq!(bare_down.status.code(), Some(0), "{}", text(&bare_down));
}

/// A build context: a folder holding a `Dockerfile` whose `WORKDIR` names the image it builds.
fn write_context(folder: &Path, workdir: &str) {
    fs::create_dir_all(folder).expect("the build context folder");
    fs::write(
        folder.join("Dockerfile"),
        format!("FROM python:3.13-slim\nWORKDIR {workdir}\n"),
    )
    .expect("write the Dockerfile");
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// One refusal: exit `1`, exactly one `next:` line carrying `next`, and zero ANSI on piped stderr.
fn assert_refusal(output: &Output, next: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{}", text(output));
    assert_eq!(stderr.matches("next:").count(), 1, "{stderr}");
    assert!(stderr.contains(&format!("next: {next}")), "{stderr}");
    assert!(
        !stderr.contains("\u{1b}["),
        "piped errors stay plain: {stderr}"
    );
}

/// Every `oneoff-*` folder or subvolume below `dir`; a reaped one-off leaves none.
fn leftover_oneoffs(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_dir() {
            continue;
        }
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with("oneoff-") {
            found.push(path.clone());
        }
        found.extend(leftover_oneoffs(&path));
    }
    found
}
