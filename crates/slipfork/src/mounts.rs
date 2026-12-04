//! Pure mount resolution shared by the composition root and its lab tests.
//!
//! `/proc/self/mountinfo` field 5 carries the kernel's `mangle_path` `\NNN` octal escapes
//! (`\040` space, `\011` tab, `\012` newline, `\134` backslash). The store root is the longest
//! mount point containing the project, so a nested Btrfs mount always wins over its parent.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

/// One `/proc/self/mountinfo` line, reduced to the fields the doctor's workspace report reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEntry {
    /// The mount point (field 5), octal-unescaped.
    pub point: PathBuf,
    /// The filesystem type after the ` - ` separator (`btrfs`, `ext4`, `overlay`, ...).
    pub fstype: String,
    /// The mount source (`/dev/loop0`, `none`, ...), octal-unescaped.
    pub source: String,
    /// `ro` appears among the per-mount options or the superblock options.
    pub read_only: bool,
}

/// Parses every mount in `/proc/self/mountinfo` text, in kernel stacking order.
///
/// The kernel line is `ID parent maj:min root point options [tags…] - fstype source superopts`;
/// a line without the ` - ` separator is skipped rather than guessed at.
#[must_use]
pub fn parse_mount_entries(text: &str) -> Vec<MountEntry> {
    text.lines().filter_map(parse_entry).collect()
}

fn parse_entry(line: &str) -> Option<MountEntry> {
    let (head, tail) = line.split_once(" - ")?;
    let mut head_fields = head.split_ascii_whitespace();
    let point = unmangle_mount_path(head_fields.nth(4)?);
    let options = head_fields.next()?;
    let mut tail_fields = tail.split_ascii_whitespace();
    let fstype = tail_fields.next()?.to_owned();
    let source = unmangle_mount_path(tail_fields.next()?)
        .to_string_lossy()
        .into_owned();
    let super_options = tail_fields.next().unwrap_or_default();
    Some(MountEntry {
        point,
        fstype,
        source,
        read_only: has_read_only(options) || has_read_only(super_options),
    })
}

fn has_read_only(options: &str) -> bool {
    options.split(',').any(|option| option == "ro")
}

/// The longest mount containing `path`; on a tie the later mount wins, as in [`mount_for`].
#[must_use]
pub fn entry_for<'a>(entries: &'a [MountEntry], path: &Path) -> Option<&'a MountEntry> {
    let mut best: Option<(&MountEntry, usize)> = None;
    for entry in entries {
        if path.starts_with(&entry.point) {
            let depth = entry.point.components().count();
            if best.is_none_or(|(_, best_depth)| depth >= best_depth) {
                best = Some((entry, depth));
            }
        }
    }
    best.map(|(entry, _)| entry)
}

/// Selects the longest mount point containing `project`, falling back to `/`.
#[must_use]
pub fn mount_for<'a>(entries: &'a [MountEntry], project: &Path) -> &'a Path {
    entry_for(entries, project).map_or(Path::new("/"), |entry| entry.point.as_path())
}

/// Decodes Linux `mangle_path` `\NNN` octal escapes (`\040`, `\011`, `\012`, `\134`).
fn unmangle_mount_path(raw: &str) -> PathBuf {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && let (Some(a), Some(b), Some(c)) = (
                octal_digit(bytes[index + 1]),
                octal_digit(bytes[index + 2]),
                octal_digit(bytes[index + 3]),
            )
        {
            decoded.push((a << 6) | (b << 3) | c);
            index += 4;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    PathBuf::from(OsString::from_vec(decoded))
}

const fn octal_digit(byte: u8) -> Option<u8> {
    if byte >= b'0' && byte <= b'7' {
        Some(byte - b'0')
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{entry_for, parse_mount_entries};

    /// Real kernel lines: sysfs, the root filesystem, a read-only superblock, and an escaped path.
    const KERNEL: &str = "\
21 29 0:20 / /sys rw,nosuid,nodev,noexec,relatime shared:7 - sysfs sysfs rw
29 1 253:1 / / rw,relatime shared:1 - ext4 /dev/vda1 rw,errors=remount-ro
40 29 7:0 /@snap /srv/snap rw,noatime - btrfs /dev/loop0 ro,subvolid=5
41 29 8:16 / /mnt/ro\\040backup ro,noatime shared:9 - btrfs /dev/sdc1 rw,space_cache=v2
";

    #[test]
    fn entries_keep_the_point_fstype_source_and_read_only_flag() {
        let entries = parse_mount_entries(KERNEL);
        let points: Vec<&Path> = entries.iter().map(|entry| entry.point.as_path()).collect();
        assert_eq!(
            points,
            [
                Path::new("/sys"),
                Path::new("/"),
                Path::new("/srv/snap"),
                Path::new("/mnt/ro backup"),
            ]
        );
        assert_eq!(entries[1].fstype, "ext4");
        assert_eq!(entries[1].source, "/dev/vda1");
        assert!(
            !entries[1].read_only,
            "`errors=remount-ro` is not a read-only option"
        );
        assert!(
            entries[2].read_only,
            "`ro` in the superblock options is read-only"
        );
        assert!(
            entries[3].read_only,
            "`ro` in the per-mount options is read-only"
        );
        assert_eq!(entries[3].source, "/dev/sdc1");
    }

    #[test]
    fn entry_for_takes_the_longest_containing_mount_and_later_wins_ties() {
        let entries = parse_mount_entries(KERNEL);
        let fstype =
            |path: &str| entry_for(&entries, Path::new(path)).map(|entry| entry.fstype.clone());
        assert_eq!(fstype("/home/u/notes").as_deref(), Some("ext4"));
        assert_eq!(fstype("/srv/snap/app").as_deref(), Some("btrfs"));
        assert_eq!(
            fstype("/srv/snapshots").as_deref(),
            Some("ext4"),
            "matching is by component, not by prefix"
        );
        assert_eq!(fstype("/mnt/ro backup/x").as_deref(), Some("btrfs"));
        assert_eq!(entry_for(&[], Path::new("/")), None);

        let tie =
            parse_mount_entries("1 1 0:1 / /x rw - tmpfs a rw\n2 1 0:2 / /x rw - btrfs b rw\n");
        assert_eq!(
            entry_for(&tie, Path::new("/x/y")).map(|entry| entry.fstype.as_str()),
            Some("btrfs"),
            "a stacked mount at the same point: the later one wins"
        );
    }

    #[test]
    fn a_line_without_the_separator_is_skipped() {
        assert!(parse_mount_entries("29 1 253:1 / / rw,relatime shared:1\n").is_empty());
    }
}
