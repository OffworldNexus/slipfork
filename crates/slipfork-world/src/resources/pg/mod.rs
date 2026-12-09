//! Golden `initdb` template for the default Postgres image and the `< 1ms` per-world `PGDATA` clone.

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
/// The one store-global cluster every world clones.
pub const TEMPLATE_NAME: &str = "postgres-18";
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
/// Rootfs-relative `initdb` locations of the PGDG, source-built, and distro images.
const INITDB_CANDIDATES: [&str; 4] = [
    "usr/lib/postgresql/18/bin/initdb",
    "usr/local/pgsql/bin/initdb",
    "usr/local/bin/initdb",
    "usr/bin/initdb",
];
/// Rootfs-relative `postgres` locations, in the same order.
const POSTGRES_CANDIDATES: [&str; 4] = [
    "usr/lib/postgresql/18/bin/postgres",
    "usr/local/pgsql/bin/postgres",
    "usr/local/bin/postgres",
    "usr/bin/postgres",
];
/// The `initdb` contract suffix a sealed template records after the image it was built from.
const INITDB_CONTRACT: &str = "initdb/v1";

/// The image the golden template is built from: the Postgres resource's pinned default.
///
/// The golden template is the default-image template. A declared `version` does not change it
/// today; the stamp is derived from this default image only.
fn default_image() -> String {
    ResourceKind::Postgres
        .image_for(None)
        .expect("the Postgres resource always pins a default image")
}

/// The version stamp for a golden template built from `image`: `<image>/initdb/v1`.
///
/// The only caller passes the default image, so the stamp is derived from the default image only
/// and a declared resource version does not change it today.
fn template_version_for(image: &str) -> String {
    format!("{image}/{INITDB_CONTRACT}")
}

#[cfg(test)]
mod tests {
    use super::{default_image, template_version_for};

    #[test]
    fn stamp_pins_the_default_image_contract() {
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
}
