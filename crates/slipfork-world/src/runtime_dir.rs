//! The tmpfs-only pod runtime directory (`$XDG_RUNTIME_DIR/slipfork/pods/<world>`) and the short
//! socket files that sit beside it in `$XDG_RUNTIME_DIR/slipfork/`.

use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::control::world_digest;
use crate::error::{Error, Result};
use crate::layout::WorldName;
use crate::secure_file::ensure_private_dir;

/// `TMPFS_MAGIC` from `<linux/magic.h>`.
const TMPFS_SUPER_MAGIC: u64 = 0x0102_1994;

/// One world's mode-`0700` tmpfs directory tree for OCI bundles and runtime secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePods {
    root: PathBuf,
}

impl RuntimePods {
    /// Creates `<runtime_dir>/slipfork/pods/<world>` mode `0700` and fails closed unless the
    /// directory really sits on tmpfs — secrets must never reach persistent disk.
    ///
    /// # Errors
    ///
    /// Fails when the directory cannot be created or does not sit on tmpfs.
    pub fn prepare(runtime_dir: &Path, world: &WorldName) -> Result<Self> {
        let root = Self::world_root(runtime_dir, world);
        ensure_private_dir(&root)?;
        verify_tmpfs(&root)?;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))
            .map_err(|source| Error::io("chmod", &root, source))?;
        Ok(Self { root })
    }

    /// `<runtime_dir>/slipfork/pods`: the tmpfs root holding one `<world>` directory per world.
    #[must_use]
    pub fn worlds_root(runtime_dir: &Path) -> PathBuf {
        slipfork_dir(runtime_dir).join("pods")
    }

    /// `<runtime_dir>/slipfork/pods/<world>`: the one place that composes the world's tmpfs root.
    #[must_use]
    pub fn world_root(runtime_dir: &Path, world: &WorldName) -> PathBuf {
        Self::worlds_root(runtime_dir).join(world.as_str())
    }

    /// Removes one world's ephemeral pod root (bundles, `crun` container state, logs) after an
    /// aborted boot, so the same fork name retries against a clean tmpfs instead of inherited
    /// `crun` state (`container 'x' already exists`) or half-written bundles.
    ///
    /// The world's short socket files are removed too, so a purged world leaves nothing behind.
    ///
    /// # Errors
    ///
    /// Returns the first I/O failure; a missing directory or socket is not a failure.
    pub fn purge(runtime_dir: &Path, world: &WorldName) -> io::Result<()> {
        remove_socket_files(&Self::world_root(runtime_dir, world))?;
        match fs::remove_dir_all(Self::world_root(runtime_dir, world)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Removes this world's socket files (`<digest>*.sock`) from `<runtime_dir>/slipfork/`.
    ///
    /// Sockets sit beside `pods/`, so a bare `remove_dir_all` of the pod root leaves them behind;
    /// the supervisor calls this on teardown so a stopped world's socket does not linger. A missing
    /// file is not an error.
    ///
    /// # Errors
    ///
    /// Returns the first I/O failure other than "not found".
    pub fn remove_sockets(&self) -> io::Result<()> {
        remove_socket_files(&self.root)
    }

    /// The world's pod root.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.root
    }

    /// `<root>/<pod-id>`; the caller creates it mode `0700`.
    #[must_use]
    pub fn pod_dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }
}

/// `<runtime_dir>/slipfork`: the parent of `pods/` and of every world's short socket files.
fn slipfork_dir(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("slipfork")
}

/// Removes every `<digest>*.sock` beside `pods_root`'s `pods/` directory, where the digest is the
/// one [`crate::control`] derives from the world name. A root with no grandparent owns no sockets.
fn remove_socket_files(pods_root: &Path) -> io::Result<()> {
    let (Some(world), Some(slipfork)) = (
        pods_root.file_name().and_then(|name| name.to_str()),
        pods_root.parent().and_then(Path::parent),
    ) else {
        return Ok(());
    };
    let digest = world_digest(world);
    let entries = match fs::read_dir(slipfork) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !(name.starts_with(&digest) && name.ends_with(".sock")) {
            continue;
        }
        match fs::remove_file(entry.path()) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn verify_tmpfs(path: &Path) -> Result<()> {
    let dir = File::open(path).map_err(|source| Error::io("open", path, source))?;
    // SAFETY: `dir` keeps a live descriptor and `statfs` is plain-old-data.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: the descriptor is live and the kernel writes exactly one `statfs`.
    let ret = unsafe { libc::fstatfs(dir.as_raw_fd(), &mut stat) };
    if ret == -1 {
        return Err(Error::io(
            "probe the filesystem of",
            path,
            io::Error::last_os_error(),
        ));
    }
    if stat.f_type as u64 == TMPFS_SUPER_MAGIC {
        Ok(())
    } else {
        Err(Error::RuntimeNotTmpfs {
            path: path.to_path_buf(),
        })
    }
}
