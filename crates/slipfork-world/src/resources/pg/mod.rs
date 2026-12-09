//! Golden `initdb` templates, one per Postgres image, and the `< 1ms` per-world `PGDATA` clone.

use std::fs;
use std::path::Path;

use crate::resources::ResourceKind;

mod databases;
mod launcher;
mod template;
mod wire;

pub use databases::{DatabaseBootstrap, DatabaseFault, DatabaseName};
pub use launcher::{PostgresClone, PostgresLauncher};
pub use template::{PgSeed, PostgresTemplate, SeedSpec, TemplateState};
pub use wire::PostgresSession;

/// Store subdirectory holding sealed golden templates.
pub const TEMPLATES_DIR: &str = "templates";
/// Version file written **inside** staging before the atomic promote.
pub const TEMPLATE_STAMP: &str = "SLIPFORK_TEMPLATE_VERSION";
/// The in-container `PGDATA` mount for every postgres pod.
pub const PGDATA: &str = "/var/lib/postgresql/data";
/// Unix-socket directory inside the cloned `PGDATA`; readiness never opens a TCP port.
pub const SOCKET_DIR: &str = ".sock";
/// Role the trust-auth pod and the pre-fork wire session log in as.
pub(super) const PG_USER: &str = "postgres";
/// Database the pre-fork wire session opens (and the stock `psql` client defaults to).
pub(super) const PG_DATABASE: &str = "postgres";
/// Dev-server flags (`specs/03-under-the-hood.md` §3): no fsync, minimal WAL, POSIX shm.
const DEV_FLAGS: [&str; 18] = [
    "-c",
    "fsync=off",
    "-c",
    "synchronous_commit=off",
    "-c",
    "full_page_writes=off",
    "-c",
    "wal_level=minimal",
    "-c",
    "max_wal_senders=0",
    "-c",
    "autovacuum=off",
    "-c",
    "shared_buffers=32MB",
    "-c",
    "dynamic_shared_memory_type=posix",
    "-c",
    "unix_socket_directories=/var/lib/postgresql/data/.sock",
];
/// Rootfs-relative `bin` directories for an image without the PGDG `usr/lib/postgresql/<major>` layout.
const FLAT_BIN_DIRS: [&str; 3] = ["usr/local/pgsql/bin", "usr/local/bin", "usr/bin"];
/// The `initdb` contract suffix a sealed template records after the image it was built from.
const INITDB_CONTRACT: &str = "initdb/v1";

/// The image a Postgres resource with no declared `version` runs: its pinned default.
fn default_image() -> String {
    ResourceKind::Postgres
        .image_for(None)
        .expect("the Postgres resource always pins a default image")
}

/// The version stamp for a golden template built from `image`: `<image>/initdb/v1`.
fn template_version_for(image: &str) -> String {
    format!("{image}/{INITDB_CONTRACT}")
}

/// The sealed directory name for `image`: every byte outside `[A-Za-z0-9._]` becomes `-`, so
/// `postgres:18` is `postgres-18` and `postgres:17` is `postgres-17`.
fn template_dir_name_for(image: &str) -> String {
    image
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// The in-container absolute path of the Postgres binary `name` inside `rootfs`, if it ships one.
///
/// The PGDG layout keeps each major under `usr/lib/postgresql/<major>/bin`, so the image's own
/// major is listed from disk (newest first) instead of being hard-coded; a source-built or distro
/// image falls back to the flat `bin` directories.
pub(super) fn postgres_binary_in(rootfs: &Path, name: &str) -> Option<String> {
    let mut majors: Vec<u32> = fs::read_dir(rootfs.join("usr/lib/postgresql"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect();
    majors.sort_unstable_by_key(|major| std::cmp::Reverse(*major));
    majors
        .into_iter()
        .map(|major| format!("usr/lib/postgresql/{major}/bin/{name}"))
        .chain(FLAT_BIN_DIRS.iter().map(|dir| format!("{dir}/{name}")))
        .find(|relative| rootfs.join(relative).is_file())
        .map(|relative| format!("/{relative}"))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{default_image, postgres_binary_in, template_dir_name_for, template_version_for};

    #[test]
    fn the_default_image_pins_its_directory_and_stamp() {
        assert_eq!(template_dir_name_for(&default_image()), "postgres-18");
        assert_eq!(
            template_version_for(&default_image()),
            "postgres:18/initdb/v1"
        );
    }

    #[test]
    fn stamp_follows_the_image_reference() {
        assert_eq!(template_version_for("postgres:19"), "postgres:19/initdb/v1");
        assert_ne!(
            template_version_for("postgres:19"),
            template_version_for(&default_image())
        );
    }

    #[test]
    fn a_declared_major_gets_its_own_directory_and_stamp() {
        assert_eq!(template_dir_name_for("postgres:17"), "postgres-17");
        assert_eq!(template_version_for("postgres:17"), "postgres:17/initdb/v1");
        assert_ne!(
            template_dir_name_for("postgres:17"),
            template_dir_name_for(&default_image())
        );
        assert_ne!(
            template_version_for("postgres:17"),
            template_version_for(&default_image())
        );
    }

    #[test]
    fn binaries_come_from_the_images_own_major() {
        let rootfs = tempfile::tempdir().expect("disk temp dir");
        let bin = rootfs.path().join("usr/lib/postgresql/17/bin");
        fs::create_dir_all(&bin).expect("plant the 17 bin directory");
        fs::write(bin.join("initdb"), "").expect("plant initdb");
        assert_eq!(
            postgres_binary_in(rootfs.path(), "initdb").as_deref(),
            Some("/usr/lib/postgresql/17/bin/initdb")
        );
        assert_eq!(postgres_binary_in(rootfs.path(), "postgres"), None);
    }
}
