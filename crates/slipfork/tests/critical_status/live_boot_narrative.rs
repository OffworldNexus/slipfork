//! Journey 5: the two-level colour narrative, the verdict, and the `-v` runtime row.

use super::*;

pub(super) fn phase(project: &Path, env: &LabEnv) {
    // 7. The owner-visible two-level narrative under a real colour PTY: outer `→ [1/2] image web`,
    //    indented `n/N` spinner phase row with indent-4 live gutter output + level-2 bar label
    //    while the child sleeps, collapsed settled inner rows, one expanded failure, and a single
    //    verdict + remedy. Fresh stamp so step 4 executes live rather than hitting step cache.
    let pty_stamp = unique_suffix();
    fs::write(
        project.join("Dockerfile"),
        format!(
            "FROM python:3.13-slim\nCOPY . /app\nWORKDIR /app\n\
             RUN sh -c 's={pty_stamp}; echo a-$s; sleep 1; echo b-$s >&2'\n\
             RUN sh -c 'echo out-{pty_stamp}; echo err-{pty_stamp} >&2; exit 3'\n"
        ),
    )
    .expect("write the uncached PTY Dockerfile");
    let narrative = run_pty(project, env, &["up"], &[], None);
    assert!(
        !narrative.status.success(),
        "the exit-3 `RUN` must fail `up`: {:?}",
        narrative.output
    );
    assert_append_only(&narrative.output, "colour-PTY failing build");
    // Append-only substitute for the removed DECSC (`ESC7`) park: completed rows advance the
    // cursor, so the live status frame after the streamed `│ a-…` line proves the `sleep 1`
    // window, and the `│ b-…` line arrives as a later completed row.
    let a_row = format!("a-{pty_stamp}\r\n");
    let b_row = format!("b-{pty_stamp}\r\n");
    let a_at = narrative
        .output
        .find(&a_row)
        .unwrap_or_else(|| panic!("no streamed `a` row: {:?}", narrative.output));
    let b_at = narrative
        .output
        .find(&b_row)
        .unwrap_or_else(|| panic!("no streamed `b` row: {:?}", narrative.output));
    assert!(a_at < b_at, "the `sleep 1` lines arrive in order");
    let live_frames = status_frames(&narrative.output[a_at..b_at]);
    assert!(
        live_frames.iter().any(|frame| {
            frame.contains("4/5 run") && frame.chars().any(|glyph| BRAILLE.contains(glyph))
        }),
        "the status frame between `a` and `b` must paint the live `4/5 run` spinner:\n{live_frames:#?}"
    );
    assert!(
        plain(&narrative.output).contains("[1/2] image web · step 4/5 RUN"),
        "the two-level bar label must name `[1/2] image web · step 4/5 RUN`:\n{}",
        plain(&narrative.output)
    );
    let completed = completed_rows(&narrative.output);
    assert_rows_once_in_order(
        &completed,
        &[
            "→ [1/2] image  web".to_owned(),
            "  ✓ 1/5 from".to_owned(),
            "  ✓ 2/5 copy".to_owned(),
            "  ✓ 3/5 workdir".to_owned(),
            "  ✓ 4/5 run".to_owned(),
            "  → 5/5 run".to_owned(),
            "✗ [1/2] image  web  failed at 5/5".to_owned(),
            "error: build `web` failed".to_owned(),
            "next:".to_owned(),
        ],
        "failing build",
    );
    let shown = plain(&narrative.output);
    assert!(
        !shown.contains("3/10"),
        "internal `outer_total * inner_total` counter `3/10` must never leak into the bar: {shown}"
    );
    assert!(
        shown.contains("→ [1/2] image  web"),
        "a fresh build must open with `→ [1/2] image  web`: {shown}"
    );
    assert!(
        shown.contains("  ✓ 1/5 from")
            && shown.contains("python:3.13-slim")
            && !shown.contains("registry-1.docker.io"),
        "`from` row must carry `python:3.13-slim` as written: {shown}"
    );
    for settled in [
        "  ✓ 1/5 from",
        "  ✓ 2/5 copy",
        "  ✓ 3/5 workdir",
        "  ✓ 4/5 run",
    ] {
        assert!(
            shown.contains(settled),
            "a settled inner step must collapse to one indented `{settled}` row: {shown}"
        );
    }
    for bracketed in ["[1/5]", "[2/5]", "[3/5]", "[4/5]", "[5/5]"] {
        assert!(
            !shown.contains(bracketed),
            "inner Dockerfile rows must never carry `{bracketed}` brackets: {shown}"
        );
    }
    assert!(
        !shown.contains("built ") && !shown.contains("✓ image web"),
        "a failed build must never print the build-end success row: {shown}"
    );
    assert!(
        shown.contains("✗ [1/2] image  web  failed at 5/5"),
        "the failed image row names the last started step: {shown}"
    );
    assert!(
        completed
            .lines()
            .any(|line| line.starts_with("  → 5/5 run")),
        "the failing instruction keeps its indented stream header: {completed}"
    );
    assert!(
        !shown.contains("\n\n\n"),
        "the failure block follows at most one blank line: {shown}"
    );
    assert!(shown.contains(&format!("    │ out-{pty_stamp}")), "{shown}");
    assert!(shown.contains(&format!("    ┃ err-{pty_stamp}")), "{shown}");
    assert!(
        shown.contains("  → 5/5 run"),
        "the failing inner step is still named once at indent 2: {shown}"
    );
    assert_eq!(
        shown.matches("error: build `web` failed").count(),
        1,
        "exactly one verdict: {shown}"
    );
    assert_eq!(
        shown.matches("next: ").count(),
        1,
        "exactly one remedy line: {shown}"
    );
    assert_eq!(
        shown.matches("slipfork logs -r ").count(),
        1,
        "the one remedy names exactly one run: {shown}"
    );
    for forbidden in [
        "sha256",
        "sealed",
        "reusing cache",
        "crun",
        "Failed to",
        " out ",
        " err ",
    ] {
        assert!(
            !shown.contains(forbidden),
            "`{forbidden}` must never appear on the default terminal: {shown}"
        );
    }

    // 8. `-v` keeps the same one verdict and one remedy; when the daemon settles a step with a
    //    runtime fact (the shipped `event["runtime"]` field; a failing instruction may omit it),
    //    the grey (`meta`) `runtime:` row sits between the verdict and the remedy.
    let verbose = run_pty(project, env, &["up", "-v"], &[], None);
    assert!(!verbose.status.success(), "{:?}", verbose.output);
    assert_append_only(&verbose.output, "colour-PTY `up -v`");
    let verbose = plain(&verbose.output);
    let verdict_at = verbose
        .find("error: build `web` failed")
        .unwrap_or_else(|| panic!("no verdict under -v: {verbose}"));
    let next_at = verbose
        .find("next: ")
        .unwrap_or_else(|| panic!("no remedy under -v: {verbose}"));
    assert_eq!(
        verbose.matches("error: build `web` failed").count(),
        1,
        "-v keeps exactly one verdict: {verbose}"
    );
    assert_eq!(
        verbose.matches("next: ").count(),
        1,
        "-v keeps exactly one remedy: {verbose}"
    );
    assert_eq!(
        verbose.matches("slipfork logs -r ").count(),
        1,
        "-v keeps exactly one run remedy: {verbose}"
    );
    if let Some(runtime_at) = verbose.find("runtime: ") {
        assert!(
            verdict_at < runtime_at && runtime_at < next_at,
            "runtime sits between verdict and next: {verbose}"
        );
    }
}
