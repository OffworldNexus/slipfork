//! The Storage remedy every "not on Btrfs" line ends with: `cd` into the first writable Btrfs
//! mount `slipfork doctor` lists, or mount a workspace image when none is listed.
//!
//! The doctor's Storage row and every refusal that asks for a Btrfs folder share this wording, so
//! the reader is told the same thing wherever the project is refused.

use super::probe::writable;
use super::workspace::{BtrfsMounts, shell_path, shorten};
use crate::world::HostEnv;

/// The remedy from the first listed mount (already shortened for display), or the install guide
/// when none is listed. `retry` is the command to run once the folder is on Btrfs; `verify` is the
/// command to run once a workspace image is mounted.
#[must_use]
pub(super) fn storage_remedy(first_mount: Option<&str>, retry: &str, verify: &str) -> String {
    match first_mount {
        Some(mount) => format!("cd {}, then run `{retry}` there", shell_path(mount)),
        None => format!(
            "mount a Btrfs workspace image (Install guide, \"Only on ext4 or XFS\"), then run `{verify}`"
        ),
    }
}

/// The remedy a refusal prints: rerun `command` once the project sits on a listed Btrfs mount.
///
/// The first listed mount is picked the way the doctor picks it: the same mount table, filtered by
/// the same writability probe, shortened under the same home folder.
#[must_use]
pub(crate) fn storage_remedy_for(host: &HostEnv, command: &str) -> String {
    let mounts = BtrfsMounts::select(&host.mount_table, writable);
    let first = mounts
        .points()
        .first()
        .map(|point| shorten(point, host.home.as_deref()));
    storage_remedy(first.as_deref(), command, command)
}

#[cfg(test)]
mod tests {
    use super::storage_remedy;

    #[test]
    fn a_listed_mount_is_the_cd_target_and_none_is_the_install_guide() {
        assert_eq!(
            storage_remedy(Some("~/slipfork"), "slipfork up", "slipfork doctor"),
            "cd ~/slipfork, then run `slipfork up` there"
        );
        assert_eq!(
            storage_remedy(Some("~/my drive"), "slipfork fork", "slipfork fork"),
            "cd ~/'my drive', then run `slipfork fork` there",
            "a mount with a space is quoted for the shell"
        );
        assert_eq!(
            storage_remedy(None, "slipfork up", "slipfork doctor"),
            "mount a Btrfs workspace image (Install guide, \"Only on ext4 or XFS\"), then run `slipfork doctor`"
        );
        assert_eq!(
            storage_remedy(None, "slipfork drop", "slipfork drop"),
            "mount a Btrfs workspace image (Install guide, \"Only on ext4 or XFS\"), then run `slipfork drop`"
        );
    }
}
