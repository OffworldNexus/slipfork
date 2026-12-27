//! Reconcile ordering: stop undeclared pods, shut the old world down, reap its `-pgid` tree.
//!
//! Everything here runs with zero daemon locks held, after the daemon sealed the new heads; a
//! failed build never reaches this module, so the old world keeps serving.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use slipfork_forkfile::PrequelTool;
use slipfork_world::control::{PROTOCOL_VERSION, Request, request_within};
use slipfork_world::{StoreLayout, WorldName};

use crate::daemon::lease;
use crate::daemon::rpc::pid_alive;
use crate::world::features::WorldFeatures;
use crate::world::{HostEnv, WorldHeads, node_envs_ready, uv_envs_ready};

/// Longest a single reconcile control call may block (`List`, `Stop`, `Shutdown`).
const RECONCILE_CALL: Duration = Duration::from_secs(10);
/// Longest the old supervisor gets to exit after `Shutdown` before its group is killed.
const RECONCILE_EXIT: Duration = Duration::from_secs(10);
const REAP_BUDGET: Duration = Duration::from_secs(5);

/// A live world detached from `Core` so its world calls run without the daemon lock.
pub(crate) struct Reconcile {
    pub(super) project: PathBuf,
    pub(super) pods_dir: PathBuf,
    pub(super) supervisor_pid: u32,
    pub(super) child: Option<Child>,
}

/// Stops undeclared pods, shuts the detached world down, and reaps it — with no daemon lock held.
pub(crate) fn reconcile(plan: Reconcile) {
    let declared = declared_ids(&plan.project);
    if let Some(declared) = &declared
        && let Ok(pods) = request_within(
            &plan.pods_dir,
            &Request::List {
                v: PROTOCOL_VERSION,
                id: "daemon-reconcile-list".to_owned(),
            },
            RECONCILE_CALL,
        )
    {
        for pod in slipfork_world::pod_statuses(&pods).unwrap_or_default() {
            if !pod.running || declared.iter().any(|id| id == &pod.id) {
                continue;
            }
            let _ = request_within(
                &plan.pods_dir,
                &Request::Stop {
                    v: PROTOCOL_VERSION,
                    id: format!("daemon-stop-{}", pod.id),
                    pod: pod.id,
                },
                RECONCILE_CALL,
            );
        }
    }
    let _ = request_within(
        &plan.pods_dir,
        &Request::Shutdown {
            v: PROTOCOL_VERSION,
            id: "daemon-reconcile-down".to_owned(),
        },
        RECONCILE_CALL,
    );
    wait_or_kill(
        plan.supervisor_pid,
        &plan.pods_dir,
        plan.child,
        RECONCILE_EXIT,
    );
}

/// Whether every `uv` env this checkout's setup binds still exists and runs inside its image.
///
/// The idle gate asks disk, not the recorded `uv sync` digest: a deleted `envs/<world>/<image>`
/// must re-sync even when the head and bundles match. Any unreadable input answers `false`, so the
/// `up` reconciles and reports the real error from the boot.
pub(crate) fn setup_envs_ready(host: &HostEnv, project: &Path, world: &WorldName) -> bool {
    let Ok((_, features, plan)) = lease::compile_checkout(project) else {
        return false;
    };
    let Ok(heads) = WorldHeads::load(&WorldHeads::path(&host.runtime_dir, world)) else {
        return false;
    };
    let install = PrequelTool::lookup("uv").map(|tool| tool.install);
    let uv_images = plan
        .steps
        .iter()
        .filter(|step| install.is_some() && step.command.as_deref() == install)
        .filter_map(|step| step.image.as_deref());
    let layout = StoreLayout::at(host.store_root_for(project));
    // A node env is overmounted only into a dev world, so only a dev world's node installs are
    // checked against disk: a deleted `<image>.node` env re-installs instead of reporting `up to date`.
    let node_ready = !features.contains("dev") || node_envs_ready(&layout, world, &plan.steps);
    node_ready && uv_envs_ready(&layout, world, uv_images, &heads.images)
}

/// Whether every service the current `Forkfile` declares already wrote its pod bundle.
pub(super) fn services_bundled(project: &Path, pods_dir: &Path) -> bool {
    declared_ids(project).is_some_and(|ids| {
        ids.iter()
            .all(|id| pods_dir.join(id).join("config.json").is_file())
    })
}

/// The ids the current `Forkfile` declares; `None` when it does not compile.
fn declared_ids(project: &Path) -> Option<Vec<String>> {
    let document = slipfork_world::read_project_forkfile(project)
        .ok()
        .and_then(|source| slipfork_forkfile::compile_in(&source, project).ok())?;
    let features = WorldFeatures::load_resolved(project, &document.document).ok()?;
    Some(
        document
            .document
            .services_with(&features)
            .into_iter()
            .map(|service| service.id.to_owned())
            .collect(),
    )
}

/// Waits `budget` for the supervisor to exit, then kills and reaps its full world process tree.
fn wait_or_kill(pid: u32, pods_dir: &Path, mut child: Option<Child>, budget: Duration) {
    let deadline = Instant::now() + budget;
    loop {
        if let Some(handle) = child.as_mut() {
            match handle.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) => {}
            }
        } else if !pid_alive(pid) {
            break;
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if let Some(handle) = child.as_mut() {
        let _ = handle.kill();
        let _ = handle.wait();
    }
    slipfork_world::reap_world_tree(pid, Some(pods_dir), REAP_BUDGET);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};

    use slipfork_image::RegistryCredentials;
    use slipfork_world::{NodeKey, StoreLayout, WorldName};
    use tempfile::TempDir;

    use super::{services_bundled, setup_envs_ready};
    use crate::world::{HEADS_VERSION, HostEnv, ImageHead, WorldHeads};
    use slipfork_forkfile::node_env_name;

    const PNPM_FORKFILE: &str = "# forkfile: 0.1\n\nimage app . {\n  dockerfile Dockerfile\n  service web {\n    port 8080\n    route /\n    run: @pnpm exec vite dev\n  }\n}\n";

    const FORKFILE: &str = "# forkfile: 0.1\n\nimage app . {\n  dockerfile Dockerfile\n  service web {\n    port 8080\n    route /\n    run: @uv run granian --interface wsgi app:app\n  }\n}\n";

    /// `services_bundled` reads the declared ids through the folder-aware compile: a missing `./<id>`
    /// declares nothing, so its bundle does not count; the folder makes the same bundle count.
    #[test]
    fn services_bundled_refuses_a_missing_image_folder_and_counts_it_once_present() {
        let root = TempDir::new_in("/var/tmp").expect("disk-backed checkout");
        let project = root.path().join("app");
        fs::create_dir_all(&project).expect("create the checkout");
        fs::write(
            project.join("Forkfile"),
            "# forkfile: 0.1\n\nimage api {\n  service api {\n    port 8000\n  }\n}\n",
        )
        .expect("write the Forkfile");
        let pods = root.path().join("pods");
        fs::create_dir_all(pods.join("api")).expect("create the pod bundle");
        fs::write(pods.join("api").join("config.json"), "{}").expect("write the bundle");

        assert!(!services_bundled(&project, &pods));
        fs::create_dir(project.join("api")).expect("create ./api");
        assert!(services_bundled(&project, &pods));
        // A Forkfile that is a link declares nothing, so the same bundle no longer counts.
        let real = project.join("Forkfile.src");
        fs::rename(project.join("Forkfile"), &real).expect("move the Forkfile aside");
        std::os::unix::fs::symlink(&real, project.join("Forkfile")).expect("link the Forkfile");
        assert!(
            !services_bundled(&project, &pods),
            "a linked Forkfile declares nothing"
        );
    }

    fn host(root: &Path) -> HostEnv {
        HostEnv {
            exe: root.join("slipfork"),
            path: vec![PathBuf::from("/usr/bin")],
            runtime_dir: root.join("run"),
            state_dir: root.join("state"),
            mount_table: Vec::new(),
            arch: std::env::consts::ARCH,
            uid: 1000,
            gid: 1000,
            resolv_conf: PathBuf::from("/etc/resolv.conf"),
            home: Some(root.join("home")),
            install_root: PathBuf::from("/"),
            display: false,
            ssh: false,
            color: false,
            opener: None,
            env: BTreeMap::new(),
            config_dir: root.join("config"),
            registry_credentials: RegistryCredentials::default(),
            store_override: Some(root.join("store")),
            drop_fault: None,
        }
    }

    /// The idle gate's disk check through the real wrapper: a deleted `envs/<world>/<image>` under
    /// a matching head answers `false`, so `up` re-syncs instead of reporting `up to date`.
    #[test]
    fn a_deleted_env_under_a_matching_head_is_not_ready() {
        let root = TempDir::new_in("/var/tmp").expect("disk-backed root");
        let project = root.path().join("project");
        fs::create_dir_all(&project).expect("project directory");
        fs::write(project.join("Forkfile"), FORKFILE).expect("write Forkfile");
        fs::write(project.join("Dockerfile"), "FROM scratch\n").expect("write Dockerfile");
        fs::write(project.join("uv.lock"), "version = 1\n").expect("write uv.lock");
        let host = host(root.path());
        let world = WorldName::parse("demo").expect("world name");

        let rootfs = root.path().join("image");
        fs::create_dir_all(rootfs.join("usr/bin")).expect("image bin");
        let python = rootfs.join("usr/bin/python3");
        fs::write(&python, "#!/bin/sh\n").expect("image interpreter");
        fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).expect("executable");
        let env = StoreLayout::at(root.path().join("store")).world_env(&world, "app");
        fs::create_dir_all(env.join("bin")).expect("venv bin");
        symlink("/usr/bin/python3", env.join("bin/python")).expect("venv python link");

        let heads = WorldHeads {
            v: HEADS_VERSION,
            world: world.as_str().to_owned(),
            image_inputs: BTreeMap::new(),
            built_at_ms: 0,
            seeds: BTreeMap::new(),
            images: BTreeMap::from([(
                "app".to_owned(),
                ImageHead {
                    key: NodeKey::world(&[], "fixture"),
                    rootfs,
                    inherited_env: Vec::new(),
                    argv: Vec::new(),
                    workdir: "/".to_owned(),
                    state: "built".to_owned(),
                },
            )]),
        };
        heads
            .save(&WorldHeads::path(&host.runtime_dir, &world))
            .expect("save the matching heads");

        assert!(
            setup_envs_ready(&host, &project, &world),
            "a healthy venv under a matching head is ready"
        );
        fs::remove_dir_all(&env).expect("delete the venv");
        assert!(
            !setup_envs_ready(&host, &project, &world),
            "a deleted venv under a matching head must not be Idle"
        );
    }

    /// A `pnpm` service in a dev world overmounts its `<image>.node` env, so the idle gate reads
    /// that env's marker: a finished install under a matching head is idle, and a deleted env must
    /// re-install instead of reporting `up to date`.
    #[test]
    fn a_deleted_node_env_under_a_matching_head_is_not_ready() {
        let root = TempDir::new_in("/var/tmp").expect("disk-backed root");
        let project = root.path().join("project");
        fs::create_dir_all(&project).expect("project directory");
        fs::write(project.join("Forkfile"), PNPM_FORKFILE).expect("write Forkfile");
        fs::write(project.join("Dockerfile"), "FROM scratch\n").expect("write Dockerfile");
        fs::write(project.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").expect("lockfile");
        fs::write(project.join("package.json"), "{}\n").expect("manifest");
        let host = host(root.path());
        let world = WorldName::parse("demo").expect("world name");
        let heads = WorldHeads {
            v: HEADS_VERSION,
            world: world.as_str().to_owned(),
            image_inputs: BTreeMap::new(),
            built_at_ms: 0,
            seeds: BTreeMap::new(),
            images: BTreeMap::from([(
                "app".to_owned(),
                ImageHead {
                    key: NodeKey::world(&[], "fixture"),
                    rootfs: root.path().join("image"),
                    inherited_env: Vec::new(),
                    argv: Vec::new(),
                    workdir: "/".to_owned(),
                    state: "built".to_owned(),
                },
            )]),
        };
        heads
            .save(&WorldHeads::path(&host.runtime_dir, &world))
            .expect("save the matching heads");

        let env = StoreLayout::at(root.path().join("store"))
            .world_env(&world, &node_env_name("app", "."));
        fs::create_dir_all(&env).expect("node env subvolume");
        assert!(
            !setup_envs_ready(&host, &project, &world),
            "an env with no finished install is not ready"
        );
        fs::write(env.join(".modules.yaml"), "layoutVersion: 5\n").expect("pnpm marker");
        assert!(
            setup_envs_ready(&host, &project, &world),
            "a finished pnpm install under a matching head is ready"
        );
        fs::remove_dir_all(&env).expect("delete the node env");
        assert!(
            !setup_envs_ready(&host, &project, &world),
            "a deleted node env under a matching head must not be Idle"
        );
    }
}
