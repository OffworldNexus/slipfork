//! The cgroup v2 pid counters this process is judged by: the tightest finite cap on its path, or
//! its own directory when no cap binds.
//!
//! A cap binds at any ancestor, so a per-command scope without a finite `pids.max` is judged by
//! the slice above it. The walk reads a cgroup tree under `root` (`/sys/fs/cgroup` in the
//! composition root), with the same rule as `tools/keep_log.py` (`PidFacts`).

use std::fs;
use std::path::Path;

use super::Limit;

/// One finite cap on the process's cgroup path, with the counters that directory reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PidCap {
    /// The cgroup directory that carries the cap, as an absolute path (`/user.slice/...`).
    pub path: String,
    /// `pids.current` of that directory.
    pub current: u64,
    /// The finite `pids.max` of that directory.
    pub max: u64,
    /// The `max` counter of `pids.events`, or `None` when that file is missing or unreadable.
    pub events_max: Option<u64>,
}

impl PidCap {
    /// Tasks still free under the cap.
    #[must_use]
    pub fn headroom(&self) -> u64 {
        self.max.saturating_sub(self.current)
    }
}

/// The counters of this process's own cgroup directory: the reading used when no finite cap
/// binds above it. Each field is `None` when its file is missing or unreadable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnCounters {
    /// This process's cgroup path, as `/proc/self/cgroup` names it.
    pub path: String,
    /// `pids.current`.
    pub current: Option<u64>,
    /// `pids.max`; `max` in the file is [`Limit::Unlimited`].
    pub max: Option<Limit>,
    /// The `max` counter of `pids.events`.
    pub events_max: Option<u64>,
}

/// The tightest finite cap from `own` (this process's `0::` path) up to `root`.
///
/// Directories that vanished are skipped, and a directory without a finite `pids.max` or without
/// `pids.current` carries no cap. The walk starts at the process's own directory and climbs, and
/// `min_by_key` keeps the first minimum, so a tie goes to the deepest directory.
#[must_use]
pub fn tightest_cap(root: &Path, own: &str) -> Option<PidCap> {
    let names: Vec<&str> = own.split('/').filter(|name| !name.is_empty()).collect();
    (0..=names.len())
        .rev()
        .filter_map(|depth| {
            let relative = names[..depth].join("/");
            let directory = root.join(&relative);
            if directory.is_dir() {
                cap_of(&directory, format!("/{relative}"))
            } else {
                None
            }
        })
        .min_by_key(PidCap::headroom)
}

/// This process's own cgroup directory, read as it stands.
#[must_use]
pub fn own_counters(root: &Path, own: &str) -> OwnCounters {
    let directory = root.join(own.trim_start_matches('/'));
    OwnCounters {
        path: own.to_owned(),
        current: read(&directory, "pids.current").and_then(|text| count(&text)),
        max: read(&directory, "pids.max").and_then(|text| Limit::parse(&text)),
        events_max: read(&directory, "pids.events").and_then(|text| events_max(&text)),
    }
}

/// The cap one cgroup directory carries, when it has both counters and a finite maximum.
fn cap_of(directory: &Path, path: String) -> Option<PidCap> {
    let max = count(&read(directory, "pids.max")?)?;
    let current = count(&read(directory, "pids.current")?)?;
    Some(PidCap {
        path,
        current,
        max,
        events_max: read(directory, "pids.events").and_then(|text| events_max(&text)),
    })
}

fn read(directory: &Path, name: &str) -> Option<String> {
    fs::read_to_string(directory.join(name)).ok()
}

/// A counter file holds one decimal number; `max` (no cap) is not a count.
fn count(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// The `max` line of a `pids.events` file: how many spawns the cgroup refused at its cap.
#[must_use]
pub fn events_max(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|line| line.strip_prefix("max "))
        .and_then(|value| value.trim().parse().ok())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{events_max, tightest_cap};

    /// Writes one cgroup directory with its pid counters under `root`.
    fn cgroup(root: &Path, relative: &str, max: &str, current: &str, events: &str) {
        let directory = root.join(relative);
        fs::create_dir_all(&directory).expect("create the cgroup directory");
        fs::write(directory.join("pids.max"), format!("{max}\n")).expect("write pids.max");
        fs::write(directory.join("pids.current"), format!("{current}\n")).expect("write current");
        fs::write(directory.join("pids.events"), events).expect("write pids.events");
    }

    #[test]
    fn a_scope_without_a_cap_is_judged_by_the_slice_above_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        cgroup(root, "user.slice/user-1000.slice", "1351", "312", "max 7\n");
        cgroup(
            root,
            "user.slice/user-1000.slice/session.scope",
            "max",
            "40",
            "max 0\n",
        );
        let cap = tightest_cap(root, "/user.slice/user-1000.slice/session.scope")
            .expect("the slice carries the cap");
        assert_eq!(cap.path, "/user.slice/user-1000.slice");
        assert_eq!((cap.current, cap.max, cap.events_max), (312, 1351, Some(7)));
    }

    #[test]
    fn the_tightest_headroom_wins_not_the_deepest_or_the_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        cgroup(root, "", "4096", "100", "max 0\n");
        cgroup(root, "user.slice", "100", "90", "max 0\n");
        cgroup(root, "user.slice/user-1000.slice", "1351", "312", "max 0\n");
        let cap = tightest_cap(root, "/user.slice/user-1000.slice/app.scope")
            .expect("a finite cap exists");
        assert_eq!(cap.path, "/user.slice", "headroom 10 beats 1039 and 3996");
    }

    #[test]
    fn a_vanished_directory_is_skipped_and_no_finite_cap_is_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        cgroup(root, "user.slice", "max", "5", "max 0\n");
        assert_eq!(tightest_cap(root, "/user.slice/gone.scope"), None);
        assert_eq!(tightest_cap(root, "/nowhere/at/all"), None);
    }

    #[test]
    fn the_events_counter_reads_only_its_max_line() {
        assert_eq!(events_max("max 46211\n"), Some(46211));
        assert_eq!(events_max("max 0\nmax_extra 3\n"), Some(0));
        assert_eq!(events_max("garbage\n"), None);
    }
}
