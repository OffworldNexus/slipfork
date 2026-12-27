//! `ps` in two steps. The facts are gathered under the daemon lock into a [`PsPlan`]; the lock is then
//! released, and [`PsPlan::finish`] reads the checkouts, but only for a request that asked for a scan.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use slipfork_vcs::VcsWorkspace;
use slipfork_world::LedgerRows;

use super::changed::{self, Question};
use crate::ps::{PsReply, PsWorld, assemble_reply, collapse_duplicate_worlds};

/// One live world's checkout and the freshness questions its services ask of it.
pub(crate) struct Pending {
    pub(super) project: PathBuf,
    pub(super) questions: Vec<Question>,
}

/// The `ps` facts gathered under the daemon lock. Nothing here touches a checkout.
pub(crate) struct PsPlan {
    pub(super) rows: LedgerRows,
    pub(super) built: BTreeMap<i64, PsWorld>,
    pub(super) pending: BTreeMap<i64, Pending>,
    pub(super) vcs: Arc<dyn VcsWorkspace>,
}

impl PsPlan {
    /// Measures the freshness questions when `scan` is set, then assembles the reply.
    #[must_use]
    pub(crate) fn finish(mut self, scan: bool) -> PsReply {
        if scan {
            self.measure();
        }
        collapse_duplicate_worlds(&self.rows, &mut self.built);
        assemble_reply(&self.rows, self.built)
    }

    /// Answers every question with one listing per checkout, however many worlds share it.
    fn measure(&mut self) {
        let mut by_project: BTreeMap<PathBuf, Vec<(i64, Question)>> = BTreeMap::new();
        for (id, pending) in std::mem::take(&mut self.pending) {
            by_project
                .entry(pending.project)
                .or_default()
                .extend(pending.questions.into_iter().map(|question| (id, question)));
        }
        for (project, asks) in by_project {
            let (ids, questions): (Vec<i64>, Vec<Question>) = asks.into_iter().unzip();
            let answers = changed::measure(self.vcs.as_ref(), &project, &questions);
            for ((id, question), changes) in ids.into_iter().zip(questions).zip(answers) {
                let Some(world) = self.built.get_mut(&id) else {
                    continue;
                };
                let Some(service) = world.services.get_mut(question.service) else {
                    continue;
                };
                service.changed_since_start = changes.code;
                service.config_changed_since_up = changes.config;
            }
        }
    }
}
