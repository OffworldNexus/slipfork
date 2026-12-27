//! Stamp persistence: per-step digests plus the epoch-paired world/PG checkpoint stamps.

mod epoch;

pub use epoch::{
    EpochState, PG_STAMP_FILE, WORLD_STAMP_FILE, WorldStamp, WorldStampStore, epoch_for,
    plan_epoch, step_digest, write_pg_checkpoint, write_pg_checkpoints,
};

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use slipfork_forkfile::boot::{InputSource, SetupNode, stamp_of};

use crate::boot::{BootStep, HookPhase};
use crate::error::{Error, Result};
use crate::layout::{HeldFolder, PROJECT_STATE_DIR};

/// The stamp a conditional setup step must match to be skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepStamp {
    /// `.slipfork/<key>` file name.
    pub key: String,
    /// Content digest written after a successful run.
    pub digest: String,
    /// The node whose inputs the digest covers; a finished step re-reads them to settle its stamp.
    pub node: SetupNode,
}

impl StepStamp {
    /// This stamp as the checkout holds it once the step has run: the digest a fresh plan computes
    /// from the inputs now on disk, such as the lockfile the install just wrote.
    #[must_use]
    pub fn settled<R: InputSource + ?Sized>(&self, source: &R) -> Self {
        let node = self.node.settled(source);
        Self {
            key: self.key.clone(),
            digest: node.stamp.clone(),
            node,
        }
    }
}

/// Stable `.slipfork/setup-<digest>.stamp` name, hashed with the compiler's own `stamp_of`.
pub(crate) fn stamp_key(node: &SetupNode) -> String {
    let inputs = vec![
        (
            PathBuf::from("image"),
            Some(node.image.clone().into_bytes()),
        ),
        (
            PathBuf::from("directory"),
            Some(node.directory.to_string_lossy().into_owned().into_bytes()),
        ),
        (
            PathBuf::from("command"),
            Some(node.command.clone().into_bytes()),
        ),
        (
            PathBuf::from("tool"),
            node.tool.clone().map(String::into_bytes),
        ),
    ];
    format!("setup-{}.stamp", stamp_of(&inputs))
}

/// `<project>/.slipfork`: stamps live in the project subvolume and survive `fork`.
///
/// A stamp is only trusted when the world and its PG sibling carry the same `world_epoch`;
/// otherwise every conditional step and fork hook re-runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StampStore {
    project: PathBuf,
    trusted: bool,
    fork_stamp: Option<WorldStamp>,
    /// Stamp keys whose recorded digest matches but whose on-disk outcome does not (an env that is
    /// missing, empty, or broken inside its image). Disk always overrides the recorded digest.
    stale: BTreeSet<String>,
}

impl StampStore {
    /// Builds a store whose stamps are honoured only when the epoch pair matches.
    #[must_use]
    pub fn gated(project: &Path, trusted: bool) -> Self {
        Self {
            project: project.to_path_buf(),
            trusted,
            fork_stamp: None,
            stale: BTreeSet::new(),
        }
    }

    /// Refuses to skip the conditional steps named by `keys` on this boot, whatever their digest.
    #[must_use]
    pub fn distrust(mut self, keys: impl IntoIterator<Item = String>) -> Self {
        self.stale.extend(keys);
        self
    }

    /// Builds a store for a forked world: when `trusted` is true, `fork_stamp` also gates
    /// `before-start` and `pre-deploy` hooks in 0ms against `<world>/.slipfork-world-stamp.json`.
    #[must_use]
    pub fn for_fork(project: &Path, trusted: bool, fork_stamp: Option<WorldStamp>) -> Self {
        Self {
            project: project.to_path_buf(),
            trusted,
            fork_stamp: trusted.then_some(fork_stamp).flatten(),
            stale: BTreeSet::new(),
        }
    }

    /// Whether the recorded stamp equals the planned digest and disk has not contradicted it.
    #[must_use]
    pub fn is_current(&self, stamp: &StepStamp) -> bool {
        self.trusted
            && !self.stale.contains(&stamp.key)
            && self
                .recorded(&stamp.key)
                .is_ok_and(|text| text.trim() == stamp.digest)
    }

    /// Whether `steps[index]` may be skipped in 0ms on this boot.
    #[must_use]
    pub fn is_step_current(&self, steps: &[BootStep], index: usize) -> bool {
        let Some(step) = steps.get(index) else {
            return false;
        };
        if let Some(stamp) = &step.stamp {
            return self.is_current(stamp);
        }
        if matches!(
            step.phase,
            Some(HookPhase::BeforeStart | HookPhase::PreDeploy)
        ) {
            return self
                .fork_stamp
                .as_ref()
                .is_some_and(|world| world.matches_hook(steps, index));
        }
        false
    }

    /// The stamp `key` as recorded, read beneath the project and never through a link.
    fn recorded(&self, key: &str) -> io::Result<String> {
        HeldFolder::open(&self.project)?.read_text(&Path::new(PROJECT_STATE_DIR).join(key))
    }

    /// Persists the digest atomically after a successful conditional step.
    pub fn record(&self, stamp: &StepStamp) -> Result<()> {
        HeldFolder::open(&self.project)
            .and_then(|project| project.ensure(Path::new(PROJECT_STATE_DIR)))
            .and_then(|state| state.replace(&stamp.key, format!("{}\n", stamp.digest).as_bytes()))
            .map_err(|source| {
                let target = self.project.join(PROJECT_STATE_DIR).join(&stamp.key);
                Error::io("write", &target, source)
            })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use slipfork_forkfile::boot::SetupNode;

    use super::{StampStore, StepStamp};

    /// A uv stamp whose digest matches on disk is still refused once the env it guards is found
    /// broken: `distrust` overrides the recorded digest, so the setup step re-runs.
    #[test]
    fn a_matching_stamp_over_a_broken_env_is_not_trusted() {
        let project = tempfile::TempDir::new_in("/var/tmp").expect("disk-backed project");
        let stamp = StepStamp {
            key: "setup-deadbeef.stamp".to_owned(),
            digest: "0123456789abcdef".to_owned(),
            node: SetupNode {
                image: "app".to_owned(),
                directory: PathBuf::from("front"),
                command: "pnpm install".to_owned(),
                tool: Some("pnpm".to_owned()),
                patterns: vec![PathBuf::from("front/pnpm-lock.yaml")],
                stamp: "0123456789abcdef".to_owned(),
                rest: "0123456789abcdef".to_owned(),
            },
        };
        StampStore::gated(project.path(), true)
            .record(&stamp)
            .expect("record the stamp");

        let trusted = StampStore::gated(project.path(), true);
        assert!(
            trusted.is_current(&stamp),
            "a matching stamp over a healthy env is trusted"
        );

        let broken = StampStore::gated(project.path(), true).distrust([stamp.key.clone()]);
        assert!(
            !broken.is_current(&stamp),
            "a matching stamp must stop being trusted once its env is broken"
        );

        let untrusted_boot = StampStore::gated(project.path(), false);
        assert!(!untrusted_boot.is_current(&stamp));
    }
}
