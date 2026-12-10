//! One-off pods: a fresh clone of an image head, started idle beside the services so an `exec` can
//! run inside it. It gets the same merged env, dev mount, workdir and `/opt/slipfork/venv` a
//! service of that image gets, through the same helpers the boot uses. It never touches a service's
//! record or pod, and [`WorldRuntime::discard_one_off`] reaps it when its `exec` ends.

use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;

use slipfork_world::control::{self, PROTOCOL_VERSION, Request, RequestError};
use slipfork_world::{Dirtiness, PodSpec, WorldEngine};

use super::WorldRuntime;
use super::pods::PodPurpose;

/// The one-off pod's main process: an idle keepalive that the `exec` argv attaches to.
const KEEPALIVE: &str = "while :; do sleep 3600; done";

impl WorldRuntime {
    /// Starts one idle one-off pod: `image`'s fresh rootfs with `subject`'s merged env and port.
    pub(in crate::world) fn launch_one_off(
        &self,
        subject: &str,
        image: &str,
    ) -> Result<String, slipfork_world::BootFailure> {
        let built = self.head_for(image)?;
        let identity = self
            .identities
            .identity(Some(image), &built.rootfs)
            .map_err(|error| error.cause().to_owned())?;
        let dev = self.dev_mounts.dev_for(image, &built)?;
        let binds = self.pod_binds(Some(image), dev.as_ref())?;
        let seq = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let id = format!("oneoff-{seq}");
        let rootfs = self.clone_rootfs(&built.rootfs, &id, false)?;
        let port = self
            .services
            .iter()
            .find(|service| service.id == subject)
            .and_then(|service| service.port);
        let spec = PodSpec {
            id: id.clone(),
            rootfs: rootfs.clone(),
            workdir: dev
                .as_ref()
                .map_or_else(|| built.workdir.clone(), |mount| mount.workdir.clone()),
            argv: vec!["/bin/sh".to_owned(), "-c".to_owned(), KEEPALIVE.to_owned()],
            inherited_env: built.inherited_env,
            env: self.pod_env_for(subject, Some(image), port),
            binds,
            files: Vec::new(),
            identity: Some(identity),
        };
        if let Err(error) = self.start_pod(&spec, PodPurpose::OneOff) {
            // A refused launch leaves neither a rootfs clone nor a bundle folder behind.
            self.reap_rootfs(&rootfs);
            let _ = fs::remove_dir_all(self.pods_dir.join(&id));
            return Err(error);
        }
        self.one_offs
            .lock()
            .map_err(|_| "one-off registry lock poisoned".to_owned())?
            .insert(id.clone(), rootfs);
        Ok(id)
    }

    /// Stops one one-off pod and reaps its rootfs clone. An id this world never launched is
    /// refused rather than guessed at, so no service pod or record can be touched through it. When
    /// the stop fails the pod may still run, so its rootfs stays registered and the error surfaces.
    pub(in crate::world) fn discard_one_off(&self, pod: &str) -> Result<(), String> {
        let rootfs = self
            .one_offs
            .lock()
            .map_err(|_| "one-off registry lock poisoned".to_owned())?
            .remove(pod)
            .ok_or_else(|| format!("`{pod}` is not a one-off pod of this world"))?;
        // Stopping through `control.sock` kills the pod's process group and deletes it, exactly as
        // `restart` stops a service.
        let stop = Request::Stop {
            v: PROTOCOL_VERSION,
            id: format!("oneoff-stop-{pod}"),
            pod: pod.to_owned(),
        };
        if let Err(error) = stop_outcome(control::request(&self.pods_dir, &stop), pod) {
            self.one_offs
                .lock()
                .map_err(|_| "one-off registry lock poisoned".to_owned())?
                .insert(pod.to_owned(), rootfs);
            return Err(error);
        }
        self.reap_rootfs(&rootfs);
        Ok(())
    }

    /// Destroys one one-off rootfs clone and forgets it in the world's clone list.
    fn reap_rootfs(&self, rootfs: &Path) {
        let _ = self.engine.destroy(rootfs, Dirtiness::Clean, true);
        if let Ok(mut clones) = self.clones.lock() {
            clones.retain(|clone| clone != rootfs);
        }
    }
}

/// Words one `Request::Stop` outcome the way the daemon prints it on the exec stream. An empty
/// reply counts as stopped; every other fault keeps the text the stop path always printed.
fn stop_outcome<T>(reply: Result<T, RequestError>, pod: &str) -> Result<(), String> {
    match reply {
        Ok(_) | Err(RequestError::Empty) => Ok(()),
        Err(RequestError::Send(cause)) => Err(format!("send stop for `{pod}`: {cause}")),
        Err(RequestError::Read(cause)) => Err(format!("read stop answer for `{pod}`: {cause}")),
        Err(RequestError::Stopped | RequestError::UnexpectedFrame) => Err(format!(
            "the world init answered the stop of `{pod}` with an unexpected frame"
        )),
        Err(other) => Err(other.to_string()),
    }
}
