//! The fork's owner state, read from the ledger (`specs/03` §7.7): whether a checkout is a fork, the
//! rules and identities and baseline it froze, and the checkouts it was forked from. Every decision is
//! `slipfork_vcs`'s; this file only turns ledger rows into those plain values.
//!
//! `check_project` is the one owner check. `slipfork owners` and `fork`'s parent refusal both call it,
//! so a verdict never comes from a second reading of the ledger.

use std::path::{Path, PathBuf};

use slipfork_vcs::{Baseline, ChangedPath, CodeOwners, OwnedFork, VcsError, VcsWorkspace, Verdict};
use slipfork_world::ledger::{ForkLedger, ForkOwners, LedgerError};

/// A fork's owner state: its name, its frozen decision state, and the checkouts it was forked from.
#[derive(Debug, Clone)]
pub struct ForkCheck {
    /// The fork's name: the last component of its checkout.
    pub name: String,
    /// The frozen decision state; `slipfork_vcs` decides every path with it.
    pub fork: OwnedFork,
    ancestors: Vec<PathBuf>,
}

impl ForkCheck {
    /// The verdicts for everything this fork changed that its record does not excuse.
    ///
    /// # Errors
    ///
    /// Returns the `git` refusal, or [`VcsError::Unverified`] when the checkout has no `.git` of its own.
    pub fn changed(
        &self,
        vcs: &dyn VcsWorkspace,
        project: &Path,
    ) -> Result<Vec<Verdict>, VcsError> {
        self.fork.changed(vcs, project, &self.ancestors)
    }
}

/// Why a checkout's owner state could not be read.
#[derive(Debug)]
pub enum CheckError {
    /// `state.db` could not be read.
    Ledger(LedgerError),
    /// A fork whose owner record or baseline is missing: `slipfork up` writes it, and it is refused
    /// until then.
    NoRecord(String),
    /// A record that names a `CODEOWNERS` file it does not hold.
    Record(String),
}

/// The owner check of the checkout at `project`: `None` for a root, which is no fork and has no record.
///
/// # Errors
///
/// Returns [`CheckError`] when the ledger cannot be read, or a fork's record is missing or unreadable.
pub fn check_project(ledger: &ForkLedger, project: &Path) -> Result<Option<ForkCheck>, CheckError> {
    let checkout = canonical(project);
    let rows = ledger.list().map_err(CheckError::Ledger)?;
    let Some(row) = rows
        .worlds
        .iter()
        .find(|row| canonical(&row.checkout_path) == checkout)
    else {
        return Ok(None);
    };
    if !rows.forks.iter().any(|edge| edge.world_id == row.id) {
        return Ok(None);
    }
    let name = project
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let record = ledger
        .fork_owners()
        .map_err(CheckError::Ledger)?
        .into_iter()
        .find(|entry| entry.world_id == row.id);
    let fork = match record {
        Some(record) => fork_from_record(&name, &record).map_err(CheckError::Record)?,
        None => None,
    };
    let Some(fork) = fork else {
        return Err(CheckError::NoRecord(name));
    };
    let mut ancestors = Vec::new();
    let mut world = row.id;
    while let Some(edge) = rows.forks.iter().find(|edge| edge.world_id == world) {
        if ancestors.len() > rows.worlds.len() {
            break;
        }
        let Some(parent) = rows
            .worlds
            .iter()
            .find(|parent| parent.id == edge.parent_id)
        else {
            break;
        };
        ancestors.push(parent.checkout_path.clone());
        world = parent.id;
    }
    Ok(Some(ForkCheck {
        name,
        fork,
        ancestors,
    }))
}

/// The decision state of one ledger record. `Ok(None)` is a record with no baseline, which an older
/// build wrote; a `CODEOWNERS` path without its text is an error, never read as "no rules".
fn fork_from_record(name: &str, record: &ForkOwners) -> Result<Option<OwnedFork>, String> {
    let Some(baseline) = &record.baseline else {
        return Ok(None);
    };
    let rules = match (&record.path, &record.text) {
        (Some(path), Some(text)) => Some(CodeOwners::parse(path, text)),
        (None, None) => None,
        _ => return Err(format!("the owner record of fork `{name}` is incomplete")),
    };
    let baseline = Baseline {
        head: baseline.head.clone(),
        files: baseline
            .files
            .iter()
            .map(|file| ChangedPath {
                path: file.path.clone(),
                blob: file.blob.clone(),
            })
            .collect(),
    };
    Ok(Some(OwnedFork::new(
        rules,
        record.identities.clone(),
        baseline,
    )))
}

/// The path as far as the filesystem can resolve it; an absent path stays as written.
fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
