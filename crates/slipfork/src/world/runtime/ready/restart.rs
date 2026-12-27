//! Readiness of recycled pods. A restart awaits each recycled pod through the same probes `up`
//! uses, but a pod that stops meanwhile fails at once. The service readiness constructor is shared.

use std::path::{Path, PathBuf};
use std::thread;
use std::time::Instant;

use slipfork_world::BootFailure;

use super::{Probe, Ready, Watch, exit_failure, probe};

/// One recycled pod's readiness, built by the owner from its world-plan declaration. A restart
/// awaits it with no runtime lock held, and a pod that stops meanwhile fails the restart at once.
pub(crate) struct RecycledReady {
    ready: Ready,
    pods_dir: PathBuf,
}

impl RecycledReady {
    /// Wraps one pod's readiness with the world pods root its probes dial.
    pub(in crate::world::runtime) fn new(ready: Ready, pods_dir: &Path) -> Self {
        Self {
            ready,
            pods_dir: pods_dir.to_path_buf(),
        }
    }

    /// Waits until the recycled pod answers under the same rule `up` applies to its boot.
    pub(crate) fn await_ready(self) -> Result<(), BootFailure> {
        self.ready.settle(&self.pods_dir, Watch::Restart, None)
    }

    /// Waits for every recycled pod at once and returns each pod's outcome in listing order. Each
    /// outcome carries the instant its own wait ended, so a caller times every pod on its own.
    pub(crate) fn await_all(
        waits: Vec<(String, Self)>,
    ) -> Vec<(String, Instant, Result<(), BootFailure>)> {
        thread::scope(|scope| {
            let handles: Vec<_> = waits
                .into_iter()
                .map(|(id, wait)| {
                    let handle = scope.spawn(move || {
                        let outcome = wait.await_ready();
                        (Instant::now(), outcome)
                    });
                    (id, handle)
                })
                .collect();
            handles
                .into_iter()
                .map(|(id, handle)| {
                    let (ended, outcome) = handle.join().unwrap_or_else(|_| {
                        (
                            Instant::now(),
                            Err(BootFailure::new(
                                "a service readiness wait panicked".to_owned(),
                            )),
                        )
                    });
                    (id, ended, outcome)
                })
                .collect()
        })
    }
}

/// The readiness of a service pod: its declared port when it has one, otherwise the portless
/// crash window.
pub(in crate::world::runtime) fn service_ready(
    pods_dir: &Path,
    service: &str,
    port: Option<u16>,
    label: String,
) -> Ready {
    match port {
        Some(port) => Ready::Service {
            pods_dir: pods_dir.to_path_buf(),
            port,
            label,
            service: service.to_owned(),
        },
        None => Ready::Portless {
            pods_dir: pods_dir.to_path_buf(),
            service: service.to_owned(),
        },
    }
}

/// The failure a port or socket wait ends with once its pod is gone, `None` while the pod is still
/// coming up. A boot waits out a pod it has not seen yet; a restart fails at once.
pub(super) fn gone(pods_dir: &Path, service: &str, watch: Watch) -> Option<BootFailure> {
    match probe(pods_dir, service) {
        Probe::Live => None,
        Probe::Exited(health) => Some(exit_failure(service, health)),
        Probe::Missing => (watch == Watch::Restart).then(|| stopped_failure(service)),
    }
}

/// A restart whose pod stopped while it was awaited: one line, and the caller adds the `next:`.
pub(super) fn stopped_failure(service: &str) -> BootFailure {
    BootFailure::new(format!("`{service}` stopped while restarting"))
}
