//! The uv setup step's own lock write, reconciled with the boot's changed-checkout guard.
//!
//! `uv sync` rewrites the checkout's `uv.lock` when a `pyproject.toml` dependency was added without
//! a lock update. That write moves the head the boot planned, so the guard would refuse the boot's
//! own work. The uv step therefore records a refresh only when the checkout tree changed during the
//! step in `uv.lock` files and nothing else. The boot adopts the post-step head only when the head
//! it planned equals the pre-step head, and the current head equals the post-step head. Any other
//! change (a user edit before, during, or after the step) leaves no refresh, so the boot refuses.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use slipfork_forkfile::boot::stamp_of;
use slipfork_world::WorldName;

use super::desired_for;
use crate::daemon::Failure;

/// Slipfork's own bookkeeping directory: stamps and this refresh never count as checkout changes.
const BOOKKEEPING: &str = ".slipfork";
/// The refresh record, `<project>/.slipfork/uv-refresh.json`.
const REFRESH_FILE: &str = "uv-refresh.json";
/// The lockfile a `uv sync` step may rewrite.
const LOCK: &str = "uv.lock";

/// What one successful uv step proved: the head before it and the head after its lock write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Refresh {
    /// The head spec the step started from.
    pub(crate) pre: String,
    /// The head spec the checkout had once the step's lock write landed.
    pub(crate) post: String,
}

/// The head spec and every checkout file's content digest, taken at one moment.
#[derive(Debug, Clone)]
pub(crate) struct Snapshot {
    spec: String,
    files: BTreeMap<PathBuf, String>,
}

/// Takes the head and the checkout tree now.
///
/// # Errors
///
/// Fails when the checkout does not compile or cannot be read; the caller then records nothing,
/// so the boot refuses on any drift instead of trusting a half-read tree.
pub(crate) fn snapshot(project: &Path, world: &WorldName) -> Result<Snapshot, Failure> {
    let spec = desired_for(project, world)?.spec;
    let mut files = BTreeMap::new();
    collect(project, project, &mut files).map_err(|error| {
        Failure::new(
            "lease-head",
            format!(
                "cannot read the checkout `{}`: {error}\nnext: restore read access, then retry `slipfork up`",
                project.display()
            ),
        )
    })?;
    Ok(Snapshot { spec, files })
}

/// Digests every file under `dir`, keyed by its path relative to `root`; `.slipfork` is skipped.
fn collect(root: &Path, dir: &Path, files: &mut BTreeMap<PathBuf, String>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let relative = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        if relative == Path::new(BOOKKEEPING) {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect(root, &path, files)?;
        } else if kind.is_symlink() {
            files.insert(
                relative,
                format!("link:{}", fs::read_link(&path)?.display()),
            );
        } else {
            let bytes = fs::read(&path)?;
            files.insert(relative, stamp_of(&[(PathBuf::new(), Some(bytes))]));
        }
    }
    Ok(())
}

/// The paths added, removed, or rewritten between two snapshots.
fn changed(before: &Snapshot, after: &Snapshot) -> BTreeSet<PathBuf> {
    before
        .files
        .keys()
        .chain(after.files.keys())
        .filter(|path| before.files.get(*path) != after.files.get(*path))
        .cloned()
        .collect()
}

/// Records the refresh a uv step earns: the checkout changed during the step in `uv.lock` files
/// only. Returns whether a refresh was written; any other change clears the record instead.
pub(crate) fn record(project: &Path, before: &Snapshot, after: &Snapshot) -> bool {
    let moved = changed(before, after);
    let lock_only = !moved.is_empty()
        && moved
            .iter()
            .all(|path| path.file_name() == Some(OsStr::new(LOCK)));
    if !lock_only {
        clear(project);
        return false;
    }
    let refresh = Refresh {
        pre: before.spec.clone(),
        post: after.spec.clone(),
    };
    write(project, &refresh).is_ok()
}

/// Whether the boot may adopt `current` in place of `planned`: a uv step recorded that its own lock
/// write moved the head from exactly `planned` to exactly `current`.
pub(crate) fn accepts(project: &Path, planned: &str, current: &str) -> bool {
    read(project).is_some_and(|refresh| refresh.pre == planned && refresh.post == current)
}

/// Drops any refresh record, so a boot never inherits one from an earlier boot.
pub(crate) fn clear(project: &Path) {
    let _ = fs::remove_file(path(project));
}

fn path(project: &Path) -> PathBuf {
    project.join(BOOKKEEPING).join(REFRESH_FILE)
}

fn write(project: &Path, refresh: &Refresh) -> io::Result<()> {
    fs::create_dir_all(project.join(BOOKKEEPING))?;
    let bytes = serde_json::to_vec(refresh).map_err(io::Error::other)?;
    fs::write(path(project), bytes)
}

fn read(project: &Path) -> Option<Refresh> {
    fs::read(path(project))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{Snapshot, accepts, changed, clear, collect, record};

    fn project(prefix: &str) -> PathBuf {
        let dir = PathBuf::from("/var/tmp").join(format!("{prefix}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("disk-backed project");
        fs::write(dir.join("uv.lock"), "version = 1\n").expect("write uv.lock");
        fs::write(dir.join("pyproject.toml"), "[project]\nname = \"a\"\n")
            .expect("write pyproject");
        fs::write(dir.join("app.py"), "print('app')\n").expect("write app.py");
        dir
    }

    fn snapshot(spec: &str, dir: &Path) -> Snapshot {
        let mut files = std::collections::BTreeMap::new();
        collect(dir, dir, &mut files).expect("read the checkout tree");
        Snapshot {
            spec: spec.to_owned(),
            files,
        }
    }

    /// A `uv sync` that only rewrites `uv.lock` is the one change a refresh may absorb.
    #[test]
    fn a_lock_only_write_is_the_only_refreshable_change() {
        let dir = project("slipfork-refresh-lock");
        let before = snapshot("old", &dir);
        fs::write(dir.join("uv.lock"), "version = 1\nrevision = 6\n").expect("rewrite uv.lock");
        let after = snapshot("new", &dir);
        assert!(
            record(&dir, &before, &after),
            "a lock-only write earns a refresh"
        );
        assert!(accepts(&dir, "old", "new"));

        fs::write(dir.join("pyproject.toml"), "[project]\nname = \"b\"\n").expect("edit manifest");
        let edited = snapshot("edited", &dir);
        assert!(
            changed(&before, &edited).contains(Path::new("pyproject.toml")),
            "a manifest edit is a change the refresh never absorbs"
        );
        assert!(
            !record(&dir, &before, &edited),
            "a lock write plus a manifest edit earns nothing"
        );
        assert!(!accepts(&dir, "old", "edited"), "the record was cleared");
        let _ = fs::remove_dir_all(&dir);
    }

    /// The adoption rule: only the exact pre-step head may become the exact post-step head.
    #[test]
    fn an_edit_before_or_after_the_step_refuses_the_adoption() {
        let dir = project("slipfork-refresh-accept");
        let before = snapshot("pre", &dir);
        fs::write(dir.join("uv.lock"), "version = 1\nrevision = 6\n").expect("rewrite uv.lock");
        let after = snapshot("post", &dir);
        assert!(record(&dir, &before, &after));

        assert!(
            accepts(&dir, "pre", "post"),
            "the planned head adopts the post-step head"
        );
        assert!(
            !accepts(&dir, "other", "post"),
            "an edit before the step refuses"
        );
        assert!(
            !accepts(&dir, "pre", "later"),
            "an edit after the step refuses"
        );
        clear(&dir);
        assert!(
            !accepts(&dir, "pre", "post"),
            "a cleared record never adopts"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
