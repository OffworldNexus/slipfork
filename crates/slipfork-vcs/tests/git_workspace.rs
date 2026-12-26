//! Real `git` against a real repository on disk under `/var/tmp`: no mocks, no scripted stubs.
//!
//! The journey is the one the daemon performs: read the branch, dirty the checkout, clean it again,
//! switch to an existing branch, then create a new one.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use slipfork_vcs::{Dirty, GitWorkspace, OnlyHolder, VcsError, VcsWorkspace};

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("the vcs lab needs a real `git` on PATH");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn workspace() -> GitWorkspace {
    GitWorkspace::new(Some(PathBuf::from("git")))
}

/// A real repository on disk (`/var/tmp`, never RAM `/tmp`) with one commit on `main`.
fn repository() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::Builder::new()
        .prefix("slipfork-vcs-")
        .tempdir_in("/var/tmp")
        .expect("the vcs lab root must be writable disk");
    let project = root.path().join("demo");
    fs::create_dir_all(&project).expect("create the checkout");
    git(&project, &["init", "-b", "main"]);
    git(&project, &["config", "user.email", "test@slipfork.local"]);
    git(&project, &["config", "user.name", "Slipfork Test"]);
    fs::write(project.join("README.md"), "lab\n").expect("write the seed file");
    git(&project, &["add", "README.md"]);
    git(&project, &["commit", "-m", "seed"]);
    (root, project)
}

/// A checkout copied the way the daemon forks one: its `.git`, a directory or a linked worktree's
/// `gitdir:` file, comes along unchanged.
fn copy_checkout(from: &Path, to: &Path) {
    let status = Command::new("cp")
        .arg("-a")
        .arg(from)
        .arg(to)
        .status()
        .expect("cp must run");
    assert!(status.success(), "cp -a {from:?} {to:?} failed");
}

fn commit_file(directory: &Path, file: &str, message: &str) -> String {
    fs::write(directory.join(file), format!("{message}\n")).expect("write the commit's file");
    git(directory, &["add", file]);
    git(directory, &["commit", "-q", "-m", message]);
    head_of(directory, "HEAD")
}

fn head_of(directory: &Path, reference: &str) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["rev-parse", reference])
        .output()
        .expect("run git rev-parse");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn a_plain_fork_keeps_its_branch_commits_until_the_printed_command_stores_them() {
    let (root, parent) = repository();
    let fork = root.path().join("fork");
    copy_checkout(&parent, &fork);
    git(&fork, &["switch", "-c", "feat"]);
    let sha = commit_file(&fork, "work.txt", "work");
    // The parent already has `slipfork/fork/feat`: the rescue must step around it, never move it.
    let main = head_of(&parent, "HEAD");
    git(&parent, &["branch", "slipfork/fork/feat", main.as_str()]);
    let workspace = workspace();

    let only = workspace
        .fork_only_commits(&fork, &parent, "fork")
        .expect("both repositories answer");
    assert_eq!(only.total, 1, "{only:?}");
    assert_eq!(
        only.holders,
        vec![OnlyHolder {
            label: "branch feat".to_owned(),
            commits: 1,
        }]
    );
    assert!(only.rescue.starts_with("git -C '"), "{}", only.rescue);
    assert!(
        only.rescue
            .ends_with("'refs/heads/feat:refs/heads/slipfork/fork/feat-2'"),
        "{}",
        only.rescue
    );

    let output = Command::new("sh")
        .arg("-c")
        .arg(&only.rescue)
        .output()
        .expect("sh must run");
    assert!(
        output.status.success(),
        "the printed command must work: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(head_of(&parent, "slipfork/fork/feat"), main);
    assert_eq!(head_of(&parent, "slipfork/fork/feat-2"), sha);
    assert!(
        workspace
            .fork_only_commits(&fork, &parent, "fork")
            .expect("both repositories answer")
            .is_empty(),
        "stored commits are no longer fork-only"
    );

    // A parent that cannot be asked fails closed: it never reads as "nothing to keep".
    assert!(
        workspace
            .fork_only_commits(&fork, &root.path().join("missing"), "fork")
            .is_err()
    );
}

#[test]
fn a_linked_worktree_fork_keeps_branch_commits_and_names_only_its_detached_head() {
    let (root, parent) = repository();
    let worktree = root.path().join("wt");
    git(
        &parent,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wtb",
            worktree.to_str().expect("utf-8 path"),
        ],
    );
    let fork = root.path().join("fork");
    copy_checkout(&worktree, &fork);
    git(&fork, &["switch", "-c", "feat"]);
    commit_file(&fork, "work.txt", "work");
    git(&fork, &["switch", "-q", "--detach"]);
    let detached = commit_file(&fork, "detached.txt", "detached");

    // The parent is the main checkout: a linked fork shares its object store and branch refs, so the
    // `feat` branch is already a parent ref and only the detached commit is fork-only.
    let only = workspace()
        .fork_only_commits(&fork, &parent, "fork")
        .expect("both repositories answer");
    assert_eq!(
        only.holders,
        vec![OnlyHolder {
            label: "detached HEAD".to_owned(),
            commits: 1,
        }],
        "{only:?}"
    );
    assert_eq!(only.total, 1);
    assert!(
        only.rescue
            .ends_with("'HEAD:refs/heads/slipfork/fork/detached'"),
        "{}",
        only.rescue
    );
    assert_eq!(head_of(&fork, "HEAD"), detached);
}

/// `git` on `directory`, returning its trimmed stdout.
fn git_stdout(directory: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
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

/// Stashes one edit to the tracked seed file, so the checkout is clean again.
fn stash_note(directory: &Path, note: &str) {
    fs::write(directory.join("README.md"), format!("{note}\n")).expect("write the note");
    git(directory, &["stash", "-q"]);
}

#[test]
fn a_fork_without_its_own_git_holds_no_commits_and_an_unreadable_one_fails_closed() {
    let (root, parent) = repository();
    let plain = root.path().join("plain");
    fs::create_dir_all(&plain).expect("create the plain fork");
    fs::write(plain.join("notes.txt"), "work\n").expect("write the work");
    let only = workspace()
        .fork_only_commits(&plain, &parent, "plain")
        .expect("no `.git` of its own means no commits");
    assert!(only.is_empty(), "{only:?}");

    // A `.git` that git cannot read is an error, never a fork with nothing to keep.
    let broken = root.path().join("broken");
    fs::create_dir_all(&broken).expect("create the broken fork");
    fs::write(broken.join(".git"), "gitdir: /nonexistent\n").expect("write a broken `.git`");
    assert!(
        workspace()
            .fork_only_commits(&broken, &parent, "broken")
            .is_err()
    );
}

#[test]
fn an_older_fork_stash_entry_is_stored_by_the_printed_command_and_the_parents_are_not_refused() {
    let (root, parent) = repository();
    // The parent's own two stash entries are copied into the fork and must stay kept.
    stash_note(&parent, "parent one");
    stash_note(&parent, "parent two");
    let fork = root.path().join("fork");
    copy_checkout(&parent, &fork);
    commit_file(&fork, "work.txt", "fork work");
    stash_note(&fork, "fork one");
    stash_note(&fork, "fork two");

    let only = workspace()
        .fork_only_commits(&fork, &parent, "fork")
        .expect("both repositories answer");
    let labels: Vec<&str> = only
        .holders
        .iter()
        .map(|holder| holder.label.as_str())
        .collect();
    assert_eq!(
        labels,
        vec!["branch main", "stash@{0}", "stash@{1}"],
        "{only:?}"
    );
    // `stash@{1}` is the older entry: no ref names it, so the rescue fetches it by its commit.
    let older = git_stdout(&fork, &["stash", "list", "--format=%H"])
        .lines()
        .nth(1)
        .expect("the older fork stash")
        .to_owned();
    assert!(
        only.rescue
            .contains(&format!("'{older}:refs/heads/slipfork/fork/stash-1'")),
        "{}",
        only.rescue
    );

    let output = Command::new("sh")
        .arg("-c")
        .arg(&only.rescue)
        .output()
        .expect("sh must run");
    assert!(
        output.status.success(),
        "the printed command must work: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(git_stdout(&parent, &["cat-file", "-t", &older]), "commit");
    assert_eq!(head_of(&parent, "refs/heads/slipfork/fork/stash-1"), older);
    assert_eq!(
        git_stdout(&parent, &["stash", "list", "--format=%H"])
            .lines()
            .count(),
        2,
        "the rescue never touches the parent's own stash list"
    );
    assert!(
        workspace()
            .fork_only_commits(&fork, &parent, "fork")
            .expect("both repositories answer")
            .is_empty(),
        "stored commits are no longer fork-only"
    );
}

#[test]
fn a_fork_commit_only_a_tag_names_is_stored_under_a_parent_tag() {
    let (root, parent) = repository();
    let fork = root.path().join("fork");
    copy_checkout(&parent, &fork);
    git(&fork, &["switch", "-c", "tmp"]);
    let sha = commit_file(&fork, "release.txt", "release");
    git(&fork, &["tag", "-a", "rel", "-m", "release"]);
    git(&fork, &["switch", "main"]);
    git(&fork, &["branch", "-D", "tmp"]);

    let only = workspace()
        .fork_only_commits(&fork, &parent, "fork")
        .expect("both repositories answer");
    assert_eq!(
        only.holders,
        vec![OnlyHolder {
            label: "tag rel".to_owned(),
            commits: 1,
        }],
        "{only:?}"
    );
    assert!(
        only.rescue
            .ends_with("'refs/tags/rel:refs/tags/slipfork/fork/rel'"),
        "{}",
        only.rescue
    );
    let output = Command::new("sh")
        .arg("-c")
        .arg(&only.rescue)
        .output()
        .expect("sh must run");
    assert!(
        output.status.success(),
        "the printed command must work: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        git_stdout(
            &parent,
            &["rev-parse", "refs/tags/slipfork/fork/rel^{commit}"]
        ),
        sha
    );
}

#[test]
fn branch_switch_and_dirtiness_track_a_real_checkout() {
    let (root, project) = repository();
    let workspace = workspace();

    assert_eq!(workspace.branch(&project).expect("branch"), "main");
    assert_eq!(workspace.dirtiness(&project).expect("clean"), Dirty::Clean);

    // An untracked file is dirty work; committing it makes the checkout clean again.
    fs::write(project.join("dirty.txt"), "bytes\n").expect("write the dirty marker");
    assert_eq!(workspace.dirtiness(&project).expect("dirty"), Dirty::Dirty);
    git(&project, &["add", "dirty.txt"]);
    git(&project, &["commit", "-m", "dirty"]);
    assert_eq!(workspace.dirtiness(&project).expect("clean"), Dirty::Clean);

    // An existing branch switches without creating a second one.
    git(&project, &["branch", "feat-existing"]);
    workspace
        .switch(&project, "feat-existing")
        .expect("switch existing");
    assert_eq!(workspace.branch(&project).expect("branch"), "feat-existing");

    // A branch the parent never had is created in the fork checkout.
    workspace.switch(&project, "feat-new").expect("switch new");
    assert_eq!(workspace.branch(&project).expect("branch"), "feat-new");

    // A checkout that never materialised is clean, so `drop` never refuses it.
    let absent = root.path().join("absent");
    assert_eq!(workspace.dirtiness(&absent).expect("absent"), Dirty::Clean);

    // A detached HEAD is a typed one-line refusal, never a `git` transcript.
    git(&project, &["checkout", "--detach", "HEAD"]);
    let error = workspace.branch(&project).expect_err("detached HEAD");
    assert!(matches!(error, VcsError::NoBranch { .. }), "{error:?}");
    let message = error.to_string();
    assert_eq!(message.lines().count(), 1, "{message}");
    assert!(message.contains("detached HEAD"), "{message}");
}

#[test]
fn a_conflicting_untracked_file_turns_switch_into_a_typed_refusal() {
    let (_root, project) = repository();
    let workspace = workspace();
    git(&project, &["checkout", "-b", "feat-conflict"]);
    fs::write(project.join("conflict.txt"), "from the branch\n").expect("branch file");
    git(&project, &["add", "conflict.txt"]);
    git(&project, &["commit", "-m", "conflict"]);
    git(&project, &["checkout", "main"]);
    fs::write(project.join("conflict.txt"), "untracked\n").expect("untracked file");

    let error = workspace
        .switch(&project, "feat-conflict")
        .expect_err("git refuses to overwrite the untracked file");
    assert!(matches!(error, VcsError::Switch { .. }), "{error:?}");
    let message = error.to_string();
    assert_eq!(message.lines().count(), 1, "{message}");
    assert!(message.contains("feat-conflict"), "{message}");
    assert_eq!(
        fs::read_to_string(project.join("conflict.txt")).expect("untouched file"),
        "untracked\n"
    );
}

#[test]
fn dirtiness_of_an_existing_non_repository_is_a_typed_refusal() {
    let root = tempfile::Builder::new()
        .prefix("slipfork-vcs-plain-")
        .tempdir_in("/var/tmp")
        .expect("the vcs lab root must be writable disk");
    let plain = root.path().join("plain");
    fs::create_dir_all(&plain).expect("create a plain directory");

    let error = workspace().dirtiness(&plain).expect_err("not a repository");
    assert!(
        matches!(
            error,
            VcsError::Command {
                action: "status",
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(error.to_string().lines().count(), 1, "{error}");
}

#[test]
fn a_missing_git_executable_is_typed_unavailable() {
    let (_root, project) = repository();
    let workspace = GitWorkspace::new(None);
    for error in [
        workspace.branch(&project).expect_err("branch"),
        workspace.switch(&project, "anything").expect_err("switch"),
        workspace.dirtiness(&project).expect_err("dirtiness"),
    ] {
        assert!(matches!(error, VcsError::Unavailable { .. }), "{error:?}");
        assert!(error.to_string().contains("git"), "{error}");
    }
}
