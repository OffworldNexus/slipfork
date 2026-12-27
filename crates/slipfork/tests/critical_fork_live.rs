//! Protected live journey for `slipfork fork` and `slipfork drop`.
//!
//! A real Btrfs scratch project (`SLIPFORK_TEST_ROOT`), a real daemon, and a real `crun` world
//! running the shipped eight-component demo (`support/demo`): PostgreSQL, Valkey, two S3 buckets
//! behind one native server, the `backend` image (FastAPI under `uvicorn --reload` for `api` plus
//! the `worker`), the SvelteKit `frontend` image (`vite dev` behind `arg VITE_CDN_URL`), and the
//! OCI `mailpit` service. A fork must reuse every sealed parent `image` subvolume (`cached`, no
//! Dockerfile re-evaluation), re-sync nothing (`uv sync`/`pnpm install`/`*:pre-deploy` stay
//! `up to date`), snapshot every resource clone after one `<5ms` direct-TCP pre-fork `CHECKPOINT`,
//! survive live PG/Valkey/S3 writes, and stay a Btrfs snapshot (never a copy) whose cost does not
//! scale with the checkout while the full 8-pod spawn-to-first-`200` median is asserted `< 15.0s`
//! (measured median `~6-7s` on the 4-vCPU dev VM; app start-up dominates, not the clone; one
//! discarded warm-up + three samples).
//! Every missing host capability FAILS CLOSED.

#[path = "support/spawn.rs"]
mod spawn;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use sea_orm::sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sea_orm::{ConnectionTrait, SqlxSqliteConnector};
use sha2::{Digest, Sha256};
use slipfork_ingress::IngressHandoff;
use slipfork_world::{
    BtrfsEngine, Dirtiness, ForkLedger, ForkName, ResourceKind, StoreLayout, WorldEngine,
    WorldName, WorldState, is_subvolume_path,
};

/// Both journeys own the one daemon socket and the `demo` world name, so this binary serialises
/// them instead of letting two labs race on `XDG_RUNTIME_DIR`.
static LAB_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

const S3_ACCESS: &str = "slipfork";
const S3_SECRET: &str = "slipfork-demo-s3";
const S3_REGION: &str = "us-east-1";
const S3_DATE: &str = "20260101";
const S3_AMZ_DATE: &str = "20260101T000000Z";

/// A per-run token so an inserted image instruction always changes the step digest; a constant
/// `RUN true` would report `cached` on the second identical test run.
fn unique_suffix() -> String {
    format!("{}-{}", std::process::id(), nanos())
}

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

use live_lab::{
    fail_closed, init_git, mount_store_for, nanos, require_btrfs_and_tmpfs,
    require_registry_egress, require_tool, wait_until,
};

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
#[path = "critical_fork/fork_cost.rs"]
mod fork_cost;
#[path = "critical_fork/mismatch_and_rollback.rs"]
mod mismatch_and_rollback;
#[path = "critical_fork/owners.rs"]
mod owners;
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

/// The project's `.forks` folder is parked inside the project (a rename cannot cross the project's
/// subvolume) and replaced by a link out of the project: `fork` refuses it with a `next:` line, and
/// nothing is written beyond the link. The folder is moved back afterwards.
fn refuse_a_linked_forks_folder(lab: &Lab) {
    let parked = lab.project.join("forks-parked");
    let target = lab
        .project
        .parent()
        .expect("scratch root")
        .join("forks-link-target");
    fs::create_dir_all(&target).expect("the folder the link names");
    fs::rename(lab.project.join(".forks"), &parked).expect("set the forks folder aside");
    std::os::unix::fs::symlink(&target, lab.project.join(".forks"))
        .expect("link the forks folder out");
    let refused = lab.run(&["fork", "feat-linked"]);
    assert!(
        !refused.status.success(),
        "a linked `.forks` refuses the fork"
    );
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("next: remove the link at"), "{stderr}");
    assert_eq!(
        fs::read_dir(&target).expect("list the link target").count(),
        0,
        "nothing is written beyond the link"
    );
    fs::remove_file(lab.project.join(".forks")).expect("drop the link");
    fs::rename(&parked, lab.project.join(".forks")).expect("restore the forks folder");
    fs::remove_dir(&target).expect("remove the empty target");
}

#[test]
fn fork_and_drop_a_live_world_without_leaving_snapshots() {
    let _guard = LAB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let lab = Lab::new();
    let (fork_project, fork_world) = fork_boot::phase(&lab);
    refuse_a_linked_forks_folder(&lab);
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

/// The fork is a CoW Btrfs subvolume whose cost does not grow with the checkout. The check is a
/// ratio of two fork costs, never a wall-clock budget (see `fork_cost`).
#[test]
fn fork_is_a_cow_snapshot_whose_cost_does_not_scale_with_the_checkout() {
    fork_cost::body();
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

/// Fork identities (`specs/02` §5, `specs/03` §7.7): owned paths are locked in a fork, an identity
/// unlocks only the paths it owns, the lock comes back after a host `git switch`, and host git never
/// runs what a world planted in `.git`.
#[test]
fn owned_paths_are_locked_in_a_fork_and_only_their_identities_unlock_them() {
    let _guard = LAB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    owners::body();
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
