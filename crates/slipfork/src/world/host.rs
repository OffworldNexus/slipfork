//! Ambient host state, resolved exactly once in the composition root and injected everywhere.
//!
//! Library crates never see this type: it exists so `main.rs` names `PATH`, the running
//! executable, the Btrfs mount store, the tmpfs runtime directory, and the invoking credentials
//! exactly once. A world scoped to its recorded store is the same value with `store_override` set.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use slipfork_image::RegistryCredentials;
use slipfork_world::DropFault;

use super::init;

/// The ambient values one world needs, named once and never re-read below the entry point.
#[derive(Debug, Clone)]
pub struct HostEnv {
    /// The running `slipfork` binary, used to re-exec `__supervise`.
    pub exe: PathBuf,
    /// `PATH` entries, in order.
    pub path: Vec<PathBuf>,
    /// `$XDG_RUNTIME_DIR` (a tmpfs mount), or `/run/user/<uid>`.
    pub runtime_dir: PathBuf,
    /// `$XDG_STATE_HOME/slipfork`, or `~/.local/state/slipfork`.
    pub state_dir: PathBuf,
    /// The host mount table, read once by the composition root from `/proc/self/mountinfo`.
    pub mount_table: Vec<crate::mounts::MountEntry>,
    /// Host architecture name (`std::env::consts::ARCH`).
    pub arch: &'static str,
    /// Invoking uid.
    pub uid: u32,
    /// Invoking gid.
    pub gid: u32,
    /// Resolver file bound read-only as `/etc/resolv.conf` in every pod and image step.
    ///
    /// Selected once by [`crate::compose::pod_resolv_conf`]: pods share the world's network
    /// namespace, where the systemd-resolved stub (`nameserver 127.0.0.53`) listens on a
    /// loopback socket that only exists in the host namespace, so it must never reach a pod.
    pub resolv_conf: PathBuf,
    /// `$HOME`, used to shorten paths in the status tree.
    pub home: Option<PathBuf>,
    /// Prefix for system paths (`SLIPFORK_INSTALL_ROOT`, `/` by default).
    pub install_root: PathBuf,
    /// `$DISPLAY` or `$WAYLAND_DISPLAY` is set, so a browser can be launched.
    pub display: bool,
    /// `$SSH_CONNECTION` or `$SSH_TTY` is set, so the session is remote.
    pub ssh: bool,
    /// ANSI styling is allowed for this invocation (`UiMode::color`).
    pub color: bool,
    /// The first `xdg-open`/`open` on the injected `PATH`, if any.
    pub opener: Option<PathBuf>,
    /// The process environment snapshot, read once by the composition root.
    pub env: BTreeMap<String, String>,
    /// `$XDG_CONFIG_HOME`, else `~/.config`: the root of `slipfork/registries.json`.
    pub config_dir: PathBuf,
    /// Per-host registry credentials, loaded once by the composition root.
    pub registry_credentials: RegistryCredentials,
    /// The `worlds.store_root` an adopted checkout keeps, overriding the mount-derived store.
    ///
    /// Set only for a world whose checkout moved across mounts: its images, leases, logs, and
    /// world data stay in the recorded store instead of silently re-homing to the new mount.
    pub(crate) store_override: Option<PathBuf>,
    /// The lab's armed crash point inside a deletion (`SLIPFORK_LAB_DROP_FAULT`); `None` in every
    /// real run, and no help text names it.
    pub(crate) drop_fault: Option<DropFault>,
}

impl HostEnv {
    /// `<mount>/.slipfork-store` (or `<data_home>/slipfork/store`) for `project`.
    ///
    /// The mount table, the data home, and the selected mount's writability are all injected by
    /// this composition root; [`slipfork_world::LogStore::root_for`] owns the rule.
    #[must_use]
    pub(crate) fn store_root_for(&self, project: &Path) -> PathBuf {
        if let Some(store) = &self.store_override {
            return store.clone();
        }
        let mount = crate::mounts::mount_for(&self.mount_table, project);
        let mounts: Vec<PathBuf> = self
            .mount_table
            .iter()
            .map(|entry| entry.point.clone())
            .collect();
        slipfork_world::LogStore::root_for(
            &mounts,
            project,
            &self.data_home(),
            Self::can_write(mount),
        )
    }

    /// The same host, scoped to one world's recorded store instead of its mount-derived store.
    #[must_use]
    pub(crate) fn with_store_root(&self, store_root: PathBuf) -> Self {
        let mut host = self.clone();
        host.store_override = Some(store_root);
        host
    }

    /// Whether this invocation is root only because `sudo` ran it: euid 0 with a non-root
    /// `SUDO_UID` in the snapshotted environment. A genuine root login carries no `SUDO_UID`.
    #[must_use]
    pub fn root_via_sudo(&self) -> bool {
        self.uid == 0
            && self
                .env
                .get("SUDO_UID")
                .and_then(|uid| uid.parse::<u32>().ok())
                .is_some_and(|uid| uid != 0)
    }

    /// `$XDG_DATA_HOME`, else `$HOME/.local/share`, read from the once-snapshotted environment.
    fn data_home(&self) -> PathBuf {
        self.env
            .get("XDG_DATA_HOME")
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| self.home.as_ref().map(|home| home.join(".local/share")))
            .unwrap_or_else(|| PathBuf::from(format!("/var/tmp/slipfork-data-{}", self.uid)))
    }

    /// `<data_home>/slipfork/store`: the store a project uses when no mount provides one.
    pub(crate) fn fallback_store(&self) -> PathBuf {
        self.data_home().join("slipfork").join("store")
    }

    pub(crate) fn tool(&self, name: &str) -> Result<PathBuf, String> {
        for directory in &self.path {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
        Err(format!(
            "`{name}` is not on PATH\nnext: install {name} (crun, util-linux) and retry"
        ))
    }

    pub(super) fn init_binary(&self) -> Result<PathBuf, String> {
        init::resolve(
            &self.exe,
            &self.path,
            self.env.get("SLIPFORK_WORLD_INIT").map(String::as_str),
        )
    }
}
