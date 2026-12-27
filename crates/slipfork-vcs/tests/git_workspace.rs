//! Real `git` against a real repository on disk under `/var/tmp`: no mocks, no scripted stubs.
//!
//! The journey is the one the daemon performs: read the branch, dirty the checkout, clean it again,
//! switch to an existing branch, then create a new one.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use slipfork_vcs::{Dirty, GitWorkspace, OnlyHolder, VcsError, VcsWorkspace};

/// The owner check's real-git cases, folded into this binary to stay under the test-binary budget.
#[path = "git_workspace/owned_changes.rs"]
mod owned_changes;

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
fn a_linked_worktree_fork_has_its_own_git_and_never_moves_the_parent_worktree() {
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
    assert!(
        workspace()
            .privatize_git(&root.path().join("absent"), &worktree)
            .is_err(),
        "a fork without a `.git` to replace fails closed"
    );
    workspace()
        .privatize_git(&fork, &worktree)
        .expect("the fork gets a git directory of its own");
    assert!(
        fork.join(".git").is_dir(),
        "the fork's `.git` is a directory"
    );

    let parent_head = head_of(&worktree, "HEAD");
    let parent_status = git_stdout(&worktree, &["status", "--porcelain"]);
    git(&fork, &["switch", "-c", "feat"]);
    let feat = commit_file(&fork, "work.txt", "work");
    // The fork's private refs carry the parent's `wtb` too, so the fork can switch to that name.
    workspace()
        .switch(&fork, "wtb")
        .expect("the fork switches to the parent's branch name");
    git(&fork, &["switch", "-q", "--detach"]);
    let detached = commit_file(&fork, "detached.txt", "detached");

    assert_eq!(workspace().branch(&worktree).expect("branch"), "wtb");
    assert_eq!(head_of(&worktree, "HEAD"), parent_head);
    assert_eq!(
        git_stdout(&worktree, &["status", "--porcelain"]),
        parent_status
    );

    // The branch and the detached commit are fork-only: the parent keeps its own `wtb` only.
    let only = workspace()
        .fork_only_commits(&fork, &parent, "fork")
        .expect("both repositories answer");
    assert_eq!(
        only.holders,
        vec![
            OnlyHolder {
                label: "branch feat".to_owned(),
                commits: 1,
            },
            OnlyHolder {
                label: "detached HEAD".to_owned(),
                commits: 1,
            },
        ],
        "{only:?}"
    );
    assert_eq!(only.total, 2);
    assert!(
        only.rescue
            .contains("'refs/heads/feat:refs/heads/slipfork/fork/feat'"),
        "{}",
        only.rescue
    );
    assert!(
        only.rescue
            .ends_with("'HEAD:refs/heads/slipfork/fork/detached'"),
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
    assert_eq!(head_of(&parent, "slipfork/fork/feat"), feat);
    assert_eq!(head_of(&parent, "slipfork/fork/detached"), detached);
    assert!(
        workspace()
            .fork_only_commits(&fork, &parent, "fork")
            .expect("both repositories answer")
            .is_empty(),
        "stored commits are no longer fork-only"
    );
    assert_eq!(workspace().branch(&worktree).expect("branch"), "wtb");
}

#[test]
fn a_fork_of_a_linked_worktree_of_a_bare_repository_is_not_bare() {
    let (root, project) = repository();
    let bare = root.path().join("bare.git");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--bare",
            project.to_str().expect("utf-8 path"),
            bare.to_str().expect("utf-8 path"),
        ],
    );
    let worktree = root.path().join("wt");
    git(
        &bare,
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
    workspace()
        .privatize_git(&fork, &worktree)
        .expect("the fork gets a git directory of its own");

    assert_eq!(
        git_stdout(&fork, &["rev-parse", "--is-bare-repository"]),
        "false",
        "the fork's copied `core.bare` is dropped"
    );
    assert_eq!(workspace().branch(&fork).expect("branch"), "wtb");
    workspace()
        .switch(&fork, "main")
        .expect("the fork switches to a branch of the bare repository");
    assert_eq!(workspace().branch(&worktree).expect("branch"), "wtb");
    assert_eq!(
        git_stdout(&bare, &["config", "--bool", "core.bare"]),
        "true",
        "the bare repository keeps its own config"
    );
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

#[test]
fn a_project_below_a_repository_root_names_that_root_and_no_other_project_does() {
    let (root, project) = repository();
    let app = project.join("app");
    fs::create_dir_all(&app).expect("create the subfolder project");
    assert_eq!(
        workspace()
            .repository_root_above(&app)
            .expect("a subfolder"),
        Some(project.canonicalize().expect("canonical root")),
        "the enclosing repository is named"
    );
    assert_eq!(
        workspace()
            .repository_root_above(&project)
            .expect("a repository root"),
        None,
        "a repository root is not a subfolder"
    );
    let linked = root.path().join("linked");
    git(
        &project,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked-x",
            linked.to_str().expect("utf-8 path"),
        ],
    );
    assert_eq!(
        workspace()
            .repository_root_above(&linked)
            .expect("a linked worktree"),
        None,
        "a linked worktree's `.git` file makes it a root"
    );
    let loose = root.path().join("loose");
    fs::create_dir_all(&loose).expect("create a project outside any repository");
    assert_eq!(
        workspace()
            .repository_root_above(&loose)
            .expect("no repository"),
        None,
        "a project outside every repository is not a subfolder"
    );

    // An enclosing repository git cannot read is an error, never "not a subfolder": the fork refuses.
    let config = project.join(".git/config");
    let mut text = fs::read_to_string(&config).expect("read the repository config");
    text.push_str("garbage line\n");
    fs::write(&config, text).expect("corrupt the repository config");
    let error = workspace()
        .repository_root_above(&app)
        .expect_err("an unreadable enclosing repository is an error");
    assert!(
        matches!(
            error,
            VcsError::Command {
                action: "rev-parse",
                ..
            }
        ),
        "{error:?}"
    );
}

#[test]
fn a_fork_inside_an_enclosing_work_tree_is_unverified_never_clean() {
    let (_root, project) = repository();
    let app = project.join("app");
    let fork = app.join(".forks/x");
    fs::create_dir_all(&fork).expect("create the subfolder fork");
    fs::write(app.join("f.txt"), "app\n").expect("write the subfolder file");
    git(&project, &["add", "-A"]);
    git(&project, &["commit", "-q", "-m", "app"]);
    fs::write(fork.join("f.txt"), "app\n").expect("copy the fork");
    // What `up` writes: the enclosing repository excludes the fork directory from its status.
    workspace()
        .ensure_excludes(&app, &[".forks"])
        .expect("exclude the fork dir");
    fs::write(fork.join("f.txt"), "edited in the fork\n").expect("edit the fork");
    fs::write(fork.join("notes.txt"), "untracked\n").expect("add an untracked file");
    assert_eq!(
        workspace().dirtiness(&project).expect("parent"),
        Dirty::Clean,
        "the enclosing repository looks clean"
    );

    let error = workspace()
        .dirtiness(&fork)
        .expect_err("a fork git cannot read is never reported clean");
    assert!(matches!(error, VcsError::Unverified { .. }), "{error:?}");
    let message = error.to_string();
    assert_eq!(message.lines().count(), 1, "{message}");
    assert!(message.contains("cannot tell whether"), "{message}");
}

#[test]
fn a_fork_of_a_main_checkout_with_linked_worktrees_names_none_of_them() {
    let (root, project) = repository();
    let linked = root.path().join("linked");
    let linked_str = linked.to_str().expect("utf-8 path");
    git(
        &project,
        &["worktree", "add", "-q", "-b", "linked-b", linked_str],
    );
    let fork = root.path().join("fork");
    copy_checkout(&project, &fork);
    workspace()
        .privatize_git(&fork, &project)
        .expect("the fork gets a git directory of its own");

    let listed = git_stdout(&fork, &["worktree", "list", "--porcelain"]);
    assert_eq!(
        listed
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        1,
        "the fork lists only itself: {listed}"
    );
    let remove = Command::new("git")
        .arg("-C")
        .arg(&fork)
        .args(["worktree", "remove", linked_str])
        .output()
        .expect("run git");
    assert!(
        !remove.status.success(),
        "the fork must not remove the parent's linked worktree"
    );
    assert!(
        linked.join(".git").is_file(),
        "the parent's linked worktree is intact"
    );
    let parent_listed = git_stdout(&project, &["worktree", "list", "--porcelain"]);
    assert_eq!(
        parent_listed
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        2,
        "the parent keeps its own registry: {parent_listed}"
    );
}
/// The head commit, the changed paths sorted, and each blob id match what git itself reports.
#[test]
fn work_state_reports_the_head_and_each_changed_path_with_its_blob() {
    let (_dir, root) = repository();
    commit_file(&root, "notes.txt", "notes");
    let head = head_of(&root, "HEAD");
    fs::write(root.join("README.md"), "edited\n").expect("edit the tracked file");
    fs::write(root.join("new.txt"), "fresh\n").expect("new file");
    fs::remove_file(root.join("notes.txt")).expect("remove the tracked file");

    let state = workspace().work_state(&root).expect("work state");
    assert_eq!(state.root, fs::canonicalize(&root).expect("canonical root"));
    assert_eq!(state.head.as_deref(), Some(head.as_str()));

    let mut changed: Vec<(String, Option<String>)> = state
        .changed
        .into_iter()
        .map(|entry| (entry.path, entry.blob))
        .collect();
    changed.sort();
    assert_eq!(
        changed,
        vec![
            (
                "README.md".to_owned(),
                Some(git_stdout(&root, &["hash-object", "--", "README.md"]))
            ),
            (
                "new.txt".to_owned(),
                Some(git_stdout(&root, &["hash-object", "--", "new.txt"]))
            ),
            ("notes.txt".to_owned(), None),
        ]
    );
}

/// A checkout inside another repository, with no `.git` of its own, reports the enclosing root but
/// no HEAD and no changes: the enclosing status is not its state.
#[test]
fn a_subfolder_checkout_without_its_own_git_reports_the_enclosing_root_only() {
    let (_dir, root) = repository();
    let sub = root.join("sub");
    fs::create_dir_all(&sub).expect("sub dir");
    fs::write(sub.join("edit.txt"), "edited\n").expect("sub file");

    let state = workspace().work_state(&sub).expect("work state");
    assert_eq!(state.root, fs::canonicalize(&root).expect("canonical root"));
    assert!(state.head.is_none());
    assert!(state.changed.is_empty());
    assert_eq!(
        workspace().work_root(&sub).expect("root"),
        fs::canonicalize(&root).expect("canonical root")
    );
}

/// Outside any repository the checkout is its own root, with no HEAD and no changes.
#[test]
fn a_directory_outside_a_repository_is_its_own_root() {
    let root = tempfile::Builder::new()
        .prefix("slipfork-vcs-plain-")
        .tempdir_in("/var/tmp")
        .expect("the vcs lab root must be writable disk");
    let plain = root.path().join("plain");
    fs::create_dir_all(&plain).expect("plain dir");

    let state = workspace().work_state(&plain).expect("work state");
    assert_eq!(state.root, plain);
    assert!(state.head.is_none());
    assert!(state.changed.is_empty());
}
