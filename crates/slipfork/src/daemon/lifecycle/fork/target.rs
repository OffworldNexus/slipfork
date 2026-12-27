//! The validated fork target, resolved under a brief `Core` lock before `CHECKPOINT` runs.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;
use slipfork_vcs::VcsWorkspace;
use slipfork_world::{ForkName, StoreLayout, WorldName};

use super::super::core::{Core, World};
use super::super::up::{invoking_env, require_env_refs};
use super::failure::{first_line, vcs_failure};
use super::{param_name, project_param};
use crate::daemon::Failure;
use crate::daemon::rpc::key_of;
use crate::world::elapsed_ms;
use crate::world::features::WorldFeatures;

/// Validated fork target resolved under a brief `Core` lock so `git` branch discovery runs with
/// zero daemon locks held.
pub(in crate::daemon) struct ForkTarget {
    pub(super) project: PathBuf,
    pub(super) world: WorldName,
    pub(super) store_root: PathBuf,
    pub(super) pods_dir: PathBuf,
    pub(super) requested_name: Option<String>,
    pub(super) vcs: Arc<dyn VcsWorkspace>,
    pub(super) started: Instant,
    /// Feature override typed on the `fork` request; `None` inherits the snapshot's file.
    pub(super) features: Option<WorldFeatures>,
    /// The invoking shell's environment the fork's `__supervise` boots with.
    pub(super) env: BTreeMap<String, String>,
    /// The `--as` identities the fork asked for, before they are validated and frozen.
    pub(super) identities: Vec<String>,
}

impl ForkTarget {
    /// Refuses the fork before its `CHECKPOINT` when a `$env.KEY` its world reads is unset.
    pub(in crate::daemon) fn require_env(&self) -> Result<(), Failure> {
        require_env_refs(&self.project, &self.env, self.features.as_ref())
    }

    /// Refuses a project that is a subfolder of another repository, before anything is created: a
    /// fork would have no git of its own, so git would read the enclosing repository for it.
    fn refuse_subfolder(&self) -> Result<(), Failure> {
        let Some(root) = self
            .vcs
            .repository_root_above(&self.project)
            .map_err(|error| vcs_failure(&error))?
        else {
            return Ok(());
        };
        let project = self.project.display();
        let top = root.display();
        Err(Failure::new(
            "fork-subfolder",
            format!(
                "`{project}` is a subfolder of the repository `{top}`, so it cannot be forked\nnext: put the Forkfile at `{top}`, then run `slipfork up` and `slipfork fork` there"
            ),
        ))
    }

    /// Resolves the fork slug outside all locks, returning `(branch_name, fork, preflight_ms)`.
    pub(in crate::daemon) fn prepare_outside_locks(
        &self,
    ) -> Result<(String, ForkName, u64), Failure> {
        self.refuse_subfolder()?;
        let started = Instant::now();
        let raw_name = match &self.requested_name {
            Some(name) => name.clone(),
            None => {
                let branch = self
                    .vcs
                    .branch(&self.project)
                    .map_err(|error| vcs_failure(&error))?;
                slipfork_forkfile::DnsLabel::slug(&branch)
                    .map_err(|error| Failure::new("invalid-fork", error.message(&branch)))?
            }
        };
        let fork = ForkName::parse(&raw_name)
            .map_err(|error| Failure::new("invalid-fork", error.to_string()))?;
        Ok((raw_name, fork, elapsed_ms(started)))
    }
}

impl Core {
    /// Validates the live parent world under a short lock before `CHECKPOINT` runs unlocked.
    pub(in crate::daemon) fn inspect_fork(&self, params: &Value) -> Result<ForkTarget, Failure> {
        let started = Instant::now();
        let project = project_param(params)?;
        // A name a crashed `drop` left `deleting` is refused before anything else, including the
        // parent-world check below, so the remedy is always `slipfork drop <name>`.
        if let Some(name) = super::param_name(params)
            && let Some(refusal) = self.deleting_refusal(&project, Some(name))?
        {
            return Err(refusal.failure());
        }
        let (parent, pods_dir) = match self.worlds.get(&key_of(&project)) {
            Some(World::Live { row, .. }) => {
                let Some(pods_dir) = row.pods_dir.clone() else {
                    return Err(Failure::new(
                        "no-world",
                        "no world is running in this project",
                    ));
                };
                (row.world_name.clone(), pods_dir)
            }
            Some(World::Booting { row, .. }) => {
                return Err(Failure::new(
                    "world-booting",
                    format!("world `{}` is still starting", row.world_name),
                ));
            }
            None => {
                return Err(Failure::new(
                    "no-world",
                    "no world is running in this project",
                ));
            }
        };
        let world = WorldName::parse(&parent)
            .map_err(|error| Failure::new("invalid-world", first_line(&error.to_string())))?;
        let features =
            WorldFeatures::from_params(params).map_err(|error| Failure::new("feature", error))?;
        let env = invoking_env(params)?;
        let identities = params
            .get("identities")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Ok(ForkTarget {
            identities,
            store_root: self.store_root(&project),
            project,
            world,
            pods_dir,
            requested_name: param_name(params).map(str::to_owned),
            vcs: Arc::clone(&self.vcs),
            started,
            features,
            env,
        })
    }

    /// Whether any artifact of `fork` already exists: a registry entry, the `.forks/<name>`
    /// checkout, the fork world snapshot, or a leftover resource clone from an earlier fork.
    ///
    /// `fork` snapshots into those exact paths, so a duplicate name must be refused before any
    /// work starts; the remedy is the one verb that removes all four (`slipfork drop <name> -f`,
    /// because a live fork's checkout carries its own run state and is never VCS-clean).
    pub(super) fn fork_artifacts_exist(&self, target: &ForkTarget, fork: &ForkName) -> bool {
        let checkout = StoreLayout::project_fork(&target.project, fork);
        if self.worlds.contains_key(&key_of(&checkout)) || checkout.exists() {
            return true;
        }
        let layout = StoreLayout::at(target.store_root.clone());
        if layout.fork_world(&target.world, fork).exists() {
            return true;
        }
        let fork_world = StoreLayout::fork_world_name(&target.world, fork);
        std::fs::read_dir(layout.worlds_root())
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                StoreLayout::parse_world_clone(&entry.file_name())
                    .is_some_and(|(world, _, _)| world == fork_world)
            })
    }
}
