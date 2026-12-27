//! Checkout copying: reproduce a plain (non-subvolume) project into a fork directory.
//!
//! `fork` on a checkout that is not itself a Btrfs subvolume cannot use `SNAP_CREATE_V2`, so it
//! clones the tree into `<project>/.forks/<fork>` instead. The user's original checkout is only
//! read; nothing is renamed, removed, or replaced.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

mod hooks;
mod lock;

pub use hooks::point_hooks;
pub use lock::{LockPlan, MAX_SINGLE_LOCKS, PlanNotice};

/// The folder under a world's pod root where world-init mounts the locked checkout view. Every pod
/// binds this view, never the host checkout. A pod's bundle is `<pods>/<id>` and no pod id starts
/// with a dot, so the two never meet.
pub const VIEW_DIR: &str = ".checkout";

use crate::error::{Error, Result};
use crate::layout::{self, HeldFolder, HeldKind};

/// Recursively copies `from` into `to`, preserving directory/file modes and real symlinks.
///
/// Directories are recreated with their mode, regular files through `io::copy` (Btrfs answers
/// that from `copy_file_range`, so payloads stay reflink/CoW-backed), and symlinks as links, never
/// followed. Both sides are reached beneath a held folder, so a folder or file replaced by a link
/// during the copy is refused. A FIFO, socket, or device node has no meaning in a checkout and fails
/// closed, as does a nested mount point.
///
/// The top-level `.forks` and `.slipfork-store` entries are skipped: `.forks` holds Slipfork's own
/// fork tree (copying it in would recurse into the destination) and `.slipfork-store` holds the
/// Btrfs store, which must never be copied into a checkout even at the mount root.
pub fn copy_checkout(from: &Path, to: &Path) -> Result<()> {
    let source = HeldFolder::open(from).map_err(|source| Error::io("inspect", from, source))?;
    let root = source
        .entry(Path::new(""))
        .map_err(|source| Error::io("inspect", from, source))?;
    let (Some(parent), Some(name)) = (to.parent(), to.file_name()) else {
        return Err(Error::UnsupportedPath {
            path: to.to_path_buf(),
        });
    };
    fs::create_dir_all(parent).map_err(|source| Error::io("create", parent, source))?;
    let target = HeldFolder::open(parent)
        .and_then(|parent| parent.ensure(Path::new(name)))
        .map_err(|source| Error::io("create", to, source))?;
    target
        .set_permissions(root.metadata.permissions())
        .map_err(|source| Error::io("chmod", to, source))?;
    let copy = CheckoutCopy {
        source,
        target,
        device: root.metadata.dev(),
    };
    copy.folder(Path::new(""))
}

/// One checkout copy: both roots held open, and the device the source must stay on.
struct CheckoutCopy {
    source: HeldFolder,
    target: HeldFolder,
    device: u64,
}

impl CheckoutCopy {
    /// Reproduces the entries of the folder `rel`, which already exists in the target.
    fn folder(&self, rel: &Path) -> Result<()> {
        let from = self.source.path().join(rel);
        let entries = self
            .source
            .entries(rel)
            .map_err(|source| Error::io("read", &from, source))?;
        for (name, _) in entries {
            if rel.as_os_str().is_empty() && layout::is_managed_entry(&name) {
                continue;
            }
            self.entry(&rel.join(name))?;
        }
        Ok(())
    }

    fn entry(&self, rel: &Path) -> Result<()> {
        let from = self.source.path().join(rel);
        let to = self.target.path().join(rel);
        let entry = self
            .source
            .entry(rel)
            .map_err(|source| Error::io("inspect", &from, source))?;
        let permissions = entry.metadata.permissions();
        match entry.kind {
            HeldKind::Folder => {
                if entry.metadata.dev() != self.device {
                    return Err(Error::NestedMount { path: from });
                }
                let folder = self
                    .target
                    .ensure(rel)
                    .map_err(|source| Error::io("create", &to, source))?;
                folder
                    .set_permissions(permissions)
                    .map_err(|source| Error::io("chmod", &to, source))?;
                self.folder(rel)
            }
            HeldKind::Link(target) => self
                .target
                .create_link(rel, &target)
                .map_err(|source| Error::io("symlink", &to, source)),
            HeldKind::File(mut input) => {
                let mut output = self
                    .target
                    .create_file(rel)
                    .map_err(|source| Error::io("create", &to, source))?;
                io::copy(&mut input, &mut output)
                    .map_err(|source| Error::io("copy", &from, source))?;
                output
                    .set_permissions(permissions)
                    .map_err(|source| Error::io("chmod", &to, source))
            }
            HeldKind::Other => Err(Error::UnsupportedEntry { path: from }),
        }
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use std::ffi::CString;
    use std::fs;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::Path;

    use tempfile::{Builder, TempDir};

    use super::copy_checkout;
    use crate::error::Error;

    /// Real disk scratch space; `/tmp` is RAM-backed and must never hold a copied checkout.
    fn scratch(prefix: &str) -> TempDir {
        Builder::new()
            .prefix(prefix)
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory")
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path)
            .expect("stat a copied entry")
            .permissions()
            .mode()
            & 0o777
    }

    #[test]
    fn copies_tree_modes_symlinks_and_skips_forks() {
        let root = scratch("slipfork-copy-checkout");
        let from = root.path().join("checkout");
        let to = root.path().join("forks/feat");
        fs::create_dir_all(from.join("src/nested")).expect("seed nested tree");
        fs::write(from.join("src/nested/main.rs"), "pub fn nested() {}\n")
            .expect("seed nested file");
        fs::set_permissions(from.join("src/nested"), fs::Permissions::from_mode(0o750))
            .expect("pin the directory mode");
        fs::write(from.join("run.sh"), "#!/bin/sh\necho demo\n").expect("seed script");
        fs::set_permissions(from.join("run.sh"), fs::Permissions::from_mode(0o755))
            .expect("pin the executable mode");
        symlink("src/nested/main.rs", from.join("link")).expect("seed a relative symlink");
        fs::create_dir_all(from.join(".forks/child")).expect("seed a stale fork tree");
        fs::write(from.join(".forks/child/leak"), "leak\n").expect("seed a stale fork payload");
        fs::create_dir_all(from.join(".slipfork-store/worlds/demo"))
            .expect("seed the Btrfs store tree");
        fs::write(from.join(".slipfork-store/worlds/demo/PG_VERSION"), "18\n")
            .expect("seed a store payload");

        copy_checkout(&from, &to).expect("copy the checkout");

        assert_eq!(
            fs::read_to_string(to.join("src/nested/main.rs")).expect("read the nested file"),
            "pub fn nested() {}\n"
        );
        assert_eq!(
            mode(&to.join("src/nested")),
            0o750,
            "directory mode preserved"
        );
        assert_eq!(mode(&to.join("run.sh")), 0o755, "executable mode preserved");
        assert!(
            fs::symlink_metadata(to.join("link"))
                .expect("probe the copied symlink")
                .file_type()
                .is_symlink(),
            "a symlink stays a link, never a followed copy"
        );
        assert_eq!(
            fs::read_link(to.join("link")).expect("read the copied symlink"),
            Path::new("src/nested/main.rs")
        );
        assert!(
            !to.join(".forks").exists(),
            "`.forks` must never be copied into the fork tree"
        );
        assert!(
            !to.join(".slipfork-store").exists(),
            "`.slipfork-store` must never be copied into the fork tree"
        );
    }

    #[test]
    fn refuses_a_fifo() {
        let root = scratch("slipfork-copy-fifo");
        let from = root.path().join("checkout");
        let to = root.path().join("forks/feat");
        fs::create_dir_all(&from).expect("seed the checkout");
        let fifo = from.join("pipe");
        let path = CString::new(fifo.as_os_str().as_bytes()).expect("encode the FIFO path");
        // SAFETY: `path` is a NUL-terminated live path and `mkfifo(3)` only reads it.
        let created = unsafe { libc::mkfifo(path.as_ptr(), 0o644) };
        assert_eq!(created, 0, "mkfifo must succeed to exercise the refusal");

        let error = copy_checkout(&from, &to).expect_err("a FIFO must fail closed");
        assert!(
            matches!(error, Error::UnsupportedEntry { .. }),
            "expected UnsupportedEntry, got {error:?}"
        );
    }
}
