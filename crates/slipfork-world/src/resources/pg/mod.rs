//! The Postgres `initdb` seed contract and the per-world `PGDATA` clone (`< 1ms`).

use std::fs;
use std::path::Path;

mod databases;
mod launcher;
mod template;
mod wire;

pub use databases::{DatabaseBootstrap, DatabaseFault, DatabaseName};
pub use launcher::{PostgresClone, PostgresLauncher};
pub use template::{PgSeed, SeedSpec};
pub use wire::PostgresSession;

/// The in-container `PGDATA` mount for every postgres pod and every `initdb` seed run.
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
/// The `initdb` contract suffix a seed records after the image it was built from.
const INITDB_CONTRACT: &str = "initdb/v1";

/// The version a seed built from `image` reproduces: `<image>/initdb/v1`.
fn template_version_for(image: &str) -> String {
    format!("{image}/{INITDB_CONTRACT}")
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

    use super::{postgres_binary_in, template_version_for};

    #[test]
    fn the_seed_version_follows_the_image_reference() {
        assert_eq!(template_version_for("postgres:18"), "postgres:18/initdb/v1");
        assert_eq!(template_version_for("postgres:19"), "postgres:19/initdb/v1");
        assert_ne!(
            template_version_for("postgres:17"),
            template_version_for("postgres:18")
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
