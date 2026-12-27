//! The fork's owner record and lock notices (`specs/03` §7.7). The parent's `CODEOWNERS` is read
//! before the snapshot, and the fork checkout's baseline is read after it. The record is kept in the
//! ledger; the lock plan is built from it and the checkout (`locks.rs`).

use std::path::Path;

use serde::Serialize;
use slipfork_vcs::{CodeOwners, VcsWorkspace, normalize_identity};
use slipfork_world::ledger::{BaselineFile, OwnersBaseline, OwnersRecord};
use slipfork_world::{LockPlan, MAX_SINGLE_LOCKS, PlanNotice};

use super::failure::{first_line, vcs_failure};
use crate::daemon::Failure;

/// One line `fork` prints on stderr: a warning (`⚠`), or a fact about the fork (`•`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(in crate::daemon) struct Notice {
    pub(in crate::daemon) warn: bool,
    pub(in crate::daemon) text: String,
}

impl Notice {
    fn warn(text: String) -> Self {
        Self { warn: true, text }
    }

    /// A fact about the fork, not a warning.
    pub(in crate::daemon) fn info(text: String) -> Self {
        Self { warn: false, text }
    }
}

/// What `fork` decided from the parent's rules before it snapshots anything.
pub(super) struct OwnersPlan {
    identities: Vec<String>,
    owners: Option<CodeOwners>,
    /// The notices the rules alone give: an identity that owns nothing, and a skipped line.
    pub(super) notices: Vec<Notice>,
}

impl OwnersPlan {
    /// Validates every `--as` identity and reads the parent's `CODEOWNERS`.
    pub(super) fn read(
        vcs: &dyn VcsWorkspace,
        parent: &Path,
        requested: &[String],
    ) -> Result<Self, Failure> {
        let mut identities: Vec<String> = Vec::new();
        for raw in requested {
            let identity = normalize_identity(raw).ok_or_else(|| {
                Failure::new(
                    "bad-identity",
                    format!("`--as {raw}` is not a user, a team or an email"),
                )
            })?;
            if !identities.contains(&identity) {
                identities.push(identity);
            }
        }
        let owners = read_rules(vcs, parent)?;
        let notices = notices(&identities, owners.as_ref());
        Ok(Self {
            identities,
            owners,
            notices,
        })
    }

    /// The parent's `CODEOWNERS`, or `None` when the project has none.
    pub(super) fn owners(&self) -> Option<&CodeOwners> {
        self.owners.as_ref()
    }

    /// The normalized identities `--as` gave the fork.
    pub(super) fn identities(&self) -> &[String] {
        &self.identities
    }

    /// The record to freeze, with the baseline of the fork checkout as it stands after the snapshot.
    /// Every fork gets a baseline, even one without `CODEOWNERS`, so a record is never mistaken for
    /// a fork an older build made.
    pub(super) fn record(
        &self,
        vcs: &dyn VcsWorkspace,
        fork: &Path,
    ) -> Result<OwnersRecord, Failure> {
        let state = vcs.work_state(fork).map_err(|error| vcs_failure(&error))?;
        let files = match &self.owners {
            Some(owners) => state
                .changed
                .into_iter()
                .filter(|changed| !owners.owners_of(&changed.path).is_empty())
                .map(|changed| BaselineFile {
                    path: changed.path,
                    blob: changed.blob,
                })
                .collect(),
            None => Vec::new(),
        };
        Ok(OwnersRecord {
            path: self.owners.as_ref().map(|owners| owners.path().to_owned()),
            text: self.owners.as_ref().map(|owners| owners.text().to_owned()),
            identities: self.identities.clone(),
            baseline: Some(OwnersBaseline {
                head: state.head,
                files,
            }),
        })
    }
}

/// The `CODEOWNERS` GitHub would read for the checkout `project`, from the top of its work tree.
pub(super) fn read_rules(
    vcs: &dyn VcsWorkspace,
    project: &Path,
) -> Result<Option<CodeOwners>, Failure> {
    let root = vcs
        .work_root(project)
        .map_err(|error| vcs_failure(&error))?;
    CodeOwners::read(&root).map_err(|error| {
        Failure::new(
            "owners-read",
            format!(
                "cannot read the CODEOWNERS file under `{}`: {}",
                root.display(),
                first_line(&error.to_string())
            ),
        )
    })
}

/// The notices the rules alone give: lines the file skips, and identities that own nothing in it.
fn notices(identities: &[String], owners: Option<&CodeOwners>) -> Vec<Notice> {
    let Some(owners) = owners else {
        return identities
            .iter()
            .map(|identity| {
                Notice::warn(format!(
                    "--as {identity} owns nothing: this project has no CODEOWNERS"
                ))
            })
            .collect();
    };
    let mut notices: Vec<Notice> = owners
        .skipped()
        .iter()
        .map(|line| {
            Notice::warn(format!(
                "line {line} of {} is invalid and skipped",
                owners.path()
            ))
        })
        .collect();
    notices.extend(
        identities
            .iter()
            .filter(|identity| !owners.names(identity))
            .map(|identity| {
                Notice::warn(format!("--as {identity} owns nothing in {}", owners.path()))
            }),
    );
    notices
}

/// The notices of a fork's lock plan, in the words `specs/02` §5 gives. Phase 1 reports the plan;
/// the read-only lines describe what the plan locks once `world-init` applies it.
pub(super) fn lock_notices(plan: &LockPlan) -> Vec<Notice> {
    plan.notices
        .iter()
        .map(|notice| match notice {
            PlanNotice::WholeProject {
                pattern,
                owners,
                path,
                line,
            } => Notice::warn(format!(
                "the whole project is read-only in this fork: {pattern} belongs to {} ({path}:{line})",
                owners.join(", ")
            )),
            PlanNotice::ReadOnly { count, path } => {
                Notice::info(format!("{count} paths are read-only in this fork ({path})"))
            }
            PlanNotice::MissingFiles { count } => Notice::info(format!(
                "{count} owned files do not exist yet: checked by slipfork owners, not locked"
            )),
            PlanNotice::TooMany { pattern, matched } => Notice::warn(format!(
                "{pattern} matches {matched} files, past the {MAX_SINGLE_LOCKS} a fork can lock one by one in total: checked by slipfork owners"
            )),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use slipfork_vcs::CodeOwners;
    use slipfork_world::{LockPlan, PlanNotice};

    use super::{Notice, lock_notices, notices};

    #[test]
    fn a_skipped_line_is_named_by_its_number_and_an_unknown_identity_by_name() {
        let owners = CodeOwners::parse(".github/CODEOWNERS", "*  @all\n!bad @x\n/ok @xowap\n");
        let identities = vec!["@xowap".to_owned(), "@nobody".to_owned()];
        assert_eq!(
            notices(&identities, Some(&owners)),
            vec![
                Notice::warn("line 2 of .github/CODEOWNERS is invalid and skipped".to_owned()),
                Notice::warn("--as @nobody owns nothing in .github/CODEOWNERS".to_owned()),
            ]
        );
    }

    #[test]
    fn a_project_without_codeowners_says_each_identity_owns_nothing() {
        assert_eq!(
            notices(&["@xowap".to_owned()], None),
            vec![Notice::warn(
                "--as @xowap owns nothing: this project has no CODEOWNERS".to_owned()
            )]
        );
        assert!(notices(&[], None).is_empty());
    }

    #[test]
    fn an_identity_the_file_names_and_a_clean_file_produce_no_notice() {
        let owners = CodeOwners::parse(".github/CODEOWNERS", "* @Xowap\n");
        assert!(notices(&["@xowap".to_owned()], Some(&owners)).is_empty());
    }

    #[test]
    fn each_plan_notice_keeps_its_words_and_its_level() {
        let plan = LockPlan {
            notices: vec![
                PlanNotice::WholeProject {
                    pattern: "*".to_owned(),
                    owners: vec!["@acme/team".to_owned()],
                    path: ".github/CODEOWNERS".to_owned(),
                    line: 1,
                },
                PlanNotice::ReadOnly {
                    count: 14,
                    path: ".github/CODEOWNERS".to_owned(),
                },
                PlanNotice::MissingFiles { count: 3 },
                PlanNotice::TooMany {
                    pattern: "*.ts".to_owned(),
                    matched: 4312,
                },
            ],
            ..LockPlan::default()
        };
        assert_eq!(
            lock_notices(&plan),
            vec![
                Notice::warn(
                    "the whole project is read-only in this fork: * belongs to @acme/team (.github/CODEOWNERS:1)"
                        .to_owned()
                ),
                Notice::info(
                    "14 paths are read-only in this fork (.github/CODEOWNERS)".to_owned()
                ),
                Notice::info(
                    "3 owned files do not exist yet: checked by slipfork owners, not locked".to_owned()
                ),
                Notice::warn(
                    "*.ts matches 4312 files, past the 1000 a fork can lock one by one in total: checked by slipfork owners"
                        .to_owned()
                ),
            ]
        );
    }
}
