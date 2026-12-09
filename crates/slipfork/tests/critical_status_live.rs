//! Live lab journey: a real world's services, ports, and routes through `status` and `ps`, plus the
//! append-only PTY boot narrative, orphaned-pod reconcile, and zero-escape plain paths.
//!
//! Builds a real Btrfs subvolume world from a `Forkfile`, boots it with `slipfork up` on a real
//! `openpty` PTY, and asserts the shipped append-only contract: completed rows are ordinary
//! newline-terminated scrollback lines, only the one status line uses `\r` + `ESC[2K`, and no
//! `DECSTBM`/`ESC[r`/`ESC[{row};1H`/DSR/alt-screen bytes exist anywhere. A second journey edits the
//! `Forkfile`, proves the undeclared pod is yellow `orphaned`, then reaps it with `slipfork up`.
//! The lab is opt-in: without `SLIPFORK_TEST_ROOT` the test fails closed with the exact remedy.

use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[path = "support/pty.rs"]
mod pty;
#[path = "support/spawn.rs"]
mod spawn;

// This suite only needs `stop`; `assert_none_left` and `StopOnDrop` serve the other live suites.
#[allow(dead_code)]
#[path = "support/lab_daemons.rs"]
mod lab_daemons;
#[allow(dead_code)]
#[path = "support/live_lab.rs"]
mod live_lab;
use lab_daemons::LabDaemons;

use slipfork_world::control::{self, InitFrame, PROTOCOL_VERSION, Request};
use slipfork_world::{
    BtrfsEngine, Dirtiness, ForkLedger, STORE_DIR, StoreLayout, WorldEngine, WorldName,
    is_btrfs_path,
};

#[path = "critical_status/forkfiles.rs"]
mod forkfiles;
use forkfiles::*;
#[path = "critical_status/lab.rs"]
mod lab;
use lab::*;
#[path = "critical_status/contract.rs"]
mod contract;
use contract::*;
#[path = "critical_status/dead_service.rs"]
mod dead_service;
#[path = "critical_status/fork_rows.rs"]
mod fork_rows;
#[path = "critical_status/live_boot_cache.rs"]
mod live_boot_cache;
#[path = "critical_status/live_boot_dockerfile.rs"]
mod live_boot_dockerfile;
#[path = "critical_status/live_boot_hooks_logs.rs"]
mod live_boot_hooks_logs;
#[path = "critical_status/live_boot_narrative.rs"]
mod live_boot_narrative;
#[path = "critical_status/live_boot_panel.rs"]
mod live_boot_panel;
#[path = "critical_status/live_boot_status.rs"]
mod live_boot_status;
#[path = "critical_status/moved_checkout.rs"]
mod moved_checkout;
#[path = "critical_status/prompt.rs"]
mod prompt;

#[test]
fn ansi_split_bar_halves_measure_as_one_24_cell_run() {
    let styled = "\u{1b}[1;36m██████████████\u{1b}[0m\u{1b}[38;5;244m░░░░░░░░░░\u{1b}[0m";
    let panel =
        format!("\u{1b}[40;1H\u{1b}[2K⠋ [{styled}]  6/10  60% · Starting api… · 1.2s\u{1b}[K");
    let readable = plain(&panel);
    assert_eq!(bar_runs(&readable), vec![24]);
    assert_eq!(panel_fills(&readable), vec![(14, 6, 10)]);

    // The very first draw precedes the first `started` frame: `0/0` has no fill ratio to check.
    let empty = format!(
        "\u{1b}[40;1H\u{1b}[2K⠋ [{}]  0/0  0% · Booting demo · 0.0s",
        "░".repeat(24)
    );
    assert_eq!(panel_fills(&plain(&empty)), Vec::new());
}

#[test]
fn pty_helper_closes_the_slave_and_never_hangs() {
    // Plain disk, reaped on every exit path: the run owns the runtime and state folders.
    let _owner =
        live_lab::RunRoot::create_plain_at(PathBuf::from("/var/tmp"), "slipfork-pty-helper");
    let dir = _owner.to_path_buf();
    let env = LabEnv {
        runtime: dir.join("run"),
        state: dir.join("state"),
    };
    fs::create_dir_all(&env.runtime).expect("create the PTY scratch runtime");
    fs::create_dir_all(&env.state).expect("create the PTY scratch state");
    let began = Instant::now();
    let out = run_pty(&dir, &env, &["--help"], &[], None);
    let elapsed = began.elapsed();
    assert!(
        out.status.success(),
        "`slipfork --help` on a PTY must exit cleanly: {:?}",
        out.output
    );
    assert!(
        out.output.contains("slipfork"),
        "the PTY output must be captured: {:?}",
        out.output
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "the PTY reader must stop as soon as the child exits, took {elapsed:?}"
    );
}

#[test]
fn live_boots_once_paints_the_panel_reconciles_orphans_and_replays_logs() {
    let mut scratch = live_lab::RunRoot::create_at(test_root(), "status");
    let root = scratch.to_path_buf();
    let store_root = mount_store_for(&root);
    let env = LabEnv::isolated(&mut scratch);
    let suffix = unique_suffix();
    let project_name = format!("live-{suffix}");
    let world_id = project_name.clone();
    let project = root.join(&project_name);
    prepare(&project, &store_root, &world_id, SUITE_FORKFILE);
    let mut guard = WorldGuard {
        run: scratch,
        project: project.clone(),
        env: env.clone(),
        store_root,
        world: world_id.clone(),
        keep: false,
    };
    assert_socket_fits(&env, &format!("feat-stopped--{world_id}"));
    live_boot_panel::phase(&project, &env, &world_id, &mut guard);
    live_boot_status::phase(&project, &env, &world_id);
    live_boot_hooks_logs::phase(&project, &env);
    live_boot_dockerfile::phase(&project, &env);
    live_boot_narrative::phase(&project, &env);
    live_boot_cache::phase(&project, &env);
}

/// A world whose checkout moves to a second path with the same directory name is adopted exactly
/// once: `ps` never claims `stopped` while the daemon serves it, `status` has one entry, the URL
/// answers, `shell` names its missing target, and the one `checkout missing` remedy clears the row.
#[test]
fn live_moved_checkout_is_adopted_once_and_ps_never_lies() {
    moved_checkout::body();
}

#[test]
fn live_ps_keeps_live_and_stopped_fork_rows_when_the_root_world_is_down() {
    fork_rows::body();
}

#[test]
fn live_prompt_is_byte_identical_across_lifecycle_verbs() {
    prompt::body();
}

/// A crashed long-lived service must never yield `✓ Ready`.
///
/// `world_answers` only proves the control socket connects, so the canonical `ps` rows decide
/// health: the restart always fails with the exact `next:` remedy, and `up` must never report
/// Ready while a subsequent `ps` still shows the service down. `--json` must agree.
#[test]
fn live_up_never_reports_ready_for_a_dead_service() {
    dead_service::body();
}
