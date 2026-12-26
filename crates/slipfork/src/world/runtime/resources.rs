//! Resource step driver: postgres `PGDATA` clones of sealed seeds, valkey, native S3, readiness.
//!
//! Each resource is *staged* here with narrow collaborator scopes (lock-free image cache, lock-free
//! Btrfs rootfs clone, lock-free `control.sock` for S3, brief supervisor lock strictly for
//! `crun run --detach`), and its readiness wait runs outside all locks.

use std::fs;
use std::net::SocketAddr;
use std::path::Path;

use slipfork_forkfile::SecretValue;
use slipfork_world::{
    BootState, DatabaseBootstrap, ImageFacts, PostgresLauncher, ResourceKind, ResourceNode,
    S3BucketSpec, S3Credentials, S3WorldConfig, SnapshotStore, StoreLayout, ValkeyLauncher,
    WorldEngine, WorldName, WorldPlan, control, is_subvolume_path,
};

use super::WorldRuntime;
use super::ready::{Ready, RecycledReady, Staged, service_ready};

/// Starts one backing resource: native S3, or a launched postgres/valkey pod.
pub(super) fn start_resource(
    runtime: &WorldRuntime,
    id: &str,
) -> Result<Staged, slipfork_world::BootFailure> {
    let node = runtime
        .resources
        .iter()
        .find(|candidate| candidate.id == id)
        .cloned()
        .ok_or_else(|| format!("unknown resource `{id}`"))?;
    let world_dir = runtime.layout.world(&runtime.world);
    if node.resource == ResourceKind::S3 {
        // Native S3: no image, no pod. The world init binds the listener inside the world
        // netns and the daemon never sees the signing secret again. A second `ConfigureS3`
        // replaces the whole server, so only the first bucket node configures every bucket.
        if runtime
            .resources
            .iter()
            .find(|candidate| candidate.resource == ResourceKind::S3)
            .is_some_and(|candidate| candidate.id != node.id)
        {
            return Ok(Staged {
                state: BootState::Ready,
                detail: "shared native S3".to_owned(),
                ready: Ready::None,
                progress: None,
            });
        }
        let credentials = S3Credentials::local(runtime.world.as_str());
        let buckets = runtime
            .resources
            .iter()
            .filter(|candidate| candidate.resource == ResourceKind::S3)
            .flat_map(|candidate| candidate.buckets.iter())
            .map(|bucket| S3BucketSpec {
                name: bucket.name().to_owned(),
                policy: bucket.policy(),
                access_key: credentials.access_key().to_owned(),
                secret_key: SecretValue::new(credentials.secret_key()),
            })
            .collect();
        let config = S3WorldConfig {
            listen_addr: SocketAddr::from(([127, 0, 0, 1], node.resource.port())),
            s3_root: world_dir.join(node.resource.data_dir()),
            buckets,
        };
        control::configure_s3(runtime.pods_dir(), config).map_err(|error| error.to_string())?;
        // The S3 endpoint is live without a pod, so it marks the world directly; pods use start_pod.
        runtime.mark_live_world();
        return Ok(Staged {
            state: BootState::Ready,
            detail: "started".to_owned(),
            ready: Ready::None,
            progress: None,
        });
    }
    let reference = node
        .resource
        .image_for(node.version.as_deref())
        .ok_or_else(|| format!("resource `{id}` has no OCI image"))?;
    let head = runtime.head_for(&reference)?;
    let rootfs = runtime.clone_rootfs(&head.rootfs, &rootfs_slot(id), true)?;
    let facts = ImageFacts {
        env: head.inherited_env.clone(),
        entrypoint: head.argv.clone(),
        cmd: Vec::new(),
    };
    let ready = match node.resource {
        ResourceKind::Postgres => stage_postgres(runtime, &node, &rootfs, &facts)?,
        ResourceKind::Valkey => stage_valkey(runtime, &node, &rootfs, &facts)?,
        ResourceKind::S3 => unreachable!("the native S3 server has no pod"),
    };
    Ok(Staged {
        state: BootState::Ready,
        detail: "started".to_owned(),
        ready,
        progress: None,
    })
}

/// The readiness of one recycled pod, from its world-plan declaration. `up` stages every resource
/// with the same builders below, so `restart` waits for a postgres or valkey pod exactly as its
/// boot did, and a plain service waits on its declared port or its portless crash window.
pub(crate) fn pod_readiness(
    layout: &StoreLayout,
    world: &WorldName,
    plan: &WorldPlan,
    pods_dir: &Path,
    id: &str,
) -> Result<RecycledReady, String> {
    let Some(node) = plan.resources.iter().find(|node| node.id == id) else {
        let port = plan
            .services
            .iter()
            .find(|service| service.id == id)
            .and_then(|service| service.port);
        let ready = service_ready(pods_dir, id, port, id.to_owned());
        return Ok(RecycledReady::new(ready, pods_dir));
    };
    let ready = match node.resource {
        ResourceKind::Postgres => {
            let rootfs = layout.world_pods(world).join(rootfs_slot(id));
            postgres_ready(layout, world, pods_dir, node, &rootfs)
                .map_err(|failure| failure.message)?
        }
        ResourceKind::Valkey => valkey_ready(pods_dir, node),
        ResourceKind::S3 => Ready::None,
    };
    Ok(RecycledReady::new(ready, pods_dir))
}

/// The clone slot a resource's rootfs occupies under its world's pods root.
fn rootfs_slot(id: &str) -> String {
    format!("res-{id}")
}

/// Clones the sealed `initdb` seed into this world's `PGDATA`, then launches the pod on it.
///
/// A world or fork that already owns its `PGDATA` clone never needs its seed: the clone step only
/// refreshes its stale runtime files. A new clone fails closed when its seed is missing or unsealed,
/// because only the daemon seals seeds (`specs/03` §6.5).
fn stage_postgres(
    runtime: &WorldRuntime,
    node: &ResourceNode,
    rootfs: &Path,
    facts: &ImageFacts,
) -> Result<Ready, slipfork_world::BootFailure> {
    let launcher = PostgresLauncher::new(runtime.layout.clone(), runtime.world.clone());
    // `dynamic_shared_memory_type=posix` needs a tmpfs; the world pod root already is one.
    let shm = runtime.pods_dir().join(format!("shm-{}", node.id));
    fs::create_dir_all(&shm).map_err(|error| format!("create `{}`: {error}", shm.display()))?;
    let owned = launcher.clone_path(&node.id);
    let source = if owned.exists() {
        owned.clone()
    } else {
        let key = runtime.seeds.get(&node.id).ok_or_else(|| {
            format!(
                "no sealed postgres seed for `{}`\nnext: run `slipfork up`",
                node.id
            )
        })?;
        let seed = SnapshotStore::new(&runtime.layout, &runtime.engine).node_dir(key);
        let sealed = is_subvolume_path(&seed).map_err(|error| seed_probe_failure(&seed, &error))?
            && runtime
                .engine
                .is_sealed(&seed)
                .map_err(|error| seed_probe_failure(&seed, &error))?;
        if !sealed {
            return Err(format!(
                "the postgres seed `{}` is missing or unsealed\nnext: run `slipfork up`",
                seed.display()
            )
            .into());
        }
        seed
    };
    launcher
        .clone(&runtime.engine, &source, &node.id)
        .map_err(|error| error.to_string())?;
    let spec = launcher
        .spec(&node.id, rootfs, &shm, facts)
        .map_err(|error| error.to_string())?;
    runtime.launch_pod(&spec)?;
    postgres_ready(
        &runtime.layout,
        &runtime.world,
        runtime.pods_dir(),
        node,
        rootfs,
    )
}

/// A postgres pod is ready once its unix socket accepts and every declared database answers. The
/// databases are reconciled after the socket answers, and before any dependent releases.
fn postgres_ready(
    layout: &StoreLayout,
    world: &WorldName,
    pods_dir: &Path,
    node: &ResourceNode,
    rootfs: &Path,
) -> Result<Ready, slipfork_world::BootFailure> {
    let databases = DatabaseBootstrap::new(pods_dir, &node.id, rootfs, &node.databases)
        .map_err(|error| error.to_string())?;
    Ok(Ready::Unix {
        socket: PostgresLauncher::new(layout.clone(), world.clone()).socket_path(&node.id),
        label: format!("postgres {}", node.id),
        service: node.id.clone(),
        databases,
    })
}

/// The seal probe itself failed, so the seed's state is unknown: fail closed with the cause.
fn seed_probe_failure(seed: &Path, error: &dyn std::fmt::Display) -> String {
    let cause = error.to_string();
    let first = cause.lines().next().unwrap_or_default();
    format!(
        "probe the postgres seed `{}`: {first}\nnext: run `slipfork up`",
        seed.display()
    )
}

fn stage_valkey(
    runtime: &WorldRuntime,
    node: &ResourceNode,
    rootfs: &Path,
    facts: &ImageFacts,
) -> Result<Ready, slipfork_world::BootFailure> {
    let launcher = ValkeyLauncher::new(runtime.layout.clone(), runtime.world.clone());
    launcher
        .prepare(&node.id)
        .map_err(|error| error.to_string())?;
    let spec = launcher
        .spec(&node.id, rootfs, facts)
        .map_err(|error| error.to_string())?;
    runtime.launch_pod(&spec)?;
    Ok(valkey_ready(runtime.pods_dir(), node))
}

/// A valkey pod is ready once its declared port accepts.
fn valkey_ready(pods_dir: &Path, node: &ResourceNode) -> Ready {
    service_ready(
        pods_dir,
        &node.id,
        Some(ResourceKind::Valkey.port()),
        format!("valkey {}", node.id),
    )
}
