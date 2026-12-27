//! The verdict for a path the user names (`slipfork owners PATH`): where it sits, where a link leads,
//! and what a folder holds. Each answer fails closed: a link nothing is known about, a folder that
//! cannot be read, or a path outside the checkout is refused rather than allowed.

use std::fs;
use std::path::{Path, PathBuf};

use super::{OwnedFork, Verdict};
use crate::{VcsError, VcsWorkspace};

impl OwnedFork {
    /// The verdict for `given`, a path the user typed relative to `cwd`. A link is judged both where
    /// it sits and where it leads; a folder is refused when an owned file beneath it is. `.git` inside
    /// a folder is not counted, since it is locked on its own.
    ///
    /// # Errors
    ///
    /// Returns the `git` refusal when the work-tree root cannot be read.
    pub fn named(
        &self,
        vcs: &dyn VcsWorkspace,
        project: &Path,
        cwd: &Path,
        given: &Path,
    ) -> Result<Verdict, VcsError> {
        let absolute = if given.is_absolute() {
            given.to_path_buf()
        } else {
            cwd.join(given)
        };
        let checkout = canonical(project);
        let root = canonical(&vcs.work_root(project)?);
        let lexical = match (absolute.parent(), absolute.file_name()) {
            (Some(parent), Some(name)) => canonical(parent).join(name),
            _ => canonical(&absolute),
        };
        let resolved = canonical(&absolute);
        let mut verdict = Verdict::free(given.to_string_lossy().into_owned());
        if is_dangling(&absolute) {
            verdict.writable = false;
            verdict.note = Some("a dangling link cannot be checked: what it points to is unknown");
        }
        let mut parts = vec![
            locate(self, &lexical, &checkout, &root),
            locate(self, &resolved, &checkout, &root),
        ];
        if resolved.strip_prefix(&checkout).is_ok() && resolved.is_dir() {
            parts.extend(self.refused_beneath(&resolved, &root));
        }
        for part in parts {
            absorb(&mut verdict, part);
        }
        Ok(verdict)
    }

    /// The refused verdicts of the files and links beneath `dir`, found without following links, so a
    /// link into an owned file is judged by its own name here and by where it leads in `named`.
    fn refused_beneath(&self, dir: &Path, root: &Path) -> Vec<Verdict> {
        let mut refused = Vec::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(folder) = pending.pop() {
            let Ok(entries) = fs::read_dir(&folder) else {
                refused.push(Verdict::locked(
                    relative(&folder, root),
                    "a folder that cannot be read is locked",
                ));
                continue;
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    refused.push(Verdict::locked(
                        relative(&folder, root),
                        "an entry that cannot be read is locked",
                    ));
                    continue;
                };
                if entry.file_name() == ".git" {
                    continue;
                }
                let path = entry.path();
                let Ok(kind) = entry.file_type() else {
                    refused.push(Verdict::locked(
                        relative(&path, root),
                        "an entry that cannot be read is locked",
                    ));
                    continue;
                };
                if kind.is_dir() {
                    pending.push(path);
                    continue;
                }
                let part = self.decide(&relative(&path, root));
                if !part.writable {
                    refused.push(part);
                }
            }
        }
        refused
    }
}

/// The verdict for one location: its root-relative name, or a refusal when it lies outside the checkout.
fn locate(fork: &OwnedFork, location: &Path, checkout: &Path, root: &Path) -> Verdict {
    match location.strip_prefix(checkout) {
        Err(_) => Verdict::locked(String::new(), "outside this fork's checkout"),
        Ok(_) => fork.decide(&relative(location, root)),
    }
}

/// Folds one part into the verdict: every owner that unlocks a refused part, and the refusal.
fn absorb(verdict: &mut Verdict, part: Verdict) {
    for owner in part.owners {
        if !verdict.owners.contains(&owner) {
            verdict.owners.push(owner);
        }
    }
    verdict.writable &= part.writable;
    verdict.note = verdict.note.or(part.note);
}

/// The root-relative name of `path` with `/` separators; `.` for the root itself.
fn relative(path: &Path, root: &Path) -> String {
    let name = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    if name.is_empty() {
        ".".to_owned()
    } else {
        name
    }
}

/// Whether `path` is a symbolic link whose target does not exist.
fn is_dangling(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
        && path.metadata().is_err()
}

/// The path as far as the filesystem can resolve it; an absent path stays as written.
fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
