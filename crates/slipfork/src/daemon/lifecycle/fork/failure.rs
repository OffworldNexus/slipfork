//! Fork refusals mapped to the daemon's typed codes and bare one-line messages.

use slipfork_vcs::VcsError;
use slipfork_world::Error as WorldError;

use crate::daemon::Failure;

/// Maps a Btrfs refusal to a typed code and a bare one-line message (the CLI owns the `next:`).
pub(in crate::daemon::lifecycle) fn btrfs_failure(error: &WorldError) -> Failure {
    match error {
        WorldError::NotBtrfs { path } => Failure::new(
            "not-btrfs",
            format!("the store `{}` is not on Btrfs", path.display()),
        ),
        WorldError::NestedMount { .. } => {
            Failure::new("nested-mount", first_line(&error.to_string()))
        }
        WorldError::UnsupportedEntry { .. } => {
            Failure::new("unsupported-entry", first_line(&error.to_string()))
        }
        WorldError::NotASubvolume { path } => Failure::new(
            "not-subvolume",
            format!("`{}` is not a Btrfs subvolume", path.display()),
        ),
        WorldError::RefusedDirtyCheckout { target } => {
            Failure::new("dirty-fork", format!("{target} has uncommitted changes"))
        }
        other => Failure::new("fork-failed", first_line(&other.to_string())),
    }
}

/// Maps a `VcsWorkspace` refusal to the daemon's typed frame codes.
pub(super) fn vcs_failure(error: &VcsError) -> Failure {
    match error {
        VcsError::Unavailable { .. } => Failure::new("git-missing", "`git` is not on PATH"),
        VcsError::NoBranch { .. } => Failure::new("git-branch", first_line(&error.to_string())),
        VcsError::Switch { .. } | VcsError::Command { .. } | VcsError::ExcludeFile { .. } => {
            Failure::new("git-switch", first_line(&error.to_string()))
        }
        VcsError::PrivateGit { .. } => Failure::new("git-private", first_line(&error.to_string())),
        VcsError::Unverified { .. } => {
            Failure::new("fork-state-unverified", first_line(&error.to_string()))
        }
    }
}

pub(super) fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("fork failed").to_owned()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn a_fork_on_a_store_that_is_not_btrfs_names_the_store_not_the_checkout() {
        let failure = btrfs_failure(&WorldError::NotBtrfs {
            path: PathBuf::from("/srv/store"),
        });
        assert_eq!(failure.code, "not-btrfs");
        assert_eq!(failure.message, "the store `/srv/store` is not on Btrfs");
    }
}
