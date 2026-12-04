//! Real backing-resource pods (`postgres:18`, `valkey/valkey:9`) plus the native S3 registry.

mod cache;
mod pg;
mod s3;

use std::path::Path;

pub use cache::ValkeyLauncher;
pub use pg::{
    DatabaseBootstrap, DatabaseFault, DatabaseName, PgSeed, PostgresClone, PostgresLauncher,
    PostgresTemplate, SeedSpec, TemplateState,
};
pub use s3::{S3Bucket, S3Credentials, S3Server};

/// A backing service backed by `worlds/<world>/<data_dir>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    /// `postgres:18` on `:5432`.
    Postgres,
    /// `valkey/valkey:9` on `:6379`.
    Valkey,
    /// Native in-process S3 server on `:8333` (no container, no image).
    S3,
}

impl ResourceKind {
    /// Directory name under the world data subvolume.
    #[must_use]
    pub const fn data_dir(self) -> &'static str {
        match self {
            Self::Postgres => "pg",
            Self::Valkey => "valkey",
            Self::S3 => "s3",
        }
    }

    /// The kind owning `directory` (`pg`, `valkey`, `s3`), so clone-name parsing has one source.
    #[must_use]
    pub fn from_data_dir(directory: &str) -> Option<Self> {
        [Self::Postgres, Self::Valkey, Self::S3]
            .into_iter()
            .find(|kind| kind.data_dir() == directory)
    }

    /// Loopback port inside the world namespace.
    #[must_use]
    pub const fn port(self) -> u16 {
        match self {
            Self::Postgres => 5432,
            Self::Valkey => 6379,
            Self::S3 => 8333,
        }
    }

    /// The pinned default major a resource runs when its `Forkfile` block declares no version.
    #[must_use]
    pub const fn default_version(self) -> Option<&'static str> {
        match self {
            Self::Postgres => Some("18"),
            Self::Valkey => Some("9"),
            Self::S3 => None,
        }
    }

    /// The upstream OCI image a container-backed resource needs; `None` for the native S3 server.
    #[must_use]
    pub const fn image(self) -> Option<&'static str> {
        match self {
            Self::Postgres => Some("postgres:18"),
            Self::Valkey => Some("valkey/valkey:9"),
            Self::S3 => None,
        }
    }

    /// The image a container-backed resource pulls: `<repository>:<declared>`, or the pinned default.
    ///
    /// A declared `version <n>` becomes the tag verbatim, so the pod and `status` read one value.
    #[must_use]
    pub fn image_for(self, declared: Option<&str>) -> Option<String> {
        let repository = match self {
            Self::Postgres => "postgres",
            Self::Valkey => "valkey/valkey",
            Self::S3 => return None,
        };
        let version = declared.or(self.default_version())?;
        Some(format!("{repository}:{version}"))
    }
}

/// Facts a pulled image config contributes to a resource pod (env + entrypoint/cmd).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageFacts {
    /// Image `config.Env` entries, inherited verbatim.
    pub env: Vec<String>,
    /// Image `config.Entrypoint`.
    pub entrypoint: Vec<String>,
    /// Image `config.Cmd`.
    pub cmd: Vec<String>,
}

/// The first rootfs-relative binary among `candidates`, as an in-container absolute path.
///
/// The launchers exec one binary each, so they never depend on the image's `PATH` and a missing
/// `initdb`/`valkey-server` fails closed before a pod bundle is drawn.
pub(crate) fn binary_in(rootfs: &Path, candidates: &[&'static str]) -> Option<String> {
    candidates
        .iter()
        .find(|relative| rootfs.join(relative).is_file())
        .map(|relative| format!("/{relative}"))
}

#[cfg(test)]
mod tests {
    use super::{ResourceKind, ValkeyLauncher};

    #[test]
    fn declared_valkey_version_selects_the_image() {
        assert_eq!(
            ResourceKind::Valkey.image_for(Some("8")).as_deref(),
            Some("valkey/valkey:8")
        );
    }

    #[test]
    fn undeclared_version_runs_the_pinned_default() {
        for kind in [ResourceKind::Postgres, ResourceKind::Valkey] {
            assert_eq!(kind.image_for(None).as_deref(), kind.image());
        }
        assert_eq!(
            ResourceKind::Valkey.image_for(None).as_deref(),
            Some("valkey/valkey:9")
        );
        assert_eq!(ResourceKind::S3.image_for(Some("1")), None);
    }

    #[test]
    fn valkey_launcher_probes_the_owner_port() {
        assert_eq!(ValkeyLauncher::PORT, ResourceKind::Valkey.port());
    }
}
