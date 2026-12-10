//! Container pods over `<pods>/control.sock` and their writable rootfs clones.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use slipfork_forkfile::{EnvRefs, PrequelTool, UV_PROJECT_VENV};
use slipfork_world::{
    Bind, BootFailure, BootStep, Dirtiness, PodEnv, PodSpec, Stream, WorldEngine, control,
    write_bundle,
};

use super::WorldRuntime;
use super::dev::{DevMount, existing_mount_point, venv_targets};
use super::helpers::{dev_binds, env_bind, merge_env, upsert_env};
use super::nodes::node_env_ready;
use super::rootfs::venv_python_ready;
use crate::world::heads::ImageHead;
use crate::world::supervise::BootSink;

/// What a launched pod is for. Only a pod of the world's declared graph keeps an otherwise empty
/// world up; a one-off `exec` pod is reaped when its command ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PodPurpose {
    /// A service, resource, or setup pod of the world's declared graph.
    World,
    /// An `exec` pod launched on demand and discarded when its command ends.
    OneOff,
}

/// Whether launching a pod of `purpose` marks the world live. A boot that fails while the world is
/// not live tears it down, so a one-off must answer `false` or an empty world would survive.
pub(super) fn pod_marks_world_live(purpose: PodPurpose) -> bool {
    matches!(purpose, PodPurpose::World)
}

impl WorldRuntime {
    /// Launches a service, resource, or setup pod over `<pods>/control.sock` with zero supervisor
    /// lock held. That pod is part of the world's declared graph, so it marks the world live.
    pub(super) fn launch_pod(&self, spec: &PodSpec) -> Result<u32, BootFailure> {
        self.start_pod(spec, PodPurpose::World)
    }

    /// Writes `<pods>/<id>/config.json` and launches the detached pod over `<pods>/control.sock`,
    /// then marks the world live only when [`pod_marks_world_live`] says `purpose` does.
    pub(super) fn start_pod(
        &self,
        spec: &PodSpec,
        purpose: PodPurpose,
    ) -> Result<u32, BootFailure> {
        write_bundle(spec, &self.pod_host, &self.pods_dir.join(&spec.id))
            .map_err(|error| error.to_string())?;
        let pid = control::launch_pod(&self.pods_dir, spec, self.boot_timeout)
            .map_err(|error| self.boot_failure(&error))?;
        if pod_marks_world_live(purpose) {
            self.mark_live_world();
        }
        Ok(pid)
    }

    /// The one boot failure a typed world error becomes. A host that ran out of process slots is
    /// named by its slots and keeps the errno for `-v`; any other error keeps its own text.
    pub(super) fn boot_failure(&self, error: &slipfork_world::Error) -> BootFailure {
        boot_failure_of(&self.host, error)
    }

    /// Runs one setup/hook/`initdb` pod over `<pods>/control.sock` with zero supervisor lock held.
    pub(super) fn run_pod_once(
        &self,
        spec: &PodSpec,
        on_line: &mut dyn FnMut(Stream, &str),
    ) -> slipfork_world::Result<i32> {
        write_bundle(spec, &self.pod_host, &self.pods_dir.join(&spec.id))?;
        control::run_once(&self.pods_dir, spec, self.boot_timeout, on_line)
    }

    /// Returns a writable pod rootfs subvolume: reuses a pre-snapshotted `<store>/pods/<world>/<slot>`
    /// from `fork` in 0ms when `reusable` is true, otherwise clones `sealed`.
    pub(super) fn clone_rootfs(
        &self,
        sealed: &Path,
        slot: &str,
        reusable: bool,
    ) -> Result<PathBuf, String> {
        let dir = self.layout.world_pods(&self.world);
        fs::create_dir_all(&dir).map_err(|error| format!("create `{}`: {error}", dir.display()))?;
        let dest = if reusable {
            let candidate = dir.join(slot);
            if slipfork_world::is_subvolume_path(&candidate).unwrap_or(false) {
                return Ok(candidate);
            }
            candidate
        } else {
            let seq = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
            dir.join(format!("{slot}-{seq}"))
        };
        if slipfork_world::is_subvolume_path(&dest).unwrap_or(false) {
            self.engine
                .destroy(&dest, Dirtiness::Clean, true)
                .map_err(|error| error.to_string())?;
        } else if dest.is_dir() {
            fs::remove_dir(&dest)
                .map_err(|error| format!("remove `{}`: {error}", dest.display()))?;
        }
        self.engine
            .clone_subvolume(sealed, &dest)
            .map_err(|error| error.to_string())?;
        if let Ok(mut clones) = self.clones.lock() {
            clones.push(dest.clone());
        }
        Ok(dest)
    }

    pub(super) fn built_for(
        &self,
        image: Option<&String>,
        _log: &mut BootSink,
    ) -> Result<ImageHead, String> {
        let image = image.ok_or_else(|| "step has no enclosing image".to_owned())?;
        self.head_for(image)
    }

    /// The daemon-sealed head for `image`; a missing head fails closed with no fallback build.
    pub(super) fn head_for(&self, image: &str) -> Result<ImageHead, String> {
        self.heads.get(image).cloned().ok_or_else(|| {
            format!(
                "no sealed image head for `{image}`\nnext: run `slipfork up` to plan this world again"
            )
        })
    }

    /// Merges image-level and subject-level runtime `env`, plus the declared `PORT`. A world with a
    /// `uv` prequel pins the owner's `uv` env last, so no `Forkfile` `env` entry can point a pod's
    /// `uv` back at the host's `.venv` or at a downloaded interpreter.
    pub(super) fn pod_env_for(
        &self,
        subject: &str,
        image: Option<&str>,
        port: Option<u16>,
    ) -> Vec<PodEnv> {
        let mut env = merge_env(&self.resolved_env, subject, image, port);
        if self.uv_world {
            let pinned = slipfork_forkfile::UV_POD_ENV
                .iter()
                .map(|(key, value)| PodEnv::new(key, value))
                .collect();
            upsert_env(&mut env, pinned);
        }
        self.pin_node_env(&mut env, image);
        env
    }

    /// The host subvolume of `image`'s world-owned venv: `envs/<world>/<image>`, never the checkout.
    pub(super) fn env_dir(&self, image: &str) -> PathBuf {
        self.layout.world_env(&self.world, image)
    }

    /// The binds one pod of `image` gets: the dev checkout, plus the world-owned venv in a `uv`
    /// world. The venv subvolume is created here, so every pod that binds it finds it on disk.
    pub(super) fn pod_binds(
        &self,
        image: Option<&str>,
        dev: Option<&DevMount>,
    ) -> Result<Vec<Bind>, String> {
        let mut binds = dev_binds(&self.features, &self.project, dev);
        if let Some(image) = image.filter(|_| self.uv_world) {
            let env = self
                .engine
                .ensure_env(&self.world, image)
                .map_err(|error| error.to_string())?;
            binds.push(env_bind(&env, UV_PROJECT_VENV));
            for target in venv_targets(dev) {
                if existing_mount_point(dev, &self.project, &target)?.is_some() {
                    binds.push(env_bind(&env, &target));
                }
            }
        }
        binds.extend(self.node_binds(image, dev)?);
        Ok(binds)
    }

    /// The conditional setup stamps this boot may not skip. A recorded digest is trusted only when
    /// disk agrees: a `uv` env missing, empty, or broken inside its image re-syncs, and a node env
    /// with no finished install's marker re-installs.
    pub(in crate::world) fn env_stale_stamps(&self, steps: &[BootStep]) -> Vec<String> {
        if !self.uv_world {
            return Vec::new();
        }
        let uv_install = PrequelTool::lookup("uv").map(|tool| tool.install);
        steps
            .iter()
            .filter_map(|step| {
                let stamp = step.stamp.as_ref()?;
                let command = step.command.as_deref()?;
                let image = step.image.as_deref()?;
                let ready = if Some(command) == uv_install {
                    self.heads
                        .get(image)
                        .is_some_and(|head| venv_python_ready(&self.env_dir(image), &head.rootfs))
                } else {
                    let tool = slipfork_forkfile::node_tool_for_command(command)?;
                    let dir = step.setup_dir.as_deref()?;
                    let env = self
                        .layout
                        .world_env(&self.world, &slipfork_forkfile::node_env_name(image, dir));
                    node_env_ready(&env, tool.markers)
                };
                (!ready).then(|| stamp.key.clone())
            })
            .collect()
    }

    /// Lowers a command's `$env.KEY` sites onto pod env entries read from the host environment.
    ///
    /// Returns the rewritten command plus the entries to bind; a key that is not set refuses the
    /// step before any pod or rootfs is built.
    pub(super) fn bind_env_refs(
        &self,
        command: &str,
    ) -> Result<(String, Vec<PodEnv>), BootFailure> {
        let refs = EnvRefs::lower(command);
        let mut entries = Vec::with_capacity(refs.keys.len());
        for key in &refs.keys {
            let Some(value) = self.host_env.get(key) else {
                return Err(BootFailure::with_remedy(
                    format!("`$env.{key}` is not set in the host environment"),
                    format!(
                        "export {key} in the shell that runs `slipfork up`, or remove `$env.{key}`"
                    ),
                ));
            };
            entries.push(PodEnv::new(&EnvRefs::pod_name(key), value));
        }
        Ok((refs.text, entries))
    }
}

/// The one boot failure a typed world error becomes. A host that ran out of process slots is named
/// by its slots and keeps the errno for `-v`; any other error keeps its own text. Every boot path
/// (the world's pods and the supervisor's own `unshare`/init spawn) classifies through here.
pub(in crate::world) fn boot_failure_of(
    host: &crate::world::HostEnv,
    error: &slipfork_world::Error,
) -> BootFailure {
    let errno = error.io_source().and_then(std::io::Error::raw_os_error);
    match (errno, crate::host::ProcessSlots::read(host).line(errno)) {
        (Some(errno), Some(line)) => {
            let (message, remedy) = crate::ui::report::split_remedy(&line.message);
            let failure = match remedy {
                Some(remedy) => BootFailure::with_remedy(message, remedy),
                None => BootFailure::new(message),
            };
            failure.with_os_errno(errno)
        }
        _ => BootFailure::new(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::{PodPurpose, pod_marks_world_live};

    /// The liveness table `start_pod` consults: a declared-graph pod marks the world live, a one-off
    /// `exec` pod never does, so an empty world with only an `exec` pod still tears down on failure.
    #[test]
    fn only_a_declared_graph_pod_marks_the_world_live() {
        let table = [(PodPurpose::World, true), (PodPurpose::OneOff, false)];
        for (purpose, marks) in table {
            assert_eq!(
                pod_marks_world_live(purpose),
                marks,
                "{purpose:?} must {}mark the world live",
                if marks { "" } else { "not " }
            );
        }
    }
}
