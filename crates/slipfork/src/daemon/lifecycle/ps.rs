//! `ps`: one row per ledger world, joined to the daemon's owned worlds for liveness.
//!
//! The ledger is authoritative for what exists — roots, live forks, stopped forks, and broken
//! rows all come from `worlds`/`forks`. The daemon only adds the live facts it can prove: an
//! owned supervisor, an answering control socket, and the pods behind it. `ps` is strictly
//! read-only: it never converges or writes, and untracked checkouts stay invisible until `up`
//! converges them, so this module never rescans `.forks`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use slipfork_world::control::{PROTOCOL_VERSION, Request};
use slipfork_world::{PodStatus, WorldRow, WorldState};

use super::core::{Core, World, ledger_failure};
use super::up;
use crate::daemon::Failure;
use crate::daemon::rpc::{pid_alive, scan_supervisors, world_answers, world_call};
use crate::daemon::view;
use crate::ps::{
    PsKind, PsReply, PsService, PsWorld, PsWorldState, assemble_reply, collapse_duplicate_worlds,
    lineage,
};

/// One world this daemon owns, with the liveness it can actually prove right now.
struct Owned {
    checkout: PathBuf,
    world: String,
    /// A live supervisor child whose pid and control socket both answer.
    live: bool,
    /// Spawned but not published yet.
    booting: bool,
    started_at_ms: Option<u64>,
    pid: Option<u32>,
    pods_dir: Option<PathBuf>,
}

/// What this daemon can prove about one ledger row right now, without writing anything.
struct Liveness {
    live: bool,
    booting: bool,
    pid: u32,
    pods_dir: Option<PathBuf>,
}

impl Core {
    pub(crate) fn ps(&mut self) -> Result<PsReply, Failure> {
        let rows = self.ledger.list().map_err(ledger_failure)?;
        let fork_names: BTreeMap<i64, String> = rows
            .forks
            .iter()
            .map(|fork| (fork.world_id, fork.name.clone()))
            .collect();
        let owned = self.owned();
        // One `/proc` walk per `ps` proves every supervisor whose ledger pid is unknown.
        let supervisors = scan_supervisors(&self.host.runtime_dir);
        let mut built: BTreeMap<i64, PsWorld> = BTreeMap::new();
        for row in &rows.worlds {
            // The daemon owns liveness; the ledger only supplies identity and the rows it alone
            // knows. A moved checkout is matched by world name until it is adopted.
            let fact = owned
                .iter()
                .find(|fact| fact.checkout == row.checkout_path)
                .or_else(|| owned.iter().find(|fact| fact.world == row.world_name));
            let probes = self.liveness(row, fact, &supervisors);
            let checkout_missing = !row.checkout_path.is_dir();
            let ledger_live = row.state == WorldState::Live;
            // A `deleting` row is never shown as running, even when a supervisor still answers:
            // `drop <fork>` or `gc` stops and finishes it.
            let state = if row.state == WorldState::Deleting {
                PsWorldState::Deleting
            } else if (probes.live || ledger_live) && checkout_missing {
                // Serving (or ledger-live) without a checkout is broken, never reaped: `ps` only
                // reports the divergence and its one remedy.
                PsWorldState::Broken
            } else if probes.live || probes.booting {
                PsWorldState::Live
            } else if ledger_live || row.state == WorldState::Broken {
                PsWorldState::Broken
            } else {
                PsWorldState::Stopped
            };
            let started_at_ms = fact
                .and_then(|fact| fact.started_at_ms)
                .or_else(|| row.started_at_ms.and_then(|ms| u64::try_from(ms).ok()))
                .unwrap_or(0);
            let live = state == PsWorldState::Live;
            let pods = if live {
                live_pods(probes.pods_dir.as_deref())
            } else {
                Vec::new()
            };
            let project = fact.map_or(row.checkout_path.as_path(), |fact| fact.checkout.as_path());
            let view = WorldView::new(
                project,
                &row.world_name,
                fork_names.get(&row.id).map(String::as_str),
                LiveFacts {
                    started_at_ms,
                    supervisor_pid: probes.pid,
                    alive: live,
                    booting: probes.booting,
                    last_up_ms: up::last_up::read(&row.store_root, &row.world_name),
                },
                &pods,
            );
            let mut world = view.ps_json(state);
            world.problem = match state {
                PsWorldState::Broken => {
                    let fork = fork_names.get(&row.id).map(String::as_str);
                    Some(broken_problem(row, fork, probes.live, checkout_missing))
                }
                PsWorldState::Live => world.problem.take(),
                PsWorldState::Stopped | PsWorldState::Deleting => view.stopped_problem.clone(),
            };
            if matches!(state, PsWorldState::Broken | PsWorldState::Deleting) {
                world.services.clear();
            }
            world.lineage = lineage(&rows, row.id);
            built.insert(row.id, world);
        }
        // Only a fork has an owner record; its identities come from the ledger, never the disk.
        let identities: BTreeMap<i64, Vec<String>> = self
            .ledger
            .fork_owners()
            .map_err(ledger_failure)?
            .into_iter()
            .map(|owners| (owners.world_id, owners.identities))
            .collect();
        for (id, world) in &mut built {
            if fork_names.contains_key(id) {
                world.identities = Some(identities.get(id).cloned().unwrap_or_default());
            }
        }
        collapse_duplicate_worlds(&rows, &mut built);
        Ok(assemble_reply(&rows, built))
    }

    /// Proves one row's liveness from what the daemon owns and the one canonical [`Core::serving`]
    /// rule; the ledger state is never trusted to decide whether a world runs.
    fn liveness(
        &self,
        row: &WorldRow,
        fact: Option<&Owned>,
        supervisors: &BTreeMap<String, u32>,
    ) -> Liveness {
        let booting = fact.is_some_and(|fact| fact.booting);
        let serving = self.serving(row, supervisors);
        let live = !booting && (serving.is_some() || fact.is_some_and(|fact| fact.live));
        let pid = fact
            .and_then(|fact| fact.pid)
            .or_else(|| serving.as_ref().and_then(|serving| serving.pid))
            .or_else(|| {
                row.supervisor_pid
                    .and_then(|pid| u32::try_from(pid).ok())
                    .filter(|pid| pid_alive(*pid))
            })
            .unwrap_or(0);
        let pods_dir = serving
            .map(|serving| serving.pods_dir)
            .or_else(|| row.pods_dir.clone())
            .or_else(|| fact.and_then(|fact| fact.pods_dir.clone()));
        Liveness {
            live,
            booting,
            pid,
            pods_dir,
        }
    }

    /// Every world this daemon owns, proving liveness through pid + control socket.
    fn owned(&self) -> Vec<Owned> {
        self.worlds
            .values()
            .map(|world| {
                let row = world.row();
                Owned {
                    checkout: row.checkout_path.clone(),
                    world: row.world_name.clone(),
                    live: matches!(world, World::Live { .. }) && proves_live(row),
                    booting: matches!(world, World::Booting { .. }),
                    started_at_ms: row.started_at_ms.and_then(|ms| u64::try_from(ms).ok()),
                    pid: row.supervisor_pid.and_then(|pid| u32::try_from(pid).ok()),
                    pods_dir: row.pods_dir.clone(),
                }
            })
            .collect()
    }
}

/// The one-line problem a broken `ps` row renders, with exactly one remedy.
fn broken_problem(
    row: &WorldRow,
    fork: Option<&str>,
    serving: bool,
    checkout_missing: bool,
) -> String {
    if checkout_missing && (serving || row.state == WorldState::Live) {
        let problem = crate::ps::checkout_problem(fork, &row.world_name);
        return crate::ps::with_remedy(&problem, fork, &row.world_name);
    }
    if row.state == WorldState::Live {
        // The ledger published `live` but nothing answers: the fix is a fresh boot, never a reap.
        return "not answering — run `slipfork up`".to_owned();
    }
    let problem = row
        .problem
        .clone()
        .unwrap_or_else(|| crate::ps::checkout_problem(fork, &row.world_name));
    crate::ps::with_remedy(&problem, fork, &row.world_name)
}

/// Whether a supervisor pid and its control socket both prove the world is serving.
fn proves_live(row: &WorldRow) -> bool {
    let pid = row
        .supervisor_pid
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| pid_alive(*pid));
    pid.is_some() && row.pods_dir.as_deref().is_some_and(world_answers)
}

/// The running pods a live world reports over its control socket.
fn live_pods(dir: Option<&Path>) -> Vec<PodStatus> {
    let Some(dir) = dir else {
        return Vec::new();
    };
    world_call(
        dir,
        &Request::List {
            v: PROTOCOL_VERSION,
            id: "daemon-list".to_owned(),
        },
    )
    .ok()
    .and_then(|reply| slipfork_world::pod_statuses(&reply).ok())
    .unwrap_or_default()
}

/// The live facts the daemon can prove about one world, rendered beside its evaluated rows.
#[derive(Debug, Default)]
pub(super) struct LiveFacts {
    /// When the owned supervisor started, or `0` when it never published.
    pub(super) started_at_ms: u64,
    /// The supervisor process group leader, or `0` when none is known.
    pub(super) supervisor_pid: u32,
    /// The supervisor pid and control socket both answer.
    pub(super) alive: bool,
    /// Spawned but not published yet.
    pub(super) booting: bool,
    /// The world's last successful `up`, when one was recorded.
    pub(super) last_up_ms: Option<u64>,
}

/// One world's evaluated rows plus the live facts the daemon can prove.
pub(super) struct WorldView {
    pub(super) project: PathBuf,
    pub(super) world: String,
    pub(super) fork: Option<String>,
    pub(super) started_at_ms: u64,
    pub(super) supervisor_pid: u32,
    pub(super) alive: bool,
    pub(super) booting: bool,
    primary_domain: Option<String>,
    services: Vec<PsService>,
    problem: Option<String>,
    /// The one problem a stopped row still names: a `Forkfile` that exists but cannot project.
    stopped_problem: Option<String>,
}

impl WorldView {
    pub(crate) fn new(
        project: &Path,
        world: &str,
        fork: Option<&str>,
        live: LiveFacts,
        pods: &[PodStatus],
    ) -> Self {
        let LiveFacts {
            started_at_ms,
            supervisor_pid,
            alive,
            booting,
            last_up_ms,
        } = live;
        let projection = Projection::evaluate(project, fork, world);
        let problem = projection.problem().map(str::to_owned);
        let stopped_problem = projection.stopped_problem().map(str::to_owned);
        let (document, features) = match projection {
            Projection::Projected { document, features } => (Some(*document), Some(*features)),
            Projection::CheckoutMissing(_)
            | Projection::ForkfileMissing(_)
            | Projection::Invalid(_) => (None, None),
        };
        let primary_domain = document
            .as_ref()
            .zip(features.as_ref())
            .and_then(|(document, features)| view::primary_domain(document, features));
        let mut services = match (&document, &features) {
            (Some(document), Some(features)) => view::services(document, features),
            _ => pods
                .iter()
                .filter(|pod| pod.running && alive)
                .map(live_service)
                .collect(),
        };
        if features.is_some() {
            let declared: Vec<String> = services.iter().map(|service| service.id.clone()).collect();
            for service in &mut services {
                if let Some(pod) = pods.iter().find(|pod| pod.id == service.id) {
                    service.pid = Some(pod.pid);
                    service.running = alive && pod.running;
                } else if service.kind == PsKind::S3 {
                    // Native S3 runs in-process inside the world init: no pod exists to look up,
                    // and the bucket is healthy exactly while its world is up.
                    service.running = alive;
                }
            }
            // UNION the live pods with the declared rows: a pod the edited `Forkfile` no longer
            // declares stays visible (yellow `orphaned`) until `slipfork up` reaps it.
            if alive {
                for pod in pods.iter().filter(|pod| pod.running) {
                    if declared.iter().any(|id| id == &pod.id) {
                        continue;
                    }
                    services.push(PsService {
                        id: pod.id.clone(),
                        kind: PsKind::Service,
                        running: true,
                        port: None,
                        version: None,
                        cdn: None,
                        policy: None,
                        pid: Some(pod.pid),
                        routes: Vec::new(),
                        orphaned: true,
                        image: None,
                        command: None,
                        databases: Vec::new(),
                        started_at_ms: None,
                        folder: None,
                        workdir: None,
                        url: None,
                        changed_since_start: None,
                        config_changed_since_up: None,
                    });
                }
            }
        }
        changed::annotate(
            &mut services,
            pods,
            project,
            world,
            started_at_ms,
            last_up_ms,
        );
        Self {
            project: project.to_path_buf(),
            world: world.to_owned(),
            fork: fork.map(str::to_owned),
            started_at_ms,
            supervisor_pid,
            alive,
            booting,
            primary_domain,
            services,
            problem,
            stopped_problem,
        }
    }

    /// The declared or live services, with their live state.
    #[must_use]
    pub(crate) fn service_rows(&self) -> &[PsService] {
        &self.services
    }

    /// The wire object for this world under its authoritative lifecycle `state`.
    #[must_use]
    pub(crate) fn ps_json(&self, state: PsWorldState) -> PsWorld {
        PsWorld {
            project: self.project.clone(),
            path: self.project.clone(),
            world: self.world.clone(),
            fork: self.fork.clone(),
            url: format!("http://{}.localhost", self.world),
            primary_domain: self.primary_domain.clone(),
            state,
            started_at_ms: (self.started_at_ms > 0).then_some(self.started_at_ms),
            supervisor_pid: (self.supervisor_pid > 0).then_some(self.supervisor_pid),
            alive: self.alive,
            booting: self.booting,
            services: self.service_rows().to_vec(),
            problem: self.problem.clone(),
            forks: Vec::new(),
            lineage: Vec::new(),
            identities: None,
        }
    }
}

/// What one checkout projects to, decided once from disk by [`Projection::evaluate`].
enum Projection {
    /// The checkout directory is gone; its `!` problem is the checkout remedy.
    CheckoutMissing(String),
    /// The checkout has no `Forkfile`: a stopped row is a bare header, a live row names the read.
    ForkfileMissing(String),
    /// The `Forkfile` exists but does not read, compile or load: the one problem a stopped row names.
    Invalid(String),
    /// The `Forkfile` compiled and its `on` features resolved.
    Projected {
        document: Box<slipfork_forkfile::Forkfile>,
        features: Box<slipfork_forkfile::FeatureSet>,
    },
}

impl Projection {
    /// Reads and compiles the project's `Forkfile` once, naming the one honest problem when it
    /// cannot. Every later decision reads this value; nothing re-probes the disk.
    fn evaluate(project: &Path, fork: Option<&str>, world: &str) -> Self {
        if !project.is_dir() {
            return Self::CheckoutMissing(crate::ps::checkout_problem(fork, world));
        }
        let path = project.join("Forkfile");
        let source = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) => {
                let problem = format!("Forkfile invalid: cannot read Forkfile: {error}");
                return if error.kind() == std::io::ErrorKind::NotFound {
                    Self::ForkfileMissing(problem)
                } else {
                    Self::Invalid(problem)
                };
            }
        };
        let document = match slipfork_forkfile::compile_in(&source, project) {
            Ok(checked) => *checked.document,
            Err(diagnostics) => return Self::Invalid(diagnostics.refusal_line()),
        };
        match crate::world::features::WorldFeatures::load_resolved(project, &document) {
            Ok(features) => Self::Projected {
                document: Box::new(document),
                features: Box::new(features),
            },
            Err(error) => Self::Invalid(error),
        }
    }

    /// The live row's problem: every state that projects nothing names why.
    fn problem(&self) -> Option<&str> {
        match self {
            Self::Projected { .. } => None,
            Self::CheckoutMissing(problem)
            | Self::ForkfileMissing(problem)
            | Self::Invalid(problem) => Some(problem.as_str()),
        }
    }

    /// The stopped row's problem: only a `Forkfile` that is present and cannot project names one.
    fn stopped_problem(&self) -> Option<&str> {
        match self {
            Self::Invalid(problem) => Some(problem.as_str()),
            Self::CheckoutMissing(_) | Self::ForkfileMissing(_) | Self::Projected { .. } => None,
        }
    }
}

mod changed;

#[cfg(test)]
mod tests;

/// One live pod projected as a service row when the `Forkfile` no longer compiles.
fn live_service(pod: &PodStatus) -> PsService {
    PsService {
        id: pod.id.clone(),
        kind: PsKind::Service,
        running: pod.running,
        port: None,
        version: None,
        cdn: None,
        policy: None,
        pid: Some(pod.pid),
        routes: Vec::new(),
        orphaned: false,
        image: None,
        command: None,
        databases: Vec::new(),
        started_at_ms: None,
        folder: None,
        workdir: None,
        url: None,
        changed_since_start: None,
        config_changed_since_up: None,
    }
}
