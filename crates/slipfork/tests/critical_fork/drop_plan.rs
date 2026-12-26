//! `drop` prints one two-row plan, and its JSON mirrors the plan.

use super::live_lab::create_fork_branch;
use super::*;
use crate::spawn::SpawnExplained;

pub(super) fn body() {
    let _guard = LAB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let lab = Lab::new();
    // One tiny service keeps this drop-focused journey fast and independent of the eight-pod demo.
    const FORKFILE: &str = concat!(
        "# forkfile: 0.1\n",
        "image app from python:3.13-slim {\n",
        "  service web {\n",
        "    run: python3 -m http.server 8000\n",
        "  }\n",
        "}\n",
    );
    fs::write(lab.project.join("Forkfile"), FORKFILE).expect("write the drop fixture");
    let git = require_tool("git");
    for args in [
        vec!["add", "Forkfile"],
        vec!["commit", "-q", "-m", "drop fixture"],
    ] {
        let status = Command::new(&git)
            .arg("-C")
            .arg(&lab.project)
            .args(&args)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }
    let up = lab.run(&["up", "--json"]);
    let _ = lab.json(&up, "up");
    create_fork_branch(&lab.project, "jello");

    let fork = lab.run(&["fork", "jello", "--json"]);
    let _ = lab.json(&fork, "fork jello");

    let drop = lab.run(&["drop", "jello"]);
    assert!(
        drop.status.success(),
        "{}",
        String::from_utf8_lossy(&drop.stderr)
    );
    assert!(
        !drop.stdout.contains(&0x1b),
        "`NO_COLOR` drop must emit zero escape bytes: {:?}",
        String::from_utf8_lossy(&drop.stdout)
    );
    let stdout = String::from_utf8_lossy(&drop.stdout);
    let lines: Vec<&str> = stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), 3, "two settled rows + one verdict: {stdout:?}");
    /// Exactly one real `ui/elapsed` token: `<1ms`, `\d+ms`, or `\d+\.\ds`.
    fn is_timing(token: &str) -> bool {
        if token == "<1ms" {
            return true;
        }
        if let Some(ms) = token.strip_suffix("ms") {
            return !ms.is_empty() && ms.bytes().all(|byte| byte.is_ascii_digit());
        }
        let Some(seconds) = token.strip_suffix('s') else {
            return false;
        };
        let Some((whole, fraction)) = seconds.split_once('.') else {
            return false;
        };
        !whole.is_empty()
            && whole.bytes().all(|byte| byte.is_ascii_digit())
            && fraction.len() == 1
            && fraction.bytes().all(|byte| byte.is_ascii_digit())
    }
    for (line, prefix) in [
        (lines[0], "✓ [1/2] stop    jello  done  pods stopped  "),
        (
            lines[1],
            "✓ [2/2] delete  jello  done  project + world data  ",
        ),
    ] {
        let timing = line
            .strip_prefix(prefix)
            .unwrap_or_else(|| panic!("the settled row shape: {line:?}"));
        let tokens: Vec<&str> = timing.split_whitespace().collect();
        assert_eq!(tokens.len(), 1, "only the timing cell may follow: {line:?}");
        assert!(is_timing(tokens[0]), "real elapsed grammar: {line:?}");
    }
    assert!(
        lines[2].starts_with("✓ Dropped jello (") && lines[2].ends_with(')'),
        "one verdict: {:?}",
        lines[2]
    );

    // The same plan in the machine transcript: one `plan` frame, four stepped frames, summary last.
    let fork = lab.run(&["fork", "jello", "--json"]);
    let _ = lab.json(&fork, "fork jello again");
    let drop = lab.run(&["drop", "jello", "--json"]);
    let frames = lab.frames(&drop, "drop jello --json");
    let summary = frames.last().expect("drop --json summary");
    assert_eq!(summary["dropped"], "jello", "{summary}");
    assert!(summary["elapsed_ms"].as_u64().is_some(), "{summary}");
    let plan = frames
        .iter()
        .find(|frame| frame["event"] == "plan")
        .expect("drop must announce one plan");
    assert_eq!(plan["total"], 2, "{plan}");
    assert_eq!(plan["rows"].as_array().map(Vec::len), Some(2), "{plan}");
    let phases: Vec<&serde_json::Value> = frames
        .iter()
        .filter(|frame| matches!(frame["event"].as_str(), Some("started" | "finished")))
        .collect();
    assert_eq!(phases.len(), 4, "{frames:?}");
    for (frame, (step, kind)) in
        phases
            .iter()
            .zip([(1, "stop"), (1, "stop"), (2, "delete"), (2, "delete")])
    {
        assert_eq!(frame["step"], step, "{frame}");
        assert_eq!(frame["total"], 2, "{frame}");
        assert_eq!(frame["kind"], kind, "{frame}");
        assert_eq!(frame["name"], "jello", "{frame}");
    }

    // An unreachable CLI control plane (the daemon socket path is not a directory) exits 1 with
    // exactly one remedy and opens no rows; this proves the client framing, not a daemon stop.
    let fork = lab.run(&["fork", "jello", "--json"]);
    let _ = lab.json(&fork, "fork jello before the dead control plane");
    let dead = lab.state_home.join("dead-runtime-dir");
    fs::write(&dead, "a regular file, never a runtime directory\n")
        .expect("write the dead runtime placeholder");
    let unreachable_control_plane = Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .args(["drop", "jello"])
        .current_dir(&lab.project)
        .env("NO_COLOR", "1")
        .env("XDG_RUNTIME_DIR", &dead)
        .env("XDG_STATE_HOME", &lab.state_home)
        .env("TERM", "dumb")
        .output_explained("run slipfork drop without a control plane");
    assert_eq!(
        unreachable_control_plane.status.code(),
        Some(1),
        "{unreachable_control_plane:?}"
    );
    let stderr = String::from_utf8_lossy(&unreachable_control_plane.stderr);
    assert_eq!(stderr.matches("next:").count(), 1, "{stderr}");
    let stdout = String::from_utf8_lossy(&unreachable_control_plane.stdout);
    assert!(
        !stdout.contains("delete") && !stdout.contains("ms") && !stdout.contains("Dropped"),
        "an unreachable control plane must open zero rows: {stdout:?}"
    );
    assert!(
        !unreachable_control_plane.stdout.contains(&0x1b),
        "{stdout:?}"
    );

    let drop = lab.run(&["drop", "jello"]);
    assert!(
        drop.status.success(),
        "{}",
        String::from_utf8_lossy(&drop.stderr)
    );
    // Commits that exist only in a fork: `drop` refuses them and prints one git command that stores
    // them in the project. Running that command makes a plain `drop` succeed; `-f` still discards.
    let kept = lab.run(&["fork", "keep", "--json"]);
    let _ = lab.json(&kept, "fork keep");
    let keep_dir = lab.project.join(".forks").join("keep");
    let kept_sha = commit_in_fork(&keep_dir, "only-in-fork.txt", "only in the fork");

    let refused = lab.run(&["drop", "keep"]);
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    let stderr = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(
        stderr.contains("fork `keep` has commits that exist only in it: branch keep (1 commit)"),
        "{stderr}"
    );
    assert_eq!(stderr.matches("next:").count(), 1, "{stderr}");
    let next = stderr
        .lines()
        .find_map(|line| line.trim().strip_prefix("next: "))
        .unwrap_or_else(|| panic!("the refusal names one git command: {stderr}"))
        .to_owned();
    assert!(next.starts_with("git -C "), "{next}");

    let refused_json = lab.run(&["drop", "keep", "--json"]);
    assert_eq!(refused_json.status.code(), Some(1), "{refused_json:?}");
    let error = String::from_utf8_lossy(&refused_json.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|frame| frame["error"].is_object())
        .unwrap_or_else(|| panic!("a refused drop emits one error object: {refused_json:?}"));
    assert_eq!(error["error"]["code"], "fork-only-commits", "{error}");
    assert_eq!(error["error"]["next"], next.as_str(), "{error}");

    let in_fork = git_in(&keep_dir, &["cat-file", "-t", &kept_sha]);
    assert!(in_fork.status.success(), "a refused drop keeps the commit");
    let rescue = Command::new("sh")
        .arg("-c")
        .arg(&next)
        .output()
        .expect("run the printed command");
    assert!(
        rescue.status.success(),
        "the printed command must work: {}",
        String::from_utf8_lossy(&rescue.stderr)
    );
    let in_project = git_in(&lab.project, &["cat-file", "-t", &kept_sha]);
    assert_eq!(String::from_utf8_lossy(&in_project.stdout).trim(), "commit");
    let branches = git_in(&lab.project, &["branch", "--list", "slipfork/keep/keep"]);
    assert!(
        String::from_utf8_lossy(&branches.stdout).contains("slipfork/keep/keep"),
        "the rescue branch is named in the project"
    );
    let dropped = lab.run(&["drop", "keep"]);
    assert!(
        dropped.status.success(),
        "{}",
        String::from_utf8_lossy(&dropped.stderr)
    );
    assert!(!keep_dir.exists(), "the fork checkout is removed");
    let still = git_in(&lab.project, &["cat-file", "-t", &kept_sha]);
    assert_eq!(String::from_utf8_lossy(&still.stdout).trim(), "commit");

    // `-f` still discards a fork whose commits exist only in it: the project never gets them.
    let forced = lab.run(&["fork", "keep2", "--json"]);
    let _ = lab.json(&forced, "fork keep2");
    let forced_dir = lab.project.join(".forks").join("keep2");
    let forced_sha = commit_in_fork(&forced_dir, "forced.txt", "forced only");
    let forced_drop = lab.run(&["drop", "keep2", "-f", "--json"]);
    let summary = lab.json(&forced_drop, "drop keep2 -f --json");
    assert_eq!(summary["dropped"], "keep2", "{summary}");
    assert!(!forced_dir.exists(), "the forced fork checkout is removed");
    let lost = git_in(&lab.project, &["cat-file", "-t", &forced_sha]);
    assert!(
        !lost.status.success(),
        "-f discards commits only the fork held"
    );

    lab.daemons.0.assert_none_left();
}

/// One commit in a fork's checkout, authored by the test; returns the commit's full sha.
fn commit_in_fork(directory: &Path, file: &str, message: &str) -> String {
    fs::write(directory.join(file), format!("{message}\n")).expect("write the fork's file");
    for args in [&["add", file][..], &["commit", "-q", "-m", message][..]] {
        let status = Command::new(require_tool("git"))
            .arg("-C")
            .arg(directory)
            .args(args)
            .env("GIT_AUTHOR_NAME", "slipfork test")
            .env("GIT_AUTHOR_EMAIL", "test@slipfork.invalid")
            .env("GIT_COMMITTER_NAME", "slipfork test")
            .env("GIT_COMMITTER_EMAIL", "test@slipfork.invalid")
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }
    String::from_utf8_lossy(&git_in(directory, &["rev-parse", "HEAD"]).stdout)
        .trim()
        .to_owned()
}

fn git_in(directory: &Path, args: &[&str]) -> std::process::Output {
    Command::new(require_tool("git"))
        .arg("-C")
        .arg(directory)
        .args(args)
        .output()
        .expect("run git")
}
