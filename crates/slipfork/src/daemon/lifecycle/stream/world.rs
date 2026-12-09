//! The live world a `shell` or `exec` addresses: its pod root, its name, and the pods it runs.
//!
//! Both the pod root and the name come from the one world entity `Core` keeps for the project, so
//! a request reads its world once and never consults the `ps` roster. A booting or absent world is
//! refused here.

use std::path::{Path, PathBuf};

use slipfork_world::control::list_pods;

use super::super::core::{Core, World};
use crate::daemon::Failure;
use crate::daemon::rpc::key_of;

/// The live world a `shell` or `exec` addresses: the pod root its control socket answers on, and
/// the name its one-off prompt shows.
pub(super) struct LiveWorld {
    pods_dir: PathBuf,
    pub(super) name: String,
}

impl LiveWorld {
    /// The ids of the pods the control socket reports running. A socket that does not answer is
    /// refused, so an unreachable world is never read as "nothing is running".
    pub(super) fn running_pods(&self) -> Result<Vec<String>, Failure> {
        let pods = list_pods(&self.pods_dir).map_err(|error| {
            Failure::new(
                "world-refused",
                format!("the live world did not list its pods: {error}"),
            )
        })?;
        Ok(pods
            .into_iter()
            .filter(|pod| pod.running)
            .map(|pod| pod.id)
            .collect())
    }
}

impl Core {
    /// The live world `project` runs: its pod root and its name, both read from the one world
    /// entity. A booting or absent world is refused here, so no caller reads a half-started world.
    pub(super) fn serving_world(&self, project: &Path) -> Result<LiveWorld, Failure> {
        let entity = self
            .worlds
            .get(&key_of(project))
            .ok_or_else(|| Failure::new("no-world", "no world is running in this project"))?;
        match entity {
            World::Booting { row, .. } => Err(Failure::new(
                "world-booting",
                format!("world `{}` is still starting", row.world_name),
            )),
            World::Live { row, .. } => {
                let pods_dir = row.pods_dir.clone().ok_or_else(|| {
                    Failure::new("no-world", "no world is running in this project")
                })?;
                Ok(LiveWorld {
                    pods_dir,
                    name: row.world_name.clone(),
                })
            }
        }
    }

    /// The live world's pod root.
    pub(in crate::daemon::lifecycle) fn live_pods_dir(
        &self,
        project: &Path,
    ) -> Result<PathBuf, Failure> {
        self.serving_world(project).map(|live| live.pods_dir)
    }
}
