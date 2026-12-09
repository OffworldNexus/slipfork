//! A real `openpty` lab harness: the child owns the slave as its controlling terminal, the parent
//! reads the master into bytes **and** a [`Screen`], answering `DSR` (`ESC[6n`) so the shipped
//! boot pane can query the real cursor of a pre-seeded shell prompt.

#![allow(dead_code)]

#[path = "vt.rs"]
pub mod vt;

pub use self::vt::Screen;

use std::fs;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// The lab terminal is 120 columns so a full panel line never wraps.
pub const COLS: u16 = 120;
/// The lab terminal is 40 rows so the `DECSTBM` region is `1;39` and the panel is row 40.
pub const ROWS: u16 = 40;

const RUN_TIMEOUT: Duration = Duration::from_secs(240);
/// How long a gated resize waits for its milestone before the run fails with the missing marker.
const RESIZE_DEADLINE: Duration = Duration::from_secs(120);
/// How often the parent re-reads the transcript while it waits for a resize milestone.
const RESIZE_POLL: Duration = Duration::from_millis(25);

/// A window resize (`SIGWINCH`) that fires only once the child's transcript satisfies `ready`, so
/// the resize lands after a real boot milestone instead of a guessed delay.
pub struct ResizeWhen<'a> {
    /// Names the milestone in the timeout message, e.g. "the hook's first streamed row".
    pub what: &'a str,
    /// Tested against the raw transcript, escapes included, on every poll.
    pub ready: &'a dyn Fn(&str) -> bool,
    /// The new terminal height.
    pub rows: u16,
    /// The new terminal width.
    pub cols: u16,
}

/// Everything one PTY run observed: raw bytes, exit status, and the final parsed screen.
pub struct PtyRun {
    /// Exact bytes the child wrote (including every escape).
    pub output: String,
    /// The child's exit status.
    pub status: ExitStatus,
    /// The terminal grid after feeding every byte.
    pub screen: Screen,
}

/// Keystrokes the harness types into the PTY once `ready` holds on the live transcript, so a shell
/// the child starts can run a probe and exit without a second harness.
pub struct Typing<'a> {
    /// Names the milestone in the timeout message, e.g. the `(notes:api)` prompt.
    pub what: &'a str,
    /// Tested against the raw transcript, escapes included, on every poll.
    pub ready: &'a dyn Fn(&str) -> bool,
    /// The bytes written to the master once the milestone holds, e.g. `"exit\n"`.
    pub keys: &'a str,
}

/// Runs `command` under a fresh 120×40 `openpty`, optionally seeding a shell prompt line.
///
/// `seed` is `(0-based row, text)`; the prompt is placed before the child starts, and a `DSR`
/// response reports the emulator's real cursor so the pane sees the prompt's row. `resize`, when
/// given, sends `SIGWINCH` once its milestone is on screen and fails the run if it never appears.
pub fn run(
    command: Command,
    seed: Option<(usize, &'static str)>,
    resize: Option<ResizeWhen<'_>>,
) -> PtyRun {
    drive(command, seed, resize, None)
}

/// Runs `command` under a fresh PTY and types `typing.keys` once `typing.ready` holds, so an
/// interactive child (a pod's shell, say) reaches a clean exit that the run then reports.
pub fn run_typing(command: Command, typing: Typing<'_>) -> PtyRun {
    drive(command, None, None, Some(typing))
}

/// Panics with every fact that tells a refused spawn apart. `NotFound` is either a missing
/// executable or a working directory `chdir` cannot enter, and `spawn` reports both the same way;
/// any other error keeps its own text. `hint` names the remedy for this call site. Every spawn in
/// the ANSI matrix funnels here.
pub fn explain_spawn(command: &Command, error: &std::io::Error, hint: &str) -> ! {
    let exe = Path::new(command.get_program());
    if error.kind() != std::io::ErrorKind::NotFound {
        panic!("cannot spawn {}: {error:?}\n  hint: {hint}", exe.display());
    }
    let cwd = command.get_current_dir().map_or_else(
        || std::env::current_dir().unwrap_or_default(),
        Path::to_path_buf,
    );
    // A bare name (`script`) is resolved through PATH; its cwd-relative facts would describe the
    // wrong file, so they are only gathered for a path-qualified executable.
    let facts = match exe.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        None => "exe: bare name, PATH lookup not checked (exists()/metadata skipped)".to_string(),
        Some(parent) => {
            let entry = match fs::symlink_metadata(exe) {
                Ok(meta) => format!(
                    "len={} mode={:o} nlink={} ino={} mtime={}",
                    meta.len(),
                    meta.mode(),
                    meta.nlink(),
                    meta.ino(),
                    meta.mtime()
                ),
                Err(why) => format!("absent ({why})"),
            };
            let listing = match fs::read_dir(parent) {
                Ok(entries) => format!(
                    "{} read_dir ok, {} entries",
                    parent.display(),
                    entries.count()
                ),
                Err(why) => format!("{} read_dir err: {why}", parent.display()),
            };
            format!(
                "exe.exists()={} read_link={:?}\n  exe: {entry}\n  exe parent: {listing}",
                exe.exists(),
                fs::read_link(exe)
            )
        }
    };
    let loadavg = fs::read_to_string("/proc/loadavg").map_or_else(
        |why| format!("unreadable ({why})"),
        |text| {
            text.split_whitespace()
                .take(3)
                .collect::<Vec<_>>()
                .join(" ")
        },
    );
    panic!(
        "cannot spawn {}: {error:?}\n  cwd: {} is_dir={}\n  {facts}\n  loadavg: {loadavg}\n  hint: {hint}",
        exe.display(),
        cwd.display(),
        cwd.is_dir(),
    );
}

/// The one PTY driver behind [`run`] and [`run_typing`].
fn drive(
    mut command: Command,
    seed: Option<(usize, &'static str)>,
    resize: Option<ResizeWhen<'_>>,
    typing: Option<Typing<'_>>,
) -> PtyRun {
    let mut master = 0;
    let mut slave = 0;
    let winsize = libc::winsize {
        ws_row: ROWS,
        ws_col: COLS,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: `openpty` fills both descriptors and reads one valid `winsize`.
    let allocated = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            &winsize,
        )
    };
    assert_eq!(allocated, 0, "openpty must allocate a real PTY");
    // SAFETY: the descriptors are freshly owned by this process.
    let slave = unsafe { fs::File::from_raw_fd(slave) };
    // SAFETY: `master` is owned here and closed when `File` drops.
    let master = unsafe { fs::File::from_raw_fd(master) };
    let master_fd = master.as_raw_fd();
    let keys = typing
        .as_ref()
        .map(|_| master.try_clone().expect("clone the PTY master for typing"));
    command
        .stdin(Stdio::from(slave.try_clone().expect("clone PTY slave")))
        .stdout(Stdio::from(slave.try_clone().expect("clone PTY slave")))
        .stderr(Stdio::from(slave));
    // SAFETY: the closure only performs `setsid(2)`/`ioctl(TIOCSCTTY)` between `fork` and `exec`.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap_or_else(|error| {
        explain_spawn(
            &command,
            &error,
            "the PTY child's executable or working directory is missing",
        )
    });
    // `Command` still owns the parent's three slave descriptors; until it is dropped the master
    // never sees EOF, so closing them here is what lets the reader finish.
    drop(command);
    // The reader appends every chunk here so the parent can gate a resize on the live transcript.
    let transcript = Arc::new(Mutex::new(Vec::<u8>::new()));
    let sink = Arc::clone(&transcript);
    let finished = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&finished);
    let reader = thread::spawn(move || {
        let mut master = master;
        let mut screen = Screen::new(usize::from(ROWS), usize::from(COLS));
        if let Some((row, prompt)) = seed {
            screen.place(row, 0, prompt);
        }
        let mut answered = 0;
        let mut chunk = [0_u8; 8192];
        loop {
            let mut poll = libc::pollfd {
                fd: master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid `pollfd` lives across the call; a 100ms tick bounds the wait so a
            // finished child can never leave the reader blocked on a held slave descriptor.
            let ready = unsafe { libc::poll(&mut poll, 1, 100) };
            if ready < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if ready == 0 {
                if flag.load(Ordering::Relaxed) {
                    break;
                }
                continue;
            }
            if poll.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) == 0 {
                continue;
            }
            match master.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    sink.lock()
                        .expect("transcript lock")
                        .extend_from_slice(&chunk[..read]);
                    screen.feed(&chunk[..read]);
                    let pending = screen.dsr_requests() - answered;
                    if pending > 0 {
                        let (row, col) = screen.cursor();
                        for _ in 0..pending {
                            let _ = write!(master, "\x1b[{};{}R", row + 1, col + 1);
                        }
                        let _ = master.flush();
                        answered += pending;
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
        screen
    });
    if let (Some(typing), Some(mut keys)) = (typing, keys) {
        await_milestone(&mut child, &transcript, typing.what, typing.ready);
        let _ = keys.write_all(typing.keys.as_bytes());
        let _ = keys.flush();
    }
    if let Some(resize) = resize {
        await_milestone(&mut child, &transcript, resize.what, resize.ready);
        let size = libc::winsize {
            ws_row: resize.rows,
            ws_col: resize.cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: the master descriptor stays open until the reader thread finishes.
        unsafe { libc::ioctl(master_fd, libc::TIOCSWINSZ, &size) };
    }
    let status = wait_bounded(&mut child);
    finished.store(true, Ordering::Relaxed);
    let screen = reader.join().expect("join the PTY reader");
    let bytes = std::mem::take(&mut *transcript.lock().expect("transcript lock"));
    PtyRun {
        output: String::from_utf8_lossy(&bytes).into_owned(),
        status,
        screen,
    }
}

/// Polls the live transcript until `resize.ready` holds. On timeout it kills the child and panics
/// naming the missing milestone and the last status frame, so a stalled boot fails loudly.
fn await_milestone(
    child: &mut std::process::Child,
    transcript: &Mutex<Vec<u8>>,
    what: &str,
    ready: &dyn Fn(&str) -> bool,
) {
    let deadline = Instant::now() + RESIZE_DEADLINE;
    loop {
        let text = {
            let bytes = transcript.lock().expect("transcript lock");
            String::from_utf8_lossy(&bytes).into_owned()
        };
        if ready(&text) {
            return;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let last_frame: String = text
                .rsplit("\r\u{1b}[2K")
                .next()
                .unwrap_or_default()
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(400)
                .collect();
            panic!(
                "timed out after {}s waiting for {} before continuing; last status frame: {last_frame:?}",
                RESIZE_DEADLINE.as_secs(),
                what
            );
        }
        thread::sleep(RESIZE_POLL);
    }
}

fn wait_bounded(child: &mut std::process::Child) -> ExitStatus {
    let deadline = Instant::now() + RUN_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status,
            Ok(None) => {}
            Err(error) => panic!("cannot wait for the PTY child: {error}"),
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "the PTY child did not finish within {}s",
                RUN_TIMEOUT.as_secs()
            );
        }
        thread::sleep(Duration::from_millis(25));
    }
}
