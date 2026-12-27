use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::resources::ResourceKind;

mod context;
mod family;
mod held;
mod names;
mod project_files;

pub use context::{CONTEXT_REMEDY, ContextRefusal};
pub use held::{HeldEntry, HeldFolder, HeldKind, leaves_folder, read_project_forkfile};
pub use project_files::{PROJECT_EXCLUDES, remove_empty_forks_dir};

// The family type is returned by `fork_family` and inferred at every call site.
#[allow(unused_imports)]
pub use family::{
    ForkDir, ForkFamily, ProjectScope, checkout_chain, fork_checkout, fork_checkouts, fork_family,
    fork_under, fork_world_id, project_dir, project_root,
};
pub(crate) use names::validate_name;
pub use names::{ForkName, WorldName};

/// Name of the store directory Slipfork owns on the Btrfs mount.
pub const STORE_DIR: &str = ".slipfork-store";
/// Read-only image/build-step subvolumes live here.
pub const IMAGES_DIR: &str = "images";
/// Per-world data subvolumes live here.
pub const WORLDS_DIR: &str = "worlds";
/// Ephemeral per-pod writable rootfs clones live here, outside `worlds/<world>`.
pub const PODS_DIR: &str = "pods";
/// Persistent per-pod capture files live here, so `logs` survives `down`.
pub const LOGS_DIR: &str = "logs";
/// World-owned `uv` venv subvolumes live here as `envs/<world>/<image>`, outside `worlds/<world>`
/// for the same reason as pod clones: a nested subvolume inside a world turns into a stub on fork.
pub const ENVS_DIR: &str = "envs";

/// Store-level shared state that outlives every world: package-manager stores and caches live under `cache/`.
pub const CACHE_DIR: &str = "cache";
/// Content-addressed sealed nodes live here (`specs/03` §6).
pub const SNAPSHOTS_DIR: &str = "snapshots";
/// Project-relative directory holding project snapshots.
pub const FORKS_DIR: &str = ".forks";
/// Project-relative directory Slipfork owns for its own state: boot stamps and the uv refresh record.
pub const PROJECT_STATE_DIR: &str = ".slipfork";

/// Absolute Btrfs store paths owned by Slipfork (`<mount>/.slipfork-store/{images,worlds,pods}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreLayout {
    store_root: PathBuf,
}

impl StoreLayout {
    /// Builds a layout whose store is `<btrfs_mount>/.slipfork-store`.
    #[must_use]
    pub fn new(btrfs_mount: impl Into<PathBuf>) -> Self {
        Self {
            store_root: btrfs_mount.into().join(STORE_DIR),
        }
    }

    /// Builds a layout directly at an injected `store_root` (`<mount>/.slipfork-store`).
    #[must_use]
    pub fn at(store_root: impl Into<PathBuf>) -> Self {
        Self {
            store_root: store_root.into(),
        }
    }

    /// The Btrfs mount (or parent directory) owning [`Self::store_root`].
    #[must_use]
    pub fn btrfs_mount(&self) -> &Path {
        self.store_root
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(&self.store_root)
    }

    /// `<mount>/.slipfork-store`.
    #[must_use]
    pub fn store_root(&self) -> PathBuf {
        self.store_root.clone()
    }

    /// `<mount>/.slipfork-store/images`.
    #[must_use]
    pub fn images_root(&self) -> PathBuf {
        self.store_root.join(IMAGES_DIR)
    }

    /// `<mount>/.slipfork-store/worlds`.
    #[must_use]
    pub fn worlds_root(&self) -> PathBuf {
        self.store_root.join(WORLDS_DIR)
    }

    /// `<mount>/.slipfork-store/pods`.
    #[must_use]
    pub fn pods_root(&self) -> PathBuf {
        self.store_root.join(PODS_DIR)
    }

    /// `<mount>/.slipfork-store/pods/<world>`: ephemeral pod rootfs clones for one world, kept
    /// outside `worlds/<world>` so snapshotting a live world never creates `ino == 2` stubs.
    #[must_use]
    pub fn world_pods(&self, world: &WorldName) -> PathBuf {
        self.pods_root().join(world.as_str())
    }

    /// `<mount>/.slipfork-store/envs/<world>`: one world's per-image venv subvolumes.
    #[must_use]
    pub fn world_envs(&self, world: &WorldName) -> PathBuf {
        self.store_root.join(ENVS_DIR).join(world.as_str())
    }

    /// `<mount>/.slipfork-store/envs/<world>/<image>`: the venv every pod of `image` binds at
    /// `/opt/slipfork/venv`. Never inside the checkout, so no pod ever reads a host `.venv`.
    #[must_use]
    pub fn world_env(&self, world: &WorldName, image: &str) -> PathBuf {
        self.world_envs(world).join(image)
    }

    /// `<mount>/.slipfork-store/cache/node`: the package-manager stores and caches every dev pod shares,
    /// bound at `/opt/slipfork/cache/node`. Shared across worlds, so no fork or drop touches it.
    #[must_use]
    pub fn node_cache(&self) -> PathBuf {
        self.store_root.join(CACHE_DIR).join("node")
    }

    /// `<mount>/.slipfork-store/envs`: every world's venv subvolumes.
    #[must_use]
    pub fn envs_root(&self) -> PathBuf {
        self.store_root.join(ENVS_DIR)
    }

    /// `<mount>/.slipfork-store/logs`: every persistent pod/image capture file.
    #[must_use]
    pub fn logs_root(&self) -> PathBuf {
        self.store_root.join(LOGS_DIR)
    }

    /// `<mount>/.slipfork-store/snapshots`: every sealed content-addressed node plus `.lock`.
    #[must_use]
    pub fn snapshots_root(&self) -> PathBuf {
        self.store_root.join(SNAPSHOTS_DIR)
    }

    /// `<mount>/.slipfork-store/logs/<world>`: one world's capture directory.
    #[must_use]
    pub fn world_logs(&self, world: &WorldName) -> PathBuf {
        self.logs_root().join(world.as_str())
    }

    /// `<mount>/.slipfork-store/logs/<world>/host.boot.errno.json`: the typed side file a boot that
    /// ran out of process slots leaves beside its host log. The supervisor writes it and the daemon
    /// reads and removes it, so this one path owner serves both sides.
    #[must_use]
    pub fn host_boot_errno(&self, world: &WorldName) -> PathBuf {
        self.world_logs(world).join("host.boot.errno.json")
    }

    /// `<mount>/.slipfork-store/logs/<world>/<id>.log`, the canonical capture file.
    #[must_use]
    pub fn pod_log(&self, world: &WorldName, id: &str) -> PathBuf {
        crate::pod_log::log_path(&self.world_logs(world), id)
    }

    /// Recovers the store layout and world from a pod rootfs `<store>/pods/<world>/<slot>`.
    ///
    /// Pod rootfs clones are created by [`Self::world_pods`], so the init can resolve the world's
    /// canonical log root from the `PodSpec` it was handed instead of probing the environment.
    /// The `.slipfork-store` directory name is the discriminator: a tmpfs run-once bundle such as
    /// `/run/user/1000/slipfork/pods/<world>/<slot>` yields `None`.
    #[must_use]
    pub fn from_pod_rootfs(rootfs: &Path) -> Option<(Self, WorldName)> {
        let world_dir = rootfs.parent()?;
        let world = WorldName::parse(world_dir.file_name()?.to_str()?).ok()?;
        let pods_dir = world_dir.parent()?;
        if pods_dir.file_name()? != OsStr::new(PODS_DIR) {
            return None;
        }
        let store_root = pods_dir.parent()?;
        if store_root.file_name()? != OsStr::new(STORE_DIR) {
            return None;
        }
        Some((
            Self {
                store_root: store_root.to_path_buf(),
            },
            world,
        ))
    }

    /// `<mount>/.slipfork-store/worlds/<world>`.
    #[must_use]
    pub fn world(&self, world: &WorldName) -> PathBuf {
        self.worlds_root().join(world.as_str())
    }

    /// `<mount>/.slipfork-store/worlds/<fork>--<world>`.
    #[must_use]
    pub fn fork_world(&self, world: &WorldName, fork: &ForkName) -> PathBuf {
        self.worlds_root()
            .join(Self::fork_world_name(world, fork).as_str())
    }

    /// The checkout of `<fork>` in the family containing `project`.
    ///
    /// A root stays itself; a fork checkout resolves to its family root, so forks of forks land
    /// flat as siblings instead of nesting under their parent.
    #[must_use]
    pub fn project_fork(project: &Path, fork: &ForkName) -> PathBuf {
        let root = fork_checkout(project).map_or_else(|| project.to_path_buf(), |(root, _)| root);
        project_fork_path(&root, fork)
    }

    /// `<fork>--<world>`: the world id a fork boots under.
    #[must_use]
    pub fn fork_world_name(world: &WorldName, fork: &ForkName) -> WorldName {
        WorldName::new(format!("{}--{}", fork.as_str(), world.as_str()))
    }

    /// `<mount>/.slipfork-store/worlds/<world>.<kind>.<pod>`: a flat sibling of the world so a
    /// world never contains a nested subvolume (`fork` snapshots would turn it into a stub).
    ///
    /// [`ResourceKind`] is the only accepted kind, so an entry outside the clone vocabulary can
    /// never be addressed (or accidentally created) through this path.
    #[must_use]
    pub fn world_clone(&self, world: &WorldName, kind: ResourceKind, pod: &str) -> PathBuf {
        self.worlds_root()
            .join(format!("{}.{}.{pod}", world.as_str(), kind.data_dir()))
    }

    /// `<mount>/.slipfork-store/worlds/<fork>--<world>.<kind>.<pod>`: the fork's clone of one
    /// flat resource sibling, snapshotted alongside the world so live databases survive `fork`.
    #[must_use]
    pub fn fork_world_clone(
        &self,
        world: &WorldName,
        fork: &ForkName,
        kind: ResourceKind,
        pod: &str,
    ) -> PathBuf {
        self.world_clone(&Self::fork_world_name(world, fork), kind, pod)
    }

    /// Splits a `worlds/` entry name back into its `<world>.<kind>.<pod>` triple.
    ///
    /// Splitting on the **last** two `.` keeps world names that themselves contain `.` intact;
    /// only the kinds [`ResourceKind::data_dir`] owns are accepted, so unrelated entries survive.
    #[must_use]
    pub fn parse_world_clone(entry: &std::ffi::OsStr) -> Option<(WorldName, ResourceKind, String)> {
        let name = entry.to_str()?;
        let (prefix, pod) = name.rsplit_once('.')?;
        let (world, directory) = prefix.rsplit_once('.')?;
        let kind = ResourceKind::from_data_dir(directory)?;
        Some((
            WorldName::parse(world).ok()?,
            kind,
            validate_name(crate::error::NameKind::Pod, pod).ok()?,
        ))
    }

    /// Splits a `worlds/` entry name back into its `<fork>--<world>` pair.
    ///
    /// The separator and both name validators live here, so no caller re-scans entry names.
    /// Splitting on the **last** `--` keeps fork names that themselves contain `-` intact, and a
    /// legacy nested `<fork>--<parent>--<root>` entry parses verbatim: store entries are adopted
    /// as-is, while [`ForkName::parse`] keeps `--` reserved for new names.
    #[must_use]
    pub fn parse_fork_world(entry: &std::ffi::OsStr) -> Option<(ForkName, WorldName)> {
        let (fork, world) = entry.to_str()?.rsplit_once("--")?;
        Some((ForkName::from_entry(fork)?, WorldName::parse(world).ok()?))
    }
}

/// Top-level project entries that belong to Slipfork's bookkeeping, never to a checkout.
///
/// `.forks` holds the project's own fork tree (copying it in would recurse into the destination)
/// and `.slipfork-store` holds the Btrfs store, which must never be copied into a checkout.
pub(crate) const MANAGED_ENTRIES: [&str; 2] = [FORKS_DIR, STORE_DIR];

/// Whether a project-root entry is one of Slipfork's own [`MANAGED_ENTRIES`].
pub(crate) fn is_managed_entry(name: &OsStr) -> bool {
    MANAGED_ENTRIES
        .iter()
        .any(|managed| name == OsStr::new(managed))
}

/// `<project>/.forks`.
#[must_use]
pub(crate) fn project_forks_dir(project: &Path) -> PathBuf {
    project.join(FORKS_DIR)
}

/// `<project>/.forks/<fork>`.
#[must_use]
pub(crate) fn project_fork_path(project: &Path, fork: &ForkName) -> PathBuf {
    project_forks_dir(project).join(fork.as_str())
}

/// Splits `path` into its parent directory and single-component file name.
pub(crate) fn split_dir(path: &Path) -> Result<(PathBuf, OsString)> {
    let name = path
        .file_name()
        .ok_or_else(|| crate::error::Error::UnsupportedPath {
            path: path.to_path_buf(),
        })?
        .to_owned();
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| crate::error::Error::UnsupportedPath {
            path: path.to_path_buf(),
        })?;
    Ok((parent.to_path_buf(), name))
}
