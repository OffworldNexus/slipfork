//! Commits that exist only in a fork: the one loss `drop` must refuse without `-f`.
//!
//! A commit is fork-only when one of the fork's own holders reaches it: a local branch, a tag
//! (peeled to the commit it names), a stash entry (every entry, not only the newest), or the
//! detached `HEAD`. No remote-tracking ref of the fork reaches it (pushed work is safe), and no ref,
//! stash entry or `HEAD` of the parent reaches it (an object the parent cannot reach counts as
//! fork-only). A fork of a checkout whose `.git` is a file (a linked worktree) gets a private copy of
//! the repository's refs and objects (`privatize_git`), so the parent's branches are kept and only the
//! fork's own commits are fork-only. A fork with no `.git` of its own holds no commit; a `.git` that git
//! cannot read is an error, never "no commits". A tag that names a non-commit, or a tag of a tag,
//! holds no commit this check follows.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use crate::{GitWorkspace, VcsError};

/// One ref or stash entry whose commits no other ref keeps: a branch, a tag, a stash entry, or the
/// detached `HEAD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlyHolder {
    /// `branch <name>`, `tag <name>`, `stash@{n}` or `detached HEAD`, as the refusal names it.
    pub label: String,
    /// The commits this holder reaches that no other ref keeps.
    pub commits: usize,
}

/// The fork's commits that exist only in it, and the one command that stores them in the parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkOnly {
    /// The holders, in order: branches, tags, stash entries (newest first), then the detached `HEAD`.
    pub holders: Vec<OnlyHolder>,
    /// The distinct fork-only commits across every holder.
    pub total: usize,
    /// A copy-pasteable `git -C <parent> fetch …` that stores each holder under a fresh ref in the
    /// parent: `refs/heads/slipfork/<fork>/…` for branches, stash entries and `HEAD`, and
    /// `refs/tags/slipfork/<fork>/…` for tags. It never overwrites a parent ref, and it is empty when
    /// `holders` is.
    pub rescue: String,
}

impl ForkOnly {
    /// Whether the fork holds no commit that the parent does not keep.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.holders.is_empty()
    }
}

/// One ref, stash entry or `HEAD` the fork holds, before its rescue ref is chosen.
struct Tip {
    label: String,
    /// The commit this tip names, after peeling an annotated tag.
    commit: String,
    /// What `git fetch` reads: a ref name, `HEAD`, or a stash commit's sha (a stash entry has no ref).
    source: String,
    /// The rescue ref in the parent, before a free suffix is chosen.
    base: String,
}

impl GitWorkspace {
    /// The commits that exist only in `fork`, measured against `parent`. A failed `git` call on
    /// either repository is an error, so the caller can fail closed.
    pub(crate) fn fork_only_commits(
        &self,
        fork: &Path,
        parent: &Path,
        name: &str,
    ) -> Result<ForkOnly, VcsError> {
        if !has_own_git(fork)? {
            return Ok(ForkOnly {
                holders: Vec::new(),
                total: 0,
                rescue: String::new(),
            });
        }
        let kept = self.parent_kept(parent)?;
        let mut taken = self.lines(
            parent,
            "for-each-ref",
            &["for-each-ref", "--format=%(refname)"],
        )?;

        let mut holders = Vec::new();
        let mut refspecs = Vec::new();
        let mut union = HashSet::new();
        for tip in self.fork_tips(fork, name)? {
            // A tip the parent keeps keeps all of its ancestors too, so its walk is skipped.
            if kept.contains(&tip.commit) {
                continue;
            }
            let only: Vec<String> = self
                .lines(
                    fork,
                    "rev-list",
                    &["rev-list", tip.commit.as_str(), "--not", "--remotes"],
                )?
                .into_iter()
                .filter(|commit| !kept.contains(commit))
                .collect();
            if only.is_empty() {
                continue;
            }
            union.extend(only.iter().cloned());
            let dest = free_ref(&tip.base, &taken).ok_or_else(|| VcsError::Command {
                action: "rescue ref name",
                reason: format!("no free `{}` ref in the parent", tip.base),
            })?;
            taken.push(dest.clone());
            refspecs.push(shell_quote(&format!("{}:{dest}", tip.source)));
            holders.push(OnlyHolder {
                label: tip.label,
                commits: only.len(),
            });
        }
        let rescue = if refspecs.is_empty() {
            String::new()
        } else {
            format!(
                "git -C {} fetch --no-tags {} {}",
                shell_quote(&parent.display().to_string()),
                shell_quote(&fork.display().to_string()),
                refspecs.join(" ")
            )
        };
        Ok(ForkOnly {
            holders,
            total: union.len(),
            rescue,
        })
    }

    /// Every commit the parent keeps: reachable from any of its refs (branches, remotes, tags, stash
    /// entries) or from its own checkout's `HEAD`. Other worktrees' `HEAD`s are not read: git's
    /// `--all` reads them all, and in git 2.47 `--single-worktree` does not exclude them, so a fork
    /// that is a worktree of the parent's repository would keep its own detached commits.
    fn parent_kept(&self, parent: &Path) -> Result<HashSet<String>, VcsError> {
        let peeled = format!("--format={PEELED_FIELDS}");
        let mut tips: Vec<String> = self
            .lines(parent, "for-each-ref", &["for-each-ref", peeled.as_str()])?
            .iter()
            .filter_map(|line| commit_named(&line.split_whitespace().collect::<Vec<_>>()))
            .collect();
        // Every stash entry is a commit the parent keeps, not only the newest (`refs/stash`).
        tips.extend(self.lines(parent, "stash list", &["stash", "list", "--format=%H"])?);
        // An unborn `HEAD` (a repository with no commit yet) has no tip to add.
        let head = self.run(parent, &["rev-parse", "--verify", "-q", "HEAD"])?;
        if head.status.success() {
            tips.push(String::from_utf8_lossy(&head.stdout).trim().to_owned());
        }
        if tips.is_empty() {
            return Ok(HashSet::new());
        }
        let mut args = vec!["rev-list"];
        args.extend(tips.iter().map(String::as_str));
        Ok(self.lines(parent, "rev-list", &args)?.into_iter().collect())
    }

    /// The fork's local branches, its tags, its stash entries, then its detached `HEAD` when there
    /// is one. A tag that names a non-commit contributes nothing.
    fn fork_tips(&self, fork: &Path, name: &str) -> Result<Vec<Tip>, VcsError> {
        let mut tips = Vec::new();
        for line in self.lines(
            fork,
            "for-each-ref",
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/heads/",
            ],
        )? {
            let Some((reference, sha)) = line.split_once(' ') else {
                continue;
            };
            let Some(branch) = reference.strip_prefix("refs/heads/") else {
                continue;
            };
            tips.push(Tip {
                label: format!("branch {branch}"),
                commit: sha.to_owned(),
                source: reference.to_owned(),
                base: format!("refs/heads/slipfork/{name}/{branch}"),
            });
        }
        let tag_format = format!("--format=%(refname) {PEELED_FIELDS}");
        for line in self.lines(
            fork,
            "for-each-ref",
            &["for-each-ref", tag_format.as_str(), "refs/tags/"],
        )? {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let Some((reference, named)) = fields.split_first() else {
                continue;
            };
            let (Some(tag), Some(commit)) =
                (reference.strip_prefix("refs/tags/"), commit_named(named))
            else {
                continue;
            };
            tips.push(Tip {
                label: format!("tag {tag}"),
                commit,
                source: (*reference).to_owned(),
                base: format!("refs/tags/slipfork/{name}/{tag}"),
            });
        }
        for (index, sha) in self
            .lines(fork, "stash list", &["stash", "list", "--format=%H"])?
            .into_iter()
            .enumerate()
        {
            tips.push(Tip {
                label: format!("stash@{{{index}}}"),
                commit: sha.clone(),
                source: sha,
                base: format!("refs/heads/slipfork/{name}/stash-{index}"),
            });
        }
        let attached = self
            .run(fork, &["symbolic-ref", "-q", "HEAD"])?
            .status
            .success();
        if !attached {
            let head = self.lines(fork, "rev-parse", &["rev-parse", "HEAD"])?;
            if let Some(sha) = head.into_iter().next() {
                tips.push(Tip {
                    label: "detached HEAD".to_owned(),
                    commit: sha,
                    source: "HEAD".to_owned(),
                    base: format!("refs/heads/slipfork/{name}/detached"),
                });
            }
        }
        Ok(tips)
    }

    /// The non-empty trimmed stdout lines of one successful `git` call.
    fn lines(
        &self,
        project: &Path,
        action: &'static str,
        args: &[&str],
    ) -> Result<Vec<String>, VcsError> {
        let output = self.run(project, args)?;
        if !output.status.success() {
            return Err(VcsError::Command {
                action,
                reason: Self::refusal(&output),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect())
    }
}

/// The `for-each-ref` fields that name a ref's object and, for an annotated tag, its peeled object.
const PEELED_FIELDS: &str = "%(objecttype) %(objectname) %(*objecttype) %(*objectname)";

/// The commit a `for-each-ref` line names, given its fields after any refname: `commit <sha>` for a
/// ref to a commit, or `tag <sha> commit <sha>` for an annotated tag of one. Trees, blobs and tags of
/// anything else name no commit, so they yield `None`.
fn commit_named(fields: &[&str]) -> Option<String> {
    match fields {
        ["commit", sha] => Some((*sha).to_owned()),
        ["tag", _, "commit", sha] => Some((*sha).to_owned()),
        _ => None,
    }
}

/// Whether `checkout` has a `.git` of its own. Only "not found" means it has none: any other error is
/// returned, so the caller fails closed instead of reading it as "no commits".
pub(crate) fn has_own_git(checkout: &Path) -> Result<bool, VcsError> {
    match fs::symlink_metadata(checkout.join(".git")) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(VcsError::Command {
            action: "inspect `.git`",
            reason: error.to_string(),
        }),
    }
}

/// How many suffixes `free_ref` tries before it gives up.
const RESCUE_TRIES: u32 = 100;

/// The first of `base`, `base-2`, … `base-100` that no taken ref equals or sits on the path of: a
/// ref `a/b` blocks `a`, and a ref `a` blocks `a/b`. A suffix cannot step around an ancestor clash,
/// so `None` means no name under `base` is free and the caller must refuse.
fn free_ref(base: &str, taken: &[String]) -> Option<String> {
    let clashes = |candidate: &str| {
        taken.iter().any(|reference| {
            reference == candidate
                || reference
                    .strip_prefix(candidate)
                    .is_some_and(|rest| rest.starts_with('/'))
                || candidate
                    .strip_prefix(reference.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    };
    if !clashes(base) {
        return Some(base.to_owned());
    }
    (2..=RESCUE_TRIES)
        .map(|suffix| format!("{base}-{suffix}"))
        .find(|candidate| !clashes(candidate))
}

/// One POSIX-shell word: single quotes, with an embedded quote written as `'\''`.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_ref_name_steps_around_exact_and_path_clashes() {
        let some = |name: &str| Some(name.to_owned());
        let taken = vec!["main".to_owned(), "slipfork/fa/x".to_owned()];
        assert_eq!(free_ref("slipfork/fa/y", &taken), some("slipfork/fa/y"));
        assert_eq!(free_ref("slipfork/fa/x", &taken), some("slipfork/fa/x-2"));
        // A ref `slipfork/fa/x` sits on the path of `slipfork/fa`, so the suffix steps past it.
        assert_eq!(
            free_ref("slipfork/fa", &["slipfork/fa/x".to_owned()]),
            some("slipfork/fa-2")
        );
        // A ref `slipfork/fa` blocks every `slipfork/fa/...` name: no suffix can help.
        assert_eq!(free_ref("slipfork/fa/x", &["slipfork/fa".to_owned()]), None);
        let twice = vec!["slipfork/fa/x".to_owned(), "slipfork/fa/x-2".to_owned()];
        assert_eq!(free_ref("slipfork/fa/x", &twice), some("slipfork/fa/x-3"));
    }

    #[test]
    fn a_shell_word_survives_an_embedded_quote() {
        assert_eq!(shell_quote("/var/tmp/a b"), "'/var/tmp/a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn only_a_commit_or_a_tag_of_one_names_a_commit() {
        assert_eq!(commit_named(&["commit", "abc"]), Some("abc".to_owned()));
        assert_eq!(
            commit_named(&["tag", "t1", "commit", "abc"]),
            Some("abc".to_owned())
        );
        assert_eq!(commit_named(&["tree", "t1"]), None);
        assert_eq!(commit_named(&["tag", "t1", "tree", "t2"]), None);
        assert_eq!(commit_named(&["tag", "t1", "tag", "t2"]), None);
    }
}
