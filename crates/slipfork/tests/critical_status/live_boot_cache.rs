//! Journey 6: pipe, eleven-step, mixed and cached builds, and a boot-time service failure.

use super::*;

pub(super) fn phase(project: &Path, env: &LabEnv) {
    // 9. `NO_COLOR` on a pipe is append-only: two levels, indent-4 gutter, zero escapes.
    let pipe_stamp = unique_suffix();
    fs::write(
        project.join("Dockerfile"),
        format!(
            "FROM python:3.13-slim\nCOPY . /app\nWORKDIR /app\n\
             RUN sh -c 's={pipe_stamp}; echo a-$s; echo b-$s >&2'\n\
             RUN sh -c 'echo out-{pipe_stamp}; echo err-{pipe_stamp} >&2; exit 3'\n"
        ),
    )
    .expect("write the uncached piped Dockerfile");
    let piped = run(project, env, &["up"]);
    assert!(!piped.status.success(), "{piped:?}");
    let piped_out = String::from_utf8_lossy(&piped.stdout).into_owned();
    let piped_err = String::from_utf8_lossy(&piped.stderr).into_owned();
    let piped_all = format!("{piped_out}\n{piped_err}");
    assert!(!piped_all.contains('\u{1b}'), "zero escapes: {piped_all}");
    assert!(!piped_all.contains('\r'), "no `\\r` redraws: {piped_all}");
    assert!(
        !BRAILLE.chars().any(|glyph| piped_all.contains(glyph)),
        "no spinner frames: {piped_all}"
    );
    assert!(piped_out.contains("→ [1/2] image  web"), "{piped_out}");
    assert!(piped_out.contains("  ✓ 1/5 from"), "{piped_out}");
    assert!(piped_out.contains("python:3.13-slim"), "{piped_out}");
    assert!(piped_out.contains("  → 4/5 run"), "{piped_out}");
    for bracketed in ["[1/5]", "[2/5]", "[3/5]", "[4/5]", "[5/5]"] {
        assert!(
            !piped_all.contains(bracketed),
            "append-only inner rows must never carry `{bracketed}`: {piped_all}"
        );
    }
    assert!(
        piped_out.contains(&format!("    │ a-{pipe_stamp}")),
        "{piped_out}"
    );
    assert!(
        piped_out.contains(&format!("    ┃ b-{pipe_stamp}")),
        "{piped_out}"
    );
    assert_eq!(
        piped_out
            .matches(&format!("    │ out-{pipe_stamp}"))
            .count(),
        1,
        "append-only must not repeat child output on failure: {piped_out}"
    );
    assert_eq!(
        piped_out
            .matches(&format!("    ┃ err-{pipe_stamp}"))
            .count(),
        1,
        "append-only must not repeat stderr output on failure: {piped_out}"
    );
    assert!(
        !piped_all.contains("built ") && !piped_all.contains("✓ image web"),
        "a failed build must never print a build-end row: {piped_all}"
    );
    assert!(
        piped_out.contains("✗ [1/2] image  web  failed at 5/5"),
        "the piped failed image row names the last started step: {piped_out}"
    );
    assert!(
        piped_out
            .lines()
            .any(|line| line.starts_with("  → 5/5 run")),
        "the piped failing instruction keeps its indented stream header: {piped_out}"
    );
    assert!(
        !piped_all.contains("\n\n\n"),
        "the piped failure block follows at most one blank line: {piped_all}"
    );
    assert_eq!(
        piped_err.matches("error: ").count(),
        1,
        "one plain failure line: {piped_all}"
    );
    assert!(
        !piped_err.contains("\n\n\nerror:"),
        "at most one blank line before `error:`: {piped_all}"
    );
    assert!(
        piped_err.contains("error: build `web` failed"),
        "the one stderr failure names the build: {piped_all}"
    );
    assert_eq!(piped_err.matches("next: ").count(), 1, "{piped_all}");
    assert_eq!(
        piped_err.matches("slipfork logs -r ").count(),
        1,
        "{piped_all}"
    );
    for forbidden in [
        "sha256",
        "sealed",
        "reusing cache",
        "crun",
        "Failed to",
        "registry-1.docker.io",
    ] {
        assert!(
            !piped_all.contains(forbidden),
            "`{forbidden}` must never appear on a non-`-v` pipe: {piped_all}"
        );
    }

    // 9b. An eleven-instruction Dockerfile proves the padded `i/11` counter column (` 1/11` vs
    //     `10/11`), one settled row per instruction in declaration order, and one `→` stream header
    //     per executed instruction. The bottom bar keeps outer `total == 2` and switches its label
    //     from the inner step to `[2/2] start api`.
    let first_stamp = unique_suffix();
    let second_stamp = unique_suffix();
    let dockerfile = |stamp: &str, last_two: &str| -> String {
        let mut lines = vec![
            "FROM python:3.13-slim".to_owned(),
            "WORKDIR /app".to_owned(),
        ];
        for index in 3..=11 {
            let run = if index >= 10 { last_two } else { stamp };
            lines.push(format!("RUN sh -c 'echo step-{index:02}-{run}'"));
        }
        lines.join("\n") + "\n"
    };
    fs::write(
        project.join("Dockerfile"),
        dockerfile(&first_stamp, &first_stamp),
    )
    .expect("write the eleven-instruction Dockerfile");
    let ok_build = run_pty(project, env, &["up"], &[], None);
    assert!(
        ok_build.status.success(),
        "the eleven-instruction Dockerfile must boot cleanly: {:?}",
        ok_build.output
    );
    assert_append_only(&ok_build.output, "colour-PTY eleven-instruction build");
    let ok_shown = plain(&ok_build.output);
    let ok_rows = completed_rows(&ok_build.output);
    let ok_screen = ok_build.screen.text();
    for visible in ["  ✓ 10/11 run", "  ✓ 11/11 run", "✓ [1/2] image  web"] {
        assert!(
            ok_screen.contains(visible),
            "the completed row `{visible}` must survive in the screen scrollback:\n{ok_screen}"
        );
    }
    let ok_fills = panel_fills(&ok_shown);
    assert!(
        ok_fills
            .iter()
            .any(|(filled, _, total)| *filled > 0 && *total == 2),
        "the bottom bar must keep outer `total == 2` and advance fractional fill as steps settle: {ok_fills:?}\n{ok_shown}"
    );
    assert!(
        ok_shown.contains("[1/2] image web · step ") && ok_shown.contains("[2/2] start  api"),
        "the bottom bar label must switch from the inner build step to the outer step:\n{ok_shown}"
    );
    let mut first_rows = vec![
        "→ [1/2] image  web".to_owned(),
        "  ✓  1/11 from".to_owned(),
        "  ✓  2/11 workdir".to_owned(),
    ];
    for index in 3..=11 {
        first_rows.push(format!("→ {index:>2}/11 run"));
        first_rows.push(format!("  ✓ {index:>2}/11"));
    }
    assert_rows_once_in_order(&ok_rows, &first_rows, "eleven-instruction build");
    for bracketed in ["[1/11]", "[2/11]", "[10/11]", "[11/11]"] {
        assert!(
            !ok_shown.contains(bracketed),
            "inner rows must never carry `{bracketed}`:\n{ok_shown}"
        );
    }
    assert!(
        ok_rows.lines().any(|line| {
            let trimmed = line.trim_start();
            trimmed.starts_with("✓ [1/2] image  web") && trimmed.contains("built ")
        }),
        "a fully executed build must settle with a `built` count:\n{ok_rows}"
    );
    assert!(
        ok_rows
            .lines()
            .any(|line| line.trim_start().starts_with("✓ [2/2] start  api")),
        "the outer service row must carry `[2/2]`:\n{ok_rows}"
    );
    for forbidden in [
        "sha256",
        "sealed",
        "reusing cache",
        "crun",
        "Failed to",
        "registry-1.docker.io",
    ] {
        assert!(
            !ok_shown.contains(forbidden),
            "`{forbidden}` must never appear on a succeeding non-`-v` build: {ok_shown}"
        );
    }
    let stopped = run(project, env, &["down"]);
    assert!(stopped.status.success(), "{stopped:?}");

    // 9c. Rebuild with exactly the last two instructions changed: nine instruction cache hits and
    //     two real executions must read `cached 9 · built 2`, with one settled row per instruction
    //     and never a full `built 11 steps` claim.
    fs::write(
        project.join("Dockerfile"),
        dockerfile(&first_stamp, &second_stamp),
    )
    .expect("write the mixed cached/built Dockerfile");
    let mixed = run_pty(project, env, &["up"], &[], None);
    assert!(
        mixed.status.success(),
        "the mixed cached/built build must boot cleanly: {:?}",
        mixed.output
    );
    assert_append_only(&mixed.output, "colour-PTY mixed cached/built build");
    let mixed_rows = completed_rows(&mixed.output);
    assert!(
        mixed_rows.lines().any(|line| {
            let trimmed = line.trim_start();
            trimmed.starts_with("✓ [1/2] image  web") && trimmed.contains("cached 9 · built 2")
        }),
        "nine cached plus two executed instructions must settle as `cached 9 · built 2`:\n{mixed_rows}"
    );
    assert!(
        !mixed_rows.contains("built 11 steps"),
        "a partial rebuild must never claim `built 11 steps`:\n{mixed_rows}"
    );
    for index in 1..=11 {
        let settled = format!("  ✓ {index:>2}/11");
        assert_eq!(
            mixed_rows.matches(&settled).count(),
            1,
            "{settled:?} must print exactly once (cache hits settle like executed rows):\n{mixed_rows}"
        );
    }
    let stopped = run(project, env, &["down"]);
    assert!(stopped.status.success(), "{stopped:?}");

    // 9d. Warm re-up on the now fully cached image: `✓ [1/2] image  web  cached`, with all eleven
    //     cache hits replayed once and no `built` claim.
    let cached_up = run_pty(project, env, &["up"], &[], None);
    assert!(
        cached_up.status.success(),
        "warm cached `up` must boot cleanly: {:?}",
        cached_up.output
    );
    assert_append_only(&cached_up.output, "colour-PTY cached boot");
    let cached_rows = completed_rows(&cached_up.output);
    let cached_screen = cached_up.screen.text();
    assert!(
        cached_screen.contains("✓ [1/2] image  web")
            && !cached_screen.contains("✓ 11/11")
            && !cached_screen.contains("✓  1/11"),
        "a fully cached image settles as one verdict with zero inner rows:\n{cached_screen}"
    );
    assert!(
        cached_rows.lines().any(|line| {
            let trimmed = line.trim_start();
            trimmed.starts_with("✓ [1/2] image  web")
                && trimmed.contains("cached")
                && !trimmed.contains("cached 9")
        }),
        "a cached image must settle as `✓ [1/2] image  web  cached`:\n{cached_rows}"
    );
    assert!(
        !cached_rows.contains("  ✓ ") && !cached_rows.contains("built "),
        "a cached image never replays instruction rows or claims a build:\n{cached_rows}"
    );
    let stopped = run(project, env, &["down"]);
    assert!(stopped.status.success(), "{stopped:?}");

    // 9e. Boot-time service failure on the colour PTY: outer `✗ [2/2] start  web`, indent-2
    //     gutter in arrival order (`│ starting web` above `┃ boom`), one verdict, and one `next:`.
    fs::write(project.join("Forkfile"), FAIL_SERVICE_FORKFILE)
        .expect("write the failing-service Forkfile");
    let svc_failed = run_pty(project, env, &["up"], &[], None);
    assert!(
        !svc_failed.status.success(),
        "a failing service must fail `up`: {:?}",
        svc_failed.output
    );
    assert_append_only(&svc_failed.output, "colour-PTY failing service");
    let svc_shown = plain(&svc_failed.output);
    let svc_screen = svc_failed.screen.text();
    assert!(
        svc_screen
            .lines()
            .any(|line| line.starts_with("✗ [2/2] start  web")),
        "the failing service expands its outer `[2/2] start  web` row:\n{svc_screen}"
    );
    let out_pos = svc_screen
        .find("  │ starting web")
        .unwrap_or_else(|| panic!("missing indent-2 stdout gutter line:\n{svc_screen}"));
    let err_pos = svc_screen
        .find("  ┃ boom: missing DATABASE_URL")
        .unwrap_or_else(|| panic!("missing indent-2 stderr gutter line:\n{svc_screen}"));
    assert!(
        out_pos < err_pos,
        "`│ starting web` must render above `┃ boom: missing DATABASE_URL`:\n{svc_screen}"
    );
    assert_eq!(
        svc_shown.matches("✗ start web failed (exit 7)").count(),
        1,
        "service failure prints exactly one verdict:\n{svc_shown}"
    );
    assert_eq!(
        svc_shown.matches("next: slipfork logs -r ").count(),
        1,
        "service failure prints exactly one `next:`:\n{svc_shown}"
    );
    let _ = run(project, env, &["down"]);
}
