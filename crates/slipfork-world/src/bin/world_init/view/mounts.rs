//! The mount calls the locked view needs: `open_tree`, `mount_setattr`, `move_mount`, and the mount
//! table. Each call names its source and target by descriptor, so a path a world can reach through a
//! link is never the thing that gets mounted.

use std::collections::BTreeMap;
use std::ffi::{CString, OsStr};
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// `open_tree(2)`: clone the mount at the descriptor into a detached mount.
const OPEN_TREE_CLONE: libc::c_uint = 1;
/// `AT_EMPTY_PATH`: the descriptor itself is the path.
const AT_EMPTY_PATH: libc::c_uint = 0x1000;
/// `AT_RECURSIVE`: the call covers every mount beneath the one it names.
const AT_RECURSIVE: libc::c_uint = 0x8000;
/// `move_mount(2)`: the source is the descriptor itself.
const MOVE_MOUNT_F_EMPTY_PATH: libc::c_uint = 0x0000_0004;
/// `move_mount(2)`: the target is the descriptor itself.
const MOVE_MOUNT_T_EMPTY_PATH: libc::c_uint = 0x0000_0040;
/// `mount_setattr(2)`: the mount refuses writes.
const MOUNT_ATTR_RDONLY: u64 = 0x0000_0001;

/// The kernel's `struct mount_attr`, read by `mount_setattr(2)`.
#[repr(C)]
struct MountAttr {
    attr_set: u64,
    attr_clr: u64,
    propagation: u64,
    userns_fd: u64,
}

/// Clones the subtree at `source` (a folder, a file or a link) into a detached mount, with every
/// mount beneath it: a disk the host mounted inside the checkout stays visible. The kernel refuses a
/// clone that leaves one out (`EINVAL`), because it would uncover what that mount hides.
pub(super) fn clone_tree(source: &impl AsRawFd) -> io::Result<OwnedFd> {
    let empty = empty_path()?;
    let flags = AT_EMPTY_PATH | AT_RECURSIVE | OPEN_TREE_CLONE | libc::O_CLOEXEC as libc::c_uint;
    // SAFETY: `empty` is NUL-terminated and outlives the call; `source` names an open descriptor.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_open_tree,
            source.as_raw_fd(),
            empty.as_ptr(),
            flags,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = RawFd::try_from(fd).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: a non-negative descriptor from `open_tree` belongs to nobody else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Prepares a detached tree before it is attached: read-only when it locks, because a later change of
/// flags does not reach a running pod, and out of the peer group its clone joined. A pin that stayed a
/// peer of the view would be copied into every pin above it, doubling the mounts at each level.
pub(super) fn seal(tree: &OwnedFd, read_only: bool) -> io::Result<()> {
    let empty = empty_path()?;
    let attr = MountAttr {
        attr_set: if read_only { MOUNT_ATTR_RDONLY } else { 0 },
        attr_clr: 0,
        propagation: libc::MS_PRIVATE,
        userns_fd: 0,
    };
    // SAFETY: `attr` and `empty` outlive the call, and `size` is `attr`'s size; `tree` is a
    // detached mount descriptor owned here.
    let set = unsafe {
        libc::syscall(
            libc::SYS_mount_setattr,
            tree.as_raw_fd(),
            empty.as_ptr(),
            AT_EMPTY_PATH | AT_RECURSIVE,
            std::ptr::from_ref(&attr),
            std::mem::size_of::<MountAttr>(),
        )
    };
    if set < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Attaches a detached mount over the entry `target` names by descriptor (a folder or a file).
pub(super) fn attach(tree: &OwnedFd, target: &impl AsRawFd) -> io::Result<()> {
    let empty = empty_path()?;
    let flags = MOVE_MOUNT_F_EMPTY_PATH | MOVE_MOUNT_T_EMPTY_PATH;
    // SAFETY: both path arguments are the empty string, so the two descriptors name the source and
    // the target; both stay open across the call.
    let moved = unsafe {
        libc::syscall(
            libc::SYS_move_mount,
            tree.as_raw_fd(),
            empty.as_ptr(),
            target.as_raw_fd(),
            empty.as_ptr(),
            flags,
        )
    };
    if moved < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Makes the mount at `root`, and each one beneath it, a shared peer, so mounts later attached there
/// propagate to every pod that binds it as a slave.
pub(super) fn share(root: &Path) -> io::Result<()> {
    let target = c_path(root)?;
    // SAFETY: `target` is NUL-terminated and names the mount point made by the caller; the other
    // arguments are unused for a propagation change.
    let made = unsafe {
        libc::mount(
            std::ptr::null(),
            target.as_ptr(),
            std::ptr::null(),
            libc::MS_SHARED | libc::MS_REC,
            std::ptr::null(),
        )
    };
    if made != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The mount points of this namespace, each with whether a read-only mount sits there.
pub(super) struct MountTable(BTreeMap<PathBuf, bool>);

impl MountTable {
    /// Reads the current table.
    pub(super) fn read() -> io::Result<Self> {
        fs::read_to_string("/proc/self/mountinfo").map(|text| Self::parse(&text))
    }

    /// A `/proc/self/mountinfo` text: field 5 is the mount point, octal escapes decoded, and field 6
    /// the mount's own flags.
    fn parse(text: &str) -> Self {
        let mut points = BTreeMap::new();
        for line in text.lines() {
            let mut fields = line.split(' ').skip(4);
            let (Some(point), Some(flags)) = (fields.next(), fields.next()) else {
                continue;
            };
            let read_only = flags.split(',').any(|flag| flag == "ro");
            *points
                .entry(PathBuf::from(OsStr::from_bytes(&unescape(point))))
                .or_default() |= read_only;
        }
        Self(points)
    }

    /// Whether `path` is a mount point, so it cannot be renamed or removed.
    pub(super) fn pinned(&self, path: &Path) -> bool {
        self.0.contains_key(path)
    }

    /// Whether `path` is a read-only mount point. A pin, or a disk the host mounted there, is not one.
    pub(super) fn locked(&self, path: &Path) -> bool {
        self.0.get(path).copied().unwrap_or(false)
    }
}

/// Decodes the `\NNN` octal escapes the kernel writes for spaces, tabs, newlines and backslashes.
fn unescape(raw: &str) -> Vec<u8> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && bytes[index + 1..index + 4]
                .iter()
                .all(|digit| (b'0'..=b'7').contains(digit));
        if escaped {
            let value = bytes[index + 1..index + 4]
                .iter()
                .fold(0u8, |acc, digit| acc * 8 + (digit - b'0'));
            out.push(value);
            index += 4;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    out
}

fn empty_path() -> io::Result<CString> {
    CString::new("").map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

#[cfg(test)]
mod tests {
    use super::{MountTable, unescape};
    use std::path::Path;

    #[test]
    fn a_mount_table_decodes_octal_escapes_and_tells_a_lock_from_a_pin() {
        assert_eq!(unescape(r"/a\040b"), b"/a b".to_vec());
        assert_eq!(unescape(r"/x\\y"), br"/x\\y".to_vec());
        let table = "36 35 98:0 /root /run/user/1000/slipfork/pods/w/checkout rw - tmpfs tmpfs rw\n\
                     37 36 0:30 / /run/a\\040b rw,relatime - tmpfs tmpfs rw\n\
                     38 37 0:30 / /run/a\\040b ro,relatime - tmpfs tmpfs rw\n";
        let table = MountTable::parse(table);
        let view = Path::new("/run/user/1000/slipfork/pods/w/checkout");
        assert!(table.pinned(view) && !table.locked(view));
        assert!(table.locked(Path::new("/run/a b")), "a lock over a pin");
        assert!(!table.pinned(Path::new("/run/a")));
    }
}
