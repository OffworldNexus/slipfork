//! Shared lab helpers for `upgrade_handover_live`: real CLI runs of one installed binary, real
//! daemon requests over the isolated `daemon.sock`, the two builds, and the probe and teardown.
//! Nothing here is mocked: every process is a real `slipfork`, and the world is the shipped one.

use std::fs::{self, FileTimes, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::lab_daemons::LabDaemons;
use slipfork_world::{
    BtrfsEngine, Dirtiness, STORE_DIR, StoreLayout, WorldEngine, WorldName, is_btrfs_path,
};

/// Longest any CLI invocation may take before the harness kills it.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(240);

/// Isolated daemon runtime (short `AF_UNIX` path) and state directory on the lab's Btrfs root.
#[derive(Clone)]
pub struct LabEnv {
    pub runtime: PathBuf,
    pub state: PathBuf,
}

impl LabEnv {
    pub fn isolated(root: &Path) -> Self {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/dev/shm/slipfork-live-runtime"));
        fs::create_dir_all(&base).expect("create the live runtime base");
        let base = fs::canonicalize(&base).unwrap_or(base);
        let pid = std::process::id();
        let runtime = base.join(format!("h{pid}"));
        let state = root.join(format!(".handover-state-{pid}"));
        fs::create_dir_all(&runtime).expect("create the isolated runtime directory");
        fs::create_dir_all(&state).expect("create the isolated state directory");
        Self { runtime, state }
    }
}

pub fn test_root() -> PathBuf {
    let Some(root) = std::env::var_os("SLIPFORK_TEST_ROOT").filter(|root| !root.is_empty()) else {
        panic!(
            "SLIPFORK_TEST_ROOT is unset or empty\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test"
        )
    };
    let root = PathBuf::from(root);
    if let Err(source) = fs::create_dir_all(&root) {
        panic!(
            "fail closed: cannot create `{}`: {source}\nnext: sudo chown -R \"$(id -u):$(id -g)\" {}",
            root.display(),
            root.display()
        );
    }
    let root = fs::canonicalize(&root).unwrap_or(root);
    assert!(
        is_btrfs_path(&root).unwrap_or(false),
        "fail closed: `{}` is not on Btrfs.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test",
        root.display()
    );
    root
}

/// The store directory of the deepest mount that holds `path`, as the shipped CLI derives it.
pub fn store_for(path: &Path) -> PathBuf {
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
        let mount = PathBuf::from(unescape_mountinfo(raw));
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

/// `/proc/self/mountinfo` escapes space, tab, newline, and backslash as three-digit octal.
pub fn unescape_mountinfo(raw: &str) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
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
    std::ffi::OsString::from_vec(out)
}

/// A `{pid}-{nanos:x}` suffix so two runs never share a project, world, or install path.
pub fn unique_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock reads after the epoch")
        .as_nanos();
    format!("{}-{:08x}", std::process::id(), nanos as u32)
}

/// Removes any earlier world of this name, then writes a fresh project with `forkfile`.
pub fn prepare(project: &Path, store_root: &Path, world: &str, forkfile: &str) {
    let engine = BtrfsEngine::new(StoreLayout::at(store_root));
    if let Ok(world) = WorldName::parse(world) {
        let _ = engine.drop_world(&world);
    }
    let _ = engine.destroy(project, Dirtiness::Clean, true);
    let _ = fs::remove_dir_all(project);
    fs::create_dir_all(project).expect("create the live project");
    fs::write(project.join("Forkfile"), forkfile).expect("write the live Forkfile");
}

/// One CLI invocation in flight: reader threads drain both pipes while it runs.
pub struct CliRun {
    child: Child,
    stdout: thread::JoinHandle<Vec<u8>>,
    stderr: thread::JoinHandle<Vec<u8>>,
}

impl CliRun {
    /// Waits for the CLI to exit, killing it at `RUN_TIMEOUT`, and returns its output.
    pub fn wait(self) -> Output {
        let Self {
            mut child,
            stdout,
            stderr,
        } = self;
        let deadline = Instant::now() + RUN_TIMEOUT;
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll the CLI") {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                break child.wait().expect("reap the killed CLI");
            }
            thread::sleep(Duration::from_millis(25));
        };
        Output {
            status,
            stdout: stdout.join().expect("stdout reader"),
            stderr: stderr.join().expect("stderr reader"),
        }
    }
}

/// Starts one CLI invocation of the exact binary at `exe`, with both pipes captured.
pub fn spawn_as(exe: &Path, project: &Path, env: &LabEnv, args: &[&str]) -> CliRun {
    let mut child = Command::new(exe)
        .args(args)
        .current_dir(project)
        .env("XDG_RUNTIME_DIR", &env.runtime)
        .env("XDG_STATE_HOME", &env.state)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the installed slipfork binary must run");
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    CliRun {
        child,
        stdout: thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdout.read_to_end(&mut bytes);
            bytes
        }),
        stderr: thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.read_to_end(&mut bytes);
            bytes
        }),
    }
}

/// One CLI invocation of the exact binary at `exe`, bounded, with both pipes captured.
pub fn run_as(exe: &Path, project: &Path, env: &LabEnv, args: &[&str]) -> Output {
    spawn_as(exe, project, env, args).wait()
}

/// The `(device, inode)` `daemon.sock` names now, or `None` when nothing is there.
pub fn socket_inode(env: &LabEnv) -> Option<(u64, u64)> {
    fs::metadata(env.runtime.join("daemon.sock"))
        .ok()
        .map(|metadata| (metadata.dev(), metadata.ino()))
}

/// The byte length of the isolated daemon log now: lines written after it belong to what follows.
pub fn log_len(env: &LabEnv) -> u64 {
    fs::metadata(env.state.join("slipfork/daemon.log")).map_or(0, |metadata| metadata.len())
}

/// The in-flight count daemon `pid` logged when it began draining, read from the log at `from`.
pub fn drain_logged(env: &LabEnv, pid: u32, from: u64) -> Option<u64> {
    let text = fs::read(env.state.join("slipfork/daemon.log")).ok()?;
    let tail = String::from_utf8_lossy(text.get(usize::try_from(from).ok()?..)?).into_owned();
    let marker = format!("slipfork daemon: draining (pid {pid}, ");
    tail.lines().find_map(|line| {
        let (_, rest) = line.split_once(marker.as_str())?;
        rest.split_once(" in flight)")?.0.parse::<u64>().ok()
    })
}

/// Waits, polling every 5 ms for at most `limit`, until the handover is observably mid-drain: the
/// successor has published its listener (`daemon.sock` no longer names `before`), and the old daemon
/// `pid` logged its drain with at least one connection in flight. Returns that in-flight count.
pub fn await_draining(
    env: &LabEnv,
    before: (u64, u64),
    pid: u32,
    log_from: u64,
    limit: Duration,
) -> Result<u64, String> {
    let deadline = Instant::now() + limit;
    loop {
        let published = socket_inode(env).is_some_and(|now| now != before);
        let drained = drain_logged(env, pid, log_from);
        if let Some(in_flight) = drained.filter(|n| *n >= 1).filter(|_| published) {
            return Ok(in_flight);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "within {limit:?}: listener published: {published}, old daemon (pid {pid}) drain line: {drained:?}"
            ));
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Diagnostic for a failed run: both pipes plus the tail of the isolated daemon log.
pub fn failure_detail(env: &LabEnv, output: &Output) -> String {
    let log = fs::read_to_string(env.state.join("slipfork/daemon.log"))
        .unwrap_or_else(|error| format!("<no daemon.log: {error}>"));
    let mut tail: Vec<&str> = log.lines().rev().take(20).collect();
    tail.reverse();
    format!(
        "stdout: {:?}\nstderr: {:?}\ndaemon.log tail:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        tail.join("\n")
    )
}

/// One request over the isolated daemon's `daemon.sock`; returns its `ok` payload.
pub fn daemon_request(env: &LabEnv, method: &str) -> serde_json::Value {
    let mut stream =
        UnixStream::connect(env.runtime.join("daemon.sock")).expect("connect the daemon socket");
    stream
        .write_all(request_frame(method).as_bytes())
        .expect("write the request");
    reply_ok(stream, method)
}

/// One request frame: `{"v":1,"id","method","params":{}}` and its newline.
fn request_frame(method: &str) -> String {
    let request = serde_json::json!({
        "v": 1, "id": format!("handover-{method}"), "method": method, "params": {}
    });
    format!("{request}\n")
}

/// Reads the one reply line on `stream` and returns its `ok` payload.
fn reply_ok(stream: UnixStream, method: &str) -> serde_json::Value {
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .expect("read the reply");
    assert!(
        !line.is_empty(),
        "`{method}`: the daemon closed the connection with no reply"
    );
    let reply: serde_json::Value = serde_json::from_str(line.trim()).expect("reply is JSON");
    assert_eq!(reply["v"], 1, "{reply}");
    assert!(reply["error"].is_null(), "`{method}` failed: {reply}");
    reply["ok"].clone()
}

/// A request whose frame is only half sent. The daemon admits the connection, counts it in flight,
/// and blocks reading the rest, so a handover's drain waits for it.
pub struct HeldRequest {
    stream: UnixStream,
    method: String,
    rest: String,
}

impl HeldRequest {
    /// Connects to `daemon.sock` and writes the first half of `method`'s frame, with no newline.
    pub fn open(env: &LabEnv, method: &str) -> Self {
        let mut stream = UnixStream::connect(env.runtime.join("daemon.sock"))
            .expect("connect the daemon socket");
        let frame = request_frame(method);
        let (first, rest) = frame.split_at(frame.len() / 2);
        stream
            .write_all(first.as_bytes())
            .expect("write the first half of the request");
        Self {
            stream,
            method: method.to_owned(),
            rest: rest.to_owned(),
        }
    }

    /// Sends the rest of the frame, then returns the reply's `ok` payload.
    pub fn finish(self) -> serde_json::Value {
        let Self {
            mut stream,
            method,
            rest,
        } = self;
        stream
            .write_all(rest.as_bytes())
            .expect("write the rest of the request");
        reply_ok(stream, &method)
    }
}

/// The pid of the daemon the socket answers for, from its own `ping`.
pub fn daemon_pid(env: &LabEnv) -> u32 {
    let pid = daemon_request(env, "ping")["pid"]
        .as_u64()
        .expect("ping names the daemon pid");
    u32::try_from(pid).expect("the pid fits")
}

/// The one world row named `world` in the unscoped `ps` reply, forks included.
pub fn world_row(env: &LabEnv, world: &str) -> serde_json::Value {
    let reply = daemon_request(env, "ps");
    find_world(reply["worlds"].as_array().map_or(&[], Vec::as_slice), world)
        .unwrap_or_else(|| panic!("the daemon has no row for `{world}`: {reply}"))
        .clone()
}

pub fn find_world<'a>(
    worlds: &'a [serde_json::Value],
    name: &str,
) -> Option<&'a serde_json::Value> {
    for world in worlds {
        if world["world"] == name {
            return Some(world);
        }
        let forks = world["forks"].as_array().map_or(&[][..], Vec::as_slice);
        if let Some(found) = find_world(forks, name) {
            return Some(found);
        }
    }
    None
}

/// Whether `pid` names a running process: its `/proc` entry exists and it is not a zombie.
pub fn running(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z'))
    })
}

/// Waits until `done` holds, polling every 50 ms, for at most `limit`.
pub fn wait_until(mut done: impl FnMut() -> bool, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    done()
}

/// Build A's bytes and build B's bytes: A with its compiled version literal patched to another
/// version of the same length, so B's own `version` and `ping` report a different version.
pub struct Builds {
    pub a: Vec<u8>,
    pub b: Vec<u8>,
    /// Build A's mtime as cargo built it; installing A keeps it (`cp -p` semantics).
    pub a_mtime: SystemTime,
    pub version_a: String,
    pub version_b: String,
}

impl Builds {
    pub fn read() -> Self {
        let built = Path::new(env!("CARGO_BIN_EXE_slipfork"));
        let a = fs::read(built).expect("read the built slipfork");
        let a_mtime = fs::metadata(built)
            .and_then(|metadata| metadata.modified())
            .expect("read the built slipfork's mtime");
        let version_a = env!("CARGO_PKG_VERSION").to_owned();
        let version_b = bump_patch(&version_a);
        let (b, patched) = replace_all(&a, version_a.as_bytes(), version_b.as_bytes());
        assert!(
            patched >= 1,
            "the compiled version `{version_a}` must be a literal in the binary"
        );
        Self {
            a,
            b,
            a_mtime,
            version_a,
            version_b,
        }
    }
}

/// `0.2.0` → `0.2.1`: the same length, so no layout in the binary moves.
pub fn bump_patch(version: &str) -> String {
    let (head, last) = version.split_at(version.len() - 1);
    let digit: u8 = last.parse().expect("the patch digit");
    format!("{head}{}", (digit + 1) % 10)
}

/// Replaces every `from` with `to` (equal lengths) and reports how many it replaced.
pub fn replace_all(bytes: &[u8], from: &[u8], to: &[u8]) -> (Vec<u8>, usize) {
    assert_eq!(from.len(), to.len(), "a version patch keeps the length");
    let mut out = bytes.to_vec();
    let mut replaced = 0;
    let mut at = 0;
    while at + from.len() <= out.len() {
        if &out[at..at + from.len()] == from {
            out[at..at + from.len()].copy_from_slice(to);
            replaced += 1;
            at += from.len();
        } else {
            at += 1;
        }
    }
    (out, replaced)
}

/// Installs `bytes` at `path` the way `make install` replaces a binary under a running daemon: a
/// new file beside it, its mtime set to `mtime`, then one rename, so the running process keeps its
/// own inode. Then pins the world-init helper (see [`pin_world_init`]).
pub fn install(path: &Path, bytes: &[u8], mtime: SystemTime) {
    let staged = path.with_extension("new");
    fs::write(&staged, bytes).expect("stage the build beside the install path");
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).expect("make the build run");
    OpenOptions::new()
        .write(true)
        .open(&staged)
        .and_then(|file| file.set_times(FileTimes::new().set_modified(mtime)))
        .expect("set the installed build's mtime");
    fs::rename(&staged, path).expect("rename the build over the install path");
    pin_world_init(path);
}

/// The product refuses a world-init helper older than the `slipfork` under test, unless both share
/// one output directory. The live harness names the helper in `SLIPFORK_WORLD_INIT`, which lives in
/// the checkout's target directory, while the installed copy lives under the lab root. So after
/// every install this sets that helper's mtime to the later of now and the installed binary's mtime:
/// the same or newer, never older. The product check is untouched; only the test's helper moves.
pub fn pin_world_init(installed: &Path) {
    let helper = PathBuf::from(
        std::env::var_os("SLIPFORK_WORLD_INIT")
            .expect("the live harness names the world-init helper in SLIPFORK_WORLD_INIT"),
    );
    let installed_time = fs::metadata(installed)
        .and_then(|metadata| metadata.modified())
        .expect("read the installed build's mtime");
    let pinned = SystemTime::now().max(installed_time);
    // Read-only open: the helper is executing while a world runs, so a write open fails with
    // `ETXTBSY`. `futimens` needs only ownership of the file, which this user has.
    fs::File::open(&helper)
        .and_then(|file| file.set_times(FileTimes::new().set_modified(pinned)))
        .unwrap_or_else(|error| {
            panic!(
                "pin the world-init helper `{}`'s mtime: {error}",
                helper.display()
            )
        });
}

/// The handover lines a run printed on stderr.
pub fn handover_lines(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|line| line.contains("upgraded daemon"))
        .map(str::to_owned)
        .collect()
}

/// Stops this lab's world through the installed binary, its daemon, and its scratch, on every path.
pub struct Guard {
    pub exe: PathBuf,
    pub project: PathBuf,
    pub env: LabEnv,
    pub store_root: PathBuf,
    pub world: String,
}

impl Drop for Guard {
    fn drop(&mut self) {
        if self.env.runtime.join("daemon.sock").exists() {
            let _ = run_as(&self.exe, &self.project, &self.env, &["down"]);
        }
        LabDaemons::new(&self.env.runtime, &self.env.state).stop();
        let engine = BtrfsEngine::new(StoreLayout::at(&self.store_root));
        if let Ok(world) = WorldName::parse(&self.world) {
            let _ = engine.drop_world(&world);
        }
        let _ = engine.destroy(&self.project, Dirtiness::Clean, true);
        let _ = fs::remove_dir_all(&self.project);
        let _ = fs::remove_dir_all(&self.env.runtime);
        let _ = fs::remove_dir_all(&self.env.state);
    }
}
