//! The scratch directory a `slipfork-world` or `slipfork-image` live suite owns, reaped on pass, fail
//! and panic. Mirrors `slipfork`'s `tests/support/run_root.rs`; it cannot include that file, so it is
//! a copy. Divergences, and only these: `create_at` does no Btrfs check (the caller does), and there
//! is no `keep()`. The reaping rules are identical.
//!
//! Drop order: a struct declares its `RunRoot` as its LAST field, and every daemon or process guard
//! above it stops in its own Drop or field, so processes stop before their directories are reaped.
//! Reaping never enters a mount point (`/proc/self/mountinfo`), never follows a symlink at the root,
//! and never panics: each failure is one `live_lab: ...` line on stderr.
#![allow(dead_code)]

use std::ffi::{CString, OsString};
use std::fs;
use std::io::Write;
use std::ops::Deref;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const BTRFS_SUPER_MAGIC: u64 = 0x9123_683E;
/// Btrfs gives every subvolume's top directory inode 256.
const SUBVOLUME_INO: u64 = 256;

/// One run's directory and the siblings it owns. Derefs to `Path`, so `run.join(..)` and `&run` keep
/// working.
pub struct RunRoot {
    root: PathBuf,
    adopted: Vec<PathBuf>,
}

impl RunRoot {
    /// A fresh `<prefix>-<pid>-<nanos>-<seq>` directory under `scratch`, on whatever filesystem it is.
    /// Btrfs-only suites check Btrfs before calling this. The final component is made with
    /// `create_dir`, so an entry that already exists fails closed.
    pub fn create_at(scratch: PathBuf, prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        fs::create_dir_all(&scratch).expect("create the run root's parent");
        // A process-wide sequence keeps two runs in one clock tick apart; the pid keeps processes apart.
        static NEXT_RUN: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT_RUN.fetch_add(1, Ordering::Relaxed);
        let root = scratch.join(format!(
            "{prefix}-{}-{nanos}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&root).expect("create the run root (it must not exist)");
        Self {
            root,
            adopted: Vec::new(),
        }
    }

    /// Registers `path`, a sibling outside the root such as a tmpfs runtime dir, for the same reaping.
    pub fn adopt(&mut self, path: PathBuf) {
        self.adopted.push(path);
    }
}

impl Deref for RunRoot {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.root
    }
}

impl AsRef<Path> for RunRoot {
    fn as_ref(&self) -> &Path {
        &self.root
    }
}

impl Drop for RunRoot {
    fn drop(&mut self) {
        reap(&self.root);
        for path in &self.adopted {
            reap(path);
        }
    }
}

/// Destroys the subvolumes under `root`, then removes what is left. A symlink at the root is
/// unlinked and never followed, and a mount point is left alone. Never panics.
fn reap(root: &Path) {
    let Ok(metadata) = fs::symlink_metadata(root) else {
        return;
    };
    if metadata.file_type().is_symlink() {
        if let Err(error) = fs::remove_file(root) {
            report(root, &error.to_string());
        }
        return;
    }
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mounts = mount_points();
    if mounts.contains(&root) {
        report(&root, "a mount point, left alone");
        return;
    }
    let mut subvolumes = Vec::new();
    unlock_and_collect(&root, &mounts, &mut subvolumes);
    for subvolume in &subvolumes {
        delete_subvolume(subvolume);
    }
    remove_tree(&root, &mounts);
    if let Err(error) = fs::remove_dir(&root)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        report(&root, &error.to_string());
    }
}

/// Deletes one subvolume; a failure is logged with the real `btrfs` error.
fn delete_subvolume(subvolume: &Path) {
    match Command::new("btrfs")
        .args(["subvolume", "delete"])
        .arg(subvolume)
        .output()
    {
        Ok(output) if output.status.success() => {}
        Ok(output) => report(subvolume, &String::from_utf8_lossy(&output.stderr)),
        Err(error) => report(subvolume, &error.to_string()),
    }
}

/// Every mount point in `/proc/self/mountinfo`. An unreadable table is logged, and nothing is known.
fn mount_points() -> Vec<PathBuf> {
    match fs::read_to_string("/proc/self/mountinfo") {
        Ok(table) => table
            .lines()
            .filter_map(|line| line.split_ascii_whitespace().nth(4))
            .map(unescape)
            .collect(),
        Err(error) => {
            let _ = writeln!(
                std::io::stderr(),
                "live_lab: cannot read /proc/self/mountinfo, so mount points are not checked: {error}"
            );
            Vec::new()
        }
    }
}

/// Decodes the `\NNN` octal escapes `/proc/self/mountinfo` uses for spaces and other bytes.
fn unescape(raw: &str) -> PathBuf {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1..=i + 3]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            out.push(
                ((bytes[i + 1] - b'0') << 6) | ((bytes[i + 2] - b'0') << 3) | (bytes[i + 3] - b'0'),
            );
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    PathBuf::from(OsString::from_vec(out))
}

fn is_mount(path: &Path, mounts: &[PathBuf]) -> bool {
    mounts.iter().any(|mount| mount.as_path() == path)
}

fn report_mount(path: &Path) {
    let _ = writeln!(
        std::io::stderr(),
        "live_lab: left {} alone: a mount point",
        path.display()
    );
}

/// Removes everything under `dir`, never entering a mount point or a foreign device. A subvolume that
/// is still there after its delete failed was already reported, so it is not reported again.
fn remove_tree(dir: &Path, mounts: &[PathBuf]) {
    let Ok(metadata) = fs::symlink_metadata(dir) else {
        return;
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            report(dir, &error.to_string());
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if is_mount(&path, mounts) {
            report_mount(&path);
            continue;
        }
        let Ok(child) = entry.metadata() else {
            continue;
        };
        if !child.is_dir() {
            if let Err(error) = fs::remove_file(&path) {
                report(&path, &error.to_string());
            }
            continue;
        }
        if is_subvolume(&path, &child) {
            continue;
        }
        if child.dev() != metadata.dev() {
            let _ = writeln!(
                std::io::stderr(),
                "live_lab: left {} alone: another device",
                path.display()
            );
            continue;
        }
        remove_tree(&path, mounts);
        if let Err(error) = fs::remove_dir(&path) {
            report(&path, &error.to_string());
        }
    }
}

/// Whether `path` is a Btrfs subvolume: its top directory is inode 256 on Btrfs. Subvolumes carry
/// their own device numbers, so this is checked before any device comparison.
fn is_subvolume(path: &Path, metadata: &fs::Metadata) -> bool {
    metadata.ino() == SUBVOLUME_INO && on_btrfs(path)
}

fn report(path: &Path, why: &str) {
    let _ = writeln!(
        std::io::stderr(),
        "live_lab: could not remove {}: {}",
        path.display(),
        why.trim()
    );
}

/// Makes every directory under `dir` walkable and collects its subvolumes, children before parents.
/// A subvolume is unsealed first, so a read-only snapshot can take the mode change that follows.
/// A mount point is never entered; a directory on another device that is not a subvolume is skipped.
fn unlock_and_collect(dir: &Path, mounts: &[PathBuf], subvolumes: &mut Vec<PathBuf>) {
    let Ok(metadata) = fs::symlink_metadata(dir) else {
        return;
    };
    let subvolume = is_subvolume(dir, &metadata);
    if subvolume {
        // Harmless on a writable subvolume; the delete reports any real failure.
        let _ = Command::new("btrfs")
            .args(["property", "set", "-ts"])
            .arg(dir)
            .args(["ro", "false"])
            .output();
    }
    let mode = PermissionsExt::from_mode(0o700);
    if let Err(error) = fs::set_permissions(dir, mode)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        report(dir, &error.to_string());
    }
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let path = entry.path();
                if is_mount(&path, mounts) {
                    report_mount(&path);
                    continue;
                }
                let Ok(child) = entry.metadata() else {
                    continue;
                };
                if !child.is_dir() {
                    continue;
                }
                if child.dev() != metadata.dev() && !is_subvolume(&path, &child) {
                    continue;
                }
                unlock_and_collect(&path, mounts, subvolumes);
            }
        }
        Err(error) => report(dir, &error.to_string()),
    }
    if subvolume {
        subvolumes.push(dir.to_path_buf());
    }
}

/// Whether `path` is on Btrfs, asked by path so a mode-000 directory still answers.
fn on_btrfs(path: &Path) -> bool {
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `statfs` is plain-old-data, zeroed before the kernel fills it.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is NUL-terminated and `stat` is a valid out-pointer for the kernel.
    let ret = unsafe { libc::statfs(c_path.as_ptr(), &mut stat) };
    ret == 0 && stat.f_type as u64 == BTRFS_SUPER_MAGIC
}
