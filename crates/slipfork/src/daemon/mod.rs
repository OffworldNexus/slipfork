//! The single per-user daemon: `<runtime_dir>/daemon.sock`, NDJSON control, lifecycles, ingress.
//!
//! One `slipfork` binary is both the CLI and the daemon (`slipfork __daemon`). The daemon owns every
//! world under the invoking UID, relays boot progress as `event` frames, and reaches world pods only
//! through each world's `<pods>/control.sock` `Dial` request. No second socket exists.

mod boot;
mod client;
mod converge;
mod door;
mod frames;
mod handoff;
mod host;
mod identity;
pub(crate) mod image;
mod ingress;
pub(crate) mod lease;
mod lifecycle;
mod lock;
pub(crate) mod mount_source;
mod reboot;
mod reconcile;
mod rpc;
mod serving;
mod spawn;
pub(crate) mod store_choice;
mod view;
mod wire;

pub use client::{DaemonClient, DaemonError};
pub(crate) use door::install_term_handler;
pub(crate) use serving::Daemon;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

use slipfork_vcs::VcsWorkspace;
use slipfork_world::LedgerError;

use crate::world::HostEnv;

/// Wall clock for ledger timestamps; the daemon is a composition root.
pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// A typed control-plane failure rendered as an `error` frame with a bare message.
#[derive(Debug, Clone)]
pub(crate) struct Failure {
    code: &'static str,
    message: String,
    /// Container-runtime plumbing (the raw OS error), shown only under `-v`.
    runtime: Option<String>,
}

impl Failure {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            runtime: None,
        }
    }

    /// Attaches the raw OS error that only `-v` shows.
    #[must_use]
    pub(crate) fn with_runtime(mut self, runtime: Option<String>) -> Self {
        self.runtime = runtime;
        self
    }
}

/// One daemon startup failure; the CLI prints exactly one `next:` line.
#[derive(Debug)]
struct Startup {
    message: String,
    next: String,
}

impl Startup {
    fn new(message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            next: next.into(),
        }
    }
}

/// Runs the socket-activated `:80` handoff in this process; called from the composition root.
pub use handoff::{Mode as IngressMode, run as run_handoff};

/// `<runtime_dir>/daemon.sock`.
#[must_use]
pub fn socket_path(host: &HostEnv) -> PathBuf {
    host.runtime_dir.join("daemon.sock")
}

/// How this `__daemon` process starts: as the primary, or as the successor of a running daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    /// Takes the runtime lock, then binds `daemon.sock` once its ledger is open.
    Primary,
    /// A handover's spawn (`__daemon --successor <dev>:<ino>`): takes `daemon.sock` over by rename,
    /// but only while it still names the `(dev, ino)` the CLI observed.
    Successor((u64, u64)),
}

impl StartMode {
    /// Reads the hidden `--successor <dev>:<ino>` flag, which only a handover's spawn passes. A
    /// missing or malformed inode names no socket, so the successor declines.
    #[must_use]
    pub fn from_args(args: &[OsString]) -> Self {
        let Some(at) = args.iter().position(|arg| arg == "--successor") else {
            return Self::Primary;
        };
        let observed = args
            .get(at + 1)
            .and_then(|arg| arg.to_str())
            .and_then(parse_inode)
            .unwrap_or((0, 0));
        Self::Successor(observed)
    }
}

fn parse_inode(text: &str) -> Option<(u64, u64)> {
    let (dev, ino) = text.split_once(':')?;
    Some((dev.parse().ok()?, ino.parse().ok()?))
}

/// Runs the daemon in this process; returns only when startup fails.
pub fn run(
    host: HostEnv,
    vcs: Arc<dyn VcsWorkspace>,
    mode: StartMode,
    mounts: mount_source::MountSource,
    term: &'static AtomicBool,
) -> ExitCode {
    match Daemon::start(host, vcs, mode, mounts, term) {
        Ok(Some(daemon)) => {
            daemon.serve();
            ExitCode::SUCCESS
        }
        Ok(None) => ExitCode::SUCCESS,
        Err(startup) => {
            report(&startup);
            ExitCode::FAILURE
        }
    }
}

fn report(startup: &Startup) {
    eprintln!("error: {}", startup.message);
    eprintln!("next: {}", startup.next);
}

/// Maps a ledger open refusal to the daemon's one startup line and one `next:` remedy.
fn startup_ledger(error: LedgerError) -> Startup {
    match error {
        LedgerError::SchemaNewer { version } => Startup::new(
            format!("state.db was written by a newer slipfork (migration {version})"),
            "upgrade slipfork",
        ),
        LedgerError::WriterBusy => Startup::new(
            "another slipfork daemon holds the ledger writer lock",
            "stop the other slipfork daemon",
        ),
        other => Startup::new(
            format!(
                "open the world ledger: {}",
                other.to_string().lines().next().unwrap_or_default()
            ),
            "check that the state directory is writable",
        ),
    }
}
