//! A plain checkout forks by copy and the source checkout is never touched.

use super::*;

pub(super) fn body() {
    let _guard = LAB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let lab = ForkLab::plain();

    let up = lab.run(&["up"]);
    assert!(
        up.status.success(),
        "up a plain checkout: {}",
        String::from_utf8_lossy(&up.stderr)
    );
    let up_out = String::from_utf8_lossy(&up.stdout);
    assert!(
        up_out.contains("✓ Ready -> http://plaindemo.localhost"),
        "the plain checkout must boot behind its own URL:\n{up_out}"
    );

    let project_before = fs::metadata(&lab.project).expect("stat the plain checkout");
    let marker_before = fs::metadata(lab.project.join("marker.txt")).expect("stat marker.txt");
    let forkfile_before = fs::metadata(lab.project.join("Forkfile")).expect("stat Forkfile");

    let fork = lab.run(&["fork", "feat-plain", "--json"]);
    assert!(
        fork.status.success(),
        "fork a plain checkout: {}",
        String::from_utf8_lossy(&fork.stderr)
    );
    let reply: serde_json::Value = String::from_utf8_lossy(&fork.stdout)
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect("fork --json must end with one summary"))
        .expect("fork --json emitted no summary");
    let fork_project = lab.project.join(".forks/feat-plain");
    assert_eq!(
        Path::new(
            reply["project"]
                .as_str()
                .expect("fork summary must report its project")
        ),
        fork_project,
        "{reply}"
    );
    assert!(
        fork_project.is_dir(),
        "a plain checkout must be copied into `.forks`: {reply}"
    );
    assert!(
        !is_subvolume_path(&fork_project).unwrap_or(true),
        "a plain checkout copy is never a subvolume"
    );
    assert!(
        fork_project.join("Forkfile").is_file(),
        "the copy must carry the Forkfile"
    );
    assert_eq!(
        fs::read_to_string(fork_project.join("marker.txt")).expect("read the copied marker"),
        "plain checkout\n",
        "the copy must carry the parent's bytes"
    );
    assert_eq!(
        fs::metadata(fork_project.join("run.sh"))
            .expect("stat the copied run.sh")
            .permissions()
            .mode()
            & 0o777,
        0o755,
        "the copy must preserve executable modes"
    );

    let project_after = fs::metadata(&lab.project).expect("restat the plain checkout");
    assert_eq!(
        (project_after.ino(), project_after.dev()),
        (project_before.ino(), project_before.dev()),
        "fork must never replace the parent checkout"
    );
    let marker_after = fs::metadata(lab.project.join("marker.txt")).expect("restat marker.txt");
    assert_eq!(
        (marker_after.ino(), marker_after.dev()),
        (marker_before.ino(), marker_before.dev()),
        "fork must never rewrite `marker.txt`"
    );
    let forkfile_after = fs::metadata(lab.project.join("Forkfile")).expect("restat Forkfile");
    assert_eq!(
        (forkfile_after.ino(), forkfile_after.dev()),
        (forkfile_before.ino(), forkfile_before.dev()),
        "fork must never rewrite `Forkfile`"
    );
    assert_eq!(
        fs::read_to_string(lab.project.join("marker.txt")).expect("reread marker.txt"),
        "plain checkout\n"
    );
    let siblings: Vec<String> = fs::read_dir(lab.project.parent().expect("scratch root"))
        .expect("read the scratch root")
        .map(|entry| {
            entry
                .expect("read a scratch entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        !siblings.iter().any(|name| name.contains(".slipfork-adopt")),
        "fork must never adopt a sibling: {siblings:?}"
    );

    let drop = lab.run(&["drop", "feat-plain", "-f"]);
    assert!(
        drop.status.success(),
        "drop the plain-copied fork: {}",
        String::from_utf8_lossy(&drop.stderr)
    );
    assert!(
        !fork_project.exists(),
        "teardown must remove the copied checkout directory"
    );
    linked_worktree(&lab);
    subfolder_fork(&lab);
    lab.daemons.0.assert_none_left();
}

/// A project in a repository subfolder (no `.git` of its own) forks with its edits intact. The fork
/// has no status of its own, so `drop` without `-f` refuses it rather than reading the enclosing
/// repository's clean status and deleting the fork's edits.
fn subfolder_fork(lab: &ForkLab) {
    let sub = lab.project.join("app");
    fs::create_dir_all(&sub).expect("create the subfolder project");
    fs::write(sub.join("Forkfile"), PLAIN_FORKFILE).expect("write the subfolder Forkfile");
    fs::write(sub.join("marker.txt"), "subfolder\n").expect("write the subfolder marker");
    git_run(&lab.project, &["add", "-A"]);
    git_run(&lab.project, &["commit", "-q", "-m", "subfolder project"]);

    let up = lab.run_in(&sub, &["up"]);
    assert!(
        up.status.success(),
        "up the subfolder project: {}",
        output_text(&up)
    );
    let fork = lab.run_in(&sub, &["fork", "feat-sub"]);
    assert!(
        fork.status.success(),
        "fork the subfolder project: {}",
        output_text(&fork)
    );
    let fork_project = sub.join(".forks/feat-sub");
    fs::write(fork_project.join("marker.txt"), "edited in fork\n").expect("edit the fork");
    fs::write(fork_project.join("notes.txt"), "untracked\n").expect("add an untracked file");
    assert_eq!(
        git_text(&lab.project, &["status", "--porcelain"]),
        "",
        "the fork's edits never show in the parent checkout"
    );

    let refused = lab.run_in(&sub, &["drop", "feat-sub"]);
    let refusal = output_text(&refused);
    assert!(
        !refused.status.success(),
        "drop without -f must refuse a fork git cannot read: {refusal}"
    );
    assert!(refusal.contains("cannot tell whether"), "{refusal}");
    assert!(refusal.contains("slipfork drop feat-sub -f"), "{refusal}");
    assert_eq!(
        fs::read_to_string(fork_project.join("marker.txt")).expect("the fork's edit"),
        "edited in fork\n"
    );
    assert!(
        fork_project.join("notes.txt").is_file(),
        "a refused drop deletes nothing"
    );

    let json = lab.run_in(&sub, &["drop", "feat-sub", "--json"]);
    assert!(
        output_text(&json).contains("fork-state-unverified"),
        "{}",
        output_text(&json)
    );

    let forced = lab.run_in(&sub, &["drop", "feat-sub", "-f"]);
    assert!(forced.status.success(), "drop -f: {}", output_text(&forced));
    assert!(!fork_project.exists(), "`-f` removes the fork's checkout");
    let down = lab.run_in(&sub, &["down"]);
    assert!(
        down.status.success(),
        "stop the subfolder project: {}",
        output_text(&down)
    );
}

fn output_text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// A linked worktree forks into a repository of its own: the fork's branch switch and commit leave
/// the worktree's branch, `HEAD` and `git status` alone, and the main checkout's branch too.
fn linked_worktree(lab: &ForkLab) {
    let worktree = lab.project.parent().expect("scratch root").join("plain-wt");
    git_run(
        &lab.project,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt-live",
            worktree.to_str().expect("utf-8 lab path"),
        ],
    );
    let up = lab.run_in(&worktree, &["up"]);
    assert!(
        up.status.success(),
        "up the linked worktree: {}",
        String::from_utf8_lossy(&up.stderr)
    );
    let worktree_head = git_text(&worktree, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let worktree_status = git_text(&worktree, &["status", "--porcelain"]);
    let main_head = git_text(&lab.project, &["rev-parse", "--abbrev-ref", "HEAD"]);

    let fork = lab.run_in(&worktree, &["fork", "feat-wt"]);
    assert!(
        fork.status.success(),
        "fork the linked worktree: {}",
        String::from_utf8_lossy(&fork.stderr)
    );
    let fork_project = worktree.join(".forks/feat-wt");
    assert_eq!(
        git_text(&fork_project, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feat-wt"
    );
    fs::write(fork_project.join("fork.txt"), "fork work\n").expect("write the fork's work");
    git_run(&fork_project, &["add", "fork.txt"]);
    git_run(&fork_project, &["commit", "-q", "-m", "fork work"]);
    git_run(&fork_project, &["switch", "-q", "wt-live"]);

    assert_eq!(
        git_text(&worktree, &["rev-parse", "--abbrev-ref", "HEAD"]),
        worktree_head,
        "the parent worktree's branch never moves"
    );
    assert_eq!(
        git_text(&worktree, &["status", "--porcelain"]),
        worktree_status,
        "the parent worktree's status never changes"
    );
    assert_eq!(
        git_text(&lab.project, &["rev-parse", "--abbrev-ref", "HEAD"]),
        main_head,
        "the main checkout's branch never moves"
    );

    // A plain `drop` refuses the commit only the fork holds, and deletes nothing.
    let refused = lab.run_in(&worktree, &["drop", "feat-wt"]);
    let refusal = output_text(&refused);
    assert!(
        !refused.status.success(),
        "drop without -f must refuse the fork-only commit: {refusal}"
    );
    assert!(
        refusal.contains("commits that exist only in it") && refusal.contains("feat-wt"),
        "{refusal}"
    );
    assert_eq!(
        git_text(
            &fork_project,
            &["rev-parse", "--verify", "refs/heads/feat-wt"]
        )
        .len(),
        40,
        "a refused drop keeps the fork's branch and its commit"
    );

    let drop = lab.run_in(&worktree, &["drop", "feat-wt", "-f"]);
    assert!(
        drop.status.success(),
        "drop the linked fork: {}",
        String::from_utf8_lossy(&drop.stderr)
    );
    let down = lab.run_in(&worktree, &["down"]);
    assert!(
        down.status.success(),
        "stop the linked worktree: {}",
        String::from_utf8_lossy(&down.stderr)
    );
}

fn git_run(directory: &Path, args: &[&str]) {
    let status = Command::new(require_tool("git"))
        .arg("-C")
        .arg(directory)
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn git_text(directory: &Path, args: &[&str]) -> String {
    let output = Command::new(require_tool("git"))
        .arg("-C")
        .arg(directory)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}
