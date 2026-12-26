//! Journey 3: hook boots, a failing hook, zero-escape `NO_COLOR` and the `logs` shapes.

use super::*;
use crate::spawn::SpawnExplained;

pub(super) fn phase(project: &Path, env: &LabEnv) {
    // 4. A hook boot on the colour PTY: no hook bytes, and a `SIGWINCH` resize keeps the same
    //    append-only narrative. (Replaces `ESC[1;39r`/`ESC[1;29r`/`ESC[30;1H`: with no scroll
    //    region or addressed pane row there is nothing to re-apply, so the substitute proves the
    //    hook rows still stream after the resize and the status line re-measures to the new width.)
    fs::write(project.join("Forkfile"), HOOK_FORKFILE).expect("write the hook Forkfile");
    assert!(project.join("Forkfile").is_file());
    // The 100-column resize waits until the hook's first streamed row is on screen instead of a
    // guessed delay: a cold store reaches the hook at a variable time, and every 120-column frame
    // painted before the hook row is then pre-resize.
    let hook_boot = run_pty(
        project,
        env,
        &["up"],
        &[],
        Some(pty::ResizeWhen {
            what: "the hook's first streamed row \" rolling-tail-1\"",
            ready: &|text: &str| text.contains(" rolling-tail-1\r\n"),
            rows: 30,
            cols: 100,
        }),
    );
    assert!(
        hook_boot.status.success(),
        "PTY `slipfork up` with hook failed: {:?}",
        hook_boot.output
    );
    assert_append_only(&hook_boot.output, "colour-PTY `up` (SIGWINCH 30×100)");
    let hook_readable = plain(&hook_boot.output);
    // The hook is a phase row: its own command anchors it, and every child line streams under it
    // in the gutter shape instead of being swallowed.
    assert!(
        hook_readable.contains("[1/") && hook_readable.contains("hook"),
        "the hook phase row must name its verb: {hook_readable}"
    );
    assert!(
        hook_readable.contains("│ rolling-tail-1") && hook_readable.contains("│ rolling-tail-2"),
        "hook output must stream under the phase row: {hook_readable}"
    );
    let tail_1 = hook_boot
        .output
        .find(" rolling-tail-1\r\n")
        .expect("the first streamed hook row");
    let tail_2 = hook_boot
        .output
        .find(" rolling-tail-2\r\n")
        .expect("the second streamed hook row");
    assert!(tail_1 < tail_2, "hook lines arrive in order");
    let resized_frames = status_frames(&hook_boot.output[tail_1..tail_2]);
    assert!(
        !resized_frames.is_empty(),
        "the status line must repaint while the hook sleeps: {:?}",
        hook_boot.output
    );
    let before_resize = status_frames(&hook_boot.output[..tail_1]);
    assert!(
        before_resize
            .iter()
            .any(|frame| frame.chars().count() > 100),
        "the 120-column status line must overflow 100 cells before SIGWINCH: {before_resize:?}"
    );
    let width = resized_frames
        .iter()
        .rev()
        .find(|frame| frame.chars().any(|glyph| BRAILLE.contains(glyph)))
        .map(|frame| frame.chars().count())
        .unwrap_or(0);
    assert!(
        (90..=100).contains(&width),
        "the post-SIGWINCH status line is re-measured into 100 columns, got {width}: {resized_frames:?}"
    );

    // 4b. A failing hook keeps the append-only rows and prints one crisp failure line; the old
    //     `ESC[r` restore pin is replaced by the no-region/no-address invariant above.
    let stopped = run(project, env, &["down"]);
    assert!(stopped.status.success(), "{stopped:?}");
    fs::write(project.join("Forkfile"), FAIL_FORKFILE).expect("write the failing Forkfile");
    assert!(project.join("Forkfile").is_file());
    let failed = run_pty(project, env, &["up"], &[], None);
    assert!(
        !failed.status.success(),
        "a failing hook must fail `up`: {:?}",
        failed.output
    );
    assert_append_only(&failed.output, "colour-PTY `up` (failing hook)");
    let failed_readable = plain(&failed.output);
    assert!(
        failed_readable.contains('✗')
            && failed_readable.contains("hook")
            && failed_readable.contains("failed"),
        "the failed row must render: {failed_readable}"
    );
    assert!(
        failed_readable.contains("✗ hook") && failed_readable.contains("failed (exit 3)"),
        "the verdict names the hook and its exit code: {failed_readable}"
    );
    assert!(
        !failed_readable.contains("Failed to"),
        "the rejected `Failed to …` sentence is gone: {failed_readable}"
    );
    assert_eq!(
        failed_readable.matches("next:").count(),
        1,
        "a failure prints exactly one `next:` line: {failed_readable}"
    );
    assert!(
        failed_readable.contains("next: slipfork logs -r "),
        "the one remedy replays the catalog run: {failed_readable}"
    );
    assert!(
        !failed_readable.contains("check logs with:"),
        "the superseded hint copy is gone: {failed_readable}"
    );
    // A failed boot may have no published live entry; best-effort cleanup before the next boot.
    let _ = run(project, env, &["down"]);

    // 4c. `NO_COLOR`/`TERM=dumb` on a real PTY emit zero escape bytes.
    fs::write(project.join("Forkfile"), ONE_SERVICE).expect("restore the service Forkfile");
    assert!(project.join("Forkfile").is_file());
    for (args, envs) in [
        (&["up"][..], &[("NO_COLOR", "1")][..]),
        (&["restart"][..], &[("TERM", "dumb")][..]),
    ] {
        let output = run_pty(project, env, args, envs, None);
        assert!(
            output.status.success(),
            "{args:?} on a plain PTY failed: {:?}",
            output.output
        );
        assert!(
            !output.output.contains('\u{1b}'),
            "{args:?} with {envs:?} emitted an escape: {:?}",
            output.output
        );
        assert!(
            !output.output.replace("\r\n", "\n").contains('\r'),
            "{args:?} with {envs:?} emitted a raw carriage return: {:?}",
            output.output
        );
        assert!(
            !BRAILLE.chars().any(|glyph| output.output.contains(glyph)),
            "{args:?} must never paint a spinner: {:?}",
            output.output
        );
        assert!(
            output.output.contains('✓'),
            "{args:?} must keep the append-only verdict shape: {:?}",
            output.output
        );
        if args == ["up"] {
            // A step that streams nothing earns only its later verdict, so a cached image and a
            // silent service never open a `→` row; the plan's `✓ [i/n]` row still ships.
            assert!(
                output.output.contains("✓ ["),
                "{args:?} must keep the append-only plan rows: {:?}",
                output.output
            );
        }
    }

    // 5. `down` keeps captures: every logs shape replays history, and `-f` follows the next `up`.
    let stopped = run(project, env, &["down"]);
    assert!(stopped.status.success(), "{stopped:?}");
    fs::write(project.join("Forkfile"), ONE_SERVICE).expect("restore the service Forkfile");
    let history = run(project, env, &["logs", "alpha"]);
    assert!(history.status.success(), "{history:?}");
    let history_text = String::from_utf8_lossy(&history.stdout).into_owned();
    assert!(history_text.contains("alpha"), "{history_text:?}");
    let dividers = history_text.matches("── alpha started ──").count();
    assert!(
        dividers > 0,
        "alpha history must carry a boot divider: {history_text:?}"
    );

    let bare = run(project, env, &["logs"]);
    assert!(bare.status.success(), "{bare:?}");
    let bare_text = String::from_utf8_lossy(&bare.stdout).into_owned();
    assert!(
        bare_text.contains("alpha │") || bare_text.contains("alpha ┃"),
        "{bare_text:?}"
    );
    let windowed = run(project, env, &["logs", "--since", "5m"]);
    assert!(windowed.status.success(), "{windowed:?}");
    let windowed_text = String::from_utf8_lossy(&windowed.stdout).into_owned();
    assert!(
        windowed_text.contains("alpha │") || windowed_text.contains("alpha ┃"),
        "{windowed_text:?}"
    );
    let all = run(project, env, &["logs", "-a"]);
    assert!(all.status.success(), "{all:?}");
    assert!(
        String::from_utf8_lossy(&all.stdout)
            .lines()
            .any(|line| line.contains("alpha") && (line.contains('│') || line.contains('┃'))),
        "{:?}",
        String::from_utf8_lossy(&all.stdout)
    );

    // A follower started while the world is down picks up the next boot's capture divider.
    let mut follower = Command::new(binary())
        .args(["logs", "-f", "alpha"])
        .current_dir(project)
        .env("XDG_RUNTIME_DIR", &env.runtime)
        .env("XDG_STATE_HOME", &env.state)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn_explained("logs -f must start");
    let mut pipe = follower.stdout.take().expect("follower stdout");
    let seen = Arc::new(std::sync::Mutex::new(String::new()));
    let sink = Arc::clone(&seen);
    let reader = std::thread::spawn(move || {
        let mut chunk = [0_u8; 4096];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    if let Ok(mut text) = sink.lock() {
                        text.push_str(&String::from_utf8_lossy(&chunk[..read]));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    std::thread::sleep(Duration::from_millis(600));
    let up = run(project, env, &["up"]);
    assert!(
        up.status.success(),
        "follower `up` failed: {}",
        String::from_utf8_lossy(&up.stderr)
    );
    wait_until_or_panic(
        "the follower to replay the next boot",
        Duration::from_secs(60),
        || {
            seen.lock()
                .is_ok_and(|text| text.matches("── alpha started ──").count() > dividers)
        },
    );
    if let Ok(pid) = i32::try_from(follower.id()) {
        // SAFETY: `kill(2)` targets the child we spawned.
        unsafe {
            libc::kill(pid, libc::SIGINT);
        }
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        match follower.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                let _ = follower.kill();
                break follower.wait().expect("kill follower");
            }
            Err(error) => panic!("cannot wait for `logs -f`: {error}"),
        }
    };
    let _ = reader.join();
    assert_eq!(status.code(), Some(0), "Ctrl-C on `logs -f` must exit 0");

    let stopped = run(project, env, &["down"]);
    assert!(stopped.status.success(), "{stopped:?}");
    wait_until_or_panic(
        "every world to report stopped",
        Duration::from_secs(60),
        || {
            let ps = run(project, env, &["ps", "--json"]);
            let text = String::from_utf8_lossy(&ps.stdout).into_owned();
            ps.status.success()
                && text.contains("\"state\":\"stopped\"")
                && !text.contains("\"state\":\"live\"")
        },
    );

    // 6. A followed world that reboots keeps its follower: one reboot line, the new boot's rows once
    //    each, the service the reboot added, `--json` parseable throughout, a clean end on `down`,
    //    and a failed reboot that ends the follower instead of hanging it.
    reboot_follow(project, env);
}

/// Forkfile after a reboot: `alpha` prints a marker of its new boot and `beta` is a service the
/// reboot adds, so a reattached follower must show both.
const REBOOT_FORKFILE: &str = "# forkfile: 0.1\n\
postgres pg {\n  version 18\n}\n\
valkey cache\n\
s3 uploads {\n  policy public-read\n  cdn assets-cdn\n}\n\
image box from python:3.13-slim {\n\
\x20 service alpha {\n    port 8101\n    route /alpha\n    run: sh -c 'echo alpha-boot-two-1; echo alpha-boot-two-2; echo alpha-boot-two-3; echo alpha-boot-two-4; echo alpha-boot-two-5; exec python3 -m http.server 8101'\n  }\n\
\x20 service beta {\n    run: sh -c 'echo beta-boot-two; exec sleep 3600'\n  }\n\
}\n";

/// Forkfile for the first boot of the reboot journey: `alpha` prints a marker the follower waits on.
const FIRST_BOOT_FORKFILE: &str = "# forkfile: 0.1\n\
postgres pg {\n  version 18\n}\n\
valkey cache\n\
s3 uploads {\n  policy public-read\n  cdn assets-cdn\n}\n\
image box from python:3.13-slim {\n\
\x20 service alpha {\n    port 8101\n    route /alpha\n    run: sh -c 'echo alpha-boot-one; exec python3 -m http.server 8101'\n  }\n\
}\n";

/// A `logs -f` child whose stdout and stderr a reader thread collects, so the test can wait on what
/// it printed, bound how long it may run, and kill it on every exit path.
struct Follower {
    child: std::process::Child,
    out: Arc<std::sync::Mutex<Vec<u8>>>,
    err: Arc<std::sync::Mutex<Vec<u8>>>,
}

impl Follower {
    fn spawn(project: &Path, env: &LabEnv, args: &[&str], no_color: bool) -> Self {
        let mut command = Command::new(binary());
        command
            .args(["logs", "-f"])
            .args(args)
            .current_dir(project)
            .env("XDG_RUNTIME_DIR", &env.runtime)
            .env("XDG_STATE_HOME", &env.state)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if no_color {
            command.env("NO_COLOR", "1");
        }
        let mut child = command.spawn_explained("logs -f must start");
        let out = collect(child.stdout.take().expect("follower stdout"));
        let err = collect(child.stderr.take().expect("follower stderr"));
        Self { child, out, err }
    }

    fn text(&self) -> String {
        let bytes = self.out.lock().expect("follower stdout lock");
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn stderr_text(&self) -> String {
        let bytes = self.err.lock().expect("follower stderr lock");
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// Waits until `check` holds over the follower's stdout, failing with its output if the child
    /// exits first or the budget runs out.
    fn await_output(&mut self, what: &str, budget: Duration, check: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + budget;
        loop {
            let text = self.text();
            if check(&text) {
                return;
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                panic!(
                    "`logs -f` exited ({status}) while waiting for {what}\nstdout: {text}\nstderr: {}",
                    self.stderr_text()
                );
            }
            assert!(
                Instant::now() < deadline,
                "timed out after {}s waiting for {what}\nstdout: {text}\nstderr: {}",
                budget.as_secs(),
                self.stderr_text()
            );
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    /// Waits for the child to end on its own; past the budget it is killed and the test fails.
    fn wait_exit(&mut self, budget: Duration) -> std::process::ExitStatus {
        let deadline = Instant::now() + budget;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return status,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Ok(None) => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    panic!(
                        "`logs -f` did not end within {}s\nstdout: {}\nstderr: {}",
                        budget.as_secs(),
                        self.text(),
                        self.stderr_text()
                    );
                }
                Err(error) => panic!("cannot wait for `logs -f`: {error}"),
            }
        }
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Drains one child pipe on a thread into a shared byte buffer.
fn collect(mut pipe: impl Read + Send + 'static) -> Arc<std::sync::Mutex<Vec<u8>>> {
    let sink = Arc::new(std::sync::Mutex::new(Vec::new()));
    let writer = Arc::clone(&sink);
    std::thread::spawn(move || {
        let mut chunk = [0_u8; 4096];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    if let Ok(mut bytes) = writer.lock() {
                        bytes.extend_from_slice(&chunk[..read]);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    sink
}

fn reboot_follow(project: &Path, env: &LabEnv) {
    fs::write(project.join("Forkfile"), FIRST_BOOT_FORKFILE)
        .expect("write the first-boot Forkfile");
    let booted = run(project, env, &["up"]);
    assert!(
        booted.status.success(),
        "the first boot must succeed: {}",
        String::from_utf8_lossy(&booted.stderr)
    );

    // The follower attaches to this world before the reboot begins: its first boot's marker shows.
    let mut follower = Follower::spawn(project, env, &["--json"], true);
    follower.await_output(
        "the first boot's alpha row",
        Duration::from_secs(120),
        |text| text.contains("alpha-boot-one"),
    );
    fs::write(project.join("Forkfile"), REBOOT_FORKFILE).expect("write the rebooting Forkfile");
    let rebooted = run(project, env, &["up"]);
    assert!(
        rebooted.status.success(),
        "the reboot `up` must succeed: {}",
        String::from_utf8_lossy(&rebooted.stderr)
    );
    follower.await_output(
        "the rebooted alpha's last row and the added beta row",
        Duration::from_secs(120),
        |text| text.contains("alpha-boot-two-5") && text.contains("beta-boot-two"),
    );

    // `down` ends the follower: exit 0, one `stopped` line, and no error or remedy.
    let stopped = run(project, env, &["down"]);
    assert!(stopped.status.success(), "{stopped:?}");
    let status = follower.wait_exit(Duration::from_secs(90));
    let text = follower.text();
    let stderr = follower.stderr_text();
    assert_eq!(
        status.code(),
        Some(0),
        "`down` ends the follower with exit 0: stdout {text} stderr {stderr}"
    );
    assert!(
        !stderr.contains("error") && !stderr.contains("next:"),
        "a stopped world prints no error or remedy: {stderr}"
    );
    for number in 1..=5 {
        let row = format!("alpha-boot-two-{number}");
        assert_eq!(
            text.matches(&row).count(),
            1,
            "the new boot's {row} row is shown exactly once: {text}"
        );
    }
    assert_eq!(
        text.matches("beta-boot-two").count(),
        1,
        "the service the reboot added is shown once: {text}"
    );
    assert_eq!(
        text.matches("is rebooting").count(),
        1,
        "a reboot prints exactly one line: {text}"
    );
    assert!(
        text.find("is rebooting") < text.find("alpha-boot-two-1"),
        "the reboot line comes before the new boot's rows: {text}"
    );
    let rows: Vec<&str> = text.lines().collect();
    assert_eq!(rows.last().copied(), Some("{\"exit\":0}"), "{text}");
    assert!(
        rows.iter()
            .rev()
            .nth(1)
            .is_some_and(|row| row.contains("\"kind\":\"divider\"") && row.contains("stopped")),
        "the last row before the exit trailer names the stop: {text}"
    );
    for line in rows {
        if let Err(error) = serde_json::from_str::<serde_json::Value>(line) {
            panic!("every `--json` line must parse through `down` ({error}): {line}");
        }
    }

    // A reboot that fails leaves no live world: the follower prints the refusal and exits non-zero.
    fs::write(project.join("Forkfile"), REBOOT_FORKFILE).expect("restore the rebooting Forkfile");
    let booted = run(project, env, &["up"]);
    assert!(
        booted.status.success(),
        "the boot before the failing reboot must succeed: {}",
        String::from_utf8_lossy(&booted.stderr)
    );
    let mut human = Follower::spawn(project, env, &[], true);
    human.await_output(
        "the rebooted alpha rows",
        Duration::from_secs(120),
        |text| text.contains("alpha-boot-two-5"),
    );
    fs::write(project.join("Forkfile"), FAIL_SERVICE_FORKFILE).expect("write the failing Forkfile");
    let failed = run(project, env, &["up"]);
    assert!(
        !failed.status.success(),
        "the failing reboot must fail `up`"
    );
    let status = human.wait_exit(Duration::from_secs(120));
    let combined = format!("{}{}", human.text(), human.stderr_text());
    assert!(
        !status.success(),
        "a failed reboot ends the follower non-zero: {combined}"
    );
    assert_eq!(
        combined.matches("did not come back up").count(),
        1,
        "a failed reboot names itself exactly once: {combined}"
    );
    assert!(
        combined.contains("next: slipfork up"),
        "the failed reboot names its one next step: {combined}"
    );
    assert_eq!(
        combined.matches("boom: missing DATABASE_URL").count(),
        1,
        "the failed boot's own error line is shown exactly once: {combined}"
    );
    let _ = run(project, env, &["down"]);
    fs::write(project.join("Forkfile"), ONE_SERVICE).expect("restore the service Forkfile");
}
