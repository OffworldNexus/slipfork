//! World-owned `uv` venvs: `envs/<world>/<image>` subvolumes, created once, forked with their world,
//! and dropped with it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::btrfs;
use crate::error::{Error, Result};
use crate::layout::WorldName;
use crate::port::WorldEngine;

use super::BtrfsEngine;
use super::teardown;

impl BtrfsEngine {
    /// Every `envs/<world>/<image>` entry of `owner`, subvolume or not, keyed by its image name.
    pub(super) fn env_entries(owner: &Path) -> Result<Vec<(String, PathBuf)>> {
        if !owner.is_dir() {
            return Ok(Vec::new());
        }
        let entries = fs::read_dir(owner).map_err(|source| Error::io("read", owner, source))?;
        let mut envs = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|source| Error::io("read", owner, source))?;
            if let Some(image) = entry.file_name().to_str() {
                envs.push((image.to_owned(), entry.path()));
            }
        }
        Ok(envs)
    }

    /// Destroys every venv in one `envs/<owner>` directory, then the emptied directory itself.
    pub(super) fn drop_env_dir(owner: &Path) -> Result<()> {
        for (_, path) in Self::env_entries(owner)? {
            teardown::destroy_if_present(&path)?;
        }
        match fs::remove_dir(owner) {
            Ok(()) => Ok(()),
            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(Error::io("remove", owner, source)),
        }
    }

    /// Resolves the world-owned venv `envs/<world>/<image>`, creating its subvolume exactly once.
    ///
    /// Services of one image start in the same instant and each resolves the venv, so the loser of
    /// a create race adopts the winner's subvolume. A plain leftover (a crash mid-create) is never a
    /// venv and is replaced; a probe error on the path fails closed with the original cause.
    pub(super) fn ensure_world_env(&self, world: &WorldName, image: &str) -> Result<PathBuf> {
        // An image name is one path component; anything else could escape `envs/<world>`.
        if image.is_empty() || image == "." || image == ".." || image.contains('/') {
            return Err(Error::UnsupportedPath {
                path: self.layout.world_env(world, image),
            });
        }
        self.ensure_store()?;
        let path = self.layout.world_env(world, image);
        if entry_present(&path)? && !btrfs::is_subvolume_path(&path)? {
            teardown::destroy_if_present(&path)?;
        }
        if !entry_present(&path)? {
            let dir = self.layout.world_envs(world);
            fs::create_dir_all(&dir).map_err(|source| Error::io("create", &dir, source))?;
            match Self::create_subvolume(&path) {
                Ok(()) => {}
                Err(create) => match btrfs::is_subvolume_path(&path) {
                    Ok(true) => {}
                    Ok(false) => return Err(create),
                    // Both causes reach the caller: the create failure stays primary, and the probe
                    // failure is kept as its context instead of being dropped.
                    Err(probe) => {
                        return Err(Error::io(
                            "create",
                            &path,
                            io::Error::other(format!("{create}; probing it also failed: {probe}")),
                        ));
                    }
                },
            }
        }
        Ok(path)
    }
}

/// Whether anything sits at `path`, without following a link: a dangling symlink is still an entry.
fn entry_present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(Error::io("inspect", path, source)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_name_is_one_path_component() {
        let dir = tempfile::TempDir::new_in("/var/tmp").expect("disk-backed root");
        let engine = BtrfsEngine::new(crate::layout::StoreLayout::new(dir.path()));
        let world = WorldName::parse("w").expect("world name");
        for bad in ["", ".", "..", "a/b"] {
            assert!(
                matches!(
                    engine.ensure_world_env(&world, bad),
                    Err(Error::UnsupportedPath { .. })
                ),
                "`{bad}` must be refused before any disk write"
            );
        }
    }
}
