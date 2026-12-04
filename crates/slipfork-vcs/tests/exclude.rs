//! `ensure_excludes` against real git on real disk under `/var/tmp`: no mocks, no stubs.
//!
//! The journey is the one `up` performs: add both project directories once, leave a second call
//! a no-op, skip what the work tree already ignores, anchor a project below the root to its own
//! prefix, follow a linked worktree to the shared exclude file, and refuse a file it cannot write.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use slipfork_vcs::{GitExclude, GitWorkspace, VcsError, VcsWorkspace};
use tempfile::TempDir;

const ENTRIES: [&str; 2] = [".slipfork", ".forks"];

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "slipfork test")
        .env("GIT_AUTHOR_EMAIL", "test@slipfork.invalid")
        .env("GIT_COMMITTER_NAME", "slipfork test")
        .env("GIT_COMMITTER_EMAIL", "test@slipfork.invalid")
        .output()
        .expect("the exclude lab needs a real `git` on PATH");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn workspace() -> GitWorkspace {
    GitWorkspace::new(Some(PathBuf::from("git")))
}

/// A real repository on disk (`/var/tmp`, never RAM `/tmp`), with `demo` as its work tree.
fn repository() -> (TempDir, PathBuf) {
    let root = tempfile::Builder::new()
        .prefix("slipfork-exclude-")
        .tempdir_in("/var/tmp")
        .expect("the exclude lab root must be writable disk");
    let repo = root.path().join("demo");
    fs::create_dir_all(&repo).expect("create the work tree");
    git(&repo, &["init", "-q"]);
    (root, repo)
}

/// The patterns in `<repo>/.git/info/exclude`, with git's default comment header skipped.
fn entries(repo: &Path) -> Vec<String> {
    fs::read_to_string(repo.join(".git/info/exclude"))
        .expect("the exclude file")
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_fresh_repo_gets_both_lines_once() {
    let (_root, repo) = repository();
    let vcs = workspace();

    assert_eq!(
        vcs.ensure_excludes(&repo, &ENTRIES).expect("writable"),
        GitExclude::Added(vec!["/.slipfork/".to_owned(), "/.forks/".to_owned()])
    );
    assert_eq!(
        vcs.ensure_excludes(&repo, &ENTRIES).expect("writable"),
        GitExclude::Unchanged
    );
    assert_eq!(entries(&repo), ["/.slipfork/", "/.forks/"]);
}

#[test]
fn an_entry_the_work_tree_already_ignores_is_skipped() {
    let (_root, repo) = repository();
    fs::write(repo.join(".gitignore"), "/.forks/\n").expect("the user's ignore rule");

    assert_eq!(
        workspace()
            .ensure_excludes(&repo, &ENTRIES)
            .expect("writable"),
        GitExclude::Added(vec!["/.slipfork/".to_owned()])
    );
    assert_eq!(entries(&repo), ["/.slipfork/"]);
    assert_eq!(
        fs::read_to_string(repo.join(".gitignore")).expect("the user's .gitignore"),
        "/.forks/\n",
        ".gitignore is never touched"
    );
}

#[test]
fn a_project_below_the_root_is_anchored_to_its_prefix() {
    let (_root, repo) = repository();
    let sub = repo.join("apps/web");
    fs::create_dir_all(&sub).expect("the nested project");

    assert_eq!(
        workspace()
            .ensure_excludes(&sub, &ENTRIES)
            .expect("writable"),
        GitExclude::Added(vec![
            "/apps/web/.slipfork/".to_owned(),
            "/apps/web/.forks/".to_owned()
        ])
    );
    assert_eq!(
        entries(&repo),
        ["/apps/web/.slipfork/", "/apps/web/.forks/"]
    );
}

#[test]
fn a_linked_worktree_writes_the_shared_exclude_file() {
    let (_root, repo) = repository();
    git(&repo, &["config", "user.email", "test@slipfork.local"]);
    git(&repo, &["config", "user.name", "Slipfork Test"]);
    git(&repo, &["commit", "--allow-empty", "-q", "-m", "seed"]);
    let linked = repo.parent().expect("the lab root").join("linked");
    let linked_str = linked.to_str().expect("utf-8 lab path");
    git(&repo, &["worktree", "add", "-q", "--detach", linked_str]);
    assert!(
        linked.join(".git").is_file(),
        "a linked worktree's `.git` is a file"
    );

    assert!(matches!(
        workspace().ensure_excludes(&linked, &ENTRIES).expect("writable"),
        GitExclude::Added(ref lines) if lines.len() == 2
    ));
    assert_eq!(entries(&repo), ["/.slipfork/", "/.forks/"]);
}

#[test]
fn a_project_outside_git_is_not_in_repo() {
    let root = tempfile::Builder::new()
        .prefix("slipfork-exclude-")
        .tempdir_in("/var/tmp")
        .expect("the exclude lab root must be writable disk");
    let plain = root.path().join("plain");
    fs::create_dir_all(&plain).expect("a plain project");

    assert_eq!(
        workspace()
            .ensure_excludes(&plain, &ENTRIES)
            .expect("outside git nothing can fail"),
        GitExclude::NotInRepo
    );
    assert!(!plain.join(".git").exists(), "no repository is created");
}

#[test]
fn a_git_refusal_other_than_not_a_repository_is_surfaced() {
    let root = tempfile::Builder::new()
        .prefix("slipfork-exclude-")
        .tempdir_in("/var/tmp")
        .expect("the exclude lab root must be writable disk");
    let file = root.path().join("not-a-directory");
    fs::write(&file, "a file, so `git -C` cannot enter it").expect("a plain file");

    assert!(
        matches!(
            workspace().ensure_excludes(&file, &ENTRIES),
            Err(VcsError::Command {
                action: "rev-parse",
                ..
            })
        ),
        "git's own refusal is an error, never a silent `NotInRepo`"
    );
}

#[test]
fn an_exclude_path_that_cannot_be_read_is_refused_with_its_path() {
    let (_root, repo) = repository();
    let exclude = repo.join(".git/info/exclude");
    fs::remove_file(&exclude).expect("the default exclude file");
    fs::create_dir(&exclude).expect("a directory where the file belongs");

    let error = workspace()
        .ensure_excludes(&repo, &ENTRIES)
        .expect_err("a directory is not a writable exclude file");
    match error {
        VcsError::ExcludeFile { path, reason } => {
            assert!(path.ends_with(".git/info/exclude"), "{}", path.display());
            assert!(!reason.is_empty() && !reason.contains('\n'), "{reason:?}");
        }
        other => panic!("expected the exclude refusal, got {other}"),
    }
}

#[test]
fn no_git_executable_is_unavailable() {
    let (_root, repo) = repository();

    assert!(matches!(
        GitWorkspace::new(None).ensure_excludes(&repo, &ENTRIES),
        Err(VcsError::Unavailable { .. })
    ));
}
