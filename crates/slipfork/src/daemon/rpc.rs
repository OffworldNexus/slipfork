//! Small world-control helpers: liveness probes and one typed request/reply call.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;
use slipfork_world::WorldName;
use slipfork_world::control::{self, Request};

use crate::world::{SuperviseArgs, WorldHeads};

/// Longest a reply may take; a real pod restart can exceed the old five seconds.
const REPLY_TIMEOUT: Duration = Duration::from_secs(300);

/// Stable registry key: the project path exactly as the client sent it.
pub(super) fn key_of(project: &Path) -> String {
    project.to_string_lossy().into_owned()
}

pub(super) fn pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

pub(super) fn world_answers(pods_dir: &Path) -> bool {
    control::control_socket_path(pods_dir)
        .ok()
        .is_some_and(|path| UnixStream::connect(path).is_ok())
}

/// Every running supervisor, keyed by world name, from one `/proc/*/cmdline` walk.
///
/// Only a `__supervise` whose `--heads` names this runtime's heads file for its world is kept,
/// so a stale or sibling world can never adopt another process group.
pub(super) fn scan_supervisors(runtime_dir: &Path) -> BTreeMap<String, u32> {
    let mut supervisors = BTreeMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return supervisors;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(cmdline) = fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let argv: Vec<OsString> = cmdline
            .split(|byte| *byte == 0)
            .filter(|arg| !arg.is_empty())
            .map(|arg| OsString::from_vec(arg.to_vec()))
            .collect();
        let Some(args) = SuperviseArgs::from_cmdline(&argv) else {
            continue;
        };
        let Ok(world) = WorldName::parse(&args.world) else {
            continue;
        };
        if args.heads != WorldHeads::path(runtime_dir, &world) {
            continue;
        }
        supervisors.entry(args.world).or_insert(pid);
    }
    supervisors
}

/// Sends one request to `<pods>/control.sock` and returns its `ok` payload.
pub(super) fn world_call(pods_dir: &Path, request: &Request) -> Result<Value, String> {
    control::request_within(pods_dir, request, REPLY_TIMEOUT).map_err(|error| error.to_string())
}
