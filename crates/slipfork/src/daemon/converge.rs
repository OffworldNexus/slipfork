//! `ConvergeExecutor` (`specs/03` §7.4): settles ledger rows against disk, then re-observes.
//!
//! The daemon feeds the pure `plan_converge` planner with the engine's on-disk facts, applies
//! every returned action here, and re-lists rows until the plan is empty (three rounds per store).
//! No frame is emitted: convergence runs before `up`/`fork`/`drop` answers, never on `ps`/`status`.
//!
//! Converge never removes a checkout that holds work: an untracked one is reported and left on
//! disk, and only an empty stub or `.partial-*` leftover is removed here.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use slipfork_world::control::{PROTOCOL_VERSION, Request};
use slipfork_world::{
    BtrfsEngine, ConvergeAction, Dirtiness, Error as WorldError, ForkName, ForkRequest,
    LedgerError, LedgerRows, LiveFork, RuntimePods, StoreLayout, WorldEngine, WorldName,
    WorldState, is_subvolume_path, kill_group, plan_converge, reap_world_tree,
};

use super::Failure;
use super::lifecycle::core::{Core, Serving, World, ledger_failure};
use super::now_ms;
use super::rpc::{key_of, pid_alive, scan_supervisors, world_answers};
use slipfork_world::control::request_within;

/// Longest one converge control call or process reap may block.
const CONVERGE_BUDGET: Duration = Duration::from_secs(5);
/// Rounds one store gets to settle before the next boot proceeds.
const CONVERGE_ROUNDS: usize = 3;

impl Core {
    /// Settles every ledger row against the store and disk before a boot, `fork`, `drop`, or
    /// startup.
    ///
    /// A world this daemon is still booting is never touched: its `Booting` row is filtered out of
    /// every round, so a boot in flight can never be reaped by its own convergence pass.
    pub(crate) fn converge(&mut self) -> Result<(), Failure> {
        let mut rows = self.ledger.list().map_err(ledger_failure)?;
        // One `/proc` walk per convergence pass proves every surviving supervisor.
        let supervisors = scan_supervisors(&self.host.runtime_dir);
        // A supervisor survives a daemon restart: every live ledger pid `/proc` still proves is
        // part of the alive set, unioned with the pids this daemon spawned itself.
        let mut alive: BTreeSet<i64> = rows
            .worlds
            .iter()
            .filter_map(|row| row.supervisor_pid)
            .collect();
        alive.extend(self.worlds.values().filter_map(World::pid).map(i64::from));
        alive.retain(|pid| u32::try_from(*pid).is_ok_and(pid_alive));
        let booting: BTreeSet<i64> = self
            .worlds
            .values()
            .filter(|world| matches!(world, World::Booting { .. }))
            .map(|world| world.row().id)
            .collect();
        // A world whose control socket answers is live: its name is passed to the store observer so
        // no stale row state or orphan sweep can tear a serving world down.
        let serving: BTreeSet<String> = self
            .serving_worlds(&rows, &supervisors)
            .into_keys()
            .collect();
        let stores: BTreeSet<PathBuf> = rows
            .worlds
            .iter()
            .map(|row| row.store_root.clone())
            .collect();
        // Each report is printed once per pass, however many rounds the store takes to settle.
        let mut reported: BTreeSet<String> = BTreeSet::new();
        for store_root in stores {
            let engine = BtrfsEngine::new(StoreLayout::at(store_root));
            for _ in 0..CONVERGE_ROUNDS {
                let input = engine
                    .observe(&rows, &alive, &serving, &self.host.runtime_dir)
                    .map_err(|error| {
                        Failure::new(
                            "converge-observe",
                            format!("observe the store: {}", one_line(&error.to_string())),
                        )
                    })?;
                let actions: Vec<ConvergeAction> = plan_converge(&input)
                    .into_iter()
                    .filter(|action| world_id(action).is_none_or(|id| !booting.contains(&id)))
                    .collect();
                // A report settles nothing, so it never keeps the loop going.
                let (reports, work): (Vec<ConvergeAction>, Vec<ConvergeAction>) =
                    actions.into_iter().partition(ConvergeAction::is_report);
                for report in reports {
                    if reported.insert(format!("{report:?}")) {
                        self.apply(report, &engine)?;
                    }
                }
                if work.is_empty() {
                    break;
                }
                for action in work {
                    self.apply(action, &engine)?;
                }
                rows = self.ledger.list().map_err(ledger_failure)?;
            }
        }
        self.adopt_survivors(&supervisors)
    }

    /// Re-adopts every serving world, repairing a stale row or keeping a pid-less one in memory.
    ///
    /// Liveness is the control socket answering. When a serving row's state, pid, or pod root
    /// differs from the proven values and a pid is known, the row is published `live`; otherwise
    /// the proven pod root is kept on an in-memory `World::Live` (never lose the socket) so
    /// `begin_up` cannot double-boot and `stop_world` never waits on a stale pod root. Idempotent,
    /// so `converge`, `down`, and `restart` may all call it.
    pub(crate) fn adopt_survivors(
        &mut self,
        supervisors: &BTreeMap<String, u32>,
    ) -> Result<(), Failure> {
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let serving = self.serving_worlds(&rows, supervisors);
        for row in &rows.worlds {
            let Some(live) = serving.get(&row.world_name) else {
                continue;
            };
            let key = key_of(&row.checkout_path);
            let owned = self.worlds.get(&key);
            if matches!(owned, Some(World::Booting { .. })) {
                continue;
            }
            let proven = live.pid.map(i64::from);
            let settled = match owned {
                Some(World::Live { .. }) => {
                    row.state == WorldState::Live
                        && row.supervisor_pid == proven
                        && row.pods_dir.as_deref() == Some(live.pods_dir.as_path())
                }
                Some(World::Booting { .. }) => true,
                None => false,
            };
            if settled {
                continue;
            }
            if owned.is_none()
                && row.state == WorldState::Live
                && row.supervisor_pid == proven
                && row.pods_dir.as_deref() == Some(live.pods_dir.as_path())
            {
                self.worlds.insert(
                    key,
                    World::Live {
                        row: row.clone(),
                        child: None,
                    },
                );
                continue;
            }
            match live.pid {
                Some(pid) => {
                    // Always repair: a stale state, pid, or pod root must never survive a pass.
                    self.publish_live(
                        &key,
                        row.id,
                        LiveFork {
                            supervisor_pid: i64::from(pid),
                            pods_dir: live.pods_dir.clone(),
                            started_at_ms: row.started_at_ms.unwrap_or_else(now_ms),
                        },
                    )?;
                }
                None => {
                    // No pid is discoverable, so only memory may repair: keep the proven pod root
                    // so `begin_up` sees this world running and `stop_world` targets the real one.
                    let mut found = row.clone();
                    // A pid `/proc` did not prove may be dead and recycled; never keep it.
                    found.supervisor_pid = None;
                    found.pods_dir = Some(live.pods_dir.clone());
                    self.worlds.insert(
                        key,
                        World::Live {
                            row: found,
                            child: None,
                        },
                    );
                }
            }
        }
        Ok(())
    }

    /// The world names whose control socket answers, with the pid and pod root that prove them.
    ///
    /// Every ledger row is proven by [`Core::serving`], then the shared runtime pod root is scanned
    /// by name so an answering world the ledger has no row for is never mistaken for an orphan.
    fn serving_worlds(
        &self,
        rows: &LedgerRows,
        supervisors: &BTreeMap<String, u32>,
    ) -> BTreeMap<String, Serving> {
        let mut serving: BTreeMap<String, Serving> = BTreeMap::new();
        for row in &rows.worlds {
            if let Some(found) = self.serving(row, supervisors) {
                serving.insert(row.world_name.clone(), found);
            }
        }
        let runtime_root = RuntimePods::worlds_root(&self.host.runtime_dir);
        let Ok(entries) = fs::read_dir(&runtime_root) else {
            return serving;
        };
        for entry in entries.flatten() {
            let Some(world) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if serving.contains_key(&world) || WorldName::parse(&world).is_err() {
                continue;
            }
            let pods_dir = entry.path();
            if !pods_dir.is_dir() || !world_answers(&pods_dir) {
                continue;
            }
            serving.insert(
                world.clone(),
                Serving {
                    pid: supervisors.get(&world).copied(),
                    pods_dir,
                },
            );
        }
        serving
    }

    /// Applies one planned action; a best-effort teardown never fails the whole convergence pass.
    fn apply(&mut self, action: ConvergeAction, engine: &BtrfsEngine) -> Result<(), Failure> {
        match action {
            ConvergeAction::ReapWorld {
                world_id,
                world_name,
                supervisor_pid,
            } => self.reap_world(world_id, &world_name, supervisor_pid),
            ConvergeAction::SweepPods { pod_dirs, .. } => {
                self.sweep_pod_dirs(&pod_dirs, engine);
            }
            ConvergeAction::UnlinkLease {
                world_id,
                world_name,
            } => self.unlink_lease(world_id, &world_name),
            ConvergeAction::MarkStopped { world_id, .. } => {
                self.ledger
                    .mark_stopped(world_id, now_ms())
                    .map_err(ledger_failure)?;
            }
            ConvergeAction::MarkBroken {
                world_id, problem, ..
            } => {
                self.ledger
                    .mark_broken(world_id, problem, now_ms())
                    .map_err(ledger_failure)?;
            }
            ConvergeAction::DeleteRow { world_id, .. } => {
                self.ledger
                    .delete_world_row(world_id)
                    .map_err(ledger_failure)?;
            }
            ConvergeAction::DeleteUntracked { checkout_path, .. } => {
                self.remove_checkout(&checkout_path, engine);
            }
            ConvergeAction::ReportUntracked { checkout_path, .. } => {
                Self::report_untracked(&checkout_path);
            }
            ConvergeAction::AdoptFork {
                root_id,
                name,
                checkout_path,
                parent_hint,
                ..
            } => self.adopt_fork(root_id, &name, &checkout_path, parent_hint)?,
            ConvergeAction::DestroyWorldData {
                world_name,
                store_root,
                ..
            } => self.destroy_world_data(&world_name, store_root),
            ConvergeAction::RemoveCheckout { checkout_path, .. } => {
                self.remove_checkout(&checkout_path, engine);
            }
            ConvergeAction::DestroyOrphan { store_root, name } => {
                self.destroy_orphan(store_root, &name);
            }
            ConvergeAction::SweepOrphanPods { pod_dirs, .. } => {
                for dir in &pod_dirs {
                    let shutdown = Request::Shutdown {
                        v: PROTOCOL_VERSION,
                        id: "daemon-converge-shutdown".to_owned(),
                    };
                    let _ = request_within(dir, &shutdown, CONVERGE_BUDGET);
                    reap_world_tree(0, Some(dir), CONVERGE_BUDGET);
                }
                self.sweep_pod_dirs(&pod_dirs, engine);
            }
        }
        Ok(())
    }

    /// Kills one world's `-pgid` tree and anything carrying its `--pods` argv.
    fn reap_world(&self, world_id: i64, world_name: &str, supervisor_pid: Option<i64>) {
        let runtime = WorldName::parse(world_name)
            .ok()
            .map(|world| RuntimePods::world_root(&self.host.runtime_dir, &world));
        let pods = self
            .row_by_id(world_id)
            .and_then(|row| row.pods_dir)
            .or(runtime);
        match supervisor_pid {
            Some(pid) => {
                if let Ok(pid) = i32::try_from(pid) {
                    kill_group(pid);
                }
                reap_world_tree(
                    u32::try_from(pid).unwrap_or(0),
                    pods.as_deref(),
                    CONVERGE_BUDGET,
                );
            }
            None => reap_world_tree(0, pods.as_deref(), CONVERGE_BUDGET),
        }
    }

    /// Removes an unreadable lease so `gc` is unblocked; a missing one is already settled.
    fn unlink_lease(&self, world_id: i64, world_name: &str) {
        let Some(store_root) = self.row_by_id(world_id).map(|row| row.store_root) else {
            return;
        };
        let Ok(world) = WorldName::parse(world_name) else {
            return;
        };
        match fs::remove_file(super::lease::path(&store_root, &world)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => Self::note(&format!("unlink the lease of `{world_name}`: {error}")),
        }
    }

    /// Registers a real untracked `.forks/<name>` checkout as a stopped fork row.
    ///
    /// A checkout the ledger refuses is reported and left on disk, never removed.
    fn adopt_fork(
        &mut self,
        root_id: i64,
        name: &str,
        checkout_path: &Path,
        parent_hint: Option<String>,
    ) -> Result<(), Failure> {
        // The lease's `origin` names the real parent; a hint with no row is reported instead of
        // silently flattening the fork onto the root.
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let parent_id = match parent_hint {
            Some(hint) => rows
                .worlds
                .iter()
                .find(|row| row.world_name == hint)
                .map_or_else(
                    || {
                        Self::note(&format!(
                            "adopting `{name}` under its root: parent `{hint}` has no ledger row"
                        ));
                        root_id
                    },
                    |row| row.id,
                ),
            None => root_id,
        };
        let Ok(fork) = ForkName::parse(name) else {
            Self::note(&format!("cannot adopt `{name}`: invalid fork name"));
            Self::report_untracked(checkout_path);
            return Ok(());
        };
        let request = ForkRequest {
            root_id,
            parent_id,
            name: fork,
            runtime_dir: self.host.runtime_dir.clone(),
            branch: String::new(),
            now_ms: now_ms(),
        };
        match self.ledger.begin_fork(request) {
            Ok(row) => {
                self.ledger
                    .mark_stopped(row.world_id, now_ms())
                    .map_err(ledger_failure)?;
            }
            Err(LedgerError::NameTooLong { .. } | LedgerError::NameCollision { .. }) => {
                Self::note(&format!(
                    "cannot adopt `{name}`: the ledger refused the fork name"
                ));
                Self::report_untracked(checkout_path);
            }
            Err(error) => return Err(ledger_failure(error)),
        }
        Ok(())
    }

    /// Destroys a world's data subvolume, its flat clones, and its tmpfs pod root.
    fn destroy_world_data(&self, world_name: &str, store_root: PathBuf) {
        let Ok(world) = WorldName::parse(world_name) else {
            return;
        };
        self.drop_world_store(&world, store_root);
    }

    /// Destroys every subvolume a vanished world left behind, plus its tmpfs pod root.
    fn destroy_orphan(&self, store_root: PathBuf, name: &str) {
        let Ok(world) = WorldName::parse(name) else {
            Self::note(&format!(
                "cannot destroy orphan `{name}`: invalid world name"
            ));
            return;
        };
        self.drop_world_store(&world, store_root);
    }

    /// The one store sweep: `drop_world` owns the layout, so no caller re-walks `worlds/`.
    fn drop_world_store(&self, world: &WorldName, store_root: PathBuf) {
        let engine = BtrfsEngine::new(StoreLayout::at(store_root));
        match engine.drop_world(world) {
            Ok(()) => {}
            Err(error) if is_not_found(&error) => {}
            Err(error) => Self::note(&format!(
                "destroy the data of `{world}`: {}",
                one_line(&error.to_string())
            )),
        }
        if let Err(error) = RuntimePods::purge(&self.host.runtime_dir, world) {
            Self::note(&format!("purge the pods of `{world}`: {error}"));
        }
    }

    /// Sweeps every observed pod directory: tmpfs roots by `remove_dir_all`, store roots by engine.
    fn sweep_pod_dirs(&self, pod_dirs: &[PathBuf], engine: &BtrfsEngine) {
        let runtime_root = RuntimePods::worlds_root(&self.host.runtime_dir);
        for dir in pod_dirs {
            let outcome = if dir.starts_with(&runtime_root) {
                match fs::remove_dir_all(dir) {
                    Ok(()) => None,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                    Err(error) => Some(error.to_string()),
                }
            } else {
                match engine.sweep_pods(dir) {
                    Ok(()) => None,
                    Err(error) if is_not_found(&error) => None,
                    Err(error) => Some(one_line(&error.to_string())),
                }
            };
            if let Some(message) = outcome {
                Self::note(&format!("sweep `{}`: {message}", dir.display()));
            }
        }
    }

    /// Removes a fork checkout that holds nothing but `.partial-*` leftovers (or nothing at all).
    ///
    /// Any other entry is real work: the directory is reported and left on disk, whatever the
    /// caller planned. An unreadable directory fails closed the same way.
    fn remove_checkout(&self, path: &Path, engine: &BtrfsEngine) {
        match fs::read_dir(path) {
            Ok(entries) => {
                // An unreadable entry counts as work: never delete what cannot be proven empty.
                let holds_work = entries.into_iter().any(|entry| {
                    !entry.is_ok_and(|entry| {
                        entry.file_name().to_string_lossy().starts_with(".partial-")
                    })
                });
                if holds_work {
                    Self::report_held(path);
                    return;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                Self::note(&format!("cannot inspect `{}`: {error}", path.display()));
                return;
            }
        }
        if is_subvolume_path(path).unwrap_or(false) {
            match engine.destroy(path, Dirtiness::Clean, true) {
                Ok(()) => {}
                Err(error) if is_not_found(&error) => {}
                Err(error) => Self::note(&format!(
                    "remove `{}`: {}",
                    path.display(),
                    one_line(&error.to_string())
                )),
            }
            return;
        }
        match fs::remove_dir_all(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => Self::note(&format!("remove `{}`: {error}", path.display())),
        }
    }

    /// Reports a `.forks/<name>` checkout with no row and no Forkfile. The remedies are the ones
    /// the binary performs: a restored Forkfile is adopted by the next `up`; `slipfork fork` refuses
    /// an existing name, and its `drop -f` remedy would delete the work, so it is never printed.
    fn report_untracked(path: &Path) {
        eprintln!(
            "slipfork daemon: converge: `{}` has no fork row and was left on disk",
            path.display()
        );
        eprintln!(
            "next: add its Forkfile back and run `slipfork up` to adopt it, or remove it by hand: rm -rf {}",
            path.display()
        );
    }

    /// Reports a directory holding real work that converge will not remove.
    fn report_held(path: &Path) {
        eprintln!(
            "slipfork daemon: converge: `{}` holds files and was left on disk",
            path.display()
        );
        eprintln!("next: remove it by hand: rm -rf {}", path.display());
    }

    /// One stderr line naming the convergence step that could not finish.
    fn note(message: &str) {
        eprintln!("slipfork daemon: converge: {message}");
    }
}

/// The row id an action settles, so a world this daemon is still booting is never touched.
fn world_id(action: &ConvergeAction) -> Option<i64> {
    match action {
        ConvergeAction::ReapWorld { world_id, .. }
        | ConvergeAction::SweepPods { world_id, .. }
        | ConvergeAction::UnlinkLease { world_id, .. }
        | ConvergeAction::MarkStopped { world_id, .. }
        | ConvergeAction::MarkBroken { world_id, .. }
        | ConvergeAction::DestroyWorldData { world_id, .. }
        | ConvergeAction::RemoveCheckout { world_id, .. }
        | ConvergeAction::DeleteRow { world_id, .. } => Some(*world_id),
        ConvergeAction::DeleteUntracked { .. }
        | ConvergeAction::ReportUntracked { .. }
        | ConvergeAction::AdoptFork { .. }
        | ConvergeAction::DestroyOrphan { .. }
        | ConvergeAction::SweepOrphanPods { .. } => None,
    }
}

fn is_not_found(error: &WorldError) -> bool {
    matches!(error, WorldError::Io { source, .. } if source.kind() == io::ErrorKind::NotFound)
}

fn one_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}
