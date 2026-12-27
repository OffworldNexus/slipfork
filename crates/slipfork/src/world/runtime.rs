//! The sharded runtime that executes boot steps concurrently from the daemon-sealed image heads,
//! plus lock-free `control.sock` `RunOnce`/`Dial`/`ConfigureS3` and narrow supervisor launches.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slipfork_forkfile::{FeatureSet, ast::Forkfile};
use slipfork_ospp::FileSecretVault;
use slipfork_world::{
    BtrfsEngine, Dirtiness, PodHost, ResourceKind, ResourceNode, ServiceNode, StoreLayout,
    WorldEngine, WorldHost, WorldName, WorldPlan, WorldStampStore, WorldSupervisor, WorldTools,
};

use super::HostEnv;
use super::heads::{ImageHead, WorldHeads};
use super::supervise::Emitter;
use crate::daemon::lease::setup_writes::Journal;
pub(crate) use nodes::node_envs_ready;
pub(crate) use rootfs::uv_envs_ready;

pub(crate) mod capture;
mod dev;
mod execute;
mod failed_deploy;
pub(crate) mod frames;
mod helpers;
mod identities;
mod lifecycle;
mod nodes;
pub(crate) mod notes;
mod oneoff;
mod pods;
mod ready;

pub(crate) use ready::RecycledReady;
pub(crate) use resources::pod_readiness;
mod resources;
mod rootfs;
mod steps;
use dev::DevMounts;
use identities::ImageIdentities;

/// The one line a non-zero pod exit writes into both the capture and the failure message.
pub(crate) fn exit_line(command: &str, code: i32) -> String {
    format!("`{command}` exited with {code}")
}

pub(super) struct WorldRuntime {
    /// The injected host, kept so a pod spawn that fails classifies its slots at failure time.
    host: HostEnv,
    engine: BtrfsEngine,
    layout: StoreLayout,
    world: WorldName,
    project: PathBuf,
    features: FeatureSet,
    resolved_env: BTreeMap<String, BTreeMap<String, (String, bool)>>,
    /// Whether this world binds the live checkout at `/project` (a `dev` world); only then every pod
    /// gets the world-owned venv and the owner's `uv` env.
    uv_world: bool,
    /// The `(image, dir)` node installs this dev world overmounts, each lockfile directory then each of
    /// its workspace packages; empty outside a dev world.
    node_dirs: Vec<(String, String)>,
    /// The images of this dev world with a pnpm install, whose pods also get pnpm 10's store settings.
    pnpm_images: Vec<String>,
    /// The host environment `$env.KEY` reads from; a missing key fails the step closed.
    host_env: BTreeMap<String, String>,
    supervisor: Mutex<WorldSupervisor>,
    pods_dir: PathBuf,
    pod_host: PodHost,
    boot_timeout: Duration,
    heads: BTreeMap<String, ImageHead>,
    /// The sealed `seed` key per Postgres resource id, planned by the daemon (`specs/03` §6.5).
    seeds: BTreeMap<String, slipfork_world::NodeKey>,
    dev_mounts: DevMounts,
    identities: ImageIdentities,
    services: Vec<ServiceNode>,
    resources: Vec<ResourceNode>,
    clones: Mutex<Vec<PathBuf>>,
    /// Rootfs clones of the live one-off pods, keyed by pod id; `exec` reaps them on exit.
    one_offs: Mutex<BTreeMap<String, PathBuf>>,
    live_world: AtomicBool,
    counter: AtomicUsize,
    total_steps: usize,
    emitter: Arc<Mutex<Emitter>>,
    /// The lockfiles this boot's setup steps wrote, journaled for the daemon's checkout guard.
    setup_writes: Journal,
}

/// The caller-injected inputs one world boot needs; every path and host fact is composed once.
pub(super) struct WorldBoot<'a> {
    pub(super) project: &'a Path,
    pub(super) world: WorldName,
    pub(super) doc: &'a Forkfile,
    pub(super) plan: &'a WorldPlan,
    pub(super) features: FeatureSet,
    pub(super) heads: &'a WorldHeads,
    pub(super) no_cache: bool,
    pub(super) env: &'a HostEnv,
    pub(super) emitter: Arc<Mutex<Emitter>>,
    /// The lock plan of this fork, applied by world-init to the checkout view.
    pub(super) locks: slipfork_world::LockPlan,
    /// The file the plan was read from, which world-init reads again at its own boot.
    pub(super) locks_file: Option<&'a Path>,
}

impl WorldRuntime {
    pub(super) fn new(boot: WorldBoot<'_>) -> Result<Self, slipfork_world::BootFailure> {
        let WorldBoot {
            project,
            world,
            doc,
            plan,
            features,
            heads,
            no_cache,
            env,
            locks,
            locks_file,
            emitter,
        } = boot;
        let scheme = "http";
        // A runtime `env` read of a service no enabled branch declares would point at nothing, so the
        // boot refuses before any pod is created.
        doc.refuse_inactive_reads(&features)?;
        // The Dockerfile owner answers where each dev image mounts its checkout; a stage that
        // never left `/` refuses the whole boot before the supervisor or any pod exists.
        // Every Dockerfile-built context must resolve inside the checkout before any image builds or
        // any pod binds it, in every world: a symlink or an outside folder refuses the boot here.
        for node in plan.images.iter().filter(|node| node.from.is_none()) {
            node.paths(project).map_err(|refusal| refusal.to_string())?;
        }
        let dev_mounts = DevMounts::load(
            project,
            world.as_str(),
            scheme,
            &plan.images,
            doc,
            &features,
        );
        dev_mounts.preflight()?;
        // A dev world overmounts one `node_modules` per install and per workspace package, each backed
        // by its own world env. A workspace that cannot be resolved aborts the boot before any pod exists.
        let node_dirs = if features.contains("dev") {
            nodes::node_install_dirs(project, &plan.steps)?
        } else {
            Vec::new()
        };
        let pnpm_images = if features.contains("dev") {
            nodes::pnpm_images(&plan.steps)
        } else {
            Vec::new()
        };
        // The Dockerfile owner answers each image's final-stage `USER`: the same answer the build's
        // `RUN` identity resolves. An unresolvable one fails its own step and never boots as root.
        let identities = ImageIdentities::load(
            project,
            world.as_str(),
            scheme,
            &plan.images,
            doc,
            &features,
        );
        let is_fork = StoreLayout::parse_fork_world(std::ffi::OsStr::new(world.as_str())).is_some();
        let engine = BtrfsEngine::new(StoreLayout::at(env.store_root_for(project)));
        let layout = engine.layout().clone();
        engine.ensure_store().map_err(|error| error.to_string())?;
        let crun = env.tool("crun")?;
        // A world whose `world_epoch` and paired PG stamps match its planned DAG keeps its
        // pre-snapshotted pod clones. The daemon already proved every head rootfs is sealed; this
        // supervisor never builds, pulls, or re-seals an image.
        let stamps = WorldStampStore::new(layout.world(&world));
        let pg_clones: Vec<_> = plan
            .resources
            .iter()
            .filter(|resource| resource.resource == ResourceKind::Postgres)
            .map(|resource| layout.world_clone(&world, resource.resource, &resource.id))
            .collect();
        // `--no-cache` bypasses the recorded stamp, so a fork rebuilds its pod clones instead of
        // reusing them. Image heads are already the daemon's cold build; this only gates stamps.
        let stamp_trusted = !no_cache
            && stamps
                .trusted_stamp(
                    plan,
                    &features,
                    &heads.image_inputs,
                    pg_clones.iter().map(PathBuf::as_path),
                )
                .is_some();
        let mut host = WorldHost::new(
            WorldTools {
                crun,
                unshare: env.tool("unshare")?,
                slirp4netns: env.tool("slirp4netns")?,
                world_init: env.init_binary()?,
            },
            env.runtime_dir.clone(),
            layout.logs_root(),
            env.uid,
            env.gid,
            Some(env.resolv_conf.clone()),
        );
        // Every world binds its checkout through the locked view, so world-init always holds it open.
        host.checkout = Some(slipfork_world::CheckoutPlan {
            project: project.to_path_buf(),
            locks,
            file: locks_file.map(Path::to_path_buf),
        });
        // The supervisor's own `unshare`/init spawn classifies through the same path as a pod.
        let supervisor = WorldSupervisor::boot(host, &world)
            .map_err(|error| pods::boot_failure_of(env, &error))?;
        let pods_dir = supervisor.pods_dir().to_path_buf();
        let pod_host = supervisor.pod_host();
        let boot_timeout = supervisor.boot_timeout();
        if !layout.world(&world).exists() {
            engine
                .create_world(&world)
                .map_err(|error| error.to_string())?;
        }
        // Pre-snapshotted `svc-*`/`res-*` pod clones come from the parent's sealed images; only a
        // fork whose `(plan, features)` epoch matches the parent may reuse them. A cross-feature
        // fork (`-F -dev`, `--no-default-features`) sweeps them and clones its own stage rootfses.
        let mut initial_clones = Vec::new();
        if is_fork && stamp_trusted && layout.world_pods(&world).is_dir() {
            if let Ok(entries) = fs::read_dir(layout.world_pods(&world)) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let keep = entry
                        .file_name()
                        .to_str()
                        .is_some_and(slipfork_world::is_reusable_pod)
                        && slipfork_world::is_subvolume_path(&path).unwrap_or(false);
                    if keep {
                        initial_clones.push(path);
                    } else if slipfork_world::is_subvolume_path(&path).unwrap_or(false) {
                        let _ = engine.destroy(&path, Dirtiness::Clean, true);
                    } else if path.is_dir() {
                        let _ = fs::remove_dir_all(&path);
                    } else {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
        } else {
            engine
                .sweep_pods(&layout.world_pods(&world))
                .map_err(|error| error.to_string())?;
        }
        // The `Forkfile` compiler owns every `arg`/`env` expression; this composition root only
        // supplies the world name and the vault lookup the compiler asks for.
        let vault = FileSecretVault::new(env.state_dir.join("secrets.json"));
        let vars = FileSecretVault::new(env.state_dir.join("vars.json"));
        let resolver = crate::secrets::EnvironmentResolver::new(&vault, &vars, &env.env);
        let resolved_env = {
            let failure = std::cell::RefCell::new(None);
            let secret =
                |component: &str,
                 key: &str,
                 generator: Option<&slipfork_forkfile::GeneratorSpec>| {
                    resolver
                        .secret(component, key, generator)
                        .unwrap_or_else(|error| {
                            failure.borrow_mut().replace(error);
                            None
                        })
                };
            let var = |key: &str, generator: Option<&slipfork_forkfile::GeneratorSpec>| {
                resolver.var(key, generator).unwrap_or_else(|error| {
                    failure.borrow_mut().replace(error);
                    None
                })
            };
            let resolved = doc.eval_all_env_with_features(
                world.as_str(),
                scheme,
                &slipfork_forkfile::Resolvers {
                    secret: &secret,
                    var: &var,
                },
                &features,
            );
            if let Some(error) = failure.into_inner() {
                return Err(format!("{}\nnext: {}", error.message, error.next).into());
            }
            resolved
        };
        // A dev world is the only world with a host bind (the checkout at `/project`), so it is the
        // only one a verbatim `uv run` can reach the host's `.venv` from, in any subdirectory such
        // as `front/`. Every pod of it binds the world venv and pins the owner's `uv` env. A
        // non-dev world has no host bind and cannot touch the checkout, so it needs neither.
        let uv_world = features.contains("dev");
        Ok(Self {
            host: env.clone(),
            host_env: env.env.clone(),
            engine,
            layout,
            world,
            project: project.to_path_buf(),
            setup_writes: Journal::new(project),
            features,
            resolved_env,
            uv_world,
            node_dirs,
            pnpm_images,
            supervisor: Mutex::new(supervisor),
            pods_dir,
            pod_host,
            boot_timeout,
            heads: heads.images.clone(),
            seeds: heads.seeds.clone(),
            dev_mounts,
            identities,
            services: plan.services.clone(),
            resources: plan.resources.clone(),
            clones: Mutex::new(initial_clones),
            one_offs: Mutex::new(BTreeMap::new()),
            live_world: AtomicBool::new(false),
            counter: AtomicUsize::new(0),
            total_steps: plan.steps.len(),
            emitter,
        })
    }

    pub(in crate::world) fn pods_dir(&self) -> &Path {
        &self.pods_dir
    }

    /// The injected store layout (used to resolve sibling resource clones).
    pub(in crate::world) fn store_layout(&self) -> StoreLayout {
        self.layout.clone()
    }

    /// `<mount>/.slipfork-store/worlds/<world>`.
    pub(in crate::world) fn world_dir(&self) -> PathBuf {
        self.layout.world(&self.world)
    }
}
