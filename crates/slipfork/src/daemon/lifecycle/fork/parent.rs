//! `fork` refuses to fork a parent fork whose own owner check fails (`specs/03` §7.7), so a fork of a
//! fork never makes a refused change look original. The parent is checked by the same `check_project`
//! as `slipfork owners`, and a parent fork with no owner record is refused until `up` writes one.

use std::path::Path;

use slipfork_vcs::{VcsWorkspace, Verdict, refusal};
use slipfork_world::ledger::ForkLedger;

use super::super::core::ledger_failure;
use super::failure::vcs_failure;
use crate::daemon::Failure;
use crate::world::owned::{CheckError, check_project};

/// Refuses to fork `parent` when it is a fork whose record is missing, or whose own owner check refuses
/// a change it holds. The root checkout is never refused here: it is not a fork.
pub(super) fn refuse_refused_parent(
    ledger: &ForkLedger,
    vcs: &dyn VcsWorkspace,
    parent: &Path,
) -> Result<(), Failure> {
    let Some(check) = check_project(ledger, parent).map_err(check_failure)? else {
        return Ok(());
    };
    let refused: Vec<Verdict> = check
        .changed(vcs, parent)
        .map_err(|error| vcs_failure(&error))?
        .into_iter()
        .filter(|verdict| !verdict.writable)
        .collect();
    if refused.is_empty() {
        return Ok(());
    }
    let (message, next) = refusal(&refused);
    Err(Failure::new(
        "owned-path",
        format!("cannot fork `{}`: {message}\nnext: {next}", check.name),
    ))
}

/// The failure a parent's unreadable owner state is, with the remedy for its cause.
fn check_failure(error: CheckError) -> Failure {
    match error {
        CheckError::Ledger(error) => ledger_failure(error),
        CheckError::NoRecord(name) => Failure::new(
            "owners-record",
            format!(
                "cannot fork `{name}`: it has no owner record yet\nnext: run `slipfork up` on the parent first"
            ),
        ),
        CheckError::Record(message) => Failure::new("owners-record", message),
    }
}
