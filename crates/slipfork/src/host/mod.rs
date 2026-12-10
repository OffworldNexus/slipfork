//! Host process slots: the per-user task budget and the one owner of spawn failure.
//!
//! `compose/host_probes.rs` reads `/proc` and `/sys` through [`HostEnv`]. This module owns the
//! plain values ([`ProcessLimits`]), the cgroup walk ([`cgroup`]), and [`ProcessSlots`], the one
//! classifier every spawn site routes its OS error through. The world and image crates keep the
//! raw OS error on their own error types and never classify it.

use std::io;

use crate::world::HostEnv;

pub(crate) mod cgroup;

/// The stable failure code for a spawn that ran out of process slots.
pub(crate) const CODE: &str = "out-of-process-slots";

/// The one remedy every slot failure carries.
pub(crate) const NEXT: &str = "slipfork doctor";

/// The percent of a finite `pids.max` at which a cgroup counts as saturated. The doctor's fail
/// level and the friendly line's numbers both read this one constant.
pub(crate) const SATURATED_PERCENT: u64 = 95;

/// A kernel limit as read: a finite cap, or no cap at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// `max` in a cgroup file, or `RLIM_INFINITY` in `getrlimit(2)`.
    Unlimited,
    /// A finite cap.
    Value(u64),
}

impl Limit {
    /// Parses a cgroup file (`max` or a number); `None` when the text is neither.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text == "max" {
            Some(Self::Unlimited)
        } else {
            text.parse().ok().map(Self::Value)
        }
    }

    /// The soft value `getrlimit(2)` reports; `RLIM_INFINITY` means no cap.
    #[must_use]
    pub fn from_rlimit(soft: u64) -> Self {
        if soft == libc::RLIM_INFINITY {
            Self::Unlimited
        } else {
            Self::Value(soft)
        }
    }
}

/// Every host fact the slot rules read. A `None` fact was missing or unreadable and never fails.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcessLimits {
    /// The cgroup directory the pid counters below describe: the tightest finite cap above this
    /// process, else its own directory.
    pub cgroup: Option<String>,
    /// `pids.current` of that directory.
    pub pids_current: Option<u64>,
    /// `pids.max` of that directory.
    pub pids_max: Option<Limit>,
    /// The `max` counter in that directory's `pids.events`: spawns the cap has refused.
    pub pids_events_max: Option<u64>,
    /// `RLIMIT_NPROC` soft limit: the cap on this user's tasks, system-wide.
    pub nproc_soft: Option<Limit>,
    /// `RLIMIT_NOFILE` soft limit.
    pub nofile_soft: Option<Limit>,
    /// `kernel.pid_max`.
    pub pid_max: Option<u64>,
    /// `kernel.threads-max`.
    pub threads_max: Option<u64>,
}

/// The unified (`0::`) cgroup path from `/proc/self/cgroup`, without the trailing newline.
#[must_use]
pub fn cgroup_path(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.strip_prefix("0::"))
        .map(|path| path.trim().to_owned())
}

/// A slot exhaustion as the user reads it: the one-line message (its `next:` remedy included) and the
/// raw OS error text that only `-v` shows on the `runtime:` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SlotLine {
    pub(crate) message: String,
    pub(crate) runtime: String,
}

/// The one owner of spawn failure: the host's process slots, read at failure time, and the single
/// errno rule that names a slot exhaustion for every spawn site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcessSlots {
    limits: ProcessLimits,
}

impl ProcessSlots {
    /// Reads the caller's slots through the injected host. Only a failure path calls this.
    pub(crate) fn read(host: &HostEnv) -> Self {
        Self {
            limits: host.process_limits(),
        }
    }

    /// The friendly line for an OS error number, or `None` for any other error.
    ///
    /// `EAGAIN` from `fork`/`clone`, and `ENOMEM` when the kernel cannot allocate a task, are the
    /// only slot exhaustions. The message carries its own `next: slipfork doctor` line, so every
    /// caller renders it through the same `split_remedy` projection as any other embedded remedy.
    #[must_use]
    pub(crate) fn friendly(&self, errno: Option<i32>) -> Option<String> {
        errno
            .filter(|errno| *errno == libc::EAGAIN || *errno == libc::ENOMEM)
            .map(|_| with_remedy(self.message()))
    }

    /// The slot line one errno names: the friendly message and the raw OS text `-v` shows. Both come
    /// from the one errno this gate reads, so the message and the runtime row cannot disagree.
    #[must_use]
    pub(crate) fn line(&self, errno: Option<i32>) -> Option<SlotLine> {
        let errno = errno?;
        let message = self.friendly(Some(errno))?;
        Some(SlotLine {
            message,
            runtime: raw_os_error(errno),
        })
    }

    /// The slot line for a daemon, CLI or supervisor spawn that failed with `error`.
    #[must_use]
    pub(crate) fn spawn(&self, error: &io::Error) -> Option<SlotLine> {
        self.line(error.raw_os_error())
    }

    /// The slot line for a typed image error, through the OS error its step or file carried.
    #[must_use]
    pub(crate) fn image(&self, error: &slipfork_image::Error) -> Option<SlotLine> {
        self.line(error.os_errno())
    }

    /// Whether `current` tasks have reached [`SATURATED_PERCENT`] of a finite `max`: the same
    /// test as the doctor's fail level, without the rounding that `percent` would add.
    #[must_use]
    pub(crate) fn saturated(current: u64, max: u64) -> bool {
        max > 0 && current.saturating_mul(100) >= SATURATED_PERCENT.saturating_mul(max)
    }

    /// The one-line message. The cgroup and its counter are named only when that cgroup is
    /// saturated, since only then is it the limit that refused the spawn; otherwise the generic
    /// per-user limit is named, because another limit (such as `RLIMIT_NPROC`) refused it.
    fn message(&self) -> String {
        let detail = match (
            &self.limits.cgroup,
            self.limits.pids_current,
            self.limits.pids_max,
        ) {
            (Some(cgroup), Some(current), Some(Limit::Value(max)))
                if Self::saturated(current, max) =>
            {
                format!("{cgroup} pids {current}/{max}")
            }
            _ => "the per-user process limit was reached".to_owned(),
        };
        format!("the host ran out of process slots: {detail}")
    }
}

/// The raw OS error text of an errno, as `-v` shows it on the `runtime:` row (`… (os error 11)`).
pub(crate) fn raw_os_error(errno: i32) -> String {
    io::Error::from_raw_os_error(errno).to_string()
}

fn with_remedy(message: String) -> String {
    format!("{message}\nnext: {NEXT}")
}

#[cfg(test)]
mod tests {
    use super::{Limit, ProcessLimits, ProcessSlots};

    #[test]
    fn only_slot_errnos_are_named() {
        let slots = ProcessSlots {
            limits: ProcessLimits::default(),
        };
        assert_eq!(
            slots.friendly(Some(libc::ENOENT)),
            None,
            "ENOENT is no slot exhaustion"
        );
        assert_eq!(slots.line(Some(libc::ENOENT)), None);
        assert!(slots.friendly(Some(libc::EAGAIN)).is_some());
        let line = slots
            .line(Some(libc::EAGAIN))
            .expect("EAGAIN names the slots");
        assert_eq!(line.runtime, super::raw_os_error(libc::EAGAIN));
    }

    #[test]
    fn saturation_is_the_fail_level_on_plain_numbers() {
        assert!(
            !ProcessSlots::saturated(1283, 1351),
            "95.0% is below 95.04%"
        );
        assert!(
            ProcessSlots::saturated(1284, 1351),
            "95.04% reaches the level"
        );
        assert!(ProcessSlots::saturated(1351, 1351));
        assert!(
            !ProcessSlots::saturated(81, 12288),
            "the 81/12288 cgroup is not full"
        );
        assert!(!ProcessSlots::saturated(5, 0), "no cap is never saturated");
    }

    #[test]
    fn a_saturated_cgroup_cap_names_its_directory_and_counter() {
        let slots = ProcessSlots {
            limits: ProcessLimits {
                cgroup: Some("/user.slice/user-1000.slice/user@1000.service".to_owned()),
                pids_current: Some(1351),
                pids_max: Some(Limit::Value(1351)),
                ..ProcessLimits::default()
            },
        };
        assert_eq!(
            slots.message(),
            "the host ran out of process slots: /user.slice/user-1000.slice/user@1000.service pids 1351/1351"
        );
    }

    #[test]
    fn an_unsaturated_cgroup_is_not_named_even_with_a_finite_cap() {
        let slots = ProcessSlots {
            limits: ProcessLimits {
                cgroup: Some(
                    "/user.slice/user-1000.slice/user@1000.service/opencode.slice".to_owned(),
                ),
                pids_current: Some(81),
                pids_max: Some(Limit::Value(12288)),
                ..ProcessLimits::default()
            },
        };
        assert_eq!(
            slots.message(),
            "the host ran out of process slots: the per-user process limit was reached"
        );
    }

    #[test]
    fn an_unlimited_or_unreadable_cgroup_reads_the_per_user_limit() {
        let unlimited = ProcessSlots {
            limits: ProcessLimits {
                cgroup: Some("/user.slice".to_owned()),
                pids_current: Some(12),
                pids_max: Some(Limit::Unlimited),
                ..ProcessLimits::default()
            },
        };
        assert_eq!(
            unlimited.message(),
            "the host ran out of process slots: the per-user process limit was reached"
        );
        let unreadable = ProcessSlots {
            limits: ProcessLimits::default(),
        };
        assert_eq!(
            unreadable.message(),
            "the host ran out of process slots: the per-user process limit was reached"
        );
    }
}
