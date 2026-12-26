//! The `initdb` seed contract: the argv and template version a sealed `seed` node is keyed by.
//!
//! The daemon runs the `initdb` into the seed's slot through `slipfork-image` (`specs/03` §6.2),
//! so this module owns only what that run is keyed by and what it must leave behind.

use std::path::Path;

use crate::error::{Error, Result};

use super::launcher::clear_stale_state;
use super::{PGDATA, postgres_binary_in, template_version_for};

/// The `initdb` argv a sealed `seed` node hashes, rootfs-absolute.
fn initdb_argv(initdb: String) -> Vec<String> {
    vec![
        initdb,
        "-D".to_owned(),
        PGDATA.to_owned(),
        "-U".to_owned(),
        "postgres".to_owned(),
        "--auth=trust".to_owned(),
        "--encoding=UTF8".to_owned(),
        "--no-sync".to_owned(),
    ]
}

/// The immutable value a `seed` node is built from: `initdb` argv + template version (§6.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedSpec {
    argv: Vec<String>,
    template_version: String,
}

impl SeedSpec {
    /// The exact `initdb` argv the seed subvolume is built with.
    #[must_use]
    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    /// The template contract, bumped when the `initdb` invocation changes.
    #[must_use]
    pub fn template_version(&self) -> &str {
        &self.template_version
    }
}

/// The `postgres` seed node's value: argv discovery plus the template version, no pods, no disk.
#[derive(Debug, Clone, Copy, Default)]
pub struct PgSeed;

impl PgSeed {
    /// The template contract an `initdb` seed built from `image` reproduces: `<image>/initdb/v1`.
    #[must_use]
    pub fn template_version(image: &str) -> String {
        template_version_for(image)
    }

    /// Discovers `initdb` inside `rootfs` and freezes the argv a `seed` node hashes for `image`.
    pub fn spec(rootfs: &Path, image: &str) -> Result<SeedSpec> {
        let initdb = postgres_binary_in(rootfs, "initdb").ok_or_else(|| Error::MissingTool {
            tool: "initdb",
            path: rootfs.join("usr/lib/postgresql"),
        })?;
        Ok(SeedSpec {
            argv: initdb_argv(initdb),
            template_version: Self::template_version(image),
        })
    }

    /// Strips the runtime files an `initdb` run may leave in its slot before the seed is sealed.
    ///
    /// The cluster itself is never touched: only inherited runtime state goes.
    pub fn finish(data: &Path) -> Result<()> {
        clear_stale_state(data)
    }
}
