//! Process limits through the shipped binary: the `Process limits` doctor row against this host's
//! real cgroup and rlimits, and the friendly spawn error under a real `RLIMIT_NPROC`.
//!
//! Every assertion drives `slipfork`. The host's limits are never changed: the low limit is set
//! by one `sh` that exists only for the test, and that `sh` execs the binary.

#[path = "support/spawn.rs"]
mod spawn;
use crate::spawn::SpawnExplained;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;
use live_lab::{RunRoot, host_scratch};

use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

const ANSI: &str = "\u{1b}[";
const OUT_OF_SLOTS: &str = "the host ran out of process slots";
const RAW_ERRNO: &str = "Resource temporarily unavailable";

/// A lab with a `~/demo` project and an isolated runtime, state, and config directory.
fn lab() -> RunRoot {
    host_scratch(
        "doctor-process-limits",
        &["home/demo", "run", "state", "config"],
    )
}

/// The `slipfork` binary run from the lab project with the lab's isolated XDG directories.
fn slipfork(root: &RunRoot, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_slipfork"));
    command
        .args(args)
        .current_dir(root.join("home/demo"))
        .env("HOME", root.join("home"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env_remove("NO_COLOR")
        .stdin(Stdio::null());
    command
}

/// The unified cgroup v2 path of this test process, which the child binary shares.
fn own_cgroup() -> String {
    fs::read_to_string("/proc/self/cgroup")
        .expect("read /proc/self/cgroup")
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .expect("a cgroup v2 unified line")
        .trim()
        .to_owned()
}

/// One file of a cgroup, read as trimmed text.
fn cgroup_file(cgroup: &str, name: &str) -> Option<String> {
    let path = Path::new("/sys/fs/cgroup")
        .join(cgroup.trim_start_matches('/'))
        .join(name);
    fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_owned())
}

/// This process's soft rlimit for `resource`.
fn soft_limit(resource: libc::c_int) -> u64 {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `getrlimit(2)` writes only into `limit`, which lives across the call.
    let status = unsafe { libc::getrlimit(resource as _, &mut limit) };
    assert_eq!(status, 0, "getrlimit must succeed");
    limit.rlim_cur
}

/// The JSON value a soft rlimit takes in `limits`: `null` when it is unlimited.
fn expected_limit(soft: u64) -> Value {
    if soft == libc::RLIM_INFINITY {
        Value::Null
    } else {
        Value::from(soft)
    }
}

#[test]
fn the_process_limits_row_reads_this_hosts_cgroup_and_limits() {
    let root = lab();
    let cgroup = own_cgroup();

    let json = slipfork(&root, &["doctor", "--json"]).output_explained("run doctor --json");
    let text = String::from_utf8_lossy(&json.stdout).into_owned();
    assert!(!text.contains(ANSI), "--json stays plain: {text}");
    let value: Value = serde_json::from_str(&text).expect("doctor --json is one object");
    let checks = value["checks"].as_array().expect("checks is an array");
    assert_eq!(checks.len(), 5, "{value}");
    let row = &checks[4];
    assert_eq!(row["name"], "Process limits", "the row is last: {value}");
    assert!(row["warn"].is_boolean(), "warn rides on this row: {row}");
    if row["warn"] == true {
        assert_eq!(row["ok"], true, "a warning never fails the row: {row}");
    }
    let limits = &row["limits"];
    // The row names the tightest finite cap above this process, else its own directory: always
    // this process's cgroup or one of its ancestors.
    let reported = limits["cgroup"].as_str().expect("the cgroup is a string");
    assert!(
        cgroup.starts_with(reported),
        "{reported} is not on {cgroup}: {limits}"
    );
    assert!(
        limits["pids_current"]
            .as_u64()
            .is_some_and(|count| count >= 1),
        "this process is a task of its own cgroup: {limits}"
    );
    match cgroup_file(reported, "pids.max").as_deref() {
        Some("max") => assert!(limits["pids_max"].is_null(), "{limits}"),
        Some(cap) => assert_eq!(
            limits["pids_max"],
            Value::from(cap.parse::<u64>().expect("a numeric pids.max")),
            "{limits}"
        ),
        None => assert!(limits.get("pids_max").is_none(), "{limits}"),
    }
    assert_eq!(
        limits["nproc_soft"],
        expected_limit(soft_limit(libc::RLIMIT_NPROC as libc::c_int)),
        "{limits}"
    );
    assert_eq!(
        limits["nofile_soft"],
        expected_limit(soft_limit(libc::RLIMIT_NOFILE as libc::c_int)),
        "{limits}"
    );
    let pid_max = fs::read_to_string("/proc/sys/kernel/pid_max").expect("pid_max is readable");
    assert_eq!(
        limits["pid_max"],
        Value::from(pid_max.trim().parse::<u64>().expect("numeric pid_max")),
        "{limits}"
    );

    let plain = slipfork(&root, &["doctor"]).output_explained("run doctor");
    let plain_text = String::from_utf8_lossy(&plain.stdout).into_owned();
    assert!(
        !plain_text.contains(ANSI),
        "a pipe stays plain: {plain_text:?}"
    );
    let rows: Vec<&str> = plain_text
        .lines()
        .filter(|line| {
            line.starts_with("  ")
                && line
                    .trim_start()
                    .chars()
                    .next()
                    .is_some_and(|mark| "✓⚠✗".contains(mark))
        })
        .collect();
    assert_eq!(rows.len(), 5, "five table rows: {plain_text}");
    assert!(
        rows[4].contains("Process limits"),
        "the row prints last: {plain_text}"
    );
}

/// Runs `slipfork <args>` with the caller's `ulimit -u 1` in front, so every later fork fails.
///
/// The limit exists only in this `sh`, which execs the binary; the host's own limits never move.
fn under_one_task(root: &RunRoot, args: &[&str]) -> Output {
    // `bash`, not `sh`: Debian's `sh` is dash, which has no `ulimit -u`.
    let mut command = Command::new("bash");
    command
        .arg("-c")
        .arg("ulimit -u 1 && exec \"$0\" \"$@\"")
        .arg(env!("CARGO_BIN_EXE_slipfork"))
        .args(args)
        .current_dir(root.join("home/demo"))
        .env("HOME", root.join("home"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env_remove("NO_COLOR")
        .stdin(Stdio::null());
    command.output_explained("run the binary under a one-task limit")
}

/// Needs a user session: root ignores `RLIMIT_NPROC`, so under root `ulimit -u 1` cannot refuse a
/// fork. Under root the test prints one line saying so and returns without asserting.
#[test]
fn a_spawn_refused_for_want_of_a_slot_prints_one_friendly_line() {
    // SAFETY: `geteuid(2)` only reads this process's credentials.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipping the friendly-error recipe: root ignores RLIMIT_NPROC");
        return;
    }
    let root = lab();

    // `gc` is the read-only verb that auto-starts the daemon; `ps` answers without one.
    let plain = under_one_task(&root, &["gc", "--dry-run"]);
    let stderr = String::from_utf8_lossy(&plain.stderr).into_owned();
    assert!(!plain.status.success(), "{stderr}");
    assert!(
        stderr.contains(&format!("error: {OUT_OF_SLOTS}")),
        "the friendly line names the slots: {stderr}"
    );
    assert!(stderr.contains("next: slipfork doctor"), "{stderr}");
    // The cgroup is at about 1% of its cap, so the line names the per-user limit, not its numbers.
    assert!(
        stderr.contains("the per-user process limit was reached"),
        "an unsaturated cgroup is not named: {stderr}"
    );
    assert!(
        !stderr.contains(" pids "),
        "no cgroup numbers when unsaturated: {stderr}"
    );
    assert!(!stderr.contains(RAW_ERRNO), "no raw errno line: {stderr}");
    assert!(
        !stderr.contains(ANSI),
        "piped errors stay plain: {stderr:?}"
    );

    let json = under_one_task(&root, &["gc", "--dry-run", "--json"]);
    let value: Value =
        serde_json::from_slice(&json.stdout).expect("a failure is one JSON object on stdout");
    assert_eq!(value["error"]["code"], "out-of-process-slots", "{value}");
    assert!(
        value["error"]["message"]
            .as_str()
            .is_some_and(|message| message.starts_with(OUT_OF_SLOTS)),
        "{value}"
    );
    assert_eq!(value["error"]["next"], "slipfork doctor", "{value}");
    assert!(
        value["error"]["message"]
            .as_str()
            .is_some_and(
                |message| message.ends_with("the per-user process limit was reached")
                    && !message.contains(" pids ")
            ),
        "the JSON message names the generic limit: {value}"
    );
    assert!(
        !String::from_utf8_lossy(&json.stdout).contains(RAW_ERRNO),
        "no raw errno in --json: {value}"
    );

    // `-v` moves the raw OS error onto the `runtime:` row; the plain run above never shows it.
    assert!(
        !stderr.contains("runtime:") && !stderr.contains("os error"),
        "the plain run hides the raw OS error: {stderr}"
    );
    let verbose = under_one_task(&root, &["-v", "gc", "--dry-run"]);
    let verbose_stderr = String::from_utf8_lossy(&verbose.stderr).into_owned();
    assert!(
        verbose_stderr.contains(&format!("runtime: {RAW_ERRNO} (os error 11)")),
        "-v names the raw OS error on the runtime row: {verbose_stderr}"
    );
    assert!(
        verbose_stderr.contains(&format!("error: {OUT_OF_SLOTS}")),
        "-v keeps the friendly line: {verbose_stderr}"
    );
    // The `runtime:` row sits between the friendly line and its one `next:`, and stays plain.
    let runtime_at = verbose_stderr.find("runtime:").unwrap_or(usize::MAX);
    let next_at = verbose_stderr.find("next:").unwrap_or(0);
    assert!(
        runtime_at < next_at,
        "the runtime row comes before next: {verbose_stderr}"
    );
    assert!(
        !verbose_stderr.contains(ANSI),
        "-v stays plain under a pipe: {verbose_stderr:?}"
    );

    // `--json` never carries the runtime row, even under `-v`.
    let verbose_json = under_one_task(&root, &["-v", "gc", "--dry-run", "--json"]);
    let verbose_value: Value =
        serde_json::from_slice(&verbose_json.stdout).expect("a failure is one JSON object");
    assert!(
        verbose_value["error"].get("runtime").is_none(),
        "--json has no runtime key: {verbose_value}"
    );
    assert!(
        !String::from_utf8_lossy(&verbose_json.stdout).contains("os error"),
        "--json hides the raw OS error even under -v: {verbose_value}"
    );
}
