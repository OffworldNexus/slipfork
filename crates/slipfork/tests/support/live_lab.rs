//! Shared lab plumbing for the live journeys that boot real worlds: the Btrfs scratch root, the
//! tmpfs runtime directory, the store root the CLI resolves, and the fail-closed host tool lookup.
//!
//! Nothing is mocked. Every missing host capability fails closed with a remedy instead of skipping.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{SystemTime, UNIX_EPOCH};

use slipfork_world::{LogStore, is_btrfs_path};

pub const MOUNT_REMEDY: &str = "mount -o user_subvol_rm_allowed,noatime <device> <mount>";
const TMPFS_MAGIC: u64 = 0x0102_1994;

/// Nanoseconds since the epoch, for run names that never collide between parallel labs.
pub fn nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before epoch")
        .as_nanos()
}

/// The `SLIPFORK_TEST_ROOT` scratch directory, created and proven to be on Btrfs.
pub fn btrfs_scratch() -> PathBuf {
    let Some(root) = std::env::var_os("SLIPFORK_TEST_ROOT").filter(|root| !root.is_empty()) else {
        panic!(
            "fail closed: SLIPFORK_TEST_ROOT is unset or empty.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test"
        )
    };
    let root = PathBuf::from(root);
    assert!(
        !root.starts_with("/tmp"),
        "fail closed: `{}` is RAM-backed tmpfs and has no Btrfs ioctls.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test",
        root.display()
    );
    fs::create_dir_all(&root).expect("create Btrfs scratch root");
    assert!(
        matches!(is_btrfs_path(&root), Ok(true)),
        "fail closed: `{}` is not on Btrfs.\nnext: run on a Btrfs host or export SLIPFORK_TEST_ROOT=<btrfs dir>; {MOUNT_REMEDY}",
        root.display()
    );
    root
}

/// A private tmpfs runtime directory for one run. `tag` names it; `socket_tail` is the longest
/// control-socket path under it, which must stay under the 108-byte AF_UNIX limit.
pub fn require_tmpfs_runtime_dir(tag: &str, socket_tail: &str) -> PathBuf {
    let uid = unsafe { libc::geteuid() };
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));
    assert!(
        dir.is_dir() && fs_magic(&dir) == TMPFS_MAGIC,
        "fail closed: `{}` is not a tmpfs runtime directory.\nnext: export XDG_RUNTIME_DIR=/run/user/{uid} (a tmpfs)",
        dir.display()
    );
    let private = dir.join(format!("{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&private);
    fs::create_dir_all(&private).expect("create the private runtime dir");
    let longest_socket = private.join(socket_tail);
    assert!(
        longest_socket.as_os_str().len() < 108,
        "fail closed: `{}` is {} bytes, over the 108-byte AF_UNIX limit.\nnext: export XDG_RUNTIME_DIR=/dev/shm/sf-live-runtime (a short tmpfs path)",
        longest_socket.display(),
        longest_socket.as_os_str().len()
    );
    fs::set_permissions(
        &private,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .expect("chmod the private runtime dir");
    private
}

fn fs_magic(path: &Path) -> u64 {
    let Ok(file) = fs::File::open(path) else {
        return 0;
    };
    // SAFETY: `statfs` is plain-old-data and the descriptor stays live across the call.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: the kernel writes one `statfs` through the valid pointer.
    let ret = unsafe { libc::fstatfs(std::os::fd::AsRawFd::as_raw_fd(&file), &mut stat) };
    if ret == 0 { stat.f_type as u64 } else { 0 }
}

/// The store root the CLI resolves for `run`: `<mount>/.slipfork-store` on a writable non-`/`
/// mount, else `$XDG_DATA_HOME/slipfork/store`, the same `LogStore::root_for` rule the journeys use.
pub fn expected_store_root(run: &Path, data_home: &Path) -> PathBuf {
    let mount = fs::canonicalize(run).unwrap_or_else(|_| run.to_path_buf());
    let mount = longest_mount_containing(&mount);
    let probe = mount.join(format!(".slipfork-write-probe-{}", std::process::id()));
    let writable = fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    LogStore::root_for(std::slice::from_ref(&mount), run, data_home, writable)
}

fn longest_mount_containing(path: &Path) -> PathBuf {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").expect("read /proc/self/mountinfo");
    mountinfo
        .lines()
        .filter_map(|line| line.split_once(" - ").map(|(head, _)| head))
        .filter_map(|head| head.split_ascii_whitespace().nth(4))
        .map(|raw| PathBuf::from(raw.replace("\\040", " ")))
        .filter(|mount| path.starts_with(mount))
        .max_by_key(|mount| mount.components().count())
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The absolute path of `name` on `PATH`, or a fail-closed panic naming the install remedy.
pub fn require_tool(name: &str) -> PathBuf {
    for directory in std::env::var_os("PATH")
        .unwrap_or_default()
        .to_string_lossy()
        .split(':')
        .filter(|directory| !directory.is_empty())
    {
        let candidate = Path::new(directory).join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("fail closed: `{name}` is not on PATH.\nnext: install {name} and re-run")
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}
