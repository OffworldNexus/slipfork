//! The fork's owner record (`specs/03` §7.7): the parent's `CODEOWNERS` is read before the snapshot,
//! and the fork checkout's baseline is read after it. Nothing is enforced here; the record is kept.

use std::path::Path;

use slipfork_vcs::{CodeOwners, VcsWorkspace, normalize_identity};
use slipfork_world::ledger::{BaselineFile, OwnersBaseline, OwnersRecord};

use super::failure::{first_line, vcs_failure};
use crate::daemon::Failure;

/// What `fork` decided from the parent's rules before it snapshots anything.
pub(super) struct OwnersPlan {
    identities: Vec<String>,
    owners: Option<CodeOwners>,
    /// One line each for stderr: an identity that owns nothing, and a skipped line.
    pub(super) notices: Vec<String>,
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
        let root = vcs.work_root(parent).map_err(|error| vcs_failure(&error))?;
        let owners = CodeOwners::read(&root).map_err(|error| {
            Failure::new(
                "owners-read",
                format!(
                    "cannot read the CODEOWNERS file under `{}`: {}",
                    root.display(),
                    first_line(&error.to_string())
                ),
            )
        })?;
        let notices = notices(&identities, owners.as_ref());
        Ok(Self {
            identities,
            owners,
            notices,
        })
    }

    /// The record to freeze, with the baseline of the fork checkout as it stands after the snapshot.
    pub(super) fn record(
        &self,
        vcs: &dyn VcsWorkspace,
        fork: &Path,
    ) -> Result<OwnersRecord, Failure> {
        let Some(owners) = &self.owners else {
            return Ok(OwnersRecord {
                identities: self.identities.clone(),
                ..OwnersRecord::default()
            });
        };
        let state = vcs.work_state(fork).map_err(|error| vcs_failure(&error))?;
        let files = state
            .changed
            .into_iter()
            .filter(|changed| !owners.owners_of(&changed.path).is_empty())
            .map(|changed| BaselineFile {
                path: changed.path,
                blob: changed.blob,
            })
            .collect();
        Ok(OwnersRecord {
            path: Some(owners.path().to_owned()),
            text: Some(owners.text().to_owned()),
            identities: self.identities.clone(),
            baseline: Some(OwnersBaseline {
                head: state.head,
                files,
            }),
        })
    }
}

/// The stderr notices: identities that own nothing in the file, and lines the file skips.
fn notices(identities: &[String], owners: Option<&CodeOwners>) -> Vec<String> {
    let Some(owners) = owners else {
        return identities
            .iter()
            .map(|identity| format!("--as {identity} owns nothing: this project has no CODEOWNERS"))
            .collect();
    };
    let mut notices: Vec<String> = owners
        .skipped()
        .iter()
        .map(|line| format!("line {line} of {} is invalid and skipped", owners.path()))
        .collect();
    notices.extend(
        identities
            .iter()
            .filter(|identity| !owners.names(identity))
            .map(|identity| format!("--as {identity} owns nothing in {}", owners.path())),
    );
    notices
}

#[cfg(test)]
mod tests {
    use slipfork_vcs::CodeOwners;

    use super::notices;

    #[test]
    fn a_skipped_line_is_named_by_its_number_and_an_unknown_identity_by_name() {
        let owners = CodeOwners::parse(".github/CODEOWNERS", "*  @all\n!bad @x\n/ok @xowap\n");
        let identities = vec!["@xowap".to_owned(), "@nobody".to_owned()];
        assert_eq!(
            notices(&identities, Some(&owners)),
            vec![
                "line 2 of .github/CODEOWNERS is invalid and skipped".to_owned(),
                "--as @nobody owns nothing in .github/CODEOWNERS".to_owned(),
            ]
        );
    }

    #[test]
    fn a_project_without_codeowners_says_each_identity_owns_nothing() {
        assert_eq!(
            notices(&["@xowap".to_owned()], None),
            vec!["--as @xowap owns nothing: this project has no CODEOWNERS".to_owned()]
        );
        assert!(notices(&[], None).is_empty());
    }

    #[test]
    fn an_identity_the_file_names_and_a_clean_file_produce_no_notice() {
        let owners = CodeOwners::parse(".github/CODEOWNERS", "* @Xowap\n");
        assert!(notices(&["@xowap".to_owned()], Some(&owners)).is_empty());
    }
}
