//! The daemon's front door: the one `daemon.sock` listener, bound before converge so connects queue.
//!
//! A primary binds the path once it holds the runtime lock and its ledger is open. A successor
//! (`__daemon --successor <dev>:<ino>`) takes the short handover lock, declines quietly unless
//! `daemon.sock` still names the inode its CLI observed, then binds a private `daemon.sock.<pid>` and
//! `rename(2)`s it over `daemon.sock`, so the path names a live listener at every instant. The
//! successor serves only once the old daemon has released the runtime lock. Cleanup removes the path
//! only while it still names this listener's inode, so it never unlinks a successor's socket.
//!
//! On SIGTERM the composition root's handler sets a flag. The door stops accepting, serves what is
//! already queued, waits up to `DRAIN_BUDGET` for in-flight connections, and exits. The signal is
//! never blocked: a blocked mask survives `exec` and would reach every process the daemon starts.

use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::Startup;
use super::lock;

/// `(device, inode)` of a socket file.
pub(super) type Inode = (u64, u64);

/// How long a successor waits for the old daemon to release the runtime lock.
const TAKEOVER_BUDGET: Duration = Duration::from_secs(15);
/// How often a waiting successor retries the runtime lock.
const LOCK_POLL: Duration = Duration::from_millis(5);
/// How long a stopping daemon waits for its in-flight connections before it exits.
const DRAIN_BUDGET: Duration = Duration::from_secs(3);
/// How often the accept loop re-checks the stop flag when no connect arrives.
const ACCEPT_POLL_MS: libc::c_int = 50;

/// The inode the socket file at `path` has now, or `None` when nothing is there.
pub(super) fn identity_of(path: &Path) -> Option<Inode> {
    fs::symlink_metadata(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

/// The one line a successor logs after its rename; the CLI that spawned it reads it back.
pub(super) fn takeover_line(pid: u32) -> String {
    format!("slipfork daemon: took over `daemon.sock` (pid {pid})")
}

/// Installs `handler` for SIGTERM with `SA_RESTART`. Only the composition root names the handler,
/// which sets the daemon's flag. A handler is reset to the default on `exec`, so every child the
/// daemon starts keeps the default SIGTERM disposition.
///
/// # Errors
///
/// Fails when the kernel refuses the new SIGTERM action.
pub(crate) fn install_term_handler(handler: extern "C" fn(libc::c_int)) -> io::Result<()> {
    // SAFETY: a zeroed `sigaction` is a valid starting point, and every field we rely on is set below.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = handler as libc::sighandler_t;
    action.sa_flags = libc::SA_RESTART;
    // SAFETY: `sigemptyset` initialises the mask field of the valid `action`.
    unsafe { libc::sigemptyset(&mut action.sa_mask) };
    // SAFETY: `action` is fully initialised; the previous action is not wanted.
    let rc = unsafe { libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The daemon's listener on its front door, the inode of the socket file it bound, and the stop
/// flag the SIGTERM handler sets, plus the count of connections in flight.
#[derive(Debug)]
pub(super) struct Door {
    listener: UnixListener,
    /// Where the listener is named: the private name until a successor publishes it.
    path: PathBuf,
    inode: Inode,
    /// Set by the SIGTERM handler: the accept loop stops, drains, and exits.
    term: &'static AtomicBool,
    /// Connections being served right now, so a stop can wait for them.
    in_flight: AtomicUsize,
}

impl Door {
    /// Binds `path` as a fresh `0600` socket, replacing a stale file. The caller holds the lock
    /// that makes this process the only binder of `path`.
    pub(super) fn bind(path: PathBuf, term: &'static AtomicBool) -> Result<Self, Startup> {
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).map_err(|error| {
            Startup::new(
                format!("bind `{}`: {error}", path.display()),
                "remove the stale socket and retry",
            )
        })?;
        let meta = fs::symlink_metadata(&path).map_err(|error| {
            Startup::new(
                format!("stat `{}`: {error}", path.display()),
                "check ownership of the runtime directory",
            )
        })?;
        let door = Self {
            listener,
            path,
            inode: (meta.dev(), meta.ino()),
            term,
            in_flight: AtomicUsize::new(0),
        };
        fs::set_permissions(&door.path, fs::Permissions::from_mode(0o600)).map_err(|error| {
            door.unlink_if_ours();
            Startup::new(
                format!("chmod `{}`: {error}", door.path.display()),
                "check ownership of the runtime directory",
            )
        })?;
        Ok(door)
    }

    /// A successor's entry. Under the handover lock it declines quietly, returning `None`, unless
    /// `socket` still names `observed`, the inode its CLI saw. Otherwise it binds a private socket
    /// and renames it over `socket`.
    pub(super) fn take_over(
        runtime_dir: &Path,
        socket: &Path,
        observed: Inode,
        term: &'static AtomicBool,
    ) -> Result<Option<Self>, Startup> {
        let handover = lock::acquire(runtime_dir, lock::HANDOVER).map_err(|error| {
            Startup::new(
                format!("lock `{}`: {error}", runtime_dir.display()),
                "slipfork doctor",
            )
        })?;
        let Some(_handover) = handover else {
            eprintln!("slipfork daemon: another successor holds the handover lock");
            return Ok(None);
        };
        // A newer handover already replaced the socket this CLI observed: leave it alone.
        if identity_of(socket) != Some(observed) {
            return Ok(None);
        }
        let mut door = Self::bind(
            runtime_dir.join(format!("daemon.sock.{}", std::process::id())),
            term,
        )?;
        door.publish(socket).map_err(|error| {
            door.unlink_if_ours();
            Startup::new(
                format!(
                    "rename `{}` over `{}`: {error}",
                    door.path.display(),
                    socket.display()
                ),
                "slipfork doctor",
            )
        })?;
        eprintln!("{}", takeover_line(std::process::id()));
        Ok(Some(door))
    }

    /// Waits for the old daemon to release the runtime lock, for at most `TAKEOVER_BUDGET`. A
    /// SIGTERM ends the wait at once. On any failure this successor's socket is unlinked, and only
    /// while the path still names it.
    pub(super) fn await_runtime_lock(&self, runtime_dir: &Path) -> Result<Option<File>, Startup> {
        let deadline = Instant::now() + TAKEOVER_BUDGET;
        loop {
            if self.stopping() {
                self.unlink_if_ours();
                return Ok(None);
            }
            match lock::acquire(runtime_dir, lock::RUNTIME) {
                Ok(Some(file)) => return Ok(Some(file)),
                Ok(None) => {}
                Err(error) => {
                    self.unlink_if_ours();
                    return Err(Startup::new(
                        format!("lock `{}`: {error}", runtime_dir.display()),
                        "slipfork doctor",
                    ));
                }
            }
            if Instant::now() >= deadline {
                self.unlink_if_ours();
                return Err(Startup::new(
                    "the previous slipfork daemon did not stop",
                    "stop the other slipfork daemon",
                ));
            }
            thread::sleep(LOCK_POLL);
        }
    }

    /// Whether SIGTERM has asked this daemon to stop.
    pub(super) fn stopping(&self) -> bool {
        self.term.load(Ordering::SeqCst)
    }

    /// Renames this socket over `target`, so `target` names a live listener at every instant.
    fn publish(&mut self, target: &Path) -> io::Result<()> {
        fs::rename(&self.path, target)?;
        self.path = target.to_path_buf();
        Ok(())
    }

    /// Whether the path still names the socket this listener bound.
    fn names_us(&self) -> bool {
        identity_of(&self.path) == Some(self.inode)
    }

    /// Removes the path only while it names this listener, so a successor's socket survives.
    pub(super) fn unlink_if_ours(&self) {
        if self.names_us() {
            let _ = fs::remove_file(&self.path);
        }
    }

    /// Serves connections until SIGTERM, then admits what is already queued, waits up to
    /// `DRAIN_BUDGET` for in-flight connections, and exits the process. Each connection runs on its
    /// own thread and is counted while it runs, so the drain can wait for it.
    pub(super) fn accept_each<F>(&self, serve: F)
    where
        F: Fn(UnixStream) + Sync,
    {
        if let Err(error) = self.listener.set_nonblocking(true) {
            eprintln!("slipfork daemon: accept failed: {error}");
            std::process::exit(1);
        }
        thread::scope(|scope| {
            let serve = &serve;
            let admit = |stream: UnixStream| {
                self.in_flight.fetch_add(1, Ordering::SeqCst);
                scope.spawn(move || {
                    serve(stream);
                    self.in_flight.fetch_sub(1, Ordering::SeqCst);
                });
            };
            while !self.term.load(Ordering::SeqCst) {
                // A signal interrupting `poll` (EINTR) is just another pass over the stop flag.
                if self.ready(ACCEPT_POLL_MS) {
                    self.admit_queued(&admit);
                }
            }
            self.admit_queued(&admit);
            eprintln!(
                "slipfork daemon: draining (pid {}, {} in flight)",
                std::process::id(),
                self.in_flight.load(Ordering::SeqCst)
            );
            self.await_drain();
            self.unlink_if_ours();
            std::process::exit(0);
        });
    }

    /// Whether a connection is queued on the listener, waiting at most `timeout_ms`.
    fn ready(&self, timeout_ms: libc::c_int) -> bool {
        let mut fd = libc::pollfd {
            fd: self.listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one initialised pollfd, and the listener outlives the call.
        unsafe { libc::poll(&mut fd, 1, timeout_ms) > 0 }
    }

    /// Admits every queued connection without blocking, until the backlog is empty.
    fn admit_queued(&self, admit: &dyn Fn(UnixStream)) {
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if stream.set_nonblocking(false).is_ok() {
                        admit(stream);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) => {
                    if error.kind() != io::ErrorKind::Interrupted {
                        eprintln!("slipfork daemon: accept failed: {error}");
                    }
                    return;
                }
            }
        }
    }

    /// Waits until no admitted connection is still running, for at most `DRAIN_BUDGET`.
    fn await_drain(&self) {
        let deadline = Instant::now() + DRAIN_BUDGET;
        while self.in_flight.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::{Door, identity_of, takeover_line};
    use crate::daemon::lock;

    fn scratch() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("door-")
            .tempdir_in("/var/tmp")
            .expect("a scratch directory")
    }

    /// A stop flag for one test: leaked, so it is `'static` like the composition root's flag.
    fn term() -> &'static AtomicBool {
        Box::leak(Box::new(AtomicBool::new(false)))
    }

    /// A successor renames its socket over `daemon.sock`; the old listener's cleanup must leave it.
    #[test]
    fn an_old_listener_never_unlinks_a_successors_socket() {
        let dir = scratch();
        let path = dir.path().join("daemon.sock");
        let old = Door::bind(path.clone(), term()).expect("bind the old door");
        let mut successor =
            Door::bind(dir.path().join("daemon.sock.1"), term()).expect("bind the successor");
        successor.publish(&path).expect("publish over the old door");
        old.unlink_if_ours();
        assert_eq!(
            identity_of(&path),
            Some(successor.inode),
            "the successor's socket survives"
        );
        assert!(successor.names_us() && !old.names_us());
    }

    /// A held handover lock makes a successor decline quietly: nothing is bound and nothing moves.
    #[test]
    fn a_held_handover_lock_makes_a_successor_decline_quietly() {
        let dir = scratch();
        let socket = dir.path().join("daemon.sock");
        let _running = Door::bind(socket.clone(), term()).expect("bind the running daemon");
        let observed = identity_of(&socket).expect("the running socket exists");
        let _held = lock::acquire(dir.path(), lock::HANDOVER)
            .expect("take the handover lock")
            .expect("the handover lock is free");
        let declined = Door::take_over(dir.path(), &socket, observed, term())
            .expect("declining is not an error");
        assert!(declined.is_none(), "a held handover lock declines");
        assert_eq!(
            identity_of(&socket),
            Some(observed),
            "the socket is untouched"
        );
        assert!(
            !dir.path()
                .join(format!("daemon.sock.{}", std::process::id()))
                .exists()
        );
    }

    /// A CLI that observed an older inode declines: the socket it would replace has moved on, and a
    /// newer successor's socket is never renamed over.
    #[test]
    fn a_stale_observed_inode_declines_and_keeps_the_newer_socket() {
        let dir = scratch();
        let socket = dir.path().join("daemon.sock");
        let _first = Door::bind(socket.clone(), term()).expect("bind the first listener");
        let stale = identity_of(&socket).expect("the first inode");
        let _newer = Door::take_over(dir.path(), &socket, stale, term())
            .expect("the first successor takes over")
            .expect("it matches the inode it observed");
        let current = identity_of(&socket);
        assert_ne!(current, Some(stale), "the rename moved the path");
        let declined =
            Door::take_over(dir.path(), &socket, stale, term()).expect("declining is not an error");
        assert!(declined.is_none(), "a stale observed inode declines");
        assert_eq!(
            identity_of(&socket),
            current,
            "the newer socket is untouched"
        );
        assert_eq!(
            takeover_line(7),
            "slipfork daemon: took over `daemon.sock` (pid 7)"
        );
    }
}
