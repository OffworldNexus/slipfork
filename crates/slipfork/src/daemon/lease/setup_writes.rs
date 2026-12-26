//! Setup writes: the journal of tool installs whose lockfile alone moved, and the rule that lets a
//! boot adopt the head those writes moved.
//!
//! A `pnpm install` or `uv sync` step may rewrite its own lockfile in the checkout, which moves that
//! node's head part. When a successful step's lockfile alone moved, the supervisor journals the
//! node's head part with the settled stamp it now holds. At `ready` the boot adopts the head the
//! checkout has only when every head part that moved since the plan is a setup part the journal
//! names, still at its journaled stamp. Any other moved part (an image, the canonical `Forkfile`,
//! the epoch, a manifest) refuses the boot with `checkout-drift`. The check reads no file tree, so
//! a service that writes unrelated files into the checkout never moves a head part.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use slipfork_forkfile::boot::SetupNode;
use slipfork_world::{HeldFolder, PROJECT_STATE_DIR};

use super::Parts;

/// The journal, `<project>/.slipfork/setup-writes.json`.
const JOURNAL: &str = "setup-writes.json";

/// Each journaled setup part's key, with the settled stamp its step left in the checkout.
type Writes = BTreeMap<String, String>;

/// The journal's write side, owned by the supervisor's `WorldRuntime`. Parallel install steps journal
/// under one gate, and every write lands atomically.
#[derive(Debug)]
pub(crate) struct Journal {
    project: PathBuf,
    gate: Mutex<()>,
}

impl Journal {
    /// Builds the journal for one checkout.
    pub(crate) fn new(project: &Path) -> Self {
        Self {
            project: project.to_path_buf(),
            gate: Mutex::new(()),
        }
    }

    /// Journals one successful tool step whose lockfile alone moved: `key` is the node's head part,
    /// `settled` the stamp it now holds. A corrupt journal fails the step rather than being rewritten.
    pub(crate) fn note(&self, key: String, settled: String) -> Result<(), String> {
        let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let mut writes = read(&self.project)?;
        writes.insert(key, settled);
        write(&self.project, &writes)
            .map_err(|error| format!("cannot write `{}`: {error}", path(&self.project).display()))
    }
}

/// Drops the journal, so a boot never inherits a setup write from an earlier boot.
pub(crate) fn reset(project: &Path) {
    let _ = HeldFolder::open(project)
        .and_then(|project| project.folder(Path::new(PROJECT_STATE_DIR)))
        .and_then(|state| state.remove(JOURNAL));
}

/// Whether the boot may adopt `current` in place of `planned`: see the module docs. A journal that
/// cannot be read refuses.
pub(crate) fn accepts(project: &Path, planned: &Parts, current: &Parts) -> bool {
    read(project).is_ok_and(|writes| accepted(planned, current, &writes))
}

/// The adoption rule: some head part moved, and every part that moved is a setup part the journal
/// names at exactly the stamp it now holds. A journaled part that did not move excuses nothing.
fn accepted(planned: &Parts, current: &Parts, writes: &Writes) -> bool {
    let moved: BTreeSet<&String> = planned
        .keys()
        .chain(current.keys())
        .filter(|key| planned.get(*key) != current.get(*key))
        .collect();
    !moved.is_empty()
        && moved.iter().all(|key| {
            SetupNode::is_setup_part(key)
                && writes
                    .get(*key)
                    .is_some_and(|settled| current.get(*key) == Some(settled))
        })
}

/// The journal's path as a message names it; every access goes through the held project.
fn path(project: &Path) -> PathBuf {
    project.join(PROJECT_STATE_DIR).join(JOURNAL)
}

/// Written beneath the held project: a `.slipfork` that is a link is refused, never written through.
fn write(project: &Path, writes: &Writes) -> io::Result<()> {
    let bytes = serde_json::to_vec(writes).map_err(io::Error::other)?;
    HeldFolder::open(project)?
        .ensure(Path::new(PROJECT_STATE_DIR))?
        .replace(JOURNAL, &bytes)
}

/// The journal as written: a missing journal is empty; an unreadable or corrupt one is an error that
/// names its file, so nothing is ever excused by a journal that cannot be trusted.
fn read(project: &Path) -> Result<Writes, String> {
    let target = path(project);
    let journal = Path::new(PROJECT_STATE_DIR).join(JOURNAL);
    match HeldFolder::open(project).and_then(|project| project.read(&journal)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("`{}` is corrupt: {error}", target.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Writes::new()),
        Err(error) => Err(format!("cannot read `{}`: {error}", target.display())),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{Journal, Writes, accepted, accepts, read, reset};
    use crate::daemon::lease::Parts;

    const SETUP: &str = "setup|front|front|pnpm install";

    fn parts(entries: &[(&str, &str)]) -> Parts {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn writes(entries: &[(&str, &str)]) -> Writes {
        parts(entries)
    }

    /// The head a boot planned: an epoch, the canonical Forkfile, an image, and one setup node.
    fn planned(setup: &str) -> Parts {
        parts(&[
            ("epoch", "e1"),
            ("canonical", "c1"),
            ("image|front", "i1"),
            (SETUP, setup),
        ])
    }

    /// A `pnpm install` whose lockfile alone moved rewrites only its own setup part, which the journal
    /// names at the stamp the step left: the boot adopts it.
    #[test]
    fn a_journaled_lockfile_write_alone_is_adopted() {
        let before = planned("s0");
        let after = planned("s1");
        assert!(accepted(&before, &after, &writes(&[(SETUP, "s1")])));
    }

    /// An edit to the canonical Forkfile moves a part no setup step journals: refuse, even beside a
    /// real lockfile write.
    #[test]
    fn any_other_part_moving_refuses_beside_a_lockfile_write() {
        let before = planned("s0");
        let mut after = planned("s1");
        after.insert("canonical".to_owned(), "c2".to_owned());
        assert!(!accepted(&before, &after, &writes(&[(SETUP, "s1")])));
    }

    /// A setup part that moved without a journal entry refuses: the write was never proved to be the
    /// lockfile's alone.
    #[test]
    fn an_unjournaled_setup_node_refuses() {
        let before = planned("s0");
        let after = planned("s1");
        assert!(!accepted(&before, &after, &writes(&[])));
    }

    /// A journal entry at a stamp other than the one the checkout now holds refuses: a later edit
    /// after the step moved the stamp.
    #[test]
    fn a_journaled_value_that_no_longer_matches_refuses() {
        let before = planned("s0");
        let after = planned("s1");
        assert!(!accepted(&before, &after, &writes(&[(SETUP, "s2")])));
    }

    /// Two install steps that both wrote lockfiles are adopted only when both were journaled.
    #[test]
    fn two_journaled_nodes_are_adopted_and_one_alone_is_not() {
        let before = parts(&[("setup|app|.|uv sync", "a0"), (SETUP, "p0")]);
        let after = parts(&[("setup|app|.|uv sync", "a1"), (SETUP, "p1")]);
        let both = writes(&[("setup|app|.|uv sync", "a1"), (SETUP, "p1")]);
        let only_uv = writes(&[("setup|app|.|uv sync", "a1")]);
        assert!(accepted(&before, &after, &both));
        assert!(!accepted(&before, &after, &only_uv));
    }

    /// A journaled node whose part did not move excuses nothing: the image moved, and the journal
    /// covers only the unchanged setup node.
    #[test]
    fn an_unchanged_journaled_node_excuses_nothing() {
        let before = planned("s0");
        let mut after = planned("s0");
        after.insert("image|front".to_owned(), "i2".to_owned());
        assert!(!accepted(&before, &after, &writes(&[(SETUP, "s0")])));
    }

    /// No moved part is never a refresh, whatever the journal says.
    #[test]
    fn no_moved_part_is_never_adopted() {
        let same = planned("s0");
        assert!(!accepted(&same, &same, &writes(&[(SETUP, "s0")])));
    }

    /// A corrupt journal refuses the adoption, and a write over it fails instead of rewriting it.
    #[test]
    fn a_corrupt_journal_refuses_and_is_never_rewritten() {
        let dir = tempfile::TempDir::new_in("/var/tmp").expect("disk-backed project");
        let project: &Path = dir.path();
        fs::create_dir_all(project.join(".slipfork")).expect("bookkeeping dir");
        fs::write(project.join(".slipfork/setup-writes.json"), b"not json").expect("corrupt");
        let before = planned("s0");
        let after = planned("s1");
        assert!(
            !accepts(project, &before, &after),
            "a corrupt journal refuses"
        );
        let note = Journal::new(project).note(SETUP.to_owned(), "s1".to_owned());
        assert!(note.is_err(), "a corrupt journal fails the step: {note:?}");
    }

    /// A journal round-trips through disk, and a reset journal records nothing.
    #[test]
    fn the_journal_round_trips_and_a_reset_clears_it() {
        let dir = tempfile::TempDir::new_in("/var/tmp").expect("disk-backed project");
        let project: &Path = dir.path();
        Journal::new(project)
            .note(SETUP.to_owned(), "s1".to_owned())
            .expect("journal the step");
        let recorded = read(project).expect("read the journal");
        assert_eq!(recorded.get(SETUP).map(String::as_str), Some("s1"));
        assert!(accepts(project, &planned("s0"), &planned("s1")));
        reset(project);
        assert!(read(project).expect("read after reset").is_empty());
    }

    /// A `.slipfork` that is a link refuses every access, and the folder it names is left untouched.
    #[test]
    fn a_linked_state_folder_is_never_written_read_or_cleared() {
        let dir = tempfile::TempDir::new_in("/var/tmp").expect("disk-backed lab");
        let project = dir.path().join("project");
        let beside = dir.path().join("beside");
        fs::create_dir_all(&project).expect("project dir");
        fs::create_dir_all(&beside).expect("folder beside the project");
        let kept = beside.join("setup-writes.json");
        fs::write(&kept, b"{}").expect("a file of the same name");
        std::os::unix::fs::symlink(&beside, project.join(".slipfork")).expect("link the folder");
        assert!(read(&project).is_err());
        let note = Journal::new(&project).note(SETUP.to_owned(), "s1".to_owned());
        assert!(
            note.is_err(),
            "a linked state folder fails the step: {note:?}"
        );
        reset(&project);
        assert_eq!(fs::read(&kept).expect("the file is still there"), b"{}");
        assert_eq!(fs::read_dir(&beside).expect("list the folder").count(), 1);
    }
}
