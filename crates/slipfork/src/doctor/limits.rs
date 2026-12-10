//! The `Process limits` doctor row: three levels over plain host numbers.
//!
//! [`check`] is pure. It reads a [`ProcessLimits`] value and returns the row, so the thresholds
//! are unit-tested on plain numbers. The rules follow `specs/02-cli-ux.md` (Doctor: process
//! limits). A missing fact never trips, and only a `✗` level counts toward the verdict.

use serde_json::{Value, json};

use super::{Check, Part};
use crate::host::{Limit, ProcessLimits};

/// The row name `doctor` prints and `--json` carries.
pub(super) const NAME: &str = "Process limits";

/// A cap below this many tasks is too small for a world plus a parallel test run.
const CAP_FLOOR: u64 = 2048;
/// `nofile` below this is below the classic default.
const NOFILE_FLOOR: u64 = 1024;
/// `pid_max` and `threads-max` below this are a small embedded or legacy default.
const KERNEL_FLOOR: u64 = 32768;
/// Percent of `pids.max` in use at which the row warns, and at which it fails.
const WARN_PERCENT: u64 = 80;
const FAIL_PERCENT: u64 = crate::host::SATURATED_PERCENT;
/// The page every `⚠` or `✗` row points to.
const REMEDY: &str =
    "see https://offworldnexus.github.io/slipfork/troubleshooting/#out-of-process-slots";

/// The three levels a fact can reach; the row takes the worst of its facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Ok,
    Warn,
    Fail,
}

/// One fact's verdict, its evidence text, and whether a healthy row shows it.
struct Fact {
    level: Level,
    text: String,
    shown_when_ok: bool,
}

impl Fact {
    /// A healthy reading; `shown` says whether the one-line healthy summary names it.
    fn healthy(text: String, shown: bool) -> Self {
        Self {
            level: Level::Ok,
            text,
            shown_when_ok: shown,
        }
    }

    /// A tripped reading: it only ever appears when the row is not healthy.
    fn tripped(level: Level, text: String) -> Self {
        Self {
            level,
            text,
            shown_when_ok: false,
        }
    }
}

/// The `Process limits` row for these host facts.
#[must_use]
pub(super) fn check(limits: &ProcessLimits) -> Check {
    let facts = facts(limits);
    let level = facts
        .iter()
        .map(|fact| fact.level)
        .max()
        .unwrap_or(Level::Ok);
    let mut parts: Vec<Part> = facts
        .into_iter()
        .filter(|fact| {
            if level == Level::Ok {
                fact.shown_when_ok
            } else {
                fact.level != Level::Ok
            }
        })
        .map(|fact| match fact.level {
            Level::Ok => Part::Meta(fact.text),
            Level::Warn => Part::Warn(fact.text),
            Level::Fail => Part::Bad(fact.text),
        })
        .collect();
    if parts.is_empty() {
        parts.push(Part::Meta("host limits not readable".to_owned()));
    }
    let next = (level != Level::Ok).then(|| REMEDY.to_owned());
    Check::limits(
        NAME,
        level != Level::Fail,
        level == Level::Warn,
        parts,
        next,
        limits.clone(),
    )
}

/// Every fact the row can show, healthy or tripped, in display order.
fn facts(limits: &ProcessLimits) -> Vec<Fact> {
    let mut facts = Vec::new();
    if let Some(current) = limits.pids_current {
        facts.push(tasks(current, limits.pids_max));
    }
    if let Some(refused) = limits.pids_events_max.filter(|refused| *refused > 0) {
        facts.push(Fact::tripped(
            Level::Warn,
            format!("{refused} refusals since the cgroup started"),
        ));
    }
    match limits.nofile_soft {
        Some(Limit::Unlimited) => facts.push(Fact::healthy("nofile unlimited".to_owned(), true)),
        Some(Limit::Value(soft)) if soft < NOFILE_FLOOR => facts.push(Fact::tripped(
            Level::Warn,
            format!("nofile soft {soft} (below {NOFILE_FLOOR})"),
        )),
        Some(Limit::Value(soft)) => facts.push(Fact::healthy(format!("nofile {soft}"), true)),
        None => {}
    }
    if let Some(Limit::Value(soft)) = limits.nproc_soft
        && soft < CAP_FLOOR
    {
        facts.push(Fact::tripped(
            Level::Warn,
            format!("nproc soft {soft} (below {CAP_FLOOR})"),
        ));
    }
    if let Some(pid_max) = limits.pid_max
        && pid_max < KERNEL_FLOOR
    {
        facts.push(Fact::tripped(
            Level::Warn,
            format!("pid_max {pid_max} (below {KERNEL_FLOOR})"),
        ));
    }
    if let Some(threads) = limits.threads_max
        && threads < KERNEL_FLOOR
    {
        facts.push(Fact::tripped(
            Level::Warn,
            format!("threads-max {threads} (below {KERNEL_FLOOR})"),
        ));
    }
    facts
}

/// The cgroup task count against its cap: a finite cap is checked for a low floor and for usage.
fn tasks(current: u64, max: Option<Limit>) -> Fact {
    match max {
        Some(Limit::Value(max)) => capped(current, max),
        Some(Limit::Unlimited) => Fact::healthy(format!("{current}/unlimited tasks"), true),
        None => Fact::healthy(format!("{current} tasks"), true),
    }
}

fn capped(current: u64, max: u64) -> Fact {
    let floor = if max < CAP_FLOOR {
        Level::Warn
    } else {
        Level::Ok
    };
    let percent = current.saturating_mul(100).checked_div(max).unwrap_or(0);
    let usage = if percent >= FAIL_PERCENT {
        Level::Fail
    } else if percent >= WARN_PERCENT {
        Level::Warn
    } else {
        Level::Ok
    };
    let level = floor.max(usage);
    if level == Level::Ok {
        return Fact::healthy(format!("{current}/{max} tasks"), true);
    }
    let mut why = Vec::new();
    if floor != Level::Ok {
        why.push(format!("cap below {CAP_FLOOR}"));
    }
    if usage != Level::Ok {
        why.push(format!("{percent}%"));
    }
    Fact::tripped(level, format!("pids {current}/{max} ({})", why.join(", ")))
}

/// The raw numbers under `limits` in `--json`. A key is omitted when its file could not be read,
/// and an unlimited cap is `null`.
#[must_use]
pub(super) fn limits_json(limits: &ProcessLimits) -> Value {
    let entries = [
        (
            "cgroup",
            limits.cgroup.as_deref().map(|cgroup| json!(cgroup)),
        ),
        (
            "pids_current",
            limits.pids_current.map(|count| json!(count)),
        ),
        ("pids_max", limits.pids_max.map(limit_json)),
        (
            "pids_events_max",
            limits.pids_events_max.map(|count| json!(count)),
        ),
        ("nproc_soft", limits.nproc_soft.map(limit_json)),
        ("nofile_soft", limits.nofile_soft.map(limit_json)),
        ("pid_max", limits.pid_max.map(|value| json!(value))),
        ("threads_max", limits.threads_max.map(|value| json!(value))),
    ];
    Value::Object(
        entries
            .into_iter()
            .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value)))
            .collect(),
    )
}

fn limit_json(limit: Limit) -> Value {
    match limit {
        Limit::Unlimited => Value::Null,
        Limit::Value(value) => json!(value),
    }
}

#[cfg(test)]
mod tests {
    use super::{REMEDY, check, limits_json};
    use crate::host::{Limit, ProcessLimits};

    /// A host with healthy numbers everywhere; each test overrides the fact it probes.
    fn healthy() -> ProcessLimits {
        ProcessLimits {
            cgroup: Some("/user.slice/user-1000.slice/user@1000.service".to_owned()),
            pids_current: Some(312),
            pids_max: Some(Limit::Value(20863)),
            pids_events_max: Some(0),
            nproc_soft: Some(Limit::Unlimited),
            nofile_soft: Some(Limit::Value(1_048_576)),
            pid_max: Some(4_194_304),
            threads_max: Some(4_194_304),
        }
    }

    fn detail(limits: &ProcessLimits) -> String {
        check(limits).detail
    }

    #[test]
    fn a_healthy_host_is_one_plain_line_with_no_remedy() {
        let row = check(&healthy());
        assert!(row.ok && !row.warn, "{row:?}");
        assert_eq!(row.detail, "312/20863 tasks · nofile 1048576");
        assert_eq!(row.next, None);
    }

    #[test]
    fn a_cap_below_the_floor_warns_and_names_only_the_tripped_facts() {
        let mut limits = healthy();
        limits.pids_max = Some(Limit::Value(1351));
        limits.nproc_soft = Some(Limit::Value(1351));
        let row = check(&limits);
        assert!(row.ok && row.warn, "a warning never fails the row: {row:?}");
        assert_eq!(
            row.detail,
            "pids 312/1351 (cap below 2048) · nproc soft 1351 (below 2048)"
        );
        assert_eq!(row.next.as_deref(), Some(REMEDY));
    }

    #[test]
    fn usage_at_eighty_percent_warns_and_below_it_stays_healthy() {
        let mut limits = healthy();
        limits.pids_max = Some(Limit::Value(4096));
        limits.pids_current = Some(3300);
        assert_eq!(detail(&limits), "pids 3300/4096 (80%)");
        assert!(check(&limits).warn);

        limits.pids_current = Some(3200);
        assert_eq!(detail(&limits), "3200/4096 tasks · nofile 1048576");
        assert!(!check(&limits).warn);
    }

    #[test]
    fn usage_at_ninety_five_percent_fails_and_is_counted() {
        let mut limits = healthy();
        limits.pids_max = Some(Limit::Value(4096));
        limits.pids_current = Some(3900);
        let row = check(&limits);
        assert!(!row.ok, "a failing row is counted: {row:?}");
        assert!(!row.warn, "a failure is not a warning: {row:?}");
        assert_eq!(row.detail, "pids 3900/4096 (95%)");
        assert_eq!(row.next.as_deref(), Some(REMEDY));
    }

    #[test]
    fn a_refused_spawn_counter_warns_only_when_positive() {
        let mut limits = healthy();
        limits.pids_events_max = Some(46211);
        assert_eq!(detail(&limits), "46211 refusals since the cgroup started");
        assert!(check(&limits).warn);
    }

    #[test]
    fn a_low_nofile_or_kernel_ceiling_warns_and_an_unlimited_cap_never_trips() {
        let mut limits = healthy();
        limits.nofile_soft = Some(Limit::Value(512));
        limits.pid_max = Some(16384);
        assert_eq!(
            detail(&limits),
            "nofile soft 512 (below 1024) · pid_max 16384 (below 32768)"
        );

        let mut unlimited = healthy();
        unlimited.pids_max = Some(Limit::Unlimited);
        unlimited.nproc_soft = Some(Limit::Unlimited);
        assert_eq!(detail(&unlimited), "312/unlimited tasks · nofile 1048576");
        assert!(!check(&unlimited).warn);
    }

    #[test]
    fn unreadable_facts_never_fail_the_row() {
        let row = check(&ProcessLimits::default());
        assert!(row.ok && !row.warn, "{row:?}");
        assert_eq!(row.detail, "host limits not readable");
        assert_eq!(row.next, None);
    }

    #[test]
    fn json_limits_omit_unreadable_keys_and_render_unlimited_as_null() {
        let mut limits = healthy();
        limits.pids_max = Some(Limit::Unlimited);
        limits.threads_max = None;
        let value = limits_json(&limits);
        assert_eq!(value["pids_max"], serde_json::Value::Null);
        assert_eq!(value["pids_current"], 312);
        assert_eq!(value["nofile_soft"], 1_048_576);
        assert!(value.get("threads_max").is_none(), "{value}");
        assert_eq!(value["cgroup"], limits.cgroup.clone().unwrap_or_default());
    }
}
