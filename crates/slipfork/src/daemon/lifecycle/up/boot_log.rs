//! The host boot log: where one `up` writes its `__supervise` stderr, and what the checkout keeps.
//!
//! The log lives in the store's per-world capture dir, never the checkout: a write through the
//! `/project` bind makes a dev server's reloader restart on every boot line.

use std::fs;
use std::path::{Path, PathBuf};

use slipfork_world::{HeldFolder, PROJECT_STATE_DIR, StoreLayout, WorldName};

use super::append::{self, AppendLog};
use crate::daemon::Failure;

/// The host boot log's file stem: `host.boot.log` beside every service's `<id>.log`.
///
/// A Forkfile identifier is `[A-Za-z_][A-Za-z0-9_-]*` (`lexer/mod.rs`), so no service id contains
/// the `.` that separates this stem from `.log`; a service `boot` writes `boot.log` instead.
pub(crate) const HOST_BOOT_STEM: &str = "host.boot";

/// A world's boot-log directory: the store's per-world capture dir, never the checkout.
pub(super) fn boot_log_dir(store_root: &Path, world: &WorldName) -> PathBuf {
    StoreLayout::at(store_root).world_logs(world)
}

/// Opens this boot's host log under the store and clears the checkout's stale `supervisor.log`.
///
/// A read-only historical host log rotates instead of bricking `up`; the returned log's path is
/// what failure tails read and what the user is told about, exactly once.
pub(super) fn open(
    project: &Path,
    store_root: &Path,
    world: &WorldName,
) -> Result<AppendLog, Failure> {
    let log_dir = boot_log_dir(store_root, world);
    fs::create_dir_all(&log_dir).map_err(|error| append::dir_refusal(&log_dir, &error))?;
    // A checkout `supervisor.log` left by an older `up` is stale and Slipfork-owned; NotFound is normal.
    let _ = HeldFolder::open(project)
        .and_then(|project| project.folder(Path::new(PROJECT_STATE_DIR)))
        .and_then(|state| state.remove("supervisor.log"));
    // A side file a failed earlier boot left must never reach this boot's exit.
    let _ = fs::remove_file(StoreLayout::at(store_root).host_boot_errno(world));
    // A journal from an earlier boot must never let this boot adopt a lockfile it did not write.
    crate::daemon::lease::setup_writes::reset(project);
    AppendLog::open_or_rotate(&log_dir, HOST_BOOT_STEM)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use slipfork_world::WorldName;
    use tempfile::TempDir;

    use super::{HOST_BOOT_STEM, boot_log_dir, open};

    /// `up` opens its host boot log under the store and removes a stale checkout `supervisor.log`
    /// that an older `up` left behind; the checkout never gains a boot log of its own.
    #[test]
    fn boot_log_never_lands_in_the_checkout() {
        let root = TempDir::new_in("/var/tmp").expect("disk-backed root");
        let checkout = root.path().join("checkout");
        let store = root.path().join("store");
        fs::create_dir_all(checkout.join(".slipfork")).expect("checkout stamps dir");
        fs::write(checkout.join(".slipfork/supervisor.log"), "stale boot\n")
            .expect("seed a stale supervisor.log");
        let world = WorldName::parse("demo").expect("valid world");

        let log = open(&checkout, &store, &world).expect("open the host boot log");
        let (_, log_path, _) = log.into_parts();

        assert_eq!(
            log_path,
            boot_log_dir(&store, &world).join(format!("{HOST_BOOT_STEM}.log"))
        );
        assert!(log_path.starts_with(&store), "{}", log_path.display());
        assert!(
            !checkout.join(".slipfork/supervisor.log").exists(),
            "the stale checkout supervisor.log is removed"
        );
        assert!(!checkout.join(".slipfork/host.boot.log").exists());
    }

    /// A service id `boot` writes `<world_logs>/boot.log`; the host log must never share that path.
    #[test]
    fn service_boot_never_maps_to_the_host_boot_log() {
        let store = std::path::Path::new("/nonexistent/store");
        let world = WorldName::parse("demo").expect("valid world");
        let host = boot_log_dir(store, &world).join(format!("{HOST_BOOT_STEM}.log"));
        let service = slipfork_world::StoreLayout::at(store).pod_log(&world, "boot");
        assert_eq!(service, boot_log_dir(store, &world).join("boot.log"));
        assert_ne!(host, service);
    }

    /// The host stem is not a Forkfile identifier, while a plain `boot` service id still is.
    #[test]
    fn host_boot_stem_fails_the_service_id_grammar() {
        let service = |id: &str| {
            slipfork_forkfile::parse(&format!(
                "# forkfile: 0.1\non mail {{\n  image mailpit from axllent/mailpit:latest {{\n    service {id} {{\n      port 8025\n    }}\n  }}\n}}\n"
            ))
        };
        assert!(
            service("boot").is_ok(),
            "control: a plain `boot` id must parse: {:?}",
            service("boot").err()
        );
        assert!(
            service(HOST_BOOT_STEM).is_err(),
            "`{HOST_BOOT_STEM}` must not parse as an id"
        );
    }
}
