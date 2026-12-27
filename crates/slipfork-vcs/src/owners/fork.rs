//! The owner decision for one fork (`specs/03` §7.7): what the fork may change, why a path is refused,
//! and the words a refusal names. It reads the rules and identities a fork froze and its baseline; the
//! ledger that holds them is the caller's business, so this module never opens a database.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::CodeOwners;
use crate::{ChangedPath, VcsError, VcsWorkspace};

/// What the fork may do with one path, and why it may not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// The path as the fork names it: root-relative for a changed path, as typed for a named one.
    pub path: String,
    /// Every owner that unlocks the path, in `CODEOWNERS` order; empty when no line owns it.
    pub owners: Vec<String>,
    /// Whether the fork may change the path.
    pub writable: bool,
    /// Why a refused path has no owner to name, in the words the output shows.
    pub note: Option<&'static str>,
}

impl Verdict {
    /// A path nothing in the fork locks.
    #[must_use]
    pub fn free(path: String) -> Self {
        Self {
            path,
            owners: Vec::new(),
            writable: true,
            note: None,
        }
    }

    /// A path locked with no owner to unlock it.
    pub(super) fn locked(path: String, note: &'static str) -> Self {
        Self {
            path,
            owners: Vec::new(),
            writable: false,
            note: Some(note),
        }
    }
}

/// The baseline a fork was created with: its first commit, and each owned file already changed then
/// with the blob id it had. A changed file whose blob is still that one is excused.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Baseline {
    /// The fork's first commit; `None` when the family had no shared commit.
    pub head: Option<String>,
    /// The owned files already changed when the fork was made.
    pub files: Vec<ChangedPath>,
}

/// One fork's frozen rules, the identities it holds, and its baseline.
#[derive(Debug, Clone)]
pub struct OwnedFork {
    pub(super) rules: Option<CodeOwners>,
    pub(super) identities: Vec<String>,
    pub(super) baseline: Baseline,
}

impl OwnedFork {
    /// The decision state of one fork. `rules` is `None` when the parent had no `CODEOWNERS`.
    #[must_use]
    pub fn new(rules: Option<CodeOwners>, identities: Vec<String>, baseline: Baseline) -> Self {
        Self {
            rules,
            identities,
            baseline,
        }
    }

    /// The identities the fork holds, lower-cased as `--as` stored them.
    #[must_use]
    pub fn identities(&self) -> &[String] {
        &self.identities
    }

    /// Whether the fork holds `owner`, compared without case.
    fn holds(&self, owner: &str) -> bool {
        self.identities
            .iter()
            .any(|identity| identity.eq_ignore_ascii_case(owner))
    }

    /// The verdict for one root-relative path, from its name alone. The `CODEOWNERS` file in use and
    /// the places GitHub reads before it are locked like `CODEOWNERS`: a file the fork made there
    /// would take over the rules.
    #[must_use]
    pub fn decide(&self, path: &str) -> Verdict {
        if path.split('/').next() == Some(".git") {
            return Verdict::locked(
                path.to_owned(),
                ".git is locked in every fork: run git on the host",
            );
        }
        let Some(rules) = &self.rules else {
            return Verdict::free(path.to_owned());
        };
        let owners = rules.owners_of(path).to_vec();
        let held = owners.iter().any(|owner| self.holds(owner));
        let codeowners = path == rules.path()
            || rules
                .earlier_locations()
                .into_iter()
                .any(|location| location == path);
        if codeowners {
            if owners.is_empty() {
                return Verdict::locked(path.to_owned(), "CODEOWNERS is locked in every fork");
            }
            return Verdict {
                path: path.to_owned(),
                owners,
                writable: held,
                note: None,
            };
        }
        let writable = owners.is_empty() || held;
        Verdict {
            path: path.to_owned(),
            owners,
            writable,
            note: None,
        }
    }

    /// The verdict for a path git reports as changed. A nested repository is listed with a trailing
    /// slash and is locked the way `.git` is.
    fn decide_changed(&self, path: &str) -> Verdict {
        match path.strip_suffix('/') {
            Some(folder) => {
                Verdict::locked(folder.to_owned(), "a nested repository is locked like .git")
            }
            None => self.decide(path),
        }
    }

    /// Every path this fork changed that its record does not already excuse: uncommitted, untracked,
    /// and the paths of the commits its branches, tags and `HEAD` hold, minus what the remote-tracking
    /// refs and each of `ancestors` (the parent checkouts) reach. A changed file whose content is the
    /// baseline's is not reported.
    ///
    /// # Errors
    ///
    /// Returns [`VcsError::Unverified`] when the checkout has no `.git` of its own, since its edits
    /// cannot be read, and the `git` refusal when its state cannot be read.
    pub fn changed(
        &self,
        vcs: &dyn VcsWorkspace,
        project: &Path,
        ancestors: &[PathBuf],
    ) -> Result<Vec<Verdict>, VcsError> {
        let state = vcs.work_state(project)?;
        if !state.own_git {
            return Err(VcsError::Unverified {
                path: project.to_path_buf(),
            });
        }
        let mut verdicts: BTreeMap<String, Verdict> = BTreeMap::new();
        for change in state.changed {
            let excused = self
                .baseline
                .files
                .iter()
                .any(|file| file.path == change.path && file.blob == change.blob);
            if !excused {
                verdicts.insert(change.path.clone(), self.decide_changed(&change.path));
            }
        }
        for path in vcs.committed_paths(project, self.baseline.head.as_deref(), ancestors)? {
            verdicts
                .entry(path.clone())
                .or_insert_with(|| self.decide_changed(&path));
        }
        Ok(verdicts.into_values().collect())
    }
}

/// The one refusal message and its `next:` remedy for refused verdicts.
#[must_use]
pub fn refusal(refused: &[Verdict]) -> (String, String) {
    let message = match refused {
        [only] => format!("this fork may not change {}: {}", only.path, reason(only)),
        many => format!("this fork may not change {} paths", many.len()),
    };
    let next = match refused.iter().find_map(|verdict| verdict.owners.first()) {
        Some(owner) => format!(
            "stop here; only the person who made this fork can allow it, by running `slipfork fork <new-name> --as {owner}` themselves"
        ),
        None => "stop here; nothing in this fork can allow it".to_owned(),
    };
    (message, next)
}

/// Why one path is refused: its note when it has no owner, else the owners that would unlock it.
fn reason(verdict: &Verdict) -> String {
    match verdict.note {
        Some(note) => note.to_owned(),
        None => format!("it is owned by {}", phrase(&verdict.owners)),
    }
}

/// `@a`, `@a or @b`, or `@a, @b or @c`: the owners of one path, in the words the output uses.
#[must_use]
pub fn phrase(owners: &[String]) -> String {
    match owners {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fork(rules: CodeOwners, identities: &[&str]) -> OwnedFork {
        OwnedFork::new(
            Some(rules),
            identities.iter().map(|id| (*id).to_owned()).collect(),
            Baseline::default(),
        )
    }

    #[test]
    fn the_codeowners_file_in_use_and_the_places_read_before_it_are_locked() {
        let fork = fork(
            CodeOwners::parse("CODEOWNERS", "/docs/* @acme/docs\n"),
            &["@acme/docs"],
        );
        let earlier = fork.decide(".github/CODEOWNERS");
        assert!(
            !earlier.writable,
            "a file GitHub reads first must be locked"
        );
        assert_eq!(earlier.note, Some("CODEOWNERS is locked in every fork"));
        assert!(!fork.decide("CODEOWNERS").writable);
        assert!(
            fork.decide("docs/a.md").writable,
            "a held owner unlocks its rule"
        );
    }

    #[test]
    fn git_and_a_nested_repository_are_locked_in_every_fork() {
        let fork = fork(CodeOwners::parse("CODEOWNERS", ""), &[]);
        assert!(!fork.decide(".git/config").writable);
        assert!(!fork.decide_changed("vendor/lib/").writable);
        assert!(fork.decide("README.md").writable);
    }

    #[test]
    fn a_phrase_names_every_owner_in_order() {
        assert_eq!(phrase(&["@a".to_owned()]), "@a");
        assert_eq!(
            phrase(&["@a".to_owned(), "@b".to_owned(), "@c".to_owned()]),
            "@a, @b or @c"
        );
    }
}
