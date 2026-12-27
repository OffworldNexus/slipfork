//! A folder held open by its descriptor, and every read and write made beneath it.
//!
//! Each path is resolved from the held descriptor in one `openat2(RESOLVE_BENEATH |
//! RESOLVE_NO_SYMLINKS)` call, so a link at any component is refused rather than followed, and what
//! is used is the descriptor that was opened, whatever its path names later.

use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File, FileType, Metadata, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// `openat2` resolve flag: no `/proc`-style magic link may be crossed.
const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
/// `openat2` resolve flag: no component may be a symbolic link.
const RESOLVE_NO_SYMLINKS: u64 = 0x04;
/// `openat2` resolve flag: every path component stays beneath the directory descriptor.
const RESOLVE_BENEATH: u64 = 0x08;
/// The rule for every path but an `ADD` source: beneath the folder, and through no link.
const STRICT: u64 = RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS;
/// `openat2` resolve flag: the folder is `/` for the lookup, so `..` and absolute links stop at it.
const RESOLVE_IN_ROOT: u64 = 0x10;
/// The rule for a path inside an image: every link is followed as the image would follow it, and
/// no lookup leaves the folder.
const IN_ROOT: u64 = RESOLVE_IN_ROOT | RESOLVE_NO_MAGICLINKS;

/// How often an open is retried when a rename elsewhere made the kernel give up on a `..` (`EAGAIN`).
const RESOLVE_ATTEMPTS: usize = 128;

/// The kernel's `struct open_how`, read by `openat2(2)`.
#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

/// Whether `error` says that a path beneath a held folder is a link, or leaves that folder.
#[must_use]
pub fn leaves_folder(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(libc::ELOOP | libc::EXDEV))
}

/// One entry beneath a [`HeldFolder`], as opened: never the target of a link.
#[derive(Debug)]
pub struct HeldEntry {
    /// The entry's own metadata; for a link, the link's.
    pub metadata: Metadata,
    /// What the entry is.
    pub kind: HeldKind,
}

/// What a [`HeldEntry`] is, with the handle or value a copy needs.
#[derive(Debug)]
pub enum HeldKind {
    /// A folder.
    Folder,
    /// A symbolic link and the target it names, unresolved.
    Link(PathBuf),
    /// A regular file, open for reading.
    File(File),
    /// A FIFO, socket, or device node.
    Other,
}

impl HeldEntry {
    /// The bytes a content key hashes: a file's content, a link's target, nothing for a folder.
    pub fn bytes(self) -> io::Result<Vec<u8>> {
        match self.kind {
            HeldKind::Folder => Ok(Vec::new()),
            HeldKind::Link(target) => Ok(target.into_os_string().into_vec()),
            HeldKind::File(mut file) => {
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)?;
                Ok(bytes)
            }
            HeldKind::Other => Err(not_a_file()),
        }
    }
}

/// A folder held open. Its path is kept for messages only; nothing is ever opened through it.
#[derive(Debug, Clone)]
pub struct HeldFolder {
    dir: Arc<File>,
    path: PathBuf,
}

impl HeldFolder {
    /// Holds the folder `path` names, with an ordinary open: a project reached through a link keeps
    /// working. Only what lies beneath it is resolved strictly.
    pub fn open(path: &Path) -> io::Result<Self> {
        let dir = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(path)?;
        Ok(Self {
            dir: Arc::new(dir),
            path: path.to_path_buf(),
        })
    }

    /// The path this folder was opened as, for messages and display.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Holds the folder `rel` beneath this one; anything but a real folder is refused.
    pub fn folder(&self, rel: &Path) -> io::Result<Self> {
        let dir = self.resolve(rel, libc::O_RDONLY | libc::O_DIRECTORY, 0, STRICT)?;
        let path = if rel.as_os_str().is_empty() || rel == Path::new(".") {
            self.path.clone()
        } else {
            self.path.join(rel)
        };
        Ok(Self {
            dir: Arc::new(dir),
            path,
        })
    }

    /// Opens the regular file `rel` for reading.
    pub fn file(&self, rel: &Path) -> io::Result<File> {
        let file = self.resolve(rel, libc::O_RDONLY | libc::O_NONBLOCK, 0, STRICT)?;
        if file.metadata()?.is_file() {
            Ok(file)
        } else {
            Err(not_a_file())
        }
    }

    /// Opens the regular file `rel` leads to, following only links that stay beneath this folder.
    /// `None` when it leads to no regular file; `EXDEV` when it leads outside.
    pub fn linked_file(&self, rel: &Path) -> io::Result<Option<File>> {
        let flags = libc::O_RDONLY | libc::O_NONBLOCK;
        match self.resolve(rel, flags, 0, RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS) {
            Ok(file) => Ok(file.metadata()?.is_file().then_some(file)),
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP | libc::ENXIO)
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Reads the regular file `rel`.
    pub fn read(&self, rel: &Path) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.file(rel)?.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// Reads the regular file `rel` as UTF-8 text.
    pub fn read_text(&self, rel: &Path) -> io::Result<String> {
        let mut text = String::new();
        self.file(rel)?.read_to_string(&mut text)?;
        Ok(text)
    }

    /// Opens the entry `rel` itself. A link at its own name is returned as a link; a link on the way
    /// to it is refused.
    pub fn entry(&self, rel: &Path) -> io::Result<HeldEntry> {
        let probe = self.handle(rel)?;
        let metadata = probe.metadata()?;
        let kind = if metadata.is_dir() {
            HeldKind::Folder
        } else if metadata.is_symlink() {
            HeldKind::Link(link_target(&probe)?)
        } else if metadata.is_file() {
            let file = self.file(rel)?;
            return Ok(HeldEntry {
                metadata: file.metadata()?,
                kind: HeldKind::File(file),
            });
        } else {
            HeldKind::Other
        };
        Ok(HeldEntry { metadata, kind })
    }

    /// Names the entry `rel` itself, whatever it is, without opening it for reading: a link at its
    /// own name is the link, and a link on the way to it is refused. A mount is made from this.
    pub fn handle(&self, rel: &Path) -> io::Result<File> {
        self.resolve(rel, libc::O_PATH | libc::O_NOFOLLOW, 0, STRICT)
    }

    /// The names and types directly inside the folder `rel`, in directory order.
    pub fn entries(&self, rel: &Path) -> io::Result<Vec<(OsString, FileType)>> {
        let folder = self.folder(rel)?;
        // The descriptor's own `/proc` name lists the held folder, whatever its path names now.
        let listing = fs::read_dir(format!("/proc/self/fd/{}", folder.as_raw_fd()))?;
        listing
            .map(|entry| {
                let entry = entry?;
                Ok((entry.file_name(), entry.file_type()?))
            })
            .collect()
    }

    /// Refuses `rel` when it is a link, passes through one, or leaves this folder, without reading
    /// it. A missing `rel` is `NotFound`.
    pub(super) fn probe(&self, rel: &Path) -> io::Result<()> {
        self.resolve(rel, libc::O_PATH, 0, STRICT).map(drop)
    }

    /// Holds the folder `rel`, creating its last component when it is missing. Every parent must
    /// already be a real folder.
    pub fn ensure(&self, rel: &Path) -> io::Result<Self> {
        if rel.components().next().is_none() {
            return Ok(self.clone());
        }
        let (parent, name) = self.beside(rel)?;
        // SAFETY: `parent` is an open directory and `name` is one NUL-terminated component, which
        // `mkdirat` creates or refuses but never follows.
        #[allow(unsafe_code)]
        let made = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o755) };
        match checked(made) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
            _ => self.folder(rel),
        }
    }

    /// Sets this folder's own mode.
    pub fn set_permissions(&self, permissions: Permissions) -> io::Result<()> {
        self.dir.set_permissions(permissions)
    }

    /// Creates the file `rel`, which must not exist, open for writing.
    pub fn create_file(&self, rel: &Path) -> io::Result<File> {
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW;
        self.resolve(rel, flags, 0o666, STRICT)
    }

    /// Creates the symbolic link `rel` naming `target`; `target` is stored, never resolved.
    pub fn create_link(&self, rel: &Path, target: &Path) -> io::Result<()> {
        let (parent, name) = self.beside(rel)?;
        let target = c_string(target.as_os_str())?;
        // SAFETY: `parent` is an open directory, and both strings are NUL-terminated and live
        // across the call; `symlinkat` never follows an existing `name`.
        #[allow(unsafe_code)]
        let made = unsafe { libc::symlinkat(target.as_ptr(), parent.as_raw_fd(), name.as_ptr()) };
        checked(made)
    }

    /// Writes `bytes` as the file `name` directly inside this folder, atomically: a fresh
    /// `<name>.tmp` renamed over it. A link at either name is replaced, never written through.
    pub fn replace(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let staged = format!("{name}.tmp");
        match self.remove(&staged) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let (from, to) = (component(&staged)?, component(name)?);
        self.create_file(Path::new(&staged))?.write_all(bytes)?;
        // SAFETY: both names are single NUL-terminated components of the one open directory, and
        // `renameat` replaces a link at `to` instead of following it.
        #[allow(unsafe_code)]
        let renamed = unsafe {
            libc::renameat(
                self.as_raw_fd(),
                from.as_ptr(),
                self.as_raw_fd(),
                to.as_ptr(),
            )
        };
        checked(renamed)
    }

    /// Removes the file or link `name` directly inside this folder.
    pub fn remove(&self, name: &str) -> io::Result<()> {
        let name = component(name)?;
        // SAFETY: `name` is one NUL-terminated component of an open directory; `unlinkat` removes a
        // link itself, never its target.
        #[allow(unsafe_code)]
        let removed = unsafe { libc::unlinkat(self.as_raw_fd(), name.as_ptr(), 0) };
        checked(removed)
    }

    /// The held parent of `rel` and its last component, for the `*at` calls that take one name.
    fn beside(&self, rel: &Path) -> io::Result<(Self, CString)> {
        let name = rel.file_name().ok_or_else(invalid)?;
        let parent = self.folder(rel.parent().unwrap_or(Path::new("")))?;
        Ok((parent, c_string(name)?))
    }

    /// Opens `rel` beneath this folder under the `resolve` rule. A `..` that leaves the folder, and
    /// an absolute path, fail with `EXDEV`; a link that `resolve` forbids fails with `ELOOP`.
    ///
    /// `openat2` has no libc wrapper, so this is one of the crate's raw syscalls.
    #[allow(unsafe_code)]
    fn resolve(&self, rel: &Path, flags: i32, mode: u64, resolve: u64) -> io::Result<File> {
        let rel = if rel.as_os_str().is_empty() {
            Path::new(".")
        } else {
            rel
        };
        let path = c_string(rel.as_os_str())?;
        let how = OpenHow {
            flags: (flags | libc::O_CLOEXEC) as u64,
            mode,
            resolve,
        };
        let mut attempt = 1;
        loop {
            // SAFETY: `path` is NUL-terminated and lives across the call, `how` is a valid
            // `open_how` of the size passed, and `self` keeps the descriptor open for the call.
            let fd = unsafe {
                libc::syscall(
                    libc::SYS_openat2,
                    self.as_raw_fd(),
                    path.as_ptr(),
                    std::ptr::from_ref(&how),
                    std::mem::size_of::<OpenHow>(),
                )
            };
            if fd >= 0 {
                let fd = RawFd::try_from(fd).map_err(|_| invalid())?;
                // SAFETY: a non-negative descriptor returned by `openat2` is owned by no one else.
                return Ok(unsafe { File::from_raw_fd(fd) });
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EAGAIN) || attempt == RESOLVE_ATTEMPTS {
                return Err(error);
            }
            attempt += 1;
        }
    }
}

impl HeldFolder {
    /// The real host path of the folder `rel` names, resolved as this folder would see it as `/`:
    /// links are followed inside it, and `..` stops at it. With `create`, every missing component is
    /// made as a folder. The result never names a link.
    pub fn in_root_dir(&self, rel: &Path, create: bool) -> io::Result<PathBuf> {
        let mut built = PathBuf::new();
        for component in rel.components() {
            if let Component::Normal(name) = component {
                built.push(name);
                if create {
                    self.make_missing(&built)?;
                }
            }
        }
        canonical(&self.open_in_root(&built)?)
    }

    /// The real host path of `rel`'s parent folder, with `rel`'s last component joined on unfollowed:
    /// a link at that name is the entry itself. Missing parents are made when `create`.
    pub fn in_root_entry(&self, rel: &Path, create: bool) -> io::Result<PathBuf> {
        let name = rel.file_name().ok_or_else(invalid)?;
        let parent = self.in_root_dir(rel.parent().unwrap_or(Path::new("")), create)?;
        Ok(parent.join(name))
    }

    /// Whether `rel`, followed inside this folder, names a folder.
    #[must_use]
    pub fn in_root_is_dir(&self, rel: &Path) -> bool {
        self.open_in_root(rel)
            .and_then(|file| file.metadata())
            .is_ok_and(|metadata| metadata.is_dir())
    }

    fn open_in_root(&self, rel: &Path) -> io::Result<File> {
        self.resolve(rel, libc::O_PATH, 0, IN_ROOT)
    }

    /// Makes `built` a folder when nothing is there yet. Its parent is resolved inside the folder
    /// first, and `mkdirat` never follows the new name.
    fn make_missing(&self, built: &Path) -> io::Result<()> {
        match self.open_in_root(built) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let parent = self.open_in_root(built.parent().unwrap_or(Path::new("")))?;
                let name = c_string(built.file_name().ok_or_else(invalid)?)?;
                // SAFETY: `parent` is an open folder inside this folder and `name` is one
                // NUL-terminated component; `mkdirat` creates it and never follows an existing one.
                #[allow(unsafe_code)]
                let made = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o755) };
                checked(made)
            }
            other => other.map(drop),
        }
    }
}

/// A held folder is where a setup node reads its inputs: only regular files beneath it are read.
impl slipfork_forkfile::boot::InputSource for HeldFolder {
    fn read_input(&self, rel: &Path) -> Option<Vec<u8>> {
        self.read(rel).ok()
    }

    fn is_file_input(&self, rel: &Path) -> bool {
        self.file(rel).is_ok()
    }
}

/// Reads `<project>/Forkfile` as text through the held project folder. A `Forkfile` that is a link
/// is refused, so the text always comes from inside the project; every caller reads it here.
pub fn read_project_forkfile(project: &Path) -> io::Result<String> {
    HeldFolder::open(project)?.read_text(Path::new("Forkfile"))
}

/// The real host path a held descriptor names, read from `/proc`.
fn canonical(file: &File) -> io::Result<PathBuf> {
    fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

impl AsRawFd for HeldFolder {
    fn as_raw_fd(&self) -> RawFd {
        self.dir.as_raw_fd()
    }
}

/// The target of the link `probe` holds, read from its own descriptor.
#[allow(unsafe_code)]
fn link_target(probe: &File) -> io::Result<PathBuf> {
    let mut target = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: `probe` is an open `O_PATH` descriptor of a link, the empty path names it, and the
    // kernel writes at most `target.len()` bytes into the live buffer.
    let length = unsafe {
        libc::readlinkat(
            probe.as_raw_fd(),
            c"".as_ptr(),
            target.as_mut_ptr().cast(),
            target.len(),
        )
    };
    let length = usize::try_from(length).map_err(|_| io::Error::last_os_error())?;
    target.truncate(length);
    Ok(PathBuf::from(OsString::from_vec(target)))
}

/// `name` as one path component; a separator, `..` or an empty name is refused.
fn component(name: &str) -> io::Result<CString> {
    if Path::new(name).file_name() != Some(OsStr::new(name)) {
        return Err(invalid());
    }
    c_string(OsStr::new(name))
}

fn c_string(text: &OsStr) -> io::Result<CString> {
    CString::new(text.as_bytes()).map_err(|_| invalid())
}

fn checked(result: libc::c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn invalid() -> io::Error {
    io::Error::from_raw_os_error(libc::EINVAL)
}

fn not_a_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")
}

#[cfg(test)]
mod tests;
