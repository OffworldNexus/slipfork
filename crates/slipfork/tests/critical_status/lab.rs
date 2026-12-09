//! Lab plumbing: isolated runtime and state, CLI and PTY drivers, the world guard, and the
//! daemon-facing helpers every status journey shares.

use super::live_lab::RunRoot;
use super::*;
use crate::spawn::{SLIPFORK_HINT, SpawnExplained};

/// Isolated daemon runtime (`tmpfs`, short `< 107`-byte `AF_UNIX` path) and state directory
/// (`SLIPFORK_TEST_ROOT` disk) so the suite never shares `~/.local/state/slipfork/worlds.json`
/// with a host user daemon.
#[derive(Clone)]
pub(super) struct LabEnv {
    pub(super) runtime: PathBuf,
    pub(super) state: PathBuf,
}

impl LabEnv {
    pub(super) fn isolated(run: &mut RunRoot) -> Self {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/dev/shm/slipfork-live-runtime"));
        fs::create_dir_all(&base).expect("create the live runtime base");
        let base = fs::canonicalize(&base).unwrap_or(base);
        let pid = std::process::id();
        let runtime = base.join(format!("r{pid}"));
        let state = run.join(format!(".state-{pid}"));
        fs::create_dir_all(&runtime).expect("create the isolated runtime directory");
        fs::create_dir_all(&state).expect("create the isolated state directory");
        run.adopt(runtime.clone());
        Self { runtime, state }
    }
}

pub(super) fn test_root() -> PathBuf {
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

/// A `{pid}-{nanos:x}` suffix so two live tests never share a project or world while keeping
/// `AF_UNIX` `control.sock` paths well under 107 bytes.
pub(super) fn unique_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock reads after the epoch")
        .as_nanos();
    format!("{}-{:08x}", std::process::id(), nanos as u32)
}

/// Fails closed when a world's control socket path would overflow `sun_path`. It measures the real
/// digest-named path the daemon binds (`<runtime>/slipfork/<digest>.sock`), not the world name, so
/// a long name still has to fit: the path is bounded below the AF_UNIX limit of 108 bytes.
pub(super) fn assert_socket_fits(env: &LabEnv, world: &str) {
    let pods_dir = env.runtime.join("slipfork/pods").join(world);
    let path = slipfork_world::control::control_socket_path(&pods_dir)
        .expect("the digest-named control socket path must fit AF_UNIX: shorten XDG_RUNTIME_DIR");
    let len = path.as_os_str().len();
    assert!(
        len < 108,
        "digest-named control socket path is {len} bytes (AF_UNIX limit is 108): {}\nnext: shorten XDG_RUNTIME_DIR so the path fits",
        path.display()
    );
}

pub(super) fn mount_store_for(path: &Path) -> PathBuf {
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
                    ((bytes[i + 1] - b'0') << 6)
                        | ((bytes[i + 2] - b'0') << 3)
                        | (bytes[i + 3] - b'0'),
                );
                i += 4;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        let mount = PathBuf::from(OsString::from_vec(out));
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

pub(super) fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_slipfork")
}

/// Longest any CLI invocation may take before the harness fails with a remedy.
pub(super) const RUN_TIMEOUT: Duration = Duration::from_secs(240);

pub(super) fn run(project: &Path, env: &LabEnv, args: &[&str]) -> Output {
    let mut child = Command::new(binary())
        .args(args)
        .current_dir(project)
        .env("XDG_RUNTIME_DIR", &env.runtime)
        .env("XDG_STATE_HOME", &env.state)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_explained(SLIPFORK_HINT);
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let out = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut stream = stdout;
        let _ = stream.read_to_end(&mut bytes);
        bytes
    });
    let err = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut stream = stderr;
        let _ = stream.read_to_end(&mut bytes);
        bytes
    });
    let status = wait_bounded(&mut child, args);
    Output {
        status,
        stdout: out.join().expect("stdout reader"),
        stderr: err.join().expect("stderr reader"),
    }
}

/// Waits for `child`, killing it at [`RUN_TIMEOUT`] and failing with the log remedy.
pub(super) fn wait_bounded(
    child: &mut std::process::Child,
    args: &[&str],
) -> std::process::ExitStatus {
    let deadline = Instant::now() + RUN_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status,
            Ok(None) => {}
            Err(error) => panic!("cannot wait for `slipfork {args:?}`: {error}"),
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "`slipfork {args:?}` did not finish within {}s\nnext: inspect the world's `host.boot.log` in the store logs and daemon.log",
                RUN_TIMEOUT.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Polls `check` until it holds or `budget` elapses; a timeout names the exact remedy.
pub(super) fn wait_until(what: &str, budget: Duration, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + budget;
    while Instant::now() < deadline {
        if check() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out after {}s waiting for {what}", budget.as_secs());
}

pub(super) struct PtyRun {
    pub(super) output: String,
    pub(super) status: std::process::ExitStatus,
    pub(super) screen: pty::Screen,
}

/// Runs `args` under a real `openpty` PTY (120x40 unless resized); `script` is not needed.
pub(super) fn run_pty(
    project: &Path,
    env: &LabEnv,
    args: &[&str],
    envs: &[(&str, &str)],
    resize: Option<pty::ResizeWhen<'_>>,
) -> PtyRun {
    run_pty_seeded(project, env, args, envs, resize, None)
}

/// Like [`run_pty`], but pre-seeds a shell prompt row; the harness still answers a `DSR` query so
/// the suite can prove the shipped pane never asks for one.
pub(super) fn run_pty_seeded(
    project: &Path,
    env: &LabEnv,
    args: &[&str],
    envs: &[(&str, &str)],
    resize: Option<pty::ResizeWhen<'_>>,
    seed: Option<(usize, &'static str)>,
) -> PtyRun {
    let mut command = Command::new(binary());
    command
        .args(args)
        .current_dir(project)
        .env("XDG_RUNTIME_DIR", &env.runtime)
        .env("XDG_STATE_HOME", &env.state)
        .env_remove("NO_COLOR")
        .env("TERM", "xterm-256color");
    for (key, value) in envs {
        command.env(key, value);
    }
    let run = pty::run(command, seed, resize);
    PtyRun {
        output: run.output,
        status: run.status,
        screen: run.screen,
    }
}
/// Stops **this world**, shuts down **this isolated test daemon**, and deletes **this project** on
/// every exit path without ever touching the host user's `~/.local/state/slipfork` worlds.
pub(super) struct WorldGuard {
    pub(super) project: PathBuf,
    pub(super) env: LabEnv,
    pub(super) store_root: PathBuf,
    pub(super) world: String,
    /// Set when step 1 fails: leave the project on disk for the lab diagnosis.
    pub(super) keep: bool,
    /// Owns the run directory: the guard stops the world and daemons first, then the run is reaped.
    pub(super) run: RunRoot,
}

impl Drop for WorldGuard {
    fn drop(&mut self) {
        if self.env.runtime.join("daemon.sock").exists() {
            let _ = run_quiet(&self.project, &self.env, &["down"]);
        }
        // Lab-scoped: only this isolated daemon's processes, never the host user's.
        LabDaemons::new(&self.env.runtime, &self.env.state).stop();
        if self.keep {
            self.run.keep();
            return;
        }
        let engine = BtrfsEngine::new(StoreLayout::at(&self.store_root));
        if let Ok(world) = WorldName::parse(&self.world) {
            let _ = engine.drop_world(&world);
        }
        let _ = engine.destroy(&self.project, Dirtiness::Clean, true);
    }
}

/// One best-effort CLI run with a short budget; the guard must never hang or panic.
pub(super) fn run_quiet(project: &Path, env: &LabEnv, args: &[&str]) -> bool {
    let Ok(mut child) = Command::new(binary())
        .args(args)
        .current_dir(project)
        .env("XDG_RUNTIME_DIR", &env.runtime)
        .env("XDG_STATE_HOME", &env.state)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {}
            Err(_) => return false,
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

pub(super) fn prepare(project: &Path, store_root: &Path, world: &str, forkfile: &str) {
    let engine = BtrfsEngine::new(StoreLayout::at(store_root));
    if let Ok(world) = WorldName::parse(world) {
        let _ = engine.drop_world(&world);
    }
    let _ = engine.destroy(project, Dirtiness::Clean, true);
    let _ = fs::remove_dir_all(project);
    fs::create_dir_all(project).expect("create the live project");
    fs::write(project.join("Forkfile"), forkfile).expect("write the live Forkfile");
}

/// Diagnostic for a failed lifecycle run: both pipes plus the tail of the isolated daemon log.
pub(super) fn failure_detail(env: &LabEnv, output: &Output) -> String {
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

pub(super) fn services(world: &serde_json::Value) -> Vec<serde_json::Value> {
    world["services"].as_array().cloned().unwrap_or_default()
}

/// Depth-first lookup of a `ps` world/fork row by world name or fork name.
pub(super) fn find_row<'a>(
    worlds: &'a [serde_json::Value],
    name: &str,
) -> Option<&'a serde_json::Value> {
    for world in worlds {
        if world["world"] == name || world["fork"] == name {
            return Some(world);
        }
        if let Some(children) = world["forks"].as_array()
            && let Some(found) = find_row(children, name)
        {
            return Some(found);
        }
    }
    None
}

/// Hands one accepted `:80` descriptor to the daemon and returns the raw response.
pub(super) fn moved_ingress(runtime: &Path, request: &str) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind the ingress probe listener");
    let mut client = TcpStream::connect(listener.local_addr().expect("probe address"))
        .expect("connect the ingress probe");
    let (accepted, _) = listener.accept().expect("accept the probe connection");
    let daemon = UnixStream::connect(runtime.join("daemon.sock")).expect("daemon.sock");
    slipfork_ingress::IngressHandoff::new(1)
        .send(&daemon, accepted.as_fd())
        .expect("hand the accepted :80 descriptor to the daemon");
    drop(accepted);
    client
        .set_read_timeout(Some(Duration::from_secs(30)))
        .expect("configure the ingress probe");
    client
        .write_all(request.as_bytes())
        .expect("write the ingress request");
    let mut response = String::new();
    client
        .read_to_string(&mut response)
        .expect("read the ingress response");
    response
}

/// The daemon's unscoped `ps` reply: the exact RPC the CLI forwards before it applies cwd scope.
pub(super) fn daemon_ps(env: &LabEnv) -> serde_json::Value {
    let socket = env.runtime.join("daemon.sock");
    let mut stream = UnixStream::connect(&socket).expect("connect the daemon socket");
    stream
        .write_all(b"{\"v\":1,\"id\":\"observe-ps\",\"method\":\"ps\",\"params\":{}}\n")
        .expect("write the ps request");
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .expect("read the ps reply");
    let reply: serde_json::Value = serde_json::from_str(line.trim()).expect("ps reply is JSON");
    assert_eq!(reply["v"], 1, "{reply}");
    reply["ok"].clone()
}
