//! The writable Btrfs mounts `slipfork doctor` lists beside the working directory.
//!
//! Pure: the mount table and a writability predicate are injected, and this module only filters
//! the table and renders what it keeps. Container-runtime and snap storage is excluded because it
//! is Btrfs a project cannot use: every mount under `/snap` goes, by path, loop-backed or not. Any
//! other loop-mounted Btrfs, such as a workspace image in the home folder, stays.

use std::path::{Path, PathBuf};

use crate::mounts::{MountEntry, entry_for};
use crate::ui::report::Palette;

/// Mount points under container-runtime or snap storage: Btrfs, but never a user workspace.
const NOISE_PREFIXES: [&str; 8] = [
    "/snap",
    "/var/lib/snapd",
    "/var/lib/docker",
    "/var/lib/containers",
    "/var/lib/containerd",
    "/run/containerd",
    "/run/docker",
    "/run/podman",
];
/// Roots under which a runtime name marks runtime storage; `/home/u/docker/ws` is a workspace.
const RUNTIME_ROOTS: [&str; 3] = ["/var/lib", "/run", "/var/run"];
/// Path components that name container-runtime storage under a runtime root.
const NOISE_COMPONENTS: [&str; 4] = ["overlay", "docker", "containerd", "podman"];
/// Mount points the Storage row names before collapsing the rest into `+N more`.
const SHOWN: usize = 5;

/// The writable Btrfs mounts on this machine: each mount point once, in mount-table order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BtrfsMounts {
    points: Vec<PathBuf>,
}

impl BtrfsMounts {
    /// Keeps each read-write Btrfs mount that is not container or snap storage, is not shadowed by
    /// a later mount at the same point, and passes `writable`.
    #[must_use]
    pub fn select(entries: &[MountEntry], writable: impl Fn(&Path) -> bool) -> Self {
        let mut points: Vec<PathBuf> = Vec::new();
        for entry in entries {
            let kept = entry.fstype == "btrfs"
                && !entry.read_only
                && !is_noise(entry)
                && is_effective(entries, entry)
                && !points.contains(&entry.point)
                && writable(entry.point.as_path());
            if kept {
                points.push(entry.point.clone());
            }
        }
        Self { points }
    }

    /// The listed mount points, in mount-table order.
    #[must_use]
    pub fn points(&self) -> &[PathBuf] {
        &self.points
    }

    /// The `Btrfs mounts:` continuation line under the Storage row, or `None` when none is listed.
    #[must_use]
    pub fn line(&self, palette: Palette, home: Option<&Path>) -> Option<String> {
        if self.points.is_empty() {
            return None;
        }
        let mut shown: Vec<String> = self
            .points
            .iter()
            .take(SHOWN)
            .map(|point| palette.path(&shorten(point, home)))
            .collect();
        let hidden = self.points.len().saturating_sub(SHOWN);
        if hidden > 0 {
            shown.push(palette.meta(&format!("+{hidden} more")));
        }
        let separator = format!(" {} ", palette.meta("·"));
        Some(format!(
            "     {} {}",
            palette.meta("Btrfs mounts:"),
            shown.join(&separator)
        ))
    }
}

/// The filesystem type under `cwd` in the injected mount table, when the table knows it.
#[must_use]
pub fn cwd_fstype(entries: &[MountEntry], cwd: &Path) -> Option<String> {
    entry_for(entries, cwd).map(|entry| entry.fstype.clone())
}

/// Shortens `path` under `home` to `~/…`, the way the status tree shows folders.
pub(super) fn shorten(path: &Path, home: Option<&Path>) -> String {
    let Some(home) = home else {
        return path.display().to_string();
    };
    let Ok(rest) = path.strip_prefix(home) else {
        return path.display().to_string();
    };
    if rest.as_os_str().is_empty() {
        "~".to_owned()
    } else {
        format!("~/{}", rest.display())
    }
}

/// The mount as a `cd` argument: safe characters verbatim, anything else single-quoted. The `~/`
/// of a home-relative path stays outside the quotes so it still expands.
pub(super) fn shell_path(shown: &str) -> String {
    if shell_safe(shown) {
        return shown.to_owned();
    }
    match shown.strip_prefix("~/") {
        Some(rest) => format!("~/{}", shell_quote(rest)),
        None => shell_quote(shown),
    }
}

fn shell_safe(text: &str) -> bool {
    text.chars().all(|character| {
        character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '/' | '~' | '-')
    })
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Whether `entry` is the mount the kernel resolves its point to: a later stacked mount at the
/// same point shadows an earlier one.
fn is_effective(entries: &[MountEntry], entry: &MountEntry) -> bool {
    entry_for(entries, &entry.point).is_some_and(|top| std::ptr::eq(top, entry))
}

/// Container-runtime and snap storage, judged by mount point alone: a workspace image
/// loop-mounted from the home directory stays listed, a Btrfs mount under `/snap` never is.
fn is_noise(entry: &MountEntry) -> bool {
    let point = entry.point.as_path();
    let runtime_root = RUNTIME_ROOTS.iter().any(|root| point.starts_with(root));
    let runtime_component = runtime_root
        && point.components().any(|component| {
            component
                .as_os_str()
                .to_str()
                .is_some_and(|name| NOISE_COMPONENTS.contains(&name))
        });
    runtime_component
        || NOISE_PREFIXES
            .iter()
            .any(|prefix| point.starts_with(prefix))
        || rootless_store(point)
}

/// `/run/user/<uid>/containers`: the rootless container store.
fn rootless_store(point: &Path) -> bool {
    let names: Vec<&str> = point
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .collect();
    matches!(names.as_slice(), ["/", "run", "user", _, "containers", ..])
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{BtrfsMounts, cwd_fstype, shell_path};
    use crate::mounts::parse_mount_entries;
    use crate::ui::report::Palette;

    /// Real mountinfo lines: the root and a home filesystem, a workspace image loop-mounted from
    /// the home directory (also a Btrfs under a `docker` name, which stays listed), writable and
    /// read-only Btrfs data disks, an escaped path, a Btrfs mount shadowed by a later tmpfs, and
    /// the runtime stacks (overlay, Btrfs under docker, rootless and podman stores, snap squashfs
    /// a loop Btrfs under `/snap`, and a non-loop Btrfs disk under `/snap`).
    const HOST: &str = "\
29 1 253:1 / / rw,relatime shared:1 - ext4 /dev/vda1 rw,errors=remount-ro
30 29 8:2 / /home rw,relatime shared:12 - ext4 /dev/vdb1 rw
31 30 7:0 / /home/u/slipfork rw,noatime shared:30 - btrfs /dev/loop0 rw,space_cache=v2,subvolid=5,subvol=/
32 30 7:4 / /home/u/docker/ws rw,noatime shared:33 - btrfs /dev/loop4 rw
33 29 8:16 /@data /mnt/data rw,noatime shared:31 - btrfs /dev/sdb1 rw,compress=zstd:3,subvolid=256,subvol=/@data
34 29 8:17 / /mnt/my\\040drive\\134data rw,noatime shared:32 - btrfs /dev/sdb2 rw
35 29 8:32 / /mnt/sealed rw,noatime shared:34 - btrfs /dev/sdc1 rw
36 29 8:48 / /mnt/archive ro,noatime shared:35 - btrfs /dev/sdd1 ro
37 29 0:45 / /var/lib/docker/overlay2/9f1c/merged rw,relatime - overlay overlay rw,lowerdir=/var/lib/docker/overlay2/l/AB,upperdir=/var/lib/docker/overlay2/9f1c/diff
38 29 8:33 /subvolumes/1f2e /var/lib/docker/btrfs/subvolumes/1f2e rw,noatime - btrfs /dev/sdb2 rw
39 29 7:1 / /snap/core/123 ro,nodev,relatime - squashfs /dev/loop1 ro
40 29 7:2 / /snap/pkg/9 rw,relatime - btrfs /dev/loop2 rw
41 29 8:49 / /run/user/1000/containers rw - btrfs /dev/sdb3 rw
42 29 8:50 / /var/lib/podman/storage rw - btrfs /dev/sdb4 rw
43 29 8:16 /@data /mnt/data rw,noatime shared:31 - btrfs /dev/sdb1 rw
44 29 8:64 / /mnt/shadowed rw - btrfs /dev/sde1 rw
45 29 0:61 / /mnt/shadowed rw - tmpfs tmpfs rw
46 29 8:80 / /snap/data rw,relatime - btrfs /dev/sdf1 rw
47 29 8:81 / /snapshots rw,relatime - btrfs /dev/sdf2 rw
48 29 8:96 /@snapd /var/lib/snapd/hostfs rw,noatime - btrfs /dev/sdg1 rw
49 29 8:112 / /var/lib/containers/storage rw,noatime - btrfs /dev/sdh1 rw
";

    /// The paths this user may write; `/mnt/sealed` is a Btrfs mount owned by root.
    const WRITABLE: [&str; 11] = [
        "/home/u/slipfork",
        "/home/u/docker/ws",
        "/mnt/data",
        r"/mnt/my drive\data",
        "/mnt/shadowed",
        "/var/lib/podman/storage",
        "/snap/pkg/9",
        "/snap/data",
        "/snapshots",
        "/var/lib/snapd/hostfs",
        "/var/lib/containers/storage",
    ];

    #[test]
    fn lists_only_writable_btrfs_mounts_in_table_order() {
        let entries = parse_mount_entries(HOST);
        let mounts = BtrfsMounts::select(&entries, |path| {
            WRITABLE.iter().any(|allowed| path == Path::new(allowed))
        });
        assert_eq!(
            mounts.points().to_vec(),
            vec![
                PathBuf::from("/home/u/slipfork"),
                PathBuf::from("/home/u/docker/ws"),
                PathBuf::from(r"/mnt/my drive\data"),
                PathBuf::from("/mnt/data"),
                PathBuf::from("/snapshots"),
            ],
            "a point sits where its effective (last stacked) mount sits; the shadowed point and \
             the runtime store and every `/snap` mount, loop-backed or not, stay out even though \
             writable, while the sibling `/snapshots` is not under `/snap`"
        );
    }

    #[test]
    fn read_only_fstype_runtime_and_shadowed_mounts_stay_out_even_when_writable() {
        let entries = parse_mount_entries(HOST);
        let mounts = BtrfsMounts::select(&entries, |_| true);
        assert_eq!(
            mounts.points().to_vec(),
            vec![
                PathBuf::from("/home/u/slipfork"),
                PathBuf::from("/home/u/docker/ws"),
                PathBuf::from(r"/mnt/my drive\data"),
                PathBuf::from("/mnt/sealed"),
                PathBuf::from("/mnt/data"),
                PathBuf::from("/snapshots"),
            ],
            "archive is ro, the docker and podman stores and every /snap mount are noise, \
             /mnt/shadowed is covered by a later tmpfs, and /mnt/data is listed once"
        );
    }

    #[test]
    fn the_line_shortens_home_paths_and_caps_at_five() {
        let mounts = BtrfsMounts::select(&parse_mount_entries(HOST), |_| true);
        let plain = mounts
            .line(Palette::new(false), Some(Path::new("/home/u")))
            .expect("mounts exist");
        assert_eq!(
            plain,
            "     Btrfs mounts: ~/slipfork · ~/docker/ws · /mnt/my drive\\data · /mnt/sealed · /mnt/data · +1 more"
        );
        assert!(
            !plain.contains('\u{1b}'),
            "no escapes without colour: {plain:?}"
        );
        assert_eq!(BtrfsMounts::default().line(Palette::new(false), None), None);

        let many = BtrfsMounts {
            points: (1..=7)
                .map(|n| PathBuf::from(format!("/mnt/d{n}")))
                .collect(),
        };
        let capped = many.line(Palette::new(false), None).expect("mounts exist");
        assert!(capped.ends_with("/mnt/d5 · +2 more"), "{capped}");
        assert!(!capped.contains("/mnt/d6"), "{capped}");
    }

    #[test]
    fn cwd_fstype_names_the_filesystem_under_the_working_directory() {
        let entries = parse_mount_entries(HOST);
        assert_eq!(
            cwd_fstype(&entries, Path::new("/home/u/slipfork/app")).as_deref(),
            Some("btrfs")
        );
        assert_eq!(
            cwd_fstype(&entries, Path::new("/home/u/notes")).as_deref(),
            Some("ext4")
        );
        assert_eq!(cwd_fstype(&[], Path::new("/home/u")), None);
    }

    #[test]
    fn shell_path_quotes_only_what_needs_it_and_keeps_the_tilde_live() {
        assert_eq!(shell_path("~/slipfork"), "~/slipfork");
        assert_eq!(shell_path("~"), "~");
        assert_eq!(shell_path("~/my drive"), "~/'my drive'");
        assert_eq!(shell_path("/mnt/my drive\\data"), "'/mnt/my drive\\data'");
        assert_eq!(shell_path("/mnt/it's"), r"'/mnt/it'\''s'");
    }
}
