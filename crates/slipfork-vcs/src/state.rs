//! The work-tree facts the owner record needs: the top of the git work tree, the checkout's HEAD
//! commit, and every path git reports as changed, each with its blob id.
//!
//! Outside a repository a checkout is its own root with no HEAD. A checkout with no `.git` of its own
//! inside another work tree reports no HEAD and no changes: the enclosing repository's status is not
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
}

impl GitWorkspace {
    /// The top of `project`'s work tree, or `project` itself outside a repository.
    pub(crate) fn work_root(&self, project: &Path) -> Result<PathBuf, VcsError> {
        let output = self.run(project, &["rev-parse", "--show-toplevel"])?;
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

    /// The work-tree state of `project`: its root, its HEAD commit, and every changed path.
    pub(crate) fn work_state(&self, project: &Path) -> Result<WorkState, VcsError> {
        let root = self.work_root(project)?;
        if !keep::has_own_git(project)? {
            return Ok(WorkState {
                root,
                head: None,
                changed: Vec::new(),
            });
        }
        let commit = self.run(&root, &["rev-parse", "--verify", "-q", "HEAD"])?;
        let head = commit
            .status
            .success()
            .then(|| String::from_utf8_lossy(&commit.stdout).trim().to_owned());
        let status = self.run(
            &root,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        )?;
        if !status.status.success() {
            return Err(VcsError::Command {
                action: "status",
                reason: Self::refusal(&status),
            });
        }
        let mut changed = Vec::new();
        let mut entries = status
            .stdout
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty());
        while let Some(entry) = entries.next() {
            let text = String::from_utf8_lossy(entry);
            let bytes = text.as_bytes();
            if bytes.len() < 4 {
                continue;
            }
            let (index, worktree) = (bytes[0], bytes[1]);
            // A rename or copy is followed by its source path, which git lists as its own entry.
            if matches!(index, b'R' | b'C') {
                entries.next();
            }
            let path = text.get(3..).unwrap_or_default().to_owned();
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
        })
    }

    /// The blob id git gives the working-tree file `path` under `root`.
    fn blob_of(&self, root: &Path, path: &str) -> Result<String, VcsError> {
        let output = self.run(root, &["hash-object", "--", path])?;
        if !output.status.success() {
            return Err(VcsError::Command {
                action: "hash-object",
                reason: Self::refusal(&output),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
}
