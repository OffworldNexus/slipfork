//! The fork's lock plan, from its frozen owner record and its checkout as it stands (`specs/03` §7.7).
//!
//! `fork` builds the plan once to report it, and every `up` and `restart` builds it again, so a file
//! that appeared since is covered. A fork with no record (an older build, or adopted from disk) gets
//! one first: the root checkout's rules, no identity, and the merge base with the root's HEAD.
//!
//! A boot reads the plan from a file, and a plan that locks something never boots without it. A
//! running fork is sent its plan instead. A root checkout has no plan and is sent nothing.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};
use slipfork_vcs::CodeOwners;
use slipfork_world::control::{PROTOCOL_VERSION, Request};
use slipfork_world::ledger::{BaselineFile, OwnersBaseline, OwnersRecord, WorldRow};
use slipfork_world::{LockPlan, VIEW_DIR, WorldName};

use super::super::core::{Core, ledger_failure};
use super::failure::vcs_failure;
use super::owners::read_rules;
use crate::daemon::Failure;

impl Core {
    /// The lock plan of a fork checkout, from its rules, the identities that hold it, and the build
    /// contexts its pods bind.
    pub(super) fn plan_locks(
        &self,
        checkout: &Path,
        owners: Option<&CodeOwners>,
        identities: &[String],
    ) -> Result<LockPlan, Failure> {
        let listing = match owners {
            Some(owners) => {
                self.vcs
                    .checkout_listing(checkout, &owners.literal_paths(), &owners.probe_paths())
            }
            None => self.vcs.checkout_listing(checkout, &[], &[]),
        }
        .map_err(|error| vcs_failure(&error))?;
        let contexts = build_contexts(checkout);
        Ok(LockPlan::build(owners, identities, &listing, &contexts))
    }

    /// Makes sure a fork has its owner record and builds its lock plan from the checkout as it stands.
    /// `None` for a root checkout, which has no record.
    fn fork_locks(&self, row: &WorldRow) -> Result<Option<LockPlan>, Failure> {
        let forks = self.ledger.fork_owners().map_err(ledger_failure)?;
        let Some(entry) = forks.into_iter().find(|entry| entry.world_id == row.id) else {
            return Ok(None);
        };
        let record = match entry.baseline {
            Some(baseline) => OwnersRecord {
                path: entry.path,
                text: entry.text,
                identities: entry.identities,
                baseline: Some(baseline),
            },
            None => {
                let record = self.adopt_record(row)?;
                self.ledger
                    .adopt_owners(row.id, &record)
                    .map_err(ledger_failure)?;
                record
            }
        };
        let owners = frozen_rules(&row.world_name, &record)?;
        self.plan_locks(&row.checkout_path, owners.as_ref(), &record.identities)
            .map(Some)
    }

    /// Writes the lock plan of a fork about to boot and names its file, for the boot to read. `None`
    /// for a root checkout and for a plan that locks nothing.
    pub(in crate::daemon) fn boot_locks(
        &self,
        row: &WorldRow,
        world: &WorldName,
    ) -> Result<Option<PathBuf>, Failure> {
        let Some(plan) = self.fork_locks(row)? else {
            return Ok(None);
        };
        let path = locks_path(&self.host.runtime_dir, world);
        write_plan(&path, &plan)?;
        plan_file(path, &plan)
    }

    /// Sends a running fork its current lock plan, which its init applies at once: a file that
    /// appeared since the boot is locked before any pod is launched again.
    ///
    /// A world that an older slipfork booted has no locked view, and its init stops on a request it
    /// does not know. It is sent nothing: the returned `warning` event says how to get the locks.
    pub(in crate::daemon) fn refresh_live_locks(
        &self,
        row: &WorldRow,
        pods_dir: &Path,
    ) -> Result<Option<Value>, Failure> {
        let Some(plan) = self.fork_locks(row)? else {
            return Ok(None);
        };
        if !pods_dir.join(VIEW_DIR).is_dir() {
            return Ok(Some(json!({
                "event": "warning",
                "text": format!(
                    "an older slipfork started `{}`, so its owned files are not locked yet",
                    row.world_name
                ),
                "next": "slipfork down, then slipfork up",
            })));
        }
        let request = Request::Lock {
            v: PROTOCOL_VERSION,
            id: "lock".to_owned(),
            plan,
        };
        crate::daemon::rpc::world_call(pods_dir, &request).map_err(|reason| {
            Failure::new(
                "locks-apply",
                format!(
                    "`{}` did not take its lock plan: {reason}\nnext: run `slipfork up` again",
                    row.world_name
                ),
            )
        })?;
        Ok(None)
    }

    /// The record a fork without one is given: the family root's rules, no identity, and a baseline
    /// of the merge base with the root's HEAD and each owned file already changed in the fork.
    fn adopt_record(&self, row: &WorldRow) -> Result<OwnersRecord, Failure> {
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let root_id = rows
            .forks
            .iter()
            .find(|fork| fork.world_id == row.id)
            .map_or(row.id, |fork| fork.root_id);
        let root = rows
            .worlds
            .iter()
            .find(|world| world.id == root_id)
            .ok_or_else(|| {
                Failure::new(
                    "no-world",
                    format!(
                        "the family root of `{}` is not in the ledger",
                        row.world_name
                    ),
                )
            })?;
        let rules = read_rules(self.vcs.as_ref(), &root.checkout_path)?;
        let state = self
            .vcs
            .work_state(&row.checkout_path)
            .map_err(|error| vcs_failure(&error))?;
        let head = self
            .vcs
            .merge_base(&row.checkout_path, &root.checkout_path)
            .map_err(|error| vcs_failure(&error))?;
        let files = match &rules {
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
            path: rules.as_ref().map(|owners| owners.path().to_owned()),
            text: rules.as_ref().map(|owners| owners.text().to_owned()),
            identities: Vec::new(),
            baseline: Some(OwnersBaseline { head, files }),
        })
    }
}

/// `<runtime_dir>/slipfork/locks/<world>.json`: the plan of one fork, read by its boot.
pub(crate) fn locks_path(runtime_dir: &Path, world: &WorldName) -> PathBuf {
    runtime_dir
        .join("slipfork")
        .join("locks")
        .join(format!("{}.json", world.as_str()))
}

/// The rules a fork froze, or `None` when its project had no `CODEOWNERS`. A record that names the
/// file but lost its text, or the reverse, is refused: read as "no rules", it would unlock the fork.
fn frozen_rules(world: &str, record: &OwnersRecord) -> Result<Option<CodeOwners>, Failure> {
    match (&record.path, &record.text) {
        (Some(path), Some(text)) => Ok(Some(CodeOwners::parse(path, text))),
        (None, None) => Ok(None),
        _ => Err(Failure::new(
            "owners-record",
            format!(
                "the owner record of `{world}` is incomplete, so its owned files cannot be locked\nnext: report this as a bug"
            ),
        )),
    }
}

/// Writes `plan` at `path`. A plan that locks nothing removes a stale file instead.
fn write_plan(path: &Path, plan: &LockPlan) -> Result<(), Failure> {
    if *plan == LockPlan::default() {
        let _ = fs::remove_file(path);
        return Ok(());
    }
    let bytes =
        serde_json::to_vec(plan).map_err(|error| Failure::new("locks-write", error.to_string()))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| locks_failure(path, &error))?;
    }
    fs::write(path, bytes).map_err(|error| locks_failure(path, &error))
}

/// The file a boot reads `plan` from: `None` only for a plan that locks nothing. A plan that locks
/// something and has no file refuses the boot, because the world would start unlocked.
fn plan_file(path: PathBuf, plan: &LockPlan) -> Result<Option<PathBuf>, Failure> {
    if *plan == LockPlan::default() {
        return Ok(None);
    }
    if path.is_file() {
        return Ok(Some(path));
    }
    Err(Failure::new(
        "locks-missing",
        format!(
            "the lock plan `{}` is missing, so the fork would start unlocked\nnext: run `slipfork up` again",
            path.display()
        ),
    ))
}

fn locks_failure(path: &Path, error: &std::io::Error) -> Failure {
    Failure::new(
        "locks-write",
        format!(
            "cannot write the lock plan `{}`: {error}\nnext: run `slipfork up` again",
            path.display()
        ),
    )
}

/// The build-context folders of a fork's `Forkfile` that exist in its checkout, root-relative and
/// `/`-separated. A context that climbs out of the checkout is left out: the plan pins only folders
/// the checkout holds, and the pod refuses the rest at its own launch.
fn build_contexts(checkout: &Path) -> Vec<String> {
    let Ok(checked) = crate::daemon::lease::load_checked(checkout) else {
        return Vec::new();
    };
    slipfork_forkfile::build_contexts(&checked.document)
        .into_iter()
        .filter_map(|context| {
            let mut parts = Vec::new();
            for component in context.components() {
                match component {
                    Component::Normal(part) => parts.push(part.to_str()?.to_owned()),
                    Component::CurDir => {}
                    _ => return None,
                }
            }
            let rel = parts.join("/");
            (!rel.is_empty() && checkout.join(&rel).is_dir()).then_some(rel)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use slipfork_world::LockPlan;
    use slipfork_world::ledger::OwnersRecord;

    use super::{frozen_rules, plan_file, write_plan};

    /// Only a plan that locks nothing boots without a file; any other one names it or is refused.
    #[test]
    fn a_plan_that_locks_something_never_boots_without_its_file() {
        let lab = tempfile::TempDir::new_in("/var/tmp").expect("disk-backed lab");
        let path = lab.path().join("locks/fork.json");
        let plan = LockPlan {
            folders: vec![".git".to_owned()],
            ..LockPlan::default()
        };
        let refused = plan_file(path.clone(), &plan).expect_err("no file was written");
        assert_eq!(refused.code, "locks-missing");
        assert!(refused.message.contains("next: "), "{}", refused.message);

        write_plan(&path, &plan).expect("write the plan");
        assert_eq!(
            plan_file(path.clone(), &plan).expect("the written plan"),
            Some(path.clone())
        );

        write_plan(&path, &LockPlan::default()).expect("a plan that locks nothing");
        assert!(!path.exists(), "a stale plan is removed");
        assert_eq!(
            plan_file(path, &LockPlan::default()).expect("no plan"),
            None
        );
    }

    /// A record that kept only one half of its rules is an error, never "no rules".
    #[test]
    fn a_record_with_a_path_and_no_text_is_refused() {
        let mut record = OwnersRecord::default();
        assert!(frozen_rules("fork", &record).expect("no rules").is_none());
        record.path = Some(".github/CODEOWNERS".to_owned());
        let refused = frozen_rules("fork", &record).expect_err("half a record");
        assert_eq!(refused.code, "owners-record");
        record.text = Some("* @acme/team\n".to_owned());
        assert!(frozen_rules("fork", &record).expect("rules").is_some());
    }
}
