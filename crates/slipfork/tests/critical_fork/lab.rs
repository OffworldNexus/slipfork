//! The real-lab fixture: one isolated daemon, world, and checkout per journey, with leak-proof teardown.

use super::live_lab::{RunRoot, create_fork_branch};
use super::*;
use crate::spawn::SpawnExplained;

pub(super) struct Lab {
    pub(super) project: PathBuf,
    pub(super) runtime: PathBuf,
    pub(super) store_root: PathBuf,
    /// Isolated `$XDG_STATE_HOME`: the daemon's SQLite ledger, lock, and log live under it.
    pub(super) state_home: PathBuf,
    /// This lab's own daemons: stopped on every exit path, never another lab's.
    pub(super) daemons: StopOnDrop,
    /// Declared last: the run directory is reaped after the daemons above stop.
    pub(super) _run: RunRoot,
}

impl Lab {
    pub(super) fn new() -> Self {
        // SAFETY: `geteuid` has no preconditions and only reads this process's credentials.
        assert_ne!(
            unsafe { libc::geteuid() },
            0,
            "the rollback journey must run as the unprivileged slipfork lab user; root bypasses filesystem refusals"
        );
        let Some(test_root) =
            std::env::var_os("SLIPFORK_TEST_ROOT").filter(|root| !root.is_empty())
        else {
            fail_closed(
                "SLIPFORK_TEST_ROOT is unset or empty.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test",
            )
        };
        let test_root = PathBuf::from(test_root);
        let runtime = require_btrfs_and_tmpfs(&test_root);
        let store_root = mount_store_for(&test_root);
        let world = WorldName::parse("demo").expect("valid world");
        let _ = BtrfsEngine::new(StoreLayout::at(&store_root)).drop_world(&world);
        let run = RunRoot::create_at(test_root.clone(), "fork-live");
        let project = run.join("demo");
        // This heavy fixture stays an explicit subvolume: its hundreds of MB of `uv`/`pnpm`
        // artifacts make a copied fork unmistakable, so the fork must be a real CoW snapshot.
        fs::create_dir_all(project.parent().expect("scratch root"))
            .expect("create the scratch root");
        BtrfsEngine::new(StoreLayout::at(&store_root))
            .create_subvolume(&project)
            .expect("create the scratch project subvolume");
        let state_home = run.join("state");
        fs::create_dir_all(state_home.join("slipfork")).expect("create the isolated state dir");
        let support = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../support/demo");
        for relative in demo_files() {
            let target = project.join(relative);
            fs::create_dir_all(target.parent().expect("fixture parent")).expect("create dirs");
            fs::copy(support.join(relative), &target).unwrap_or_else(|error| {
                fail_closed(&format!(
                    "copy `{}` into the lab: {error}",
                    support.join(relative).display()
                ))
            });
        }
        init_git(&project);
        let daemons = StopOnDrop(LabDaemons::new(&runtime, &state_home));
        Self {
            project,
            runtime,
            store_root,
            state_home,
            daemons,
            _run: run,
        }
    }

    pub(super) fn run(&self, args: &[&str]) -> Output {
        self.run_in(&self.project, args)
    }

    /// The one `__daemon` serving this lab runtime; its pid names the lease publish temp file.
    ///
    /// Only a daemon whose `XDG_RUNTIME_DIR` EQUALS this lab's runtime counts. A leaked daemon from
    /// an earlier run may name a runtime that merely contains ours; picking it would block the
    /// wrong daemon's publish, so anything other than exactly one exact match fails closed.
    pub(super) fn daemon_pid(&self) -> u32 {
        let processes: Vec<(u32, Vec<u8>, Vec<u8>)> = daemons_for(&self.runtime, &self.state_home)
            .into_iter()
            .filter_map(|pid| {
                let cmdline = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
                let environ = fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
                Some((pid, cmdline, environ))
            })
            .collect();
        match lab_daemons::exact_runtime_daemon(&self.runtime, &processes) {
            Ok(pid) => pid,
            Err(message) => fail_closed(&message),
        }
    }

    pub(super) fn run_in(&self, directory: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_slipfork"))
            .args(args)
            .current_dir(directory)
            .env("NO_COLOR", "1")
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("XDG_STATE_HOME", &self.state_home)
            .env("TERM", "dumb")
            .output_explained("run slipfork")
    }

    /// Runs one command inside a live pod through the real `slipfork exec` control path.
    pub(super) fn exec(&self, directory: &Path, target: &str, argv: &[&str]) -> String {
        let mut args = vec!["exec", target, "--"];
        args.extend_from_slice(argv);
        let output = self.run_in(directory, &args);
        assert!(
            output.status.success(),
            "exec {target} {argv:?} failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// Hands one accepted `:80` descriptor to the daemon and returns the raw response.
    pub(super) fn ingress(&self, request: &str) -> String {
        let listener =
            TcpListener::bind(("127.0.0.1", 0)).expect("bind the ingress probe listener");
        let mut client = TcpStream::connect(listener.local_addr().expect("probe address"))
            .expect("connect the ingress probe");
        let (accepted, _) = listener.accept().expect("accept the probe connection");
        let daemon = UnixStream::connect(self.runtime.join("daemon.sock")).expect("daemon.sock");
        IngressHandoff::new(1)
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

    pub(super) fn get(&self, host: &str, path: &str) -> String {
        self.ingress(&format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
        ))
    }

    /// A real SigV4 `PUT`; `key_path` is the bucket-qualified target the S3 verifier sees after
    /// the CDN rewrite, `send_path` is the bare object path the CDN authority receives.
    pub(super) fn signed_put(
        &self,
        host: &str,
        key_path: &str,
        send_path: &str,
        body: &str,
    ) -> String {
        let payload = hex(&Sha256::digest(body.as_bytes()));
        let headers = signed_headers("PUT", key_path, host, &payload);
        let mut request = format!(
            "PUT {send_path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        request.push_str(body);
        self.ingress(&request)
    }

    /// Every NDJSON frame a `--json` verb streamed before its final summary line.
    pub(super) fn frames(&self, output: &Output, label: &str) -> Vec<serde_json::Value> {
        assert!(
            output.status.success(),
            "{label} failed: stdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| {
                serde_json::from_str(line)
                    .unwrap_or_else(|error| panic!("{label} must emit NDJSON: {error}"))
            })
            .collect()
    }

    /// The last non-empty stdout line: every verb streams NDJSON frames, then one summary.
    pub(super) fn json(&self, output: &Output, label: &str) -> serde_json::Value {
        self.frames(output, label)
            .pop()
            .unwrap_or_else(|| panic!("{label} emitted no JSON"))
    }

    /// One timed `fork` sample: `spawn` -> the fork's first `200 OK`, then `drop -f`.
    pub(super) fn sample(&self, name: &str) -> Duration {
        println!("loadavg at `{name}` start: {}", Self::loadavg());
        create_fork_branch(&self.project, name);
        let started = Instant::now();
        let fork = self.run(&["fork", name, "--json"]);
        let cli_total = started.elapsed();
        let reply = self.json(&fork, &format!("fork {name}"));
        let world = reply["world"].as_str().expect("fork world").to_owned();
        let snapshot_ms = reply["snapshot_ms"]
            .as_u64()
            .expect("fork --json must report `snapshot_ms`");
        // `snapshot_ms` is reported, never gated on the clock: it includes a whole-filesystem
        // `syncfs`, so a loaded runner stretches it (`specs/02` quotes a quiet median of ~230ms).
        // The deterministic claim, checked below, is that the fork's checkout and world are Btrfs
        // subvolumes, not copies, and that its cost does not scale with the checkout, which
        // `fork_cost` proves with a ratio.
        let snapshot_project = self.project.join(".forks").join(name);
        let snapshot_world = self.store_root.join("worlds").join(&world);
        for (label, path) in [("checkout", &snapshot_project), ("world", &snapshot_world)] {
            assert!(
                is_subvolume_path(path)
                    .unwrap_or_else(|error| panic!("probe {}: {error}", path.display())),
                "the fork {label} must be a CoW Btrfs subvolume, not a copy: {} ({reply})",
                path.display()
            );
        }
        let get_started = Instant::now();
        let response = self.get(&format!("{world}.localhost"), "/");
        let get_root = get_started.elapsed();
        assert_object(&response, "Slipfork demo");
        let elapsed = started.elapsed();
        // After the timed GET, every shipped row must already have finished, not just `front`.
        let frames = self.frames(&fork, &format!("fork {name}"));
        for row in [
            "pg", "cache", "uploads", "assets", "api", "worker", "front", "mailpit",
        ] {
            assert!(
                frames
                    .iter()
                    .any(|frame| frame["event"] == "finished" && frame["name"] == row),
                "fork `{name}` must finish `{row}` before publishing: {frames:?}"
            );
        }
        // Zero rebuilds and zero re-syncs: every shipped image is adopted `cached`, and no setup or
        // hook command executes again. The warm rows must surface as `up to date`, not vanish.
        for frame in &frames {
            if frame["event"] != "finished" {
                continue;
            }
            let kind = frame["kind"].as_str().unwrap_or_default();
            assert!(
                kind != "setup" && kind != "hook",
                "fork `{name}` must re-run no setup/hook step: {frame}"
            );
            if kind == "image" {
                assert_eq!(
                    frame["state"], "cached",
                    "every fork image must be adopted `cached`: {frame}"
                );
            }
        }
        for name in ["uv sync", "pnpm install"] {
            assert!(
                frames.iter().any(|frame| {
                    frame["event"] == "up-to-date"
                        && frame["kind"] == "setup"
                        && frame["name"] == name
                }),
                "the warm `{name}` setup row must report `up to date`: {frames:?}"
            );
        }
        assert!(
            frames.iter().any(|frame| {
                frame["event"] == "up-to-date"
                    && frame["kind"] == "hook"
                    && frame["name"]
                        .as_str()
                        .is_some_and(|name| name.ends_with(":pre-deploy"))
            }),
            "the warm `*:pre-deploy` hook row must report `up to date`: {frames:?}"
        );
        let status = self.get(&format!("{world}.localhost"), "/api/status");
        assert!(
            status.contains("\"counts\":"),
            "the forked API must serve `/api/status`: {status}"
        );
        Self::report_fork_phases(name, cli_total, get_root, elapsed, &frames);
        println!("fork sample `{name}`: {elapsed:?} (snapshot_ms={snapshot_ms})");
        let drop = self.run(&["drop", name, "-f", "--json"]);
        let _ = self.json(&drop, &format!("drop {name}"));
        elapsed
    }

    /// The host load the fork samples ran under: the first three fields of `/proc/loadavg`.
    pub(super) fn loadavg() -> String {
        fs::read_to_string("/proc/loadavg").map_or_else(
            |error| format!("unreadable ({error})"),
            |text| {
                text.split_whitespace()
                    .take(3)
                    .collect::<Vec<_>>()
                    .join(" ")
            },
        )
    }

    /// One line per fork: the wall time split into the CLI run and the first `GET /` (plus the
    /// remainder), then every settled row's own duration, slowest first, so a regression names
    /// the phase that moved. Measurement only; no gate reads these numbers.
    pub(super) fn report_fork_phases(
        name: &str,
        cli_total: Duration,
        get_root: Duration,
        wall: Duration,
        frames: &[serde_json::Value],
    ) {
        let other = wall.saturating_sub(cli_total + get_root);
        let mut rows: Vec<(u64, String)> = frames
            .iter()
            .filter(|frame| frame["event"] == "finished")
            .filter_map(|frame| {
                let ms = frame["duration_ms"]
                    .as_u64()
                    .or_else(|| frame["elapsed_ms"].as_u64())?;
                let label = format!(
                    "{}:{}={ms}ms",
                    frame["kind"].as_str().unwrap_or("?"),
                    frame["name"].as_str().unwrap_or("?")
                );
                Some((ms, label))
            })
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.0));
        let rows: Vec<String> = rows.into_iter().map(|(_, label)| label).collect();
        println!(
            "fork phases `{name}`: wall={}ms cli_total={}ms get_root={}ms other={}ms finished (slowest first): {}",
            wall.as_millis(),
            cli_total.as_millis(),
            get_root.as_millis(),
            other.as_millis(),
            rows.join(" ")
        );
    }

    pub(super) fn fork_project(&self) -> PathBuf {
        self.project.join(".forks/feat-auth")
    }

    pub(super) fn fork_world(&self) -> PathBuf {
        self.store_root.join("worlds/feat-auth--demo")
    }

    pub(super) fn shutdown_daemon(&self) {
        let socket = self.runtime.join("daemon.sock");
        if let Ok(mut stream) = UnixStream::connect(socket) {
            let _ = stream.write_all(b"{\"v\":1,\"id\":\"bye\",\"method\":\"shutdown\"}\n");
            let mut reply = [0_u8; 256];
            let _ = stream.read(&mut reply);
        }
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        // A panicked rollback journey may leave the isolated registry read-only.
        let _ = fs::set_permissions(
            self.state_home.join("slipfork"),
            fs::Permissions::from_mode(0o755),
        );
        if self.runtime.join("daemon.sock").exists() {
            let _ = self.run(&["drop", "feat-auth", "-f"]);
            let _ = self.run(&["down"]);
            self.shutdown_daemon();
        }
        self.daemons.0.stop();
        let engine = BtrfsEngine::new(StoreLayout::at(&self.store_root));
        if let Ok(world) = WorldName::parse("demo") {
            let _ = engine.drop_world(&world);
        }
        // `_run` reaps the subvolumes and folders of this lab after this body returns.
    }
}

/// Collects every real Btrfs subvolume below `directory` (nested ones included).
pub(super) fn collect_subvolumes(directory: &Path, found: &mut Vec<PathBuf>) {
    if !directory.is_dir() {
        return;
    }
    if is_subvolume_path(directory).unwrap_or(false) {
        found.push(directory.to_path_buf());
    }
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry
            .file_type()
            .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
        {
            collect_subvolumes(&path, found);
        }
    }
}
