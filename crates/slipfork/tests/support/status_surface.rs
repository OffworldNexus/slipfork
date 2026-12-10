//! Shared fixtures for the `status_surface_*` suites: the renderer helpers, the real-binary runner,
//! and the `doctor` probes. Nothing here mocks: every helper runs real code or real processes.
#![allow(dead_code)]

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use slipfork::boot::outer_widths;
use slipfork::status::{self};
use slipfork::ui::report::Row;
use slipfork::ui::report::visible_width;

#[path = "live_lab.rs"]
#[allow(dead_code)]
mod live_lab;
#[allow(unused_imports)]
pub use live_lab::host_scratch;

pub const ANSI: &str = "\u{1b}[";

/// Measures the outer kind and target columns over the complete planned row set.
pub fn plan_widths(rows: &[&Row]) -> slipfork::boot::OuterWidths {
    let rows: Vec<(String, String)> = rows
        .iter()
        .map(|row| {
            (
                row.keyword.clone().unwrap_or_default(),
                row.target.clone().unwrap_or_default(),
            )
        })
        .collect();
    outer_widths(&rows)
}

/// The visible column index where `needle` starts on one rendered row.
pub fn column_start(line: &str, needle: &str) -> usize {
    let byte = line
        .find(needle)
        .unwrap_or_else(|| panic!("`{needle}` missing from `{line}`"));
    visible_width(&line[..byte])
}

pub fn isolated(root: &Path, args: &[&str]) -> Output {
    isolated_in(root, root, args)
}

/// Like [`isolated`], but runs from `cwd` instead of the scratch `root`.
pub fn isolated_in(root: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("NO_COLOR", "1")
        .output_explained(SLIPFORK_HINT)
}

pub fn reply(value: Value) -> slipfork::ps::PsReply {
    status::parse(&value).expect("the fabricated payload follows the ps schema")
}

pub fn demo_reply() -> slipfork::ps::PsReply {
    reply(json!({
        "worlds": [{
            "project": "/home/me/projects/demo",
            "path": "/home/me/projects/demo",
            "world": "demo",
            "url": "http://demo.localhost",
            "started_at_ms": 1_000_000_000,
            "supervisor_pid": 11,
            "alive": true,
            "booting": false,
            "services": [
                { "id": "api", "kind": "service", "running": true, "port": 8000,
                  "routes": [{ "prefix": "/api", "port": 8000, "mode": "preserve" }] },
                { "id": "worker", "kind": "service", "running": true },
                { "id": "front", "kind": "service", "running": true, "port": 5173,
                  "routes": [{ "prefix": "/", "port": 5173, "mode": "preserve" }] },
                { "id": "mailpit", "kind": "service", "running": true, "port": 8025,
                  "routes": [{ "prefix": "/", "port": 8025, "mode": "preserve",
                               "domain": "mail" }] },
                { "id": "pg", "kind": "postgres", "running": true, "port": 5432, "version": "18",
                  "databases": ["app_db"] },
                { "id": "cache", "kind": "valkey", "running": true, "port": 6379, "version": "7" },
                { "id": "uploads", "kind": "s3", "running": true, "port": 8333, "policy": "private" },
                { "id": "assets", "kind": "s3", "running": true, "port": 8333, "policy": "public-read", "cdn": "assets-cdn" }
            ],
            "forks": [{
                "project": "/home/me/projects/demo/.forks/feat-auth",
                "path": "/home/me/projects/demo/.forks/feat-auth",
                "world": "feat-auth--demo",
                "fork": "feat-auth",
                "url": "http://feat-auth--demo.localhost",
                "started_at_ms": 1_000_000_500,
                "supervisor_pid": 12,
                "alive": true,
                "booting": false,
                "services": [
                    { "id": "api", "kind": "service", "running": true, "port": 8000,
                      "routes": [{ "prefix": "/api", "port": 8000, "mode": "preserve" }] }
                ]
            }]
        }]
    }))
}

pub fn row_count(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            line.starts_with("  ✓") || line.starts_with("  ✗") || line.starts_with("  ⚠")
        })
        .count()
}

pub fn next_count(text: &str) -> usize {
    text.lines()
        .filter(|line| line.trim_start().starts_with("next:"))
        .count()
}

pub fn userns_ok() -> bool {
    Command::new("/usr/bin/unshare")
        .arg("--user")
        .arg("/usr/bin/true")
        .output()
        .is_ok_and(|output| output.status.success())
}
