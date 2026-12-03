//! Deciding and spawning one `up`: Idle by leased head, heal outside the lock, or reconcile.
//!
//! The head walks the build context, so it is computed before the daemon lock is taken; the pod
//! list that distinguishes Idle from heal is read only after the lock is released.

mod adopt;
mod append;
mod heal;
mod plan;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use slipfork_world::{
    ChainEntry, ForkName, LedgerError, RuntimePods, StoreLayout, WorldName, WorldRow,
    checkout_chain,
};

use super::core::{Core, World, ledger_failure};
use crate::daemon::Failure;
use crate::daemon::boot::BootSession;
use crate::daemon::lease::{self, Head};
use crate::daemon::now_ms;
use crate::daemon::rpc::{key_of, pid_alive, world_answers};
use crate::world::features::WorldFeatures;

pub(crate) use heal::settle;
pub(crate) use plan::{Reconcile, reconcile, setup_envs_ready};

/// What one `up` must do, decided under the daemon lock and executed outside it.
pub(crate) enum UpAction {
    /// `lease.head == desired head` and every service is bundled: `settle` prints the one
    /// `up to date` row when every pod is healthy, and restarts only the pods that are down.
    Idle(Box<Heal>),
    /// The leased head differs (or a service bundle is missing): stop the old world, boot anew.
    Reconcile,
    /// Nothing live; boot normally.
    Boot,
}

/// A head-matched world detached from [`Core`] so its health check never holds the daemon lock.
pub(crate) struct Heal {
    world: String,
    project: PathBuf,
    pods_dir: PathBuf,
    supervisor_pid: u32,
    started_at_ms: u64,
    fork: Option<String>,
}

/// The `project` parameter every lifecycle request carries.
pub(crate) fn project_path(params: &Value) -> Result<PathBuf, Failure> {
    params
        .get("project")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| Failure::new("bad-params", "`project` is required"))
}

/// The invoking shell's environment a lifecycle request carries in its `env` field.
///
/// The client sends its own snapshot on every `up`, `restart`, and `fork`; the daemon never reads
/// the environment it was started with, so `$env.KEY` and `__supervise` see the caller's values.
pub(crate) fn invoking_env(params: &Value) -> Result<BTreeMap<String, String>, Failure> {
    let object = params
        .get("env")
        .and_then(Value::as_object)
        .ok_or_else(|| Failure::new("bad-params", "`env` is required"))?;
    object
        .iter()
        .map(|(key, value)| {
            value
                .as_str()
                .map(|text| (key.clone(), text.to_owned()))
                .ok_or_else(|| Failure::new("bad-params", format!("`env.{key}` must be a string")))
        })
        .collect()
}

/// The first `$env.KEY` in `keys` that `env` does not set, if any.
pub(crate) fn unset_env_ref<'a>(
    keys: &'a [String],
    env: &BTreeMap<String, String>,
) -> Option<&'a str> {
    keys.iter()
        .map(String::as_str)
        .find(|key| !env.contains_key(*key))
}

/// Refuses one boot before anything starts when a `$env.KEY` its `Forkfile` reads is unset.
pub(crate) fn require_env_refs(
    project: &Path,
    env: &BTreeMap<String, String>,
    features: Option<&WorldFeatures>,
) -> Result<(), Failure> {
    let keys = crate::daemon::lifecycle::plan::env_refs_with(project, features);
    match unset_env_ref(&keys, env) {
        None => Ok(()),
        Some(key) => Err(Failure::new(
            "env-unset",
            format!(
                "`$env.{key}` is not set in the host environment\nnext: export {key} in the shell that runs `slipfork up`, or remove `$env.{key}`"
            ),
        )),
    }
}

/// Whether an `up` may stay Idle: never with `--no-cache`, and only on a matching head whose
/// declared services already wrote their bundles and whose `uv` envs still exist on disk.
fn is_idle(no_cache: bool, head_matches: bool, bundled: bool, envs_ready: bool) -> bool {
    !no_cache && head_matches && bundled && envs_ready
}

/// The fail-closed notice for a fork whose ancestor checkout is genuinely missing.
fn missing_checkout(role: &str, world: &WorldName, path: &Path) -> Failure {
    Failure::new(
        "no-checkout",
        format!(
            "the fork's {role} `{world}` has no checkout at `{}`\nnext: restore `{}`, run `slipfork up` there, then retry `slipfork fork`",
            path.display(),
            path.display()
        ),
    )
}

/// The supervisor pid of a row, or `0` when it has never been published.
fn pid_of(row: &WorldRow) -> u32 {
    row.supervisor_pid
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or(0)
}

impl Core {
    /// Decides one idempotent `up`: a matching lease stays Idle/heals; an edited head reconciles.
    pub(crate) fn up_plan(
        &mut self,
        params: &Value,
        desired: Option<&Head>,
        envs_ready: bool,
    ) -> Result<UpAction, Failure> {
        let no_cache = params
            .get("no_cache")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let project = project_path(params)?;
        let key = key_of(&project);
        let Some(World::Live { row, .. }) = self.worlds.get(&key) else {
            return Ok(UpAction::Boot);
        };
        let Some(pods_dir) = row.pods_dir.clone() else {
            return Ok(UpAction::Boot);
        };
        let supervisor_pid = pid_of(row);
        if supervisor_pid == 0 || !pid_alive(supervisor_pid) || !world_answers(&pods_dir) {
            return Ok(UpAction::Boot);
        }
        if is_idle(
            no_cache,
            self.head_matches(&row.checkout_path, &row.world_name, desired),
            plan::services_bundled(&row.checkout_path, &pods_dir),
            envs_ready,
        ) {
            return Ok(UpAction::Idle(Box::new(Heal {
                world: row.world_name.clone(),
                project: row.checkout_path.clone(),
                pods_dir,
                supervisor_pid,
                started_at_ms: row
                    .started_at_ms
                    .and_then(|ms| u64::try_from(ms).ok())
                    .unwrap_or(0),
                fork: self.fork_name(row.id),
            })));
        }
        // Do not detach yet: the daemon must pre-plan every image first, so a failed build leaves
        // the old world serving. The caller detaches after the heads are sealed.
        Ok(UpAction::Reconcile)
    }

    /// Whether the live world's leased head still equals the head planned for this checkout.
    pub(crate) fn head_matches(&self, project: &Path, world: &str, desired: Option<&Head>) -> bool {
        let Some(desired) = desired else {
            return false;
        };
        let Ok(world) = WorldName::parse(world) else {
            return false;
        };
        lease::read(&self.store_root(project), &world)
            .is_some_and(|lease| lease.head == desired.head)
    }

    /// Detaches the live world so `reconcile` and the reboot run outside the daemon lock.
    pub(crate) fn detach_live(&mut self, key: &str) -> Option<Reconcile> {
        let pods_dir = match self.worlds.get(key) {
            Some(World::Live { row, .. }) => row.pods_dir.clone()?,
            _ => return None,
        };
        let Some(World::Live { row, child }) = self.worlds.remove(key) else {
            return None;
        };
        let supervisor_pid = pid_of(&row);
        self.remove_lease(&row.checkout_path, &row.world_name);
        self.ingress = None;
        Some(Reconcile {
            project: row.checkout_path,
            pods_dir,
            supervisor_pid,
            child,
        })
    }
}

impl Core {
    /// Spawns `__supervise` and leaves a `Booting` entry; the returned session owns the boot.
    ///
    /// `world_id` names the row a fork already reserved; `None` registers (or reuses) the root row
    /// for this checkout. The caller holds one `Core` guard for the reservation, so a fork
    /// snapshot and its boot can never observe two different world maps.
    pub(crate) fn begin_up(
        &mut self,
        params: &Value,
        planned: lease::Planned,
        world_id: Option<i64>,
    ) -> Result<BootSession, Failure> {
        let project = project_path(params)?;
        let env = invoking_env(params)?;
        let requested = params.get("world").and_then(Value::as_str);
        let key = key_of(&project);
        // Registration is not work: the Idle path repairs the ancestry before any decision.
        let chain_row = self.ensure_chain(&project, requested)?;
        match self.worlds.get(&key) {
            Some(World::Booting { row, .. }) => {
                return Err(Failure::new(
                    "world-booting",
                    format!("world `{}` is still starting", row.world_name),
                ));
            }
            Some(World::Live { row, .. }) if self.serving(row, &BTreeMap::new()).is_some() => {
                return Err(Failure::new(
                    "world-running",
                    format!("world `{}` is already running", row.world_name),
                ));
            }
            _ => {}
        }
        if let Some(stale) = self.worlds.remove(&key) {
            stale.reap_if_exited();
        }
        let row = match world_id {
            Some(id) => self.row_by_id(id).ok_or_else(|| {
                Failure::new("no-world", "the world row disappeared from the ledger")
            })?,
            None => chain_row,
        };
        self.spawn(project, key, &env, params, planned, row)
    }

    /// Registers this checkout's world and every ancestor implied by its `.forks` path hops.
    ///
    /// This is the one registration owner: every `up` (including Idle), `restart`, and `fork`
    /// runs it, so a fork checkout booted without its ancestors repairs the chain from disk
    /// instead of demanding a row nobody wrote. A moved root is adopted first, and every row it
    /// registers stays in the root's recorded store, not the leaf checkout's mount.
    pub(crate) fn ensure_chain(
        &mut self,
        project: &Path,
        requested: Option<&str>,
    ) -> Result<WorldRow, Failure> {
        let chain = self.chain_entries(project, requested)?;
        let root_checkout = chain[0].checkout_path.clone();
        let root_world = chain[0].world_name.clone();
        let adopted = self.adopt_moved(&root_checkout, &root_world)?;
        let store = adopted.map_or_else(|| self.store_root(&root_checkout), |row| row.store_root);
        self.ledger
            .ensure_chain(store, chain, now_ms())
            .map_err(|error| match error {
                LedgerError::NameTaken { world_name } => Failure::new(
                    "world-name-taken",
                    format!(
                        "world `{world_name}` is already registered in this store\nnext: rename this checkout (its world name derives from the directory name) and retry"
                    ),
                ),
                other => ledger_failure(other),
            })
    }

    /// The root-to-project checkout chain implied by `project`'s `.forks/<name>` components.
    ///
    /// The hop walk itself lives in the layout owner; this method only maps names onto it. Names
    /// come from an existing ledger row at the exact checkout, else from the parent world
    /// (`<fork>--<root>`); `requested` renames only a still-unregistered root project. Every
    /// ancestor must be a real directory: a fork never invents a root that has no checkout.
    fn chain_entries(
        &self,
        project: &Path,
        requested: Option<&str>,
    ) -> Result<Vec<ChainEntry>, Failure> {
        let chain = checkout_chain(project);
        let checkouts: Vec<PathBuf> = chain.iter().map(|(path, _)| path.clone()).collect();
        let hops: Vec<Option<ForkName>> = chain.into_iter().map(|(_, fork)| fork).collect();

        let rows = self.ledger.list().map_err(ledger_failure)?;
        let mut names: Vec<WorldName> = Vec::with_capacity(checkouts.len());
        for (index, checkout) in checkouts.iter().enumerate() {
            let existing = rows
                .worlds
                .iter()
                .find(|row| row.checkout_path == *checkout);
            let name = match existing {
                Some(row) => WorldName::parse(&row.world_name).map_err(|error| {
                    let message = error.to_string();
                    Failure::new(
                        "invalid-world",
                        message.lines().next().unwrap_or_default().to_owned(),
                    )
                })?,
                None if index == 0 => {
                    let requested = if checkouts.len() == 1 {
                        requested
                    } else {
                        None
                    };
                    crate::world::WorldIdentities::new(Some(&self.ledger))
                        .name(checkout, requested)
                        .map_err(|message| Failure::new("world", message))?
                }
                None => {
                    let parent = names.get(index - 1).ok_or_else(|| {
                        Failure::new(
                            "invalid-fork",
                            "a fork checkout has no parent world ahead of it",
                        )
                    })?;
                    let fork = hops[index].as_ref().ok_or_else(|| {
                        Failure::new(
                            "invalid-fork",
                            "a nested checkout has no `.forks` hop ahead of it",
                        )
                    })?;
                    StoreLayout::fork_world_name(parent, fork)
                }
            };
            names.push(name);
        }

        for index in 0..checkouts.len().saturating_sub(1) {
            // A live checkout's ancestors structurally exist; this fires only on a concurrent
            // checkout removal between path derivation and registration.
            if !checkouts[index].is_dir() {
                let role = if index == 0 {
                    "root world"
                } else {
                    "parent world"
                };
                return Err(missing_checkout(role, &names[index], &checkouts[index]));
            }
        }

        Ok(checkouts
            .into_iter()
            .enumerate()
            .map(|(index, checkout_path)| ChainEntry {
                world_name: names[index].clone(),
                checkout_path,
                fork: hops[index].clone(),
            })
            .collect())
    }

    /// `env` is the invoking environment `__supervise` is spawned with, never the daemon's own.
    fn spawn(
        &mut self,
        project: PathBuf,
        key: String,
        env: &BTreeMap<String, String>,
        params: &Value,
        planned: lease::Planned,
        row: WorldRow,
    ) -> Result<BootSession, Failure> {
        let world = WorldName::parse(&row.world_name).map_err(|error| {
            Failure::new(
                "invalid-world",
                error.to_string().lines().next().unwrap_or_default(),
            )
        })?;
        let pods_dir = RuntimePods::world_root(&self.host.runtime_dir, &world);
        // The boot log lives in the store's per-world capture dir, never the checkout: a write
        // through the `/project` bind makes a dev server's reloader restart on every boot line.
        let log_dir = boot_log_dir(&row.store_root, &world);
        fs::create_dir_all(&log_dir).map_err(|error| append::dir_refusal(&log_dir, &error))?;
        // A checkout `supervisor.log` left by an older `up` is stale and Slipfork-owned; NotFound is normal.
        let _ = fs::remove_file(project.join(".slipfork/supervisor.log"));
        // A read-only historical host log rotates instead of bricking `up`; the effective
        // path is what failure tails read and what the user is told about, exactly once.
        let log = append::AppendLog::open_or_rotate(&log_dir, HOST_BOOT_STEM)?;
        let (log_file, log_path, note) = log.into_parts();
        let mut command = Command::new(&self.host.exe);
        command.env_clear().envs(env);
        match &note {
            Some(note) => {
                command.env(append::UP_NOTE_ENV, note);
            }
            None => {
                command.env_remove(append::UP_NOTE_ENV);
            }
        }
        command
            .arg("__supervise")
            .arg("--project")
            .arg(&project)
            .arg("--name")
            .arg(world.as_str())
            .arg("--heads")
            .arg(crate::world::WorldHeads::path(
                &self.host.runtime_dir,
                &world,
            ))
            // An adopted checkout keeps the store recorded on its row (its original mount).
            .arg("--store")
            .arg(&row.store_root);
        if params.get("no_cache").and_then(Value::as_bool) == Some(true) {
            command.arg("--no-cache");
        }
        let mut child = command
            .current_dir(&project)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log_file))
            .spawn()
            .map_err(|error| {
                Failure::new(
                    "supervisor-spawn",
                    format!("cannot start `__supervise`: {error}"),
                )
            })?;
        let supervisor_pid = child.id();
        let stdout = child.stdout.take();
        let store_root = row.store_root.clone();
        let world_name = row.world_name.clone();
        let world_id = row.id;
        self.worlds
            .insert(key.clone(), World::Booting { row, child });
        Ok(BootSession::new(
            key,
            world_id,
            log_path,
            stdout,
            supervisor_pid,
            pods_dir,
            project,
            store_root,
            world_name,
            planned,
        ))
    }
}

/// The host boot log's file stem: `host.boot.log` beside every service's `<id>.log`.
///
/// A Forkfile identifier is `[A-Za-z_][A-Za-z0-9_-]*` (`lexer/mod.rs`), so no service id contains
/// the `.` that separates this stem from `.log`; a service `boot` writes `boot.log` instead.
const HOST_BOOT_STEM: &str = "host.boot";

/// A world's boot-log directory: the store's per-world capture dir, never the checkout.
fn boot_log_dir(store_root: &std::path::Path, world: &WorldName) -> PathBuf {
    slipfork_world::StoreLayout::at(store_root).world_logs(world)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use serde_json::json;
    use slipfork_world::WorldName;

    use super::{
        HOST_BOOT_STEM, boot_log_dir, invoking_env, is_idle, missing_checkout, unset_env_ref,
    };

    /// `up` appends its host boot log under the store, so a checkout never gains `host.boot.log`
    /// or `supervisor.log` while the lab boots (the live suite asserts this on a real boot).
    #[test]
    fn boot_log_never_lands_in_the_checkout() {
        let root = tempfile::TempDir::new_in("/var/tmp").expect("disk-backed root");
        let checkout = root.path().join("checkout");
        let store = root.path().join("store");
        std::fs::create_dir_all(checkout.join(".slipfork")).expect("checkout stamps dir");
        let world = WorldName::parse("demo").expect("valid world");
        let log_dir = boot_log_dir(&store, &world);
        assert!(log_dir.starts_with(&store), "{}", log_dir.display());
        std::fs::create_dir_all(&log_dir).expect("store logs dir");
        let log = super::append::AppendLog::open_or_rotate(&log_dir, HOST_BOOT_STEM)
            .expect("host boot log");
        assert_eq!(log.path(), log_dir.join(format!("{HOST_BOOT_STEM}.log")));
        assert!(!checkout.join(".slipfork/host.boot.log").exists());
        assert!(!checkout.join(".slipfork/supervisor.log").exists());
    }

    /// A service id `boot` writes `<world_logs>/boot.log`; the host log must never share that path.
    #[test]
    fn service_boot_never_maps_to_the_host_boot_log() {
        let store = std::path::Path::new("/nonexistent/store");
        let world = WorldName::parse("demo").expect("valid world");
        let host = boot_log_dir(store, &world).join(format!("{HOST_BOOT_STEM}.log"));
        let service = slipfork_world::StoreLayout::at(store).pod_log(&world, "boot");
        assert_eq!(service, boot_log_dir(store, &world).join("boot.log"));
        assert_ne!(host, service);
    }

    /// The host stem is not a Forkfile identifier, while a plain `boot` service id still is.
    #[test]
    fn host_boot_stem_fails_the_service_id_grammar() {
        let service = |id: &str| {
            slipfork_forkfile::parse(&format!(
                "# forkfile: 0.1\non mail {{\n  image mailpit from axllent/mailpit:latest {{\n    service {id} {{\n      port 8025\n    }}\n  }}\n}}\n"
            ))
        };
        assert!(
            service("boot").is_ok(),
            "control: a plain `boot` id must parse: {:?}",
            service("boot").err()
        );
        assert!(
            service(HOST_BOOT_STEM).is_err(),
            "`{HOST_BOOT_STEM}` must not parse as an id"
        );
    }

    /// `$env.KEY` resolves only from the request's own `env`: a key absent there is unset even
    /// when the daemon process happens to carry it, because the daemon never looks.
    #[test]
    fn env_refs_resolve_from_the_request_env_alone() {
        let keys = vec!["DOCS_ORIGIN".to_owned(), "API_TOKEN".to_owned()];
        let request = invoking_env(&json!({
            "project": "/abs/app",
            "env": { "DOCS_ORIGIN": "http://docs.localhost:8123", "PATH": "/usr/bin" },
        }))
        .expect("a string-valued env parses");
        assert_eq!(
            unset_env_ref(&keys, &request),
            Some("API_TOKEN"),
            "the first key the request does not carry is the refusal"
        );
        let complete: BTreeMap<String, String> = request
            .into_iter()
            .chain([("API_TOKEN".to_owned(), "t".to_owned())])
            .collect();
        assert_eq!(unset_env_ref(&keys, &complete), None);
    }

    /// The request must carry an `env` object of strings; a missing or typed-wrong field is
    /// refused rather than silently spawning `__supervise` with an empty environment.
    #[test]
    fn invoking_env_refuses_a_request_without_a_string_env() {
        let missing = invoking_env(&json!({ "project": "/abs/app" }))
            .expect_err("a request without `env` is malformed");
        assert_eq!(missing.code, "bad-params");
        let numeric = invoking_env(&json!({ "env": { "PORT": 8000 } }))
            .expect_err("a non-string value is malformed");
        assert!(numeric.message.contains("`env.PORT` must be a string"));
    }

    /// A matching head is Idle only with a warm cache and every declared service bundled.
    #[test]
    fn no_cache_never_idles_even_with_a_matching_head() {
        assert!(
            is_idle(false, true, true, true),
            "a warm matching world is Idle"
        );
        assert!(
            !is_idle(false, true, true, false),
            "a deleted uv env under a matching head re-syncs, never `up to date`"
        );
        assert!(
            !is_idle(true, true, true, true),
            "`--no-cache` always re-plans and rebuilds"
        );
        assert!(
            !is_idle(false, false, true, true),
            "a changed head reconciles"
        );
        assert!(
            !is_idle(false, true, false, true),
            "a missing bundle reconciles"
        );
    }

    /// The fail-closed ancestor notice names the role, world, and path with exactly one remedy.
    #[test]
    fn missing_checkout_names_the_world_and_its_one_remedy() {
        let world = WorldName::parse("test1").expect("valid world");
        let failure = missing_checkout("root world", &world, Path::new("/abs/test1"));
        assert_eq!(failure.code, "no-checkout");
        assert!(
            failure
                .message
                .contains("the fork's root world `test1` has no checkout at `/abs/test1`"),
            "{}",
            failure.message
        );
        assert!(
            failure.message.contains(
                "next: restore `/abs/test1`, run `slipfork up` there, then retry `slipfork fork`"
            ),
            "{}",
            failure.message
        );
        assert_eq!(
            failure.message.matches("next:").count(),
            1,
            "{}",
            failure.message
        );

        let parent = missing_checkout("parent world", &world, Path::new("/abs/test1/.forks/feat"));
        assert!(
            parent.message.contains("the fork's parent world `test1`"),
            "{}",
            parent.message
        );
        assert_eq!(
            parent.message.matches("next:").count(),
            1,
            "{}",
            parent.message
        );
    }
}
