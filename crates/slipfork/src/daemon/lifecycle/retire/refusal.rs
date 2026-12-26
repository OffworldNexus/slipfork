//! The one refusal a fork or family verb prints, with the `kept` reason `gc` reports for it.
//!
//! `drop`, `gc`, `up`, and `fork` all decide through [`Refusal`], so the failure each verb prints and
//! the reason `gc` keeps a world can never disagree.

use std::path::{Path, PathBuf};

use slipfork_vcs::{ForkOnly, VcsError};
use slipfork_world::WorldState;

use super::super::core::{Core, ledger_failure};
use super::fork_label;
use crate::daemon::Failure;
/// The one decision that keeps a world's data, shared by `drop` and `slipfork gc`.
///
/// Each variant is one refusal; [`Refusal::reason`] is the `kept` word `gc` prints and
/// [`Refusal::failure`] the one line `drop` prints, so the two verbs can never disagree.
pub(crate) enum Refusal {
    /// The world is serving: its supervisor is alive or its row says it is running.
    Running { world: String },
    /// A fork of the family is still active.
    ForkActive { fork: String, root: String },
    /// A fork of the family still has its checkout under the family root.
    ForkCheckout {
        fork: String,
        root: String,
        checkout: PathBuf,
    },
    /// A fork's checkout sits outside its gone root: work `drop` never deletes.
    ForkOutsideRoot { fork: String, checkout: PathBuf },
    /// The world's store is not usable: not Btrfs, unreadable, or its disk unmounted.
    StoreUnusable(Failure),
    /// The ledger could not be read, so no world can be decided: the verb fails.
    Ledger(Failure),
    /// A fork a crashed `drop` or `gc` left `deleting`: `up` and `fork` refuse it until it is
    /// finished by `drop <fork>` or `gc`.
    Deleting { fork: String },
    /// A fork whose checkout holds uncommitted work: `gc` never discards it.
    Dirty { fork: String },
    /// A fork holding commits that exist only in it: `drop` and `gc` keep it until the commits are
    /// stored in the parent, which the `next:` command does.
    OnlyCommits { fork: String, only: ForkOnly },
    /// The fork's commits cannot be checked, because `git` cannot answer for it or its parent: `drop`
    /// and `gc` fail closed.
    CommitsUnverified { fork: String, error: VcsError },
}

impl Refusal {
    /// The `kept` reason `slipfork gc --json` reports for this refusal.
    pub(crate) const fn reason(&self) -> &'static str {
        match self {
            Self::Running { .. } => "running",
            Self::ForkActive { .. } => "fork-active",
            Self::ForkCheckout { .. } => "fork-checkout",
            Self::ForkOutsideRoot { .. } => "fork-outside-root",
            Self::StoreUnusable(_) => "store-unusable",
            Self::Ledger(_) => "ledger",
            Self::Deleting { .. } => "deleting",
            Self::Dirty { .. } => "dirty-fork",
            Self::OnlyCommits { .. } => "fork-only-commits",
            Self::CommitsUnverified { .. } => "fork-commits-unverified",
        }
    }

    /// The one failure `drop` prints for this refusal, with its `next:` remedy.
    pub(crate) fn failure(self) -> Failure {
        match self {
            Self::Running { world } => Failure::new(
                "world-running",
                format!(
                    "world `{world}` is still running\nnext: run `slipfork down {world}`, then retry `slipfork drop {world}`"
                ),
            ),
            Self::ForkActive { fork, root } => Failure::new(
                "world-running",
                format!(
                    "fork `{fork}` of `{root}` is still active\nnext: run `slipfork down {fork}` first"
                ),
            ),
            Self::ForkCheckout {
                fork,
                root,
                checkout,
            } => Failure::new(
                "fork-checkout",
                format!(
                    "fork `{fork}` of `{root}` still has its checkout at `{}`\nnext: move or drop that fork first, then retry `slipfork drop {root}`",
                    checkout.display()
                ),
            ),
            Self::ForkOutsideRoot { fork, checkout } => Failure::new(
                "fork-outside-root",
                format!(
                    "fork `{fork}` has its checkout at `{}`, outside its gone root\nnext: move or delete that checkout yourself, then retry `slipfork drop {fork}`",
                    checkout.display()
                ),
            ),
            Self::Deleting { fork } => Failure::new(
                "fork-deleting",
                format!(
                    "fork `{fork}` is half-deleted by an interrupted drop\nnext: slipfork drop {fork} (or slipfork gc, which finishes it too)"
                ),
            ),
            Self::Dirty { fork } => Failure::new(
                "dirty-fork",
                format!("fork `{fork}` has uncommitted changes"),
            ),
            Self::OnlyCommits { fork, only } => {
                let holders = only
                    .holders
                    .iter()
                    .map(|holder| format!("{} ({})", holder.label, commit_count(holder.commits)))
                    .collect::<Vec<_>>()
                    .join(", ");
                Failure::new(
                    "fork-only-commits",
                    format!(
                        "fork `{fork}` has commits that exist only in it: {holders}\nnext: {}",
                        only.rescue
                    ),
                )
            }
            Self::CommitsUnverified { fork, error } => {
                let reason = error.to_string();
                Failure::new(
                    "fork-commits-unverified",
                    format!(
                        "cannot check fork `{fork}` for commits only it holds: {}\nnext: fix that, or run `slipfork drop {fork} -f` to discard the fork anyway",
                        reason.lines().next().unwrap_or_default()
                    ),
                )
            }
            Self::StoreUnusable(failure) | Self::Ledger(failure) => failure,
        }
    }
}

/// `1 commit` or `N commits`.
fn commit_count(commits: usize) -> String {
    if commits == 1 {
        "1 commit".to_owned()
    } else {
        format!("{commits} commits")
    }
}

impl Core {
    /// The refusal for a fork a crashed `drop` left `deleting`, which `up` (the project's own row,
    /// or the `requested` fork of its family) and `fork <name>` (under `project`'s family) name.
    /// Roots are never `deleting`, so a root never refuses here.
    pub(crate) fn deleting_refusal(
        &self,
        project: &Path,
        requested: Option<&str>,
    ) -> Result<Option<Refusal>, Failure> {
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let family = slipfork_world::fork_checkout(project)
            .map_or_else(|| project.to_path_buf(), |(root, _)| root);
        let Some(root) = rows.worlds.iter().find(|row| row.checkout_path == family) else {
            return Ok(None);
        };
        // A plain `up` in a deleting fork's checkout is that fork's own row, and a boot or `fork`
        // names it through `requested`, by fork name or by world name.
        let deleting = rows
            .worlds
            .iter()
            .filter(|row| row.state == WorldState::Deleting)
            .find(|row| {
                rows.forks.iter().any(|edge| {
                    edge.world_id == row.id
                        && edge.root_id == root.id
                        && (row.checkout_path == project
                            || requested
                                .is_some_and(|name| edge.name == name || row.world_name == name))
                })
            });
        Ok(deleting.map(|row| Refusal::Deleting {
            fork: fork_label(&rows.forks, row).to_owned(),
        }))
    }
}
