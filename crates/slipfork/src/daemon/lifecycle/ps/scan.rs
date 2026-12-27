//! The checkout files a freshness answer reads, with their modification times.
//!
//! A git checkout is listed by git through `VcsWorkspace::listed_files`, so `.gitignore` decides. A
//! folder with no `.git` of its own is walked here, within a fixed entry cap and time budget. Neither
//! path reads `.git`, dependency installs, caches or build output, and neither runs under the daemon
//! lock: the caller reaches this only after the lock is released.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use slipfork_vcs::{FileListing, VcsWorkspace};
use slipfork_world::relative_path_string;

use super::changed::{is_skipped, within};

/// The most entries a plain folder's walk visits before its answer is unknown.
const WALK_ENTRY_CAP: usize = 20_000;
/// The longest a plain folder's walk may run before its answer is unknown.
const WALK_BUDGET: Duration = Duration::from_secs(2);

/// Every counted file under `scopes`, with its modification time in epoch milliseconds, or `None`
/// when the checkout's files are unknown. Skipped folders never appear.
#[must_use]
pub(super) fn stat_scope(
    vcs: &dyn VcsWorkspace,
    project: &Path,
    scopes: &[String],
) -> Option<Vec<(String, u64)>> {
    let listed = match vcs.listed_files(project, scopes) {
        FileListing::Listed(files) => files,
        FileListing::Plain => walk(project, scopes)?,
        FileListing::Unknown => return None,
    };
    let mut paths: Vec<String> = listed
        .into_iter()
        .filter(|path| !is_skipped(path) && scopes.iter().any(|scope| within(path, scope)))
        .collect();
    paths.sort();
    paths.dedup();
    Some(
        paths
            .into_iter()
            .filter_map(|path| mtime_ms(&project.join(&path)).map(|ms| (path, ms)))
            .collect(),
    )
}

/// Every file and symlink under `scopes` in a folder with no `.git`. `None` past the entry cap or
/// the time budget, so a huge tree answers unknown instead of stalling the status call.
fn walk(project: &Path, scopes: &[String]) -> Option<Vec<String>> {
    let started = Instant::now();
    let mut pending: Vec<PathBuf> = scopes.iter().map(|scope| project.join(scope)).collect();
    let mut found = Vec::new();
    let mut visited = 0_usize;
    while let Some(path) = pending.pop() {
        visited += 1;
        if visited > WALK_ENTRY_CAP || started.elapsed() > WALK_BUDGET {
            return None;
        }
        let Ok(rel) = path.strip_prefix(project) else {
            continue;
        };
        let Some(rel) = relative_path_string(rel) else {
            continue;
        };
        if is_skipped(&rel) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(entries) = fs::read_dir(&path) {
                pending.extend(entries.flatten().map(|entry| entry.path()));
            }
        } else {
            found.push(rel);
        }
    }
    Some(found)
}

/// The modification time in epoch milliseconds of an existing regular file.
fn mtime_ms(path: &Path) -> Option<u64> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let since = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(since.as_millis()).ok()
}
