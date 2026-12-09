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
}
