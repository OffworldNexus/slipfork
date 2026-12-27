//! The owner check against real `git` on disk under `/var/tmp`: no mocks. Each test builds the
//! repository state an edit leaves behind (a staged rename, a gitlink, a merge resolution, a planted
//! `fsmonitor`, a dangling link) and asserts the check refuses or reports it, never allows it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use slipfork_vcs::{Baseline, CodeOwners, GitWorkspace, OwnedFork, VcsError, VcsWorkspace};

fn git(dir: &Path, args: &[&str]) {
    let output = git_output(dir, args);
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_output(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Slipfork Test")
        .env("GIT_AUTHOR_EMAIL", "test@slipfork.local")
        .env("GIT_COMMITTER_NAME", "Slipfork Test")
        .env("GIT_COMMITTER_EMAIL", "test@slipfork.local")
        .output()
        .expect("the owner check needs a real `git` on PATH")
}

fn head_of(dir: &Path) -> String {
    let output = git_output(dir, &["rev-parse", "HEAD"]);
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn workspace() -> GitWorkspace {
    GitWorkspace::new(Some(PathBuf::from("git")))
}

/// A real repository on disk with one commit on `main`: `owned.txt` (owned by `@acme/platform`),
/// `free.txt`, and `docs/a.md` (owned by `@acme/docs`). Returns the directory holding it and its root.
fn repository() -> (tempfile::TempDir, PathBuf) {
    let holder = tempfile::Builder::new()
        .prefix("slipfork-owned-")
        .tempdir_in("/var/tmp")
        .expect("the owner lab must be writable disk");
    let project = holder.path().join("demo");
    fs::create_dir_all(project.join("docs")).expect("create the checkout");
    git(&project, &["init", "-q", "-b", "main"]);
    fs::write(project.join("owned.txt"), "owned\n").expect("write owned.txt");
    fs::write(project.join("free.txt"), "free\n").expect("write free.txt");
    fs::write(project.join("docs/a.md"), "doc\n").expect("write docs/a.md");
    git(&project, &["add", "--", "."]);
    git(&project, &["commit", "-q", "-m", "base"]);
    (holder, project)
}

fn owners(identities: &[&str]) -> OwnedFork {
    OwnedFork::new(
        Some(CodeOwners::parse(
            ".github/CODEOWNERS",
            "/owned.txt @acme/platform\n/docs/* @acme/docs\n",
        )),
        identities.iter().map(|id| (*id).to_owned()).collect(),
        Baseline::default(),
    )
}

fn changed_paths(project: &Path) -> Vec<String> {
    workspace()
        .work_state(project)
        .expect("read the work state")
        .changed
        .into_iter()
        .map(|change| change.path)
        .collect()
}

#[test]
fn a_staged_rename_lists_the_owned_source_path() {
    let (_holder, project) = repository();
    git(&project, &["mv", "owned.txt", "renamed.txt"]);
    let paths = changed_paths(&project);
    assert!(
        paths.iter().any(|path| path == "owned.txt"),
        "the renamed-away owned path must be listed, not hidden by the rename: {paths:?}"
    );
    assert!(paths.iter().any(|path| path == "renamed.txt"));
}

#[test]
fn a_staged_gitlink_still_lists() {
    let (_holder, project) = repository();
    let commit = head_of(&project);
    git(
        &project,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{commit},sub"),
        ],
    );
    assert!(
        changed_paths(&project).iter().any(|path| path == "sub"),
        "a staged submodule pointer must be listed even with submodules ignored"
    );
}

#[test]
fn an_edit_made_in_a_merge_resolution_is_a_committed_change() {
    let (_holder, project) = repository();
    let base = head_of(&project);
    git(&project, &["switch", "-q", "-c", "other"]);
    fs::write(project.join("owned.txt"), "other\n").expect("edit on the other branch");
    git(&project, &["commit", "-q", "-am", "other"]);
    git(&project, &["switch", "-q", "main"]);
    fs::write(project.join("owned.txt"), "main\n").expect("edit on main");
    git(&project, &["commit", "-q", "-am", "main"]);
    let merged = git_output(&project, &["merge", "--no-edit", "other"]);
    assert!(!merged.status.success(), "the two edits must conflict");
    fs::write(project.join("owned.txt"), "resolved\n").expect("resolve the conflict");
    fs::write(project.join("free.txt"), "resolved free\n").expect("edit a file in the merge");
    git(&project, &["add", "--", "owned.txt", "free.txt"]);
    git(&project, &["commit", "-q", "--no-edit"]);

    let paths = workspace()
        .committed_paths(&project, Some(&base), &[])
        .expect("read the committed paths");
    assert!(
        paths.iter().any(|path| path == "free.txt"),
        "a merge resolution's own edit must be checked against every parent: {paths:?}"
    );
}

#[test]
fn a_baseline_without_a_head_checks_every_commit() {
    let (_holder, project) = repository();
    let paths = workspace()
        .committed_paths(&project, None, &[])
        .expect("read the committed paths");
    assert!(
        paths.iter().any(|path| path == "owned.txt"),
        "with no base every commit is checked, the first one included: {paths:?}"
    );
}

#[test]
fn a_repository_without_commits_has_no_head_and_no_committed_paths() {
    let holder = tempfile::Builder::new()
        .prefix("slipfork-unborn-")
        .tempdir_in("/var/tmp")
        .expect("the owner lab must be writable disk");
    let project = holder.path().join("empty");
    fs::create_dir_all(&project).expect("create the checkout");
    git(&project, &["init", "-q", "-b", "main"]);
    let state = workspace()
        .work_state(&project)
        .expect("read the work state");
    assert!(state.own_git && state.head.is_none());
    let paths = workspace()
        .committed_paths(&project, None, &[])
        .expect("an unborn repository is not an error");
    assert!(paths.is_empty());
}

#[test]
fn a_remote_tracking_ref_excludes_the_commits_it_reaches() {
    let (_holder, project) = repository();
    let base = head_of(&project);
    git(&project, &["switch", "-q", "-c", "feat"]);
    fs::write(project.join("owned.txt"), "fetched\n").expect("edit on feat");
    git(&project, &["commit", "-q", "-am", "fetched"]);
    let fetched = head_of(&project);
    git(&project, &["switch", "-q", "main"]);
    git(&project, &["branch", "-q", "-D", "feat"]);
    git(
        &project,
        &["update-ref", "refs/remotes/origin/feat", &fetched],
    );
    let paths = workspace()
        .committed_paths(&project, Some(&base), &[])
        .expect("read the committed paths");
    assert!(
        !paths.iter().any(|path| path == "owned.txt"),
        "a commit the remote-tracking refs reach is not the fork's: {paths:?}"
    );
}

#[test]
fn an_ancestor_without_its_own_git_excludes_nothing() {
    let (_holder, project) = repository();
    let base = head_of(&project);
    git(&project, &["switch", "-q", "-c", "feat"]);
    fs::write(project.join("owned.txt"), "feat\n").expect("edit on feat");
    git(&project, &["commit", "-q", "-am", "feat"]);
    git(&project, &["switch", "-q", "main"]);
    let plain = project.join("plain");
    fs::create_dir_all(&plain).expect("a folder with no git of its own");
    let paths = workspace()
        .committed_paths(&project, Some(&base), std::slice::from_ref(&plain))
        .expect("read the committed paths");
    assert!(
        paths.iter().any(|path| path == "owned.txt"),
        "the enclosing repository's refs must not excuse the fork's commit: {paths:?}"
    );
}

#[test]
fn a_fork_with_no_git_of_its_own_is_an_error_not_clean() {
    let (_holder, project) = repository();
    let plain = project.join("plain");
    fs::create_dir_all(&plain).expect("a folder with no git of its own");
    let refused = owners(&[]).changed(&workspace(), &plain, &[]);
    assert!(
        matches!(refused, Err(VcsError::Unverified { .. })),
        "a checkout whose edits cannot be read must be refused, not allowed: {refused:?}"
    );
}

#[test]
fn a_dangling_link_is_refused_even_when_nothing_owns_its_name() {
    let (_holder, project) = repository();
    std::os::unix::fs::symlink("nowhere", project.join("dangling")).expect("plant a dangling link");
    let verdict = owners(&[])
        .named(&workspace(), &project, &project, Path::new("dangling"))
        .expect("name the link");
    assert!(!verdict.writable, "a dangling link is refused: {verdict:?}");
}

#[test]
fn a_folder_with_an_owned_file_beneath_is_refused_until_the_owner_is_held() {
    let (_holder, project) = repository();
    let refused = owners(&[])
        .named(&workspace(), &project, &project, Path::new("docs"))
        .expect("name the folder");
    assert!(
        !refused.writable,
        "docs holds a file @acme/docs owns: {refused:?}"
    );
    assert_eq!(refused.owners, vec!["@acme/docs".to_owned()]);

    let held = owners(&["@acme/docs"])
        .named(&workspace(), &project, &project, Path::new("docs"))
        .expect("name the folder");
    assert!(
        held.writable,
        "the owner is held, so the folder is writable"
    );
}

#[test]
fn the_root_is_refused_when_an_owned_file_lies_anywhere_in_it() {
    let (_holder, project) = repository();
    let root = owners(&[])
        .named(&workspace(), &project, &project, Path::new("."))
        .expect("name the root");
    assert!(!root.writable, "the root holds owned.txt: {root:?}");
    assert!(root.owners.iter().any(|owner| owner == "@acme/platform"));
}

#[test]
fn status_never_runs_a_command_the_repository_planted() {
    let (_holder, project) = repository();
    let marker = project.parent().expect("the holder").join("fsmonitor-ran");
    git(
        &project,
        &[
            "config",
            "core.fsmonitor",
            &format!("touch {}", marker.display()),
        ],
    );
    changed_paths(&project);
    assert!(
        !marker.exists(),
        "the owner check must not run a fsmonitor the repository configured"
    );
}
