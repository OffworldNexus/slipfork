//! Journey 1: one colour-PTY boot paints the append-only panel and proves the per-row contract.

use super::*;

pub(super) fn phase(project: &Path, env: &LabEnv, world_id: &str, guard: &mut WorldGuard) {
    // 1. One rich colour-PTY boot: append-only rows in scrollback, one in-place status line,
    //    24-cell panel maths, one row per task. The DECSTBM/`ESC[{row};1H` widget is gone, so the
    //    substitute invariants are "zero cursor addressing", "only `\r\x1b[2K` owns a line", and
    //    "every completed row is newline-terminated", all asserted by `assert_append_only`.
    // Captured before the boot: the boot itself fills `images/`, so only the pre-boot state tells
    // a cold store (every `FROM` pulled, `from` row printed) from a warm one (verdict only).
    let store_was_warm = store_has_images(Path::new(&guard.store_root));
    let boot = run_pty(project, env, &["up"], &[], None);
    let boot_log = StoreLayout::at(&guard.store_root)
        .world_logs(&WorldName::parse(&guard.world).expect("world name"))
        .join("host.boot.log");
    if !boot.status.success() {
        guard.keep = true;
        let supervisor = fs::read_to_string(&boot_log)
            .unwrap_or_else(|error| format!("<no host.boot.log: {error}>"));
        panic!(
            "PTY `slipfork up` failed\nstdout: {:?}\nstderr: {:?}\nhost.boot.log:\n{supervisor}",
            boot.output, boot.output
        );
    }
    // The boot log lives in the store: a checkout that gains one reloads a dev server per line.
    assert!(
        !project.join(".slipfork/host.boot.log").exists()
            && !project.join(".slipfork/supervisor.log").exists(),
        "`up` wrote a boot log into the checkout {}",
        project.display()
    );
    assert_append_only(&boot.output, "colour-PTY `up`");
    assert!(
        boot.output.matches("\r\u{1b}[2K").count() > 1,
        "a colour PTY owns the one repainted status line: {:?}",
        boot.output
    );
    assert!(
        BRAILLE.chars().any(|glyph| boot.output.contains(glyph)),
        "a colour PTY must show the Braille spinner: {:?}",
        boot.output
    );
    let readable = plain(&boot.output);
    let runs = bar_runs(&readable);
    assert!(
        !runs.is_empty(),
        "a colour PTY must show the panel bar: {:?}",
        boot.output
    );
    assert!(
        runs.iter().all(|cells| *cells == BAR_CELLS),
        "every panel draw is exactly {BAR_CELLS} cells: {runs:?}"
    );
    let fills = panel_fills(&readable);
    assert!(
        !fills.is_empty(),
        "at least one complete panel draw must be measured: {readable}"
    );
    for (filled, done, total) in fills {
        let low = (done * BAR_CELLS + total / 2) / total;
        let high = ((done + 1).min(total) * BAR_CELLS + total / 2) / total;
        assert!(
            done <= total && filled >= low && filled <= high,
            "filled cells {filled} must lie within outer slot [{done}/{total}..={}/{total}] = [{low}..={high}]: {readable}",
            (done + 1).min(total)
        );
    }
    let boot_rows: Vec<&str> = readable
        .split(['\n', '\r'])
        .filter(|row| row.contains('✓'))
        .collect();
    for resource in ["pg", "cache", "uploads"] {
        assert_eq!(
            boot_rows
                .iter()
                .filter(|row| {
                    row.contains("resource")
                        && row.contains("ready")
                        && row.split_whitespace().any(|cell| cell == resource)
                })
                .count(),
            1,
            "the boot must print exactly one finished `{resource}` row: {readable}"
        );
    }
    assert!(
        readable.contains("alpha") && readable.contains("beta"),
        "both services must render a finished row: {readable}"
    );
    // A warm store prints only the cached verdict `[i/n] image box cached`, so the `from` row is
    // checked only on a cold store; a warm store accepts that verdict instead.
    let rows_match = |wanted: fn(&str) -> bool| readable.split(['\n', '\r']).any(wanted);
    let from_row = rows_match(|row| row.contains("python:3.13-slim") && row.contains("from"));
    let cached_box =
        rows_match(|row| row.contains("image") && row.contains("box") && row.contains("cached"));
    let observed = if store_was_warm { "warm" } else { "cold" };
    assert!(
        (from_row || (store_was_warm && cached_box)) && !readable.contains("registry-1.docker.io"),
        "{observed} store: `from` row must carry the reference as written, never normalized (a warm store may print only the cached `box` verdict): {readable}"
    );
    for forbidden in [
        "sha256",
        "sealed",
        "reusing cache",
        "crun",
        "Failed to",
        "dockerfile",
    ] {
        assert!(
            !readable.contains(forbidden),
            "engine bookkeeping `{forbidden}` must never reach the terminal without `-v`: {readable}"
        );
    }
    // Completed rows are ordinary scrollback lines, printed exactly once each. The old pane
    // asserted `ESC[2K` + `ESC[r` before the verdict; the substitute proves the one status line is
    // erased in place (`\r\x1b[2K`) and every finished row, including the verdict, ends in `\n`.
    let rows = completed_rows(&boot.output);
    let verdict_rows: Vec<&str> = rows
        .lines()
        .filter(|line| line.starts_with("✓ ["))
        .collect();
    assert!(
        !verdict_rows.is_empty(),
        "the boot must settle at least one completed outer row: {rows}"
    );
    let unique: std::collections::BTreeSet<&str> = verdict_rows.iter().copied().collect();
    assert_eq!(
        unique.len(),
        verdict_rows.len(),
        "every completed boot row prints exactly once: {rows}"
    );
    let mut slots: Vec<usize> = verdict_rows
        .iter()
        .map(|row| {
            let open = row.find('[').unwrap_or_else(|| panic!("no counter: {row}"));
            let close = row[open..]
                .find('/')
                .unwrap_or_else(|| panic!("no counter: {row}"));
            row[open + 1..open + close]
                .trim()
                .parse()
                .unwrap_or_else(|_| panic!("no counter: {row}"))
        })
        .collect();
    slots.sort_unstable();
    assert_eq!(
        slots,
        (1..=verdict_rows.len()).collect::<Vec<_>>(),
        "the completed rows cover every plan slot exactly once: {rows}"
    );
    let verdict_at = boot
        .output
        .find("✓ Ready")
        .unwrap_or_else(|| panic!("the final verdict must print: {:?}", boot.output));
    let before_verdict = &boot.output[..verdict_at];
    let clear = before_verdict.rfind("\r\u{1b}[2K").unwrap_or_else(|| {
        panic!("the status line must be erased before the verdict: {before_verdict:?}")
    });
    assert!(
        !before_verdict[clear + 5..].contains('\n'),
        "the verdict follows the one in-place status-line erase, not a stray row: {:?}",
        &before_verdict[clear..]
    );
    assert!(
        boot.output[verdict_at..].contains(&format!("{world_id}.localhost")),
        "the verdict must carry the world URL: {:?}",
        boot.output
    );
}

/// The warm marker the Makefile's cold reset clears: a non-empty `<store>/images` directory.
fn store_has_images(store_root: &Path) -> bool {
    fs::read_dir(store_root.join("images")).is_ok_and(|mut entries| entries.next().is_some())
}
