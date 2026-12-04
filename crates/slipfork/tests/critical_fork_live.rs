//! Protected live journey for `slipfork fork` and `slipfork drop`.
//!
//! A real Btrfs scratch project (`SLIPFORK_TEST_ROOT`), a real daemon, and a real `crun` world
//! running the shipped eight-component demo (`support/demo`): PostgreSQL, Valkey, two S3 buckets
//! behind one native server, the `backend` image (FastAPI under `uvicorn --reload` for `api` plus
//! the `worker`), the SvelteKit `frontend` image (`vite dev` behind `arg VITE_CDN_URL`), and the
//! OCI `mailpit` service. A fork must reuse every sealed parent `image` subvolume (`cached`, no
//! Dockerfile re-evaluation), re-sync nothing (`uv sync`/`pnpm install`/`*:pre-deploy` stay
//! `up to date`), snapshot every resource clone after one `<5ms` direct-TCP pre-fork `CHECKPOINT`,
//! survive live PG/Valkey/S3 writes, and keep Slipfork's own CoW snapshot `< 500ms` while the full
//! 8-pod spawn-to-first-`200` median stays `< 8.0s` (measured `~5.5s` on the 4-vCPU droplet)
//! giving 2-vCPU GitHub Actions loop-Btrfs headroom (one discarded warm-up + three samples).
//! Every missing host capability FAILS CLOSED.

use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use sea_orm::sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sea_orm::{ConnectionTrait, SqlxSqliteConnector};
use sha2::{Digest, Sha256};
use slipfork_ingress::IngressHandoff;
use slipfork_world::{
    BtrfsEngine, Dirtiness, ForkLedger, ForkName, ResourceKind, STORE_DIR, StoreLayout,
    WorldEngine, WorldName, WorldState, is_subvolume_path,
};

const BTRFS_SUPER_MAGIC: u64 = 0x9123_683E;
const TMPFS_MAGIC: u64 = 0x0102_1994;

/// Both journeys own the one daemon socket and the `demo` world name, so this binary serialises
/// them instead of letting two labs race on `XDG_RUNTIME_DIR`.
static LAB_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

const S3_ACCESS: &str = "slipfork";
const S3_SECRET: &str = "slipfork-demo-s3";
const S3_REGION: &str = "us-east-1";
const S3_DATE: &str = "20260101";
const S3_AMZ_DATE: &str = "20260101T000000Z";

fn fail_closed(message: &str) -> ! {
    panic!("fail closed: {message}");
}

fn fs_magic(path: &Path) -> u64 {
    let Ok(file) = fs::File::open(path) else {
        return 0;
    };
    // SAFETY: `statfs` is plain-old-data and the descriptor stays live across the call.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: the kernel writes one `statfs` through the valid pointer.
    let ret = unsafe { libc::fstatfs(file.as_raw_fd(), &mut stat) };
    if ret == 0 { stat.f_type as u64 } else { 0 }
}

fn mount_store_for(path: &Path) -> PathBuf {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").expect("read /proc/self/mountinfo");
    let mut best: Option<(PathBuf, usize)> = None;
    for line in mountinfo.lines() {
        let Some((head, _)) = line.split_once(" - ") else {
            continue;
        };
        let Some(raw) = head.split_ascii_whitespace().nth(4) else {
            continue;
        };
        let mount = unmangle(raw);
        if canonical.starts_with(&mount) {
            let depth = mount.components().count();
            if best.as_ref().is_none_or(|(_, prev)| depth >= *prev) {
                best = Some((mount, depth));
            }
        }
    }
    best.map_or_else(|| PathBuf::from("/"), |(mount, _)| mount)
        .join(STORE_DIR)
}

fn unmangle(raw: &str) -> PathBuf {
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

fn require_tool(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| fail_closed(&format!("`{name}` is missing; install it and retry")))
}

fn require_registry_egress() {
    let address = ("registry-1.docker.io", 443)
        .to_socket_addrs()
        .ok()
        .and_then(|mut addresses| addresses.next());
    let Some(address) = address else {
        fail_closed(
            "docker.io does not resolve.\nnext: connect the host to the network, then retry",
        );
    };
    assert!(
        TcpStream::connect_timeout(&address, Duration::from_secs(5)).is_ok(),
        "fail closed: no registry egress to registry-1.docker.io:443.\nnext: connect the host to the network, then retry"
    );
}

fn wait_until(mut condition: impl FnMut() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A per-run token so an inserted image instruction always changes the step digest; a constant
/// `RUN true` would report `cached` on the second identical test run.
fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

use lab_daemons::{LabDaemons, StopOnDrop};

#[path = "critical_fork/daemons.rs"]
mod daemons;
use daemons::*;
#[path = "critical_fork/wire.rs"]
mod wire;
use wire::*;
#[path = "critical_fork/lab.rs"]
mod lab;
use lab::*;
#[path = "critical_fork/fork_lab.rs"]
mod fork_lab;
use fork_lab::*;
#[path = "critical_fork/ancestry.rs"]
mod ancestry;
#[path = "critical_fork/drop_plan.rs"]
mod drop_plan;
#[path = "critical_fork/fork_boot.rs"]
mod fork_boot;
#[path = "critical_fork/fork_copy.rs"]
mod fork_copy;
#[path = "critical_fork/mismatch_and_rollback.rs"]
mod mismatch_and_rollback;
#[path = "critical_fork/publish.rs"]
mod publish;
#[path = "critical_fork/root_context.rs"]
mod root_context;

/// M3.123: a fork's prep frames and its merged `plan` frame share one denominator.
///
/// The renderer derives `[i/N]` from the plan's row positions, so `--json` must never expose a
/// narrower `total` on a prep frame: every planned row that echoes a counter uses the plan total.
fn assert_one_fork_denominator(frames: &[serde_json::Value], label: &str) {
    let plan = frames
        .iter()
        .find(|frame| frame["event"] == "plan")
        .unwrap_or_else(|| panic!("{label} must announce one plan: {frames:?}"));
    let rows = plan["rows"].as_array().expect("plan rows");
    let total = plan["total"].as_u64().expect("plan total");
    assert_eq!(
        total,
        u64::try_from(rows.len()).expect("plan rows fit u64"),
        "{label}: one merged total: {plan}"
    );
    assert!(
        total >= 5,
        "{label}: the fork plan is prep + world rows: {plan}"
    );
    for kind in ["fork", "git"] {
        assert!(
            rows.iter().any(|row| row["kind"] == kind),
            "{label}: `{kind}` prep row in the plan: {plan}"
        );
    }
    let mut echoed = 0;
    for frame in frames
        .iter()
        .filter(|frame| matches!(frame["event"].as_str(), Some("finished" | "up-to-date")))
    {
        let Some(step) = frame["step"].as_u64() else {
            continue;
        };
        let kind = frame["kind"].as_str().unwrap_or_default();
        let name = frame["name"].as_str().unwrap_or_default();
        let Some(position) = rows
            .iter()
            .position(|row| row["kind"] == kind && row["name"] == name)
        else {
            continue;
        };
        assert_eq!(
            step,
            u64::try_from(position).expect("row fits u64") + 1,
            "{label}: `{kind} {name}` must echo its merged plan position: {frame}"
        );
        assert_eq!(
            frame["total"].as_u64(),
            Some(total),
            "{label}: `{kind} {name}` must share the plan denominator: {frame}"
        );
        echoed += 1;
    }
    assert!(
        echoed >= 2,
        "{label}: the prep frames must echo the merged plan: {frames:?}"
    );
}

#[test]
fn fork_and_drop_a_live_world_without_leaving_snapshots() {
    let _guard = LAB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let lab = Lab::new();
    let (fork_project, fork_world) = fork_boot::phase(&lab);
    mismatch_and_rollback::phase(&lab, &fork_project, &fork_world);
}

/// M3.51.2 gate proof, independent of the long CoW journey: a fork that reaches `ready` but whose
/// registry `publish()` cannot persist must roll back atomically. On HEAD this leaks — `publish()`
/// fails *after* inserting the live entry and taking the supervisor child, so the old
/// `discard_fork` purged the tmpfs pods and unlinked the snapshots under two live pods. The
/// `/proc` scan below is the assertion that catches that leak.
#[test]
fn failed_fork_publish_rolls_back_without_leaking() {
    publish::body();
}

#[test]
fn fork_copies_a_plain_checkout_without_touching_it() {
    fork_copy::body();
}

#[test]
fn up_in_a_fork_registers_its_ancestry_and_fork_from_a_fork_succeeds() {
    ancestry::body();
}

#[test]
fn fork_adopts_a_root_context_image_cached_across_a_branch_switch() {
    root_context::body();
}

/// M3.133: `drop` is one two-row plan (`[1/2]`..`[2/2]`, one row per step) plus one verdict under
/// `NO_COLOR`, `--json` mirrors those steps, and an unreachable control plane surfaces one remedy.
#[test]
fn drop_prints_one_two_row_plan_and_json_mirrors_it() {
    drop_plan::body();
}

/// `daemon_pid`'s exact-runtime selection, unit-tested over REAL spawned processes: each fixture is
/// a live `sh` whose argv carries `__daemon` and whose environment names one runtime, as a daemon's.
#[cfg(test)]
#[path = "critical_fork/daemon_pid_selection.rs"]
mod daemon_pid_selection;
