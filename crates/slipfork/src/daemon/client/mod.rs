//! The one thin client for `<runtime_dir>/daemon.sock`; it owns the daemon's lifetime.
//!
//! Every local verb connects here and nowhere else. When no daemon answers, the client spawns
//! `slipfork __daemon` detached and waits while that child lives for the socket. When an older
//! build answers, the connecting verb hands it over (`handover`); a read-only verb refuses.

mod call;
mod error;
mod handover;
mod notice;
mod pty;
mod unit;
mod wire;

pub use error::DaemonError;
pub use notice::ConnectNotice;

use std::fs;
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::os::fd::RawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};
use std::time::{Duration, Instant};

use serde_json::json;

use super::identity::{DaemonIdentity, StaleDaemon, Standing};
use super::socket_path;
use super::spawn::spawn_daemon;
use crate::world::HostEnv;

/// The longest a live, freshly spawned daemon may take to bind its socket. Readiness follows the
/// child: a daemon that exits sooner fails at once with its own remedy, so this bounds only a
/// child that is alive but hung. Measured worst start-to-bind under load is 21 s (M3.253); this is
/// 70 s, above three times that.
pub(super) const STARTUP_CEILING: Duration = Duration::from_secs(70);
/// How often a waiting client re-checks the socket and the spawned child.
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// How long a failed exchange waits for a watched child to exit and report its own startup error.
const EXIT_GRACE: Duration = Duration::from_secs(1);
/// How often the live `starting daemon` line redraws on a terminal.
const LINE_INTERVAL: Duration = Duration::from_millis(200);

/// A connected daemon client with its own request sequence.
#[derive(Debug)]
pub struct DaemonClient {
    stream: UnixStream,
    socket: std::path::PathBuf,
    next: u64,
    interrupt: Option<&'static std::sync::atomic::AtomicBool>,
}

impl DaemonClient {
    /// Connects to the daemon, starting one detached when the socket is absent or stale.
    ///
    /// An older build that answers is handed over to this build (see `handover`), so an upgraded
    /// CLI never refuses with a manual kill.
    ///
    /// # Errors
    ///
    /// Fails at once when a freshly spawned daemon exits, reporting its own `error:`/`next:` pair
    /// verbatim when it logged one; fails after `STARTUP_CEILING` only when that child is alive but
    /// never answers; and with one `next:` when a handover is unsafe (see `handover::plan`).
    pub fn connect(
        host: &HostEnv,
        emit: &mut dyn FnMut(&ConnectNotice),
    ) -> Result<Self, DaemonError> {
        let socket = socket_path(host);
        match UnixStream::connect(&socket) {
            Ok(stream) => return Self::admit(stream, socket, host, emit),
            Err(error) if is_absent(&error) => {}
            Err(error) => {
                return Err(DaemonError::new(
                    "daemon-unavailable",
                    format!("connect `{}`: {error}", socket.display()),
                ));
            }
        }
        // Only what this spawn appends to the log can be its remedy; an older failed start's pair
        // is not ours.
        let (log, log_from) = daemon_log(host);
        let mut child = spawn_daemon(host)?;
        // One typed notice on the ephemeral autostart path; the caller prints its exact bytes.
        emit(&ConnectNotice::Ephemeral { color: host.color });
        let deadline = Instant::now() + STARTUP_CEILING;
        let mut stderr = io::stderr();
        let progress = wait_line_enabled(host).then_some(&mut stderr as &mut dyn Write);
        wait_for_socket(
            &socket,
            Some(&mut child),
            &log,
            log_from,
            deadline,
            progress,
            |stream| Self::handshake(stream, socket.clone(), host).map(Some),
        )
    }

    /// Connects only when a daemon already answers; read-only verbs never spawn one.
    ///
    /// A stale daemon is refused, not handed over: a read-only verb changes nothing, and its
    /// refusal names `slipfork up`, which does the handover.
    ///
    /// # Errors
    ///
    /// Propagates transport failures other than an absent or refused socket.
    pub fn connect_existing(host: &HostEnv) -> Result<Option<Self>, DaemonError> {
        let socket = socket_path(host);
        match UnixStream::connect(&socket) {
            Ok(stream) => Self::handshake(stream, socket, host).map(Some),
            Err(error) if is_absent(&error) => Ok(None),
            Err(error) => Err(DaemonError::new(
                "daemon-unavailable",
                format!("connect `{}`: {error}", socket.display()),
            )),
        }
    }

    /// Verifies the daemon that answered; a current build is used, an older one is handed over.
    fn admit(
        stream: UnixStream,
        socket: PathBuf,
        host: &HostEnv,
        emit: &mut dyn FnMut(&ConnectNotice),
    ) -> Result<Self, DaemonError> {
        let identity = DaemonIdentity::new(&host.exe);
        let mut client = Self::new(stream, socket);
        match client.verify_identity(&identity)? {
            Standing::Current => Ok(client),
            Standing::Stale(stale) => client.hand_over(host, &identity, &stale, emit),
        }
    }

    /// Verifies the daemon that answered, refusing any build but this one.
    ///
    /// The ephemeral start passes: the daemon it just spawned is this very binary.
    fn handshake(stream: UnixStream, socket: PathBuf, host: &HostEnv) -> Result<Self, DaemonError> {
        let identity = DaemonIdentity::new(&host.exe);
        let mut client = Self::new(stream, socket);
        match client.verify_identity(&identity)? {
            Standing::Current => Ok(client),
            Standing::Stale(stale) => Err(identity.refusal(&stale, &client.socket)),
        }
    }

    /// Pings the daemon once and classifies the build that answered.
    ///
    /// A daemon that cannot even answer `ping` predates the handshake and is stale.
    fn verify_identity(&mut self, identity: &DaemonIdentity) -> Result<Standing, DaemonError> {
        let reply = match self.call_streaming("ping", json!({}), &mut |_| {}) {
            Ok(reply) => reply,
            Err(error) if error.code == "unknown-method" => {
                return Ok(Standing::Stale(StaleDaemon::unidentified()));
            }
            Err(error) => return Err(error),
        };
        identity.standing(&reply)
    }

    fn new(stream: UnixStream, socket: std::path::PathBuf) -> Self {
        Self {
            stream,
            socket,
            next: 0,
            interrupt: None,
        }
    }

    /// The live socket descriptor, so a relay can drop the connection when its reader vanishes.
    #[must_use]
    pub(crate) fn stream_fd(&self) -> RawFd {
        std::os::fd::AsRawFd::as_raw_fd(&self.stream)
    }

    /// Aborts blocking polls as `"interrupted"` once `flag` is set by a `SIGINT` handler, while
    /// retrying benign `EINTR` wakeups such as `SIGWINCH`.
    #[must_use]
    pub fn with_interrupt(mut self, flag: &'static std::sync::atomic::AtomicBool) -> Self {
        self.interrupt = Some(flag);
        self
    }

    fn is_interrupted(&self) -> bool {
        self.interrupt
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
    }
}

fn is_absent(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
    )
}

/// The daemon log and its current length; a spawn's own `error:`/`next:` pair lies past that offset.
pub(super) fn daemon_log(host: &HostEnv) -> (PathBuf, u64) {
    let log = host.state_dir.join("daemon.log");
    let from = fs::metadata(&log).map_or(0, |meta| meta.len());
    (log, from)
}

/// Whether a waiting client draws its live line: stderr is a terminal and `NO_COLOR` is unset.
pub(super) fn wait_line_enabled(host: &HostEnv) -> bool {
    io::stderr().is_terminal() && !host.env.contains_key("NO_COLOR")
}

/// Waits until a spawned daemon answers `socket` with what `attempt` accepts, while `child` lives.
///
/// Each poll connects and offers the stream to `attempt`: `Ok(Some)` ends the wait, `Ok(None)` and
/// a failed connect keep it going, and `Err` ends it at once. A child that exits ends the wait at
/// once with its own `error:`/`next:` pair from `log` (written at or after `log_from`), or with its
/// exit status. `deadline` bounds a live child that never answers. With `progress`, one live line
/// shows the elapsed wait and is cleared when the wait ends; `None` keeps the wait silent.
pub(super) fn wait_for_socket<T>(
    socket: &Path,
    mut child: Option<&mut Child>,
    log: &Path,
    log_from: u64,
    deadline: Instant,
    progress: Option<&mut dyn Write>,
    mut attempt: impl FnMut(UnixStream) -> Result<Option<T>, DaemonError>,
) -> Result<T, DaemonError> {
    let mut line = progress.map(StartLine::new);
    loop {
        if let Ok(stream) = UnixStream::connect(socket) {
            match attempt(stream) {
                Ok(Some(found)) => return Ok(found),
                Ok(None) => {}
                Err(error) => {
                    // A daemon that fails converge exits on this very connection, so its reset
                    // ping is not the story: its own `error:`/`next:` pair is, once it has exited.
                    if let Some(child) = child.as_deref_mut()
                        && let Some(status) = exit_within(child, EXIT_GRACE)
                    {
                        return Err(exited_startup(log, log_from, status, socket));
                    }
                    return Err(error);
                }
            }
        }
        // A child that exited has already written its `error:` and `next:` lines (or none).
        if let Some(status) = child.as_deref_mut().and_then(exit_status) {
            return Err(exited_startup(log, log_from, status, socket));
        }
        let now = Instant::now();
        let left = deadline.saturating_duration_since(now);
        if left.is_zero() {
            return Err(did_not_answer(socket, log));
        }
        if let Some(line) = line.as_mut() {
            line.tick(now);
        }
        std::thread::sleep(POLL_INTERVAL.min(left));
    }
}

/// The child's exit status once it has exited; `None` while it runs.
fn exit_status(child: &mut Child) -> Option<ExitStatus> {
    child.try_wait().ok().flatten()
}

/// The child's exit status if it exits within `grace`; `None` while it still runs.
fn exit_within(child: &mut Child, grace: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + grace;
    loop {
        if let Some(status) = exit_status(child) {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The failure for a spawned daemon that exited before it answered: its own remedy when it logged
/// one during this spawn, otherwise the exit status with the log to read.
fn exited_startup(log: &Path, from: u64, status: ExitStatus, socket: &Path) -> DaemonError {
    match startup_remedy(log, from) {
        Some(remedy) => DaemonError::new("daemon-startup", remedy),
        None => DaemonError::new(
            "daemon-unavailable",
            format!(
                "the slipfork daemon exited ({status}) before it answered at `{}`\nnext: check the daemon log at `{}`",
                socket.display(),
                log.display()
            ),
        ),
    }
}

/// The failure for a live spawned daemon that never answered within `STARTUP_CEILING`.
fn did_not_answer(socket: &Path, log: &Path) -> DaemonError {
    DaemonError::new(
        "daemon-unavailable",
        format!(
            "the slipfork daemon did not answer at `{}` within {}s (see `{}`)\nnext: slipfork doctor",
            socket.display(),
            STARTUP_CEILING.as_secs(),
            log.display()
        ),
    )
}

/// The live `starting daemon ... <elapsed>s` line: redrawn in place, cleared when the wait ends.
struct StartLine<'a> {
    out: &'a mut dyn Write,
    started: Instant,
    last_draw: Option<Instant>,
    drawn: bool,
}

impl<'a> StartLine<'a> {
    fn new(out: &'a mut dyn Write) -> Self {
        Self {
            out,
            started: Instant::now(),
            last_draw: None,
            drawn: false,
        }
    }

    /// Redraws the line in place as one `\r\x1b[2K` status frame, at most once per `LINE_INTERVAL`.
    fn tick(&mut self, now: Instant) {
        if self
            .last_draw
            .is_some_and(|at| now.duration_since(at) < LINE_INTERVAL)
        {
            return;
        }
        self.last_draw = Some(now);
        self.drawn = true;
        let elapsed = now.duration_since(self.started).as_secs_f64();
        let _ = write!(self.out, "\r\x1b[2Kstarting daemon ... {elapsed:.1}s");
        let _ = self.out.flush();
    }

    fn clear(&mut self) {
        if self.drawn {
            let _ = write!(self.out, "\r\x1b[2K");
            let _ = self.out.flush();
            self.drawn = false;
        }
    }
}

impl Drop for StartLine<'_> {
    fn drop(&mut self) {
        self.clear();
    }
}

/// The last `error:` line a daemon appended to `log` at or after byte `from`, with the `next:` line
/// written after it. Only complete lines count, so a pair still being written is not returned.
fn startup_remedy(log: &Path, from: u64) -> Option<String> {
    let mut file = fs::File::open(log).ok()?;
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    let lines: Vec<&str> = text
        .split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'))
        .collect();
    let (index, error) = lines
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, line)| line.strip_prefix("error: ").map(|error| (index, error)))?;
    let next = lines.get(index + 1)?.strip_prefix("next: ")?;
    Some(format!("{error}\nnext: {next}"))
}

#[cfg(test)]
mod tests;
