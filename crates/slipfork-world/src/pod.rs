//! OCI pod values and the minimal non-root `config.json` that `crun` accepts.
//!
//! Pods carry no `network` stanza, so they run in the world's network namespace and share its
//! `127.0.0.1`; no pod can see the host loopback. Bundles live on the mode-`0700` tmpfs runtime
//! directory; `config.json` carries runtime `env` and is mode `0600`, never argv.

mod folder;
mod oci;

pub use folder::{checkout_folder, relative_path_string};

use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, NameKind, Result};
use crate::identity::Identity;
use crate::layout::validate_name;
use crate::pod_env::{
    PodIdentityMapping, group_contents, materialise_home, needs_home, passwd_contents,
};
use crate::secure_file::{ensure_private_dir, touch_private, write_private};

/// OCI ids and hostnames share one lowercase bounded alphabet.
const MAX_ID: usize = 63;

/// Where a bind mount's source lives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BindSource {
    /// A host path (the project subvolume or a world data subvolume).
    Host(PathBuf),
    /// The checkout as world-init's locked view: every pod binds the view locked at this boot,
    /// never the host path. Read-only when the lock plan locks the whole checkout.
    Checkout,
    /// A file written into this pod's tmpfs bundle, named in [`PodSpec::files`].
    Bundle(String),
    /// A context folder: opened beneath `project` at each launch and bound from that descriptor
    /// (`pins/<index>` in the bundle), so the pod gets the folder that was checked.
    Context {
        /// The checkout root the folder is contained in.
        project: PathBuf,
        /// The folder, relative to `project`; `""` for the root.
        rel: PathBuf,
    },
}

/// Whether a pod rootfs under `<pods>/<world>` is snapshotted with its world on `fork`.
///
/// Resource clones (`res-*`) and running services (`svc-*`) carry warm runtime caches; boot and
/// setup pods are ephemeral and must never travel into a fork.
#[must_use]
pub fn is_reusable_pod(id: &str) -> bool {
    id.starts_with("res-") || id.starts_with("svc-")
}

/// One bind mount into the pod rootfs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bind {
    /// Where the source lives.
    pub source: BindSource,
    /// Absolute in-container destination.
    pub destination: String,
    /// `true` mounts `ro`; `false` mounts `rw`.
    pub read_only: bool,
}

/// One runtime environment entry; `Debug` always redacts the value.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodEnv {
    /// Variable name.
    pub key: String,
    /// Variable value (may be a secret; never logged).
    pub value: String,
}

impl PodEnv {
    /// Builds one `key=value` pair.
    #[must_use]
    pub fn new(key: &str, value: &str) -> Self {
        Self {
            key: key.to_owned(),
            value: value.to_owned(),
        }
    }
}

impl fmt::Debug for PodEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PodEnv")
            .field("key", &self.key)
            .field("value", &"[REDACTED]")
            .finish()
    }
}

/// One tmpfs file written into the pod bundle before launch; `Debug` redacts contents.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodFile {
    /// Single-component file name inside the bundle.
    pub name: String,
    /// Exact contents (backend configs, bucket policies).
    pub contents: String,
}

impl fmt::Debug for PodFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PodFile")
            .field("name", &self.name)
            .field("contents", &"[REDACTED]")
            .finish()
    }
}

/// Everything needed to render one pod, as plain values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodSpec {
    /// OCI container id and per-pod UTS hostname.
    pub id: String,
    /// Writable CoW clone of the enclosing image subvolume.
    pub rootfs: PathBuf,
    /// Absolute working directory inside the pod.
    pub workdir: String,
    /// Entrypoint argv (never carries secrets).
    pub argv: Vec<String>,
    /// Environment inherited verbatim from the image config (`PATH`, `PG_MAJOR`, …).
    #[serde(default)]
    pub inherited_env: Vec<String>,
    /// Runtime environment, materialised only in tmpfs `config.json`.
    #[serde(default)]
    pub env: Vec<PodEnv>,
    /// Project/data subvolume and config binds.
    #[serde(default)]
    pub binds: Vec<Bind>,
    /// Files written into the bundle for [`BindSource::Bundle`].
    #[serde(default)]
    pub files: Vec<PodFile>,
    /// Container identity to run as; `None` keeps the historical invoking-host identity.
    #[serde(default)]
    pub identity: Option<Identity>,
}

impl PodSpec {
    /// Validates ids, absolute paths, env keys, bind destinations, and bundle file references.
    pub fn validate(&self) -> Result<()> {
        validate_name(NameKind::Pod, &self.id)?;
        if self.id.len() > MAX_ID {
            return Err(Error::InvalidPod {
                id: self.id.clone(),
                reason: format!("id longer than {MAX_ID} bytes"),
            });
        }
        if self.argv.is_empty() {
            return Err(Error::InvalidPod {
                id: self.id.clone(),
                reason: "argv is empty".to_owned(),
            });
        }
        if !self.rootfs.is_absolute() {
            return Err(Error::InvalidPod {
                id: self.id.clone(),
                reason: format!("rootfs `{}` is not absolute", self.rootfs.display()),
            });
        }
        absolute(&self.id, "workdir", &self.workdir)?;
        for pair in &self.inherited_env {
            let key = pair.split_once('=').map(|(key, _)| key).unwrap_or(pair);
            if key.is_empty() || key.contains('\u{0}') || pair.contains('\u{0}') {
                return Err(Error::InvalidPod {
                    id: self.id.clone(),
                    reason: format!("invalid inherited env `{pair}`"),
                });
            }
        }
        for env in &self.env {
            if env.key.is_empty()
                || env.key.contains('=')
                || env.key.contains('\u{0}')
                || env.value.contains('\u{0}')
            {
                return Err(Error::InvalidPod {
                    id: self.id.clone(),
                    reason: format!("invalid env key `{}`", env.key),
                });
            }
        }
        for file in &self.files {
            if !is_single_component(&file.name) {
                return Err(Error::InvalidPod {
                    id: self.id.clone(),
                    reason: format!("bundle file `{}` is not one component", file.name),
                });
            }
        }
        for bind in &self.binds {
            absolute(&self.id, "bind destination", &bind.destination)?;
            if let BindSource::Context { project, rel } = &bind.source
                && (!project.is_absolute()
                    || rel.is_absolute()
                    || rel
                        .components()
                        .any(|part| matches!(part, std::path::Component::ParentDir)))
            {
                return Err(Error::InvalidPod {
                    id: self.id.clone(),
                    reason: format!(
                        "context bind `{}` is not a folder inside its project",
                        bind.destination
                    ),
                });
            }
            if let BindSource::Bundle(name) = &bind.source {
                if !self.files.iter().any(|file| &file.name == name) {
                    return Err(Error::InvalidPod {
                        id: self.id.clone(),
                        reason: format!("bind references undeclared bundle file `{name}`"),
                    });
                }
            }
        }
        Ok(())
    }
}

/// Host values a pod config needs; injected by the supervisor, never read from the environment.
#[derive(Debug, Clone)]
pub struct PodHost {
    /// `crun` executable path.
    pub crun: PathBuf,
    /// Optional resolver file bound read-only into each pod as `/etc/resolv.conf`.
    ///
    /// Must hold a non-loopback `nameserver`: the world's network namespace, which every pod
    /// shares, has no systemd-resolved stub on `127.0.0.53`, so a loopback-only file breaks all
    /// egress DNS.
    pub resolv_conf: Option<PathBuf>,
    /// Invoking uid, identity-mapped inside the world user namespace.
    pub uid: u32,
    /// Invoking gid, identity-mapped inside the world user namespace.
    pub gid: u32,
    /// The checkout view a [`BindSource::Checkout`] bind names: `<pods>/.checkout`, where world-init
    /// mounts the locked checkout. `None` for a world with no checkout.
    pub checkout: Option<PathBuf>,
    /// The lock plan of the view: a bind whose source it locks is asked for `ro`.
    pub locks: crate::LockPlan,
}

/// A written tmpfs bundle: `<dir>/config.json` mode `0600` plus declared files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodBundle {
    /// The bundle directory (inside the world tmpfs pod root).
    pub dir: PathBuf,
    /// `<dir>/config.json`.
    pub config: PathBuf,
}

/// Writes the bundle for `spec` into `dir` and returns the config path.
pub fn write_bundle(spec: &PodSpec, host: &PodHost, dir: &Path) -> Result<PodBundle> {
    spec.validate()?;
    if host.checkout.is_none()
        && spec
            .binds
            .iter()
            .any(|bind| matches!(bind.source, BindSource::Checkout))
    {
        return Err(Error::InvalidPod {
            id: spec.id.clone(),
            reason: "the checkout is not mounted for this world".to_owned(),
        });
    }
    ensure_private_dir(dir)?;
    for file in &spec.files {
        write_private(&dir.join(&file.name), file.contents.as_bytes())?;
    }
    let pod = PodIdentityMapping::resolve(spec, host);
    let passwd = pod.synthetic.then(|| dir.join("passwd"));
    if let Some(passwd) = &passwd {
        write_private(
            passwd,
            passwd_contents(&pod.account, pod.identity.uid, pod.identity.gid).as_bytes(),
        )?;
        let group = dir.join("group");
        write_private(
            &group,
            group_contents(&pod.account, pod.identity.gid).as_bytes(),
        )?;
    }
    let hosts = dir.join("hosts");
    write_private(&hosts, hosts_contents(&spec.id).as_bytes())?;
    if spec.rootfs.join("etc").is_dir() && !spec.rootfs.join("etc/hosts").exists() {
        let _ = touch_private(&spec.rootfs.join("etc/hosts"));
    }
    // The host path only materialises the mountpoint; `process.cwd` must stay the *container*
    // path (`/project`), or the pod starts in an empty directory inside the rootfs clone.
    let workdir = rooted(&spec.rootfs, &spec.workdir);
    if !workdir.is_dir() {
        fs::create_dir_all(&workdir).map_err(|source| Error::io("create", &workdir, source))?;
    }
    // The identity's home must be writable inside its own rootfs; without it `HOME` points at an
    // image path the mapped user cannot create (`uv`, `git`, and `pnpm` then fail).
    if needs_home(spec, &pod, host.uid) {
        materialise_home(&rooted(&spec.rootfs, &pod.account.home))?;
    }
    for bind in &spec.binds {
        let destination = rooted(&spec.rootfs, &bind.destination);
        match &bind.source {
            BindSource::Host(_) | BindSource::Checkout | BindSource::Context { .. } => {
                if !destination.is_dir() {
                    fs::create_dir_all(&destination)
                        .map_err(|source| Error::io("create", &destination, source))?;
                }
            }
            BindSource::Bundle(_) => {
                if let Some(parent) = destination.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|source| Error::io("create", parent, source))?;
                }
                touch_private(&destination)?;
            }
        }
    }
    let config = dir.join("config.json");
    let rendered = serde_json::to_vec_pretty(&oci::config(
        spec,
        host,
        &pod,
        dir,
        passwd.as_deref(),
        &hosts,
        Path::new(&spec.workdir),
    ))
    .map_err(|source| Error::Json {
        path: config.clone(),
        source,
    })?;
    write_private(&config, &rendered)?;
    Ok(PodBundle {
        dir: dir.to_path_buf(),
        config,
    })
}

/// `/etc/hosts` maps `<hostname>.localhost`, `localhost`, and the pod's UTS `hostname` locally
/// so `socket.getfqdn("0.0.0.0")` resolves in microseconds without hitting `127.0.0.53` DNS.
fn hosts_contents(hostname: &str) -> String {
    format!(
        "127.0.0.1 {hostname}.localhost localhost {hostname}\n::1 {hostname}.localhost localhost ip6-localhost ip6-loopback {hostname}\n"
    )
}

fn rooted(rootfs: &Path, destination: &str) -> PathBuf {
    rootfs.join(destination.trim_start_matches('/'))
}

fn absolute(id: &str, label: &str, value: &str) -> Result<()> {
    let path = Path::new(value);
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(Error::InvalidPod {
            id: id.to_owned(),
            reason: format!("{label} `{value}` must be absolute without `..`"),
        });
    }
    Ok(())
}

fn is_single_component(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}
