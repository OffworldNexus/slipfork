//! A private git directory for a fork of a checkout whose `.git` is a file, and the fork's own
//! worktree registry.
//!
//! A linked worktree, a submodule and a `--separate-git-dir` checkout keep their git state behind a
//! `.git` *file* that names a git directory elsewhere. A snapshot copies that file, so the fork's git
//! calls would read and write the parent's own `HEAD`, index and refs. [`GitWorkspace::privatize_git`]
//! replaces the copied file with a real directory: the repository's common state (objects, refs,
//! config, hooks, exclude file, stash reflog) and the parent worktree's own state (`HEAD`, index,
//! reflog, in-progress operations). Every file is copied, never hard-linked. Slipfork adds no
//! `objects/info/alternates`: an existing one is copied as it is.
//!
//! A main checkout with a `.git` directory keeps the same copy minus its `worktrees/` registry. That
//! registry names the parent's linked worktrees; a fork that kept it would list them and let
//! `git worktree remove` delete their directories.

use std::fs;
use std::io;
use std::os::unix::fs as unix_fs;
use std::path::{Path, PathBuf};

use crate::{GitWorkspace, VcsError};

/// Whether `relative` (a path below a git directory) is state of one worktree, not of the whole
/// repository. A linked worktree's `HEAD` sits beside the main worktree's, in the common directory,
/// so a linked fork must take these from the parent's own git directory, never from the common one.
fn worktree_local(relative: &str) -> bool {
    matches!(
        relative,
        "HEAD"
            | "index"
            | "ORIG_HEAD"
            | "MERGE_HEAD"
            | "CHERRY_PICK_HEAD"
            | "REVERT_HEAD"
            | "AUTO_MERGE"
            | "config.worktree"
            | "logs/HEAD"
            | "refs/bisect"
            | "refs/worktree"
            | "refs/rewritten"
            | "rebase-apply"
            | "rebase-merge"
    ) || relative.starts_with("sharedindex.")
        || relative.starts_with("BISECT_")
}

/// Copies `source` into `target`, skipping `.lock` files and every entry `skip` names by its path
/// below the git directory. Symbolic links stay links; regular files are `std::fs::copy`, which
/// reflinks on Btrfs.
fn copy_tree(
    source: &Path,
    target: &Path,
    below: &str,
    skip: &dyn Fn(&str) -> bool,
) -> io::Result<()> {
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative = if below.is_empty() {
            name.clone()
        } else {
            format!("{below}/{name}")
        };
        if name.ends_with(".lock") || skip(&relative) {
            continue;
        }
        let from = entry.path();
        let to = target.join(&name);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&from, &to, &relative, skip)?;
        } else if kind.is_symlink() {
            unix_fs::symlink(fs::read_link(&from)?, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Removes the fork's copy of the repository's `worktrees/` registry, when it has one.
fn drop_registry(fork: &Path) -> Result<(), VcsError> {
    let registry = fork.join(".git").join("worktrees");
    let refused = |error: io::Error| VcsError::PrivateGit {
        path: fork.to_path_buf(),
        reason: one_line(&error.to_string()),
    };
    match fs::symlink_metadata(&registry) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&registry).map_err(&refused),
        Ok(_) => fs::remove_file(&registry).map_err(&refused),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(refused(error)),
    }
}

/// The first line of an error, so every refusal stays one line long.
fn one_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}

impl GitWorkspace {
    /// Replaces the `.git` file `fork` copied from `parent` with a private git directory, when
    /// `parent` reads its git state through a `.git` file, and drops the fork's copy of the
    /// `worktrees/` registry in every case. Nothing is written into `parent`. A failure can leave a
    /// partial `.git` in `fork`; the caller's rollback removes the fork, so nothing reads that copy.
    pub(crate) fn privatize_git(&self, fork: &Path, parent: &Path) -> Result<(), VcsError> {
        if !parent.join(".git").is_file() {
            return drop_registry(fork);
        }
        let git_dir = self.git_location(parent, "--git-dir")?;
        let common = self.git_location(parent, "--git-common-dir")?;
        let linked = git_dir != common;
        let refused = |error: io::Error| VcsError::PrivateGit {
            path: fork.to_path_buf(),
            reason: one_line(&error.to_string()),
        };
        let target = fork.join(".git");
        fs::remove_file(&target).map_err(&refused)?;
        fs::create_dir(&target).map_err(&refused)?;

        // The common directory minus the main worktree's own state (a linked parent), and never its
        // `worktrees/` registry, which would name the parent's other worktrees to the fork.
        let skip_common =
            |relative: &str| relative == "worktrees" || (linked && worktree_local(relative));
        copy_tree(&common, &target, "", &skip_common).map_err(&refused)?;
        if linked {
            let skip_link =
                |relative: &str| matches!(relative, "commondir" | "gitdir" | "worktrees");
            copy_tree(&git_dir, &target, "", &skip_link).map_err(&refused)?;
        }

        // A bare repository's worktree, or a submodule, carries `core.bare` or `core.worktree` in its
        // config. Left in place they would make the fork's directory a bare or foreign work tree.
        for file in ["config", "config.worktree"] {
            let path = target.join(file);
            if !path.is_file() {
                continue;
            }
            let path = path.to_string_lossy().into_owned();
            for key in ["core.bare", "core.worktree"] {
                let output = self.run(
                    fork,
                    &["config", "--file", path.as_str(), "--unset-all", key],
                )?;
                // Exit status 5 is git's "no such key", which is the state we want.
                if !output.status.success() && output.status.code() != Some(5) {
                    return Err(VcsError::PrivateGit {
                        path: fork.to_path_buf(),
                        reason: GitWorkspace::refusal(&output),
                    });
                }
            }
        }
        drop_registry(fork)
    }

    /// The absolute location git reports for one repository directory of `parent`.
    fn git_location(&self, parent: &Path, flag: &str) -> Result<PathBuf, VcsError> {
        let output = self.run(parent, &["rev-parse", "--path-format=absolute", flag])?;
        if !output.status.success() {
            return Err(VcsError::Command {
                action: "rev-parse",
                reason: GitWorkspace::refusal(&output),
            });
        }
        Ok(PathBuf::from(
            String::from_utf8_lossy(&output.stdout).trim(),
        ))
    }
}
