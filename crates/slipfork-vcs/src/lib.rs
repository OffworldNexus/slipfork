//! Worktrees, branch topology, and dirty snapshots for the Git backend.
//!
//! `VcsWorkspace` is the canonical `specs/03-under-the-hood.md` §5 port: the daemon asks this crate
//! which branch a checkout is on, switches it, and asks whether it carries uncommitted work. The
//! adapter never reads the environment and never shells out through `/bin/sh`; the composition root
//! injects the executable path, so `GIT_DIR` and friends cannot redirect a call.
//!
//! Only [`GitWorkspace`] ships in 0.1.0; a Jujutsu adapter is future work and has no type here.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

mod exclude;
mod files;
mod keep;
mod owners;
mod private_git;
mod state;

pub use exclude::GitExclude;
pub use files::FileListing;
pub use keep::{ForkOnly, OnlyHolder};
pub use owners::{
    Baseline, CheckoutListing, CodeOwners, Governing, LiteralPath, LockCheck, OwnedFork,
    OwnerPattern, Verdict, is_identity, mentions_lock, normalize_identity, phrase, refusal,
};
pub use state::{ChangedPath, WorkState};

/// Whether a checkout carries uncommitted or untracked work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dirty {
    /// Safe to discard or snapshot as-is.
    Clean,
    /// Refused without an explicit `--force`.
    Dirty,
}

/// One typed VCS refusal: a single line that never dumps an argv or a full stderr transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VcsError {
    /// The injected `git` executable could not be started at all.
    Unavailable {
        /// The operating-system error, already one line.
        reason: String,
    },
    /// The checkout is detached or is not a repository, so it has no branch name.
    NoBranch {
        /// The checkout directory.
        path: PathBuf,
    },
    /// Switching to a branch failed.
    Switch {
        /// The checkout directory.
        path: PathBuf,
        /// The requested branch.
        branch: String,
        /// The first line of `git`'s own refusal.
        reason: String,
    },
    /// The repository's exclude file could not be read or appended to.
    ExcludeFile {
        /// The exclude file git reads for this checkout.
        path: PathBuf,
        /// The operating-system error, already one line.
        reason: String,
    },
    /// The fork's private git directory could not be built from its parent's.
    PrivateGit {
        /// The fork checkout that was to get its own `.git`.
        path: PathBuf,
        /// The first line of the failure.
        reason: String,
    },
    /// A fork with no `.git` of its own inside another work tree: git reads its enclosing repository's
    /// status, which never shows the fork's edits, so the fork cannot be checked.
    Unverified {
        /// The fork checkout git cannot read.
        path: PathBuf,
    },
    /// Any other `git` invocation failed.
    Command {
        /// What the call was trying to read, for the one-line message.
        action: &'static str,
        /// The first line of `git`'s own refusal.
        reason: String,
    },
}

impl fmt::Display for VcsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable { reason } => write!(formatter, "cannot run git: {reason}"),
            Self::NoBranch { path } => write!(
                formatter,
                "`{}` has no git branch (detached HEAD)",
                path.display()
            ),
            Self::Switch {
                path,
                branch,
                reason,
            } => write!(
                formatter,
                "cannot switch `{}` to {branch}: {reason}",
                path.display()
            ),
            Self::ExcludeFile { path, reason } => write!(
                formatter,
                "cannot update the git exclude file `{}`: {reason}",
                path.display()
            ),
            Self::Unverified { path } => write!(
                formatter,
                "cannot tell whether `{}` holds edits: it has no `.git` of its own inside another work tree",
                path.display()
            ),
            Self::PrivateGit { path, reason } => write!(
                formatter,
                "cannot give `{}` its own git directory: {reason}",
                path.display()
            ),
            Self::Command { action, reason } => write!(formatter, "git {action} failed: {reason}"),
        }
    }
}

impl std::error::Error for VcsError {}

/// Branch topology and dirty-snapshot detection for one checkout.
///
/// Every method is absolute-path in and typed error out: the adapter never reads the environment,
/// never caches a repository handle, and never makes a caller pre-parse `git` output.
pub trait VcsWorkspace: Send + Sync {
    /// The checkout's current branch, refusing a detached `HEAD`.
    fn branch(&self, project: &Path) -> Result<String, VcsError>;

    /// Switches `project` to `branch`, creating it when the parent never had it.
    fn switch(&self, project: &Path, branch: &str) -> Result<(), VcsError>;

    /// Whether `project` carries uncommitted or untracked work.
    ///
    /// A path that is not a directory is `Clean`: a fork whose checkout never materialised must not
    /// block its own removal.
    fn dirtiness(&self, project: &Path) -> Result<Dirty, VcsError>;

    /// Adds `/<entry>/` lines for `entries` to the repository's exclude file, so `git status` stops
    /// listing them, and reports whether anything was written.
    ///
    /// `entries` are project-root names supplied by the caller. A project outside a work tree is
    /// [`GitExclude::NotInRepo`]; an exclude file that cannot be written is
    /// [`VcsError::ExcludeFile`] and leaves the file as it was.
    fn ensure_excludes(&self, project: &Path, entries: &[&str]) -> Result<GitExclude, VcsError>;

    /// Gives the fork checkout `fork` a git directory of its own when its parent `parent` reads its
    /// git state through a `.git` file (a linked worktree, a submodule, a `--separate-git-dir`
    /// checkout). The copied `.git` file names the parent's git directory, so without this every git
    /// call in the fork would move the parent's `HEAD`. The fork gets copies of the repository's
    /// objects, refs and config, and of the parent worktree's own `HEAD`, index and logs. Whatever the
    /// parent's `.git`, the fork drops its copy of the `worktrees/` registry, so it never names or
    /// removes the parent's linked worktrees. `parent` is never written.
    ///
    /// A fork that cannot be given its own repository is [`VcsError::PrivateGit`], and it leaves no
    /// `.git` to be mistaken for the parent's.
    fn privatize_git(&self, fork: &Path, parent: &Path) -> Result<(), VcsError>;

    /// The commits that exist only in `fork`: reached by one of its local branches, tags, stash
    /// entries or its detached `HEAD`, not by its remote-tracking refs, and not by any ref, stash entry
    /// or `HEAD` of `parent`. A fork with no `.git` of its own holds none. `name` is the fork's name,
    /// which its rescue branches are filed under in `parent`.
    ///
    /// A failed `git` call on either repository is an error: the caller must refuse, never assume
    /// the commits are kept.
    fn fork_only_commits(
        &self,
        fork: &Path,
        parent: &Path,
        name: &str,
    ) -> Result<ForkOnly, VcsError>;

    /// The top of `project`'s git work tree, or `project` itself outside a repository. Cheap: it
    /// reads no status, so it is safe on a parent checkout of any size.
    fn work_root(&self, project: &Path) -> Result<PathBuf, VcsError>;

    /// The work-tree state of `project`: its root, its HEAD commit, and every changed path with its
    /// blob id. A checkout with no `.git` of its own reports `own_git: false`, no HEAD and no changes.
    fn work_state(&self, project: &Path) -> Result<WorkState, VcsError>;

    /// The paths the commits `HEAD`, branches and tags hold change since `base`, the fork's first
    /// commit, minus what the remote-tracking refs and each of `ancestors` reach. With no `base` every
    /// such commit is checked. A checkout with no `.git` of its own is an error for the owner check.
    fn committed_paths(
        &self,
        project: &Path,
        base: Option<&str>,
        ancestors: &[PathBuf],
    ) -> Result<Vec<String>, VcsError>;

    /// The files a fork checkout holds for its lock plan (`specs/03` §7.7): the files git tracks or
    /// would add, the ignored files each `literals` pattern names, the submodule `.git` files, and
    /// which of `probes` exist. A checkout with no `.git` of its own lists no files.
    fn checkout_listing(
        &self,
        root: &Path,
        literals: &[LiteralPath],
        probes: &[String],
    ) -> Result<CheckoutListing, VcsError>;

    /// The merge base of `fork`'s HEAD and `root`'s HEAD, or `None` when either has no commit or
    /// they share no history.
    fn merge_base(&self, fork: &Path, root: &Path) -> Result<Option<String>, VcsError>;

    /// The files `scopes` hold in `project`, as git lists them for `status --json`: the tracked files
    /// and the untracked ones `.gitignore` keeps, each scope a literal path. A checkout with no `.git`
    /// of its own is [`FileListing::Plain`]; git that fails or runs past its budget is `Unknown`.
    fn listed_files(&self, project: &Path, scopes: &[String]) -> FileListing;

    /// The root of the repository `project` is a subfolder of: `project` is inside a work tree but
    /// has no `.git` of its own. `None` for a repository root (a `.git` directory or file, such as a
    /// linked worktree, a submodule or a fork's private `.git`) and for a project outside every
    /// repository.
    ///
    /// A fork of such a subfolder has no git of its own, so git would read the enclosing
    /// repository's state for it; `fork` refuses the project before it creates anything.
    fn repository_root_above(&self, project: &Path) -> Result<Option<PathBuf>, VcsError>;
}

/// The `git` adapter behind [`VcsWorkspace`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorkspace {
    git: Option<PathBuf>,
}

impl GitWorkspace {
    /// Builds the adapter around the executable the composition root resolved.
    ///
    /// `None` is a typed refusal for a host without `git`: every method then returns
    /// [`VcsError::Unavailable`] instead of falling back to an ambient `PATH` lookup.
    #[must_use]
    pub fn new(git: Option<PathBuf>) -> Self {
        Self { git }
    }

    /// Runs one plumbing call with a clean environment, so an inherited `GIT_DIR` cannot point it
    /// at another repository.
    fn run(&self, project: &Path, args: &[&str]) -> Result<Output, VcsError> {
        let git = self.git.as_ref().ok_or_else(|| VcsError::Unavailable {
            reason: "no `git` executable was found on PATH".to_owned(),
        })?;
        Command::new(git)
            .env_clear()
            .arg("-C")
            .arg(project)
            .args(args)
            .output()
            .map_err(|error| VcsError::Unavailable {
                reason: error.to_string(),
            })
    }

    /// Runs a read-only owner check with fsmonitor and hooks off, so a `.git` a world planted cannot
    /// run a command. Only the owner check uses it: the other calls keep the user's own hooks.
    fn run_checked(&self, project: &Path, args: &[&str]) -> Result<Output, VcsError> {
        let mut full = vec![
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ];
        full.extend_from_slice(args);
        self.run(project, &full)
    }

    /// The first non-empty line of `git`'s own stderr, or a bare fallback.
    fn refusal(output: &Output) -> String {
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("git refused the operation")
            .to_owned()
    }
}

impl VcsWorkspace for GitWorkspace {
    fn branch(&self, project: &Path) -> Result<String, VcsError> {
        let output = self.run(project, &["rev-parse", "--abbrev-ref", "HEAD"])?;
        let branch = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !output.status.success() || branch.is_empty() || branch == "HEAD" {
            return Err(VcsError::NoBranch {
                path: project.to_path_buf(),
            });
        }
        Ok(branch)
    }

    fn switch(&self, project: &Path, branch: &str) -> Result<(), VcsError> {
        let reference = format!("refs/heads/{branch}");
        let existing = self.run(project, &["rev-parse", "--verify", &reference])?;
        let output = if existing.status.success() {
            self.run(project, &["switch", branch])?
        } else {
            self.run(project, &["switch", "-c", branch])?
        };
        if !output.status.success() {
            return Err(VcsError::Switch {
                path: project.to_path_buf(),
                branch: branch.to_owned(),
                reason: Self::refusal(&output),
            });
        }
        Ok(())
    }

    fn dirtiness(&self, project: &Path) -> Result<Dirty, VcsError> {
        if !project.is_dir() {
            return Ok(Dirty::Clean);
        }
        // A fork with no `.git` of its own inside another work tree reads its enclosing repository's
        // status, which never lists the fork's edits (its directory is excluded): it is never clean.
        if !keep::has_own_git(project)? {
            let inside = self.run(project, &["rev-parse", "--is-inside-work-tree"])?;
            if inside.status.success() && inside.stdout.starts_with(b"true") {
                return Err(VcsError::Unverified {
                    path: project.to_path_buf(),
                });
            }
        }
        let output = self.run(project, &["status", "--porcelain"])?;
        if !output.status.success() {
            return Err(VcsError::Command {
                action: "status",
                reason: Self::refusal(&output),
            });
        }
        if output.stdout.is_empty() {
            return Ok(Dirty::Clean);
        }
        Ok(Dirty::Dirty)
    }

    fn ensure_excludes(&self, project: &Path, entries: &[&str]) -> Result<GitExclude, VcsError> {
        GitWorkspace::ensure_excludes(self, project, entries)
    }

    fn privatize_git(&self, fork: &Path, parent: &Path) -> Result<(), VcsError> {
        GitWorkspace::privatize_git(self, fork, parent)
    }

    fn fork_only_commits(
        &self,
        fork: &Path,
        parent: &Path,
        name: &str,
    ) -> Result<ForkOnly, VcsError> {
        GitWorkspace::fork_only_commits(self, fork, parent, name)
    }

    fn work_root(&self, project: &Path) -> Result<PathBuf, VcsError> {
        GitWorkspace::work_root(self, project)
    }

    fn checkout_listing(
        &self,
        root: &Path,
        literals: &[LiteralPath],
        probes: &[String],
    ) -> Result<CheckoutListing, VcsError> {
        self.checkout_listing(root, literals, probes)
    }

    fn merge_base(&self, fork: &Path, root: &Path) -> Result<Option<String>, VcsError> {
        self.merge_base(fork, root)
    }

    fn listed_files(&self, project: &Path, scopes: &[String]) -> FileListing {
        self.listed_files(project, scopes)
    }

    fn committed_paths(
        &self,
        project: &Path,
        base: Option<&str>,
        ancestors: &[PathBuf],
    ) -> Result<Vec<String>, VcsError> {
        self.committed_changes(project, base, ancestors)
    }

    fn work_state(&self, project: &Path) -> Result<WorkState, VcsError> {
        GitWorkspace::work_state(self, project)
    }

    fn repository_root_above(&self, project: &Path) -> Result<Option<PathBuf>, VcsError> {
        if keep::has_own_git(project)? {
            return Ok(None);
        }
        let output = self.run(project, &["rev-parse", "--show-toplevel"])?;
        if !output.status.success() {
            // `run` clears the environment, so git answers in English. Its "not a git repository (or
            // any ..." answer (plain, or stopped at a filesystem boundary) is the only one that means
            // no enclosing repository. Any other refusal (bad config, dubious ownership) means the
            // enclosing repository cannot be read, so it is an error, never "not a subfolder".
            if String::from_utf8_lossy(&output.stderr).contains("not a git repository (or any") {
                return Ok(None);
            }
            return Err(VcsError::Command {
                action: "rev-parse",
                reason: Self::refusal(&output),
            });
        }
        let root = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok((!root.is_empty()).then(|| PathBuf::from(root)))
    }
}
