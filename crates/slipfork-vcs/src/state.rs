//! The work-tree facts the owner record needs: the top of the git work tree, the checkout's HEAD
//! commit, and every path git reports as changed, each with its blob id.
//!
//! Every call here runs with fsmonitor and hooks off (`GitWorkspace::run_checked`), so a `.git` a
//! world planted cannot run a command while the owner check reads it. Outside a repository a checkout
//! is its own root with no HEAD. A checkout with no `.git` of its own inside another work tree reports
//! no HEAD and no changes, and says so with `own_git: false`: the enclosing repository's status is not
//! its state.

use std::path::{Path, PathBuf};

use crate::keep;
use crate::{GitWorkspace, VcsError};

/// One path git reports as changed, relative to the work-tree root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedPath {
    /// The path with `/` separators.
    pub path: String,
    /// The blob id of the working-tree file; `None` when it is gone or is not a regular file.
    pub blob: Option<String>,
}

/// What [`crate::VcsWorkspace::work_state`] reports for one checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkState {
    /// The top of the git work tree, or the checkout itself outside a repository.
    pub root: PathBuf,
    /// The HEAD commit; `None` for an unborn branch or a checkout with no state of its own.
    pub head: Option<String>,
    /// Every changed and untracked path; empty when the checkout has no state of its own.
    pub changed: Vec<ChangedPath>,
    /// Whether the checkout has a `.git` of its own. When it does not, `head` and `changed` say
    /// nothing about the checkout.
    pub own_git: bool,
}

impl GitWorkspace {
    /// The top of `project`'s work tree, or `project` itself outside a repository.
    pub(crate) fn work_root(&self, project: &Path) -> Result<PathBuf, VcsError> {
        let output = self.run_checked(project, &["rev-parse", "--show-toplevel"])?;
        if output.status.success() {
            let top = String::from_utf8_lossy(&output.stdout);
            return Ok(PathBuf::from(top.trim_end_matches(['\n', '\r'])));
        }
        if String::from_utf8_lossy(&output.stderr).contains("not a git repository") {
            return Ok(project.to_path_buf());
        }
        Err(VcsError::Command {
            action: "rev-parse",
            reason: Self::refusal(&output),
        })
    }

    /// The HEAD commit of the repository at `root`. `rev-parse --verify -q` exits `1` only for an
    /// unborn branch, which is `None`; any other failure means the commit cannot be read, so it is an
    /// error and never "no commits".
    fn head_sha(&self, root: &Path) -> Result<Option<String>, VcsError> {
        let output = self.run_checked(root, &["rev-parse", "--verify", "-q", "HEAD"])?;
        match output.status.code() {
            Some(0) => Ok(Some(
                String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            )),
            Some(1) => Ok(None),
            _ => Err(VcsError::Command {
                action: "rev-parse",
                reason: Self::refusal(&output),
            }),
        }
    }

    /// The work-tree state of `project`: its root, its HEAD commit, and every changed path.
    pub(crate) fn work_state(&self, project: &Path) -> Result<WorkState, VcsError> {
        let root = self.work_root(project)?;
        if !keep::has_own_git(project)? {
            return Ok(WorkState {
                root,
                head: None,
                changed: Vec::new(),
                own_git: false,
            });
        }
        let head = self.head_sha(&root)?;
        // `--no-renames` lists a staged rename as its delete and its add, so both paths are checked and
        // no source path follows an entry. `--ignore-submodules=dirty` keeps the commits a submodule
        // pointer moves to, so a staged gitlink lists; `all` hides it (git 2.47, checked by a real-git
        // test), and it still skips scanning each submodule's worktree.
        let status = self.run_checked(
            &root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--no-renames",
                "--ignore-submodules=dirty",
            ],
        )?;
        if !status.status.success() {
            return Err(VcsError::Command {
                action: "status",
                reason: Self::refusal(&status),
            });
        }
        let mut changed = Vec::new();
        for entry in status
            .stdout
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let text = String::from_utf8_lossy(entry);
            let bytes = text.as_bytes();
            // Porcelain v1 is `XY <path>`: an entry shorter than that is unreadable, never skipped.
            let (Some(worktree), Some(path)) = (bytes.get(1).copied(), text.get(3..)) else {
                return Err(VcsError::Command {
                    action: "status",
                    reason: "git printed a status entry this check cannot read".to_owned(),
                });
            };
            let path = path.to_owned();
            let blob = if worktree == b'D' || !root.join(&path).is_file() {
                None
            } else {
                Some(self.blob_of(&root, &path)?)
            };
            changed.push(ChangedPath { path, blob });
        }
        Ok(WorkState {
            root,
            head,
            changed,
            own_git: true,
        })
    }

    /// The paths the commits this checkout holds change, each once. Those are the commits its `HEAD`,
    /// branches and tags reach, minus the ones `base` reaches when there is a `base` (its first commit),
    /// the remote-tracking refs reach, and the refs of each ancestor checkout reach. With no `base`
    /// every such commit is checked. A merge is checked against all its parents, so an edit made in a
    /// merge resolution is seen. An ancestor's commit this checkout does not hold cannot be named to
    /// git, so it excludes nothing here.
    pub(crate) fn committed_changes(
        &self,
        project: &Path,
        base: Option<&str>,
        ancestors: &[PathBuf],
    ) -> Result<Vec<String>, VcsError> {
        if !keep::has_own_git(project)? {
            return Ok(Vec::new());
        }
        let root = self.work_root(project)?;
        let head = self.head_sha(&root)?;
        let mut excluded: Vec<String> = Vec::new();
        for ancestor in ancestors {
            // An ancestor with no `.git` of its own would list the enclosing repository's refs instead,
            // so it excludes nothing rather than the wrong commits.
            if !keep::has_own_git(ancestor)? {
                continue;
            }
            let refs = self.run_checked(ancestor, &["for-each-ref", "--format=%(objectname)"])?;
            if !refs.status.success() {
                return Err(VcsError::Command {
                    action: "for-each-ref",
                    reason: Self::refusal(&refs),
                });
            }
            for sha in String::from_utf8_lossy(&refs.stdout).lines().map(str::trim) {
                if sha.is_empty() || excluded.iter().any(|known| known == sha) {
                    continue;
                }
                let commit = format!("{sha}^{{commit}}");
                if self
                    .run_checked(&root, &["cat-file", "-e", commit.as_str()])?
                    .status
                    .success()
                {
                    excluded.push(sha.to_owned());
                }
            }
        }
        let local = self.run_checked(
            &root,
            &[
                "for-each-ref",
                "--count=1",
                "--format=%(refname)",
                "refs/heads",
                "refs/tags",
            ],
        )?;
        if head.is_none() && local.stdout.is_empty() {
            return Ok(Vec::new());
        }
        let mut args: Vec<&str> = vec![
            "log",
            "-z",
            "--format=",
            "--name-only",
            "--no-renames",
            "--diff-merges=combined",
        ];
        if head.is_some() {
            args.push("HEAD");
        }
        args.extend(["--branches", "--tags", "--not"]);
        if let Some(base) = base {
            args.push(base);
        }
        args.push("--remotes");
        args.extend(excluded.iter().map(String::as_str));
        let output = self.run_checked(&root, &args)?;
        if !output.status.success() {
            return Err(VcsError::Command {
                action: "log",
                reason: Self::refusal(&output),
            });
        }
        let mut paths: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for entry in output.stdout.split(|byte| *byte == 0) {
            let text = String::from_utf8_lossy(entry);
            let path = text.trim_matches('\n');
            if !path.is_empty() {
                paths.insert(path.to_owned());
            }
        }
        Ok(paths.into_iter().collect())
    }

    /// The blob id git gives the working-tree file `path` under `root`.
    fn blob_of(&self, root: &Path, path: &str) -> Result<String, VcsError> {
        let output = self.run_checked(root, &["hash-object", "--", path])?;
        if !output.status.success() {
            return Err(VcsError::Command {
                action: "hash-object",
                reason: Self::refusal(&output),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
}
