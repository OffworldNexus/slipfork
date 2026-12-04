//! Streaming, failure output, and width-degradation behavior.

use serde_json::json;

use super::super::super::{Action, Columns, LiveKey, Narrative, Phase, wrap_gutter};
use crate::ui::report::Palette;

#[test]
fn a_degenerate_width_keeps_the_elapsed_cell_and_drops_the_args() {
    let phase = Phase::new(
        LiveKey::Step {
            image: "api".to_owned(),
            index: 3,
        },
        Some((3, 5)),
        "RUN".to_owned(),
        "api".to_owned(),
        "sh -c 'sleep 1; echo done'".to_owned(),
        Columns::default(),
    );
    let row = phase.live_row('⠋', 1200, 12, Palette::new(true));
    assert!(
        console::measure_text_width(&row) <= 12,
        "the live row never exceeds the terminal width: {row:?}"
    );
    assert!(row.contains("1.2s"), "the elapsed cell survives: {row:?}");
    assert!(
        !row.contains("sh -c") && !row.ends_with('…'),
        "the args are dropped, never the progress cell: {row:?}"
    );
}

#[test]
fn twenty_streamed_lines_survive_and_the_failure_never_repeats_them() {
    let plain = Palette::new(false);
    let mut narrative = Narrative::new(false);
    narrative.step(
        &json!({
            "event": "step",
            "image": "api",
            "index": 1,
            "total": 2,
            "instruction": "RUN",
            "args": "sh -c 'burst'",
            "state": "started",
            "elapsed_ms": 0,
        }),
        plain,
    );
    let mut streamed = 0;
    let mut headers = 0;
    for number in 1..=20 {
        for action in narrative.log(
            &json!({
                "event": "log",
                "image": "api",
                "index": 1,
                "stream": "stdout",
                "line": format!("line-{number:02}"),
            }),
            80,
            plain,
        ) {
            match action {
                Action::Output { .. } => streamed += 1,
                Action::Print(_) => headers += 1,
                _ => {}
            }
        }
    }
    assert_eq!(streamed, 20, "all twenty lines stream live");
    assert_eq!(headers, 1, "the step prints one header, never one per line");

    let failed = narrative.failed(
        &json!({
            "event": "failed",
            "phase": "run",
            "target": "api",
            "exit_code": 1,
            "run_id": "5be421",
            "next": "slipfork logs -r 5be421",
        }),
        plain,
    );
    let printed: Vec<&str> = failed
        .iter()
        .filter_map(|action| match action {
            Action::Print(row) => Some(row.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        printed,
        ["  ✗ 1/2 run  sh -c 'burst'"],
        "the append-only failure keeps one `✗` row"
    );
    assert!(
        !failed
            .iter()
            .any(|action| matches!(action, Action::Output { .. })),
        "the twenty already-streamed lines are not replayed"
    );
}

#[test]
fn append_only_tail_prints_one_line_per_phase_and_none_when_settled_or_anchored() {
    let plain = Palette::new(false);
    let mut narrative = Narrative::new(false);
    narrative.step(
        &json!({
            "event": "step",
            "image": "api",
            "index": 1,
            "total": 2,
            "instruction": "RUN",
            "args": "sh -c 'slow'",
            "state": "started",
            "elapsed_ms": 0,
        }),
        plain,
    );
    let tail = |phase: &str| {
        json!({
            "event": "step",
            "image": "api",
            "index": 1,
            "total": 2,
            "instruction": "RUN",
            "args": "sh -c 'slow'",
            "state": "tail",
            "phase": phase,
            "elapsed_ms": 3100,
        })
    };
    let printed = |actions: &[Action]| -> Vec<String> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::Print(row) => Some(row.to_owned()),
                _ => None,
            })
            .collect()
    };

    for phase in ["sealing", "recording", "publishing"] {
        let rows = printed(&narrative.step(&tail(phase), plain));
        assert_eq!(rows.len(), 1, "one line per transition: {rows:?}");
        assert_eq!(
            rows[0],
            format!("    · 1/2 run  3.1s · {phase}"),
            "the append-only tail line names the phase"
        );
        assert!(
            printed(&narrative.step(&tail(phase), plain)).is_empty(),
            "a repeated label is not a new transition, so it never prints twice"
        );
    }
    assert!(
        printed(&narrative.step(&tail("executing"), plain)).is_empty(),
        "execution itself never gets a tail line"
    );
    assert!(
        printed(&narrative.step(&tail("recording"), Palette::new(true))).is_empty(),
        "an anchored pane repaints the row in place instead of printing"
    );
}

#[test]
fn engine_notes_stay_hidden_by_default_and_dim_under_verbose_without_a_gutter() {
    let frame = json!({
        "event": "note",
        "text": "sealed sha256:deadbeef: reusing cache",
    });
    assert!(
        Narrative::new(false)
            .note(&frame, Palette::new(true))
            .is_empty(),
        "default runs hide engine bookkeeping"
    );
    let verbose = Narrative::new(true).note(&frame, Palette::new(true));
    assert_eq!(verbose.len(), 1);
    let Action::Print(row) = &verbose[0] else {
        panic!("expected Action::Print, got {verbose:?}");
    };
    assert_eq!(
        row,
        "  \u{1b}[38;5;244msealed sha256:deadbeef: reusing cache\u{1b}[0m"
    );
    assert!(!row.contains('│') && !row.contains('┃'), "{row:?}");
}

#[test]
fn no_color_journals_emit_zero_escapes_and_zero_carriage_returns() {
    let plain = Palette::new(false);
    let mut narrative = Narrative::new(false);
    let mut actions = Vec::new();
    actions.extend(narrative.started(
        &json!({
            "event": "started",
            "step": 2,
            "total": 2,
            "kind": "service",
            "name": "web",
            "command": "python3 -m http.server 8195",
        }),
        Some((2, 2)),
    ));
    actions.extend(narrative.step(
        &json!({
            "event": "step",
            "image": "api",
            "index": 1,
            "total": 1,
            "instruction": "RUN",
            "args": "echo hi",
            "state": "started",
            "elapsed_ms": 0,
        }),
        plain,
    ));
    actions.extend(narrative.step(
        &json!({
            "event": "step",
            "image": "api",
            "index": 1,
            "total": 1,
            "instruction": "RUN",
            "args": "echo hi",
            "state": "done",
            "elapsed_ms": 4,
        }),
        plain,
    ));
    actions.extend(narrative.log(
        &json!({
            "event": "log",
            "image": "api",
            "index": 1,
            "stream": "stdout",
            "line": "hi",
        }),
        80,
        plain,
    ));
    actions.extend(narrative.finished(
        &json!({
            "event": "finished",
            "step": 2,
            "total": 2,
            "kind": "service",
            "name": "web",
            "state": "ready",
            "duration_ms": 1200,
        }),
        plain,
    ));
    actions.extend(narrative.failed(
        &json!({
            "event": "failed",
            "phase": "run",
            "target": "web",
            "exit_code": 1,
            "next": "slipfork logs -r 5be421",
        }),
        plain,
    ));

    let mut texts = Vec::new();
    for action in &actions {
        match action {
            Action::Output {
                text,
                stream,
                indent,
            } => {
                texts.extend(wrap_gutter(stream, text, usize::MAX, plain, *indent));
            }
            Action::Settle(row) | Action::Print(row) | Action::Diagnose(row) => {
                texts.push(row.clone());
            }
        }
    }
    for text in &texts {
        assert!(
            !text.contains('\u{1b}'),
            "NO_COLOR/pipe output is escape-free: {text:?}"
        );
        assert!(
            !text.contains('\r'),
            "NO_COLOR/pipe output is carriage-return-free: {text:?}"
        );
    }
}

#[test]
fn a_coloured_child_line_wraps_at_visible_width_without_splitting_the_sequence() {
    let plain = Palette::new(false);
    let line = "\u{1b}[31mabcdefghij\u{1b}[0m";
    // width 12 minus the 2-space indent and 2-cell gutter leaves the 8-cell minimum budget.
    let rows = wrap_gutter("stdout", line, 12, plain, 2);
    assert_eq!(rows.len(), 2, "{rows:?}");
    let visible: Vec<String> = rows
        .iter()
        .map(|row| crate::ui::strip(row).into_owned())
        .collect();
    assert_eq!(visible, vec!["  │ abcdefgh", "  │ ij"]);
    for row in &rows {
        assert!(
            crate::ui::visible_width(row) <= 12,
            "a coloured row must wrap at its visible width: {row:?}"
        );
        assert!(
            !crate::ui::strip(row).contains('\u{1b}'),
            "no sequence fragment survives the wrap: {row:?}"
        );
    }
    // The reset closes the row, so colour never bleeds onto the next one.
    assert!(rows[0].ends_with("\u{1b}[0m"), "{:?}", rows[0]);

    // A pipe never wraps: the same escaped word stays one whole row.
    let piped = wrap_gutter("stdout", line, usize::MAX, plain, 2);
    assert_eq!(piped.len(), 1, "{piped:?}");
    assert_eq!(crate::ui::strip(&piped[0]), "  │ abcdefghij");
}

#[test]
fn a_streamed_line_wraps_at_word_boundaries_and_keeps_the_gutter_on_every_row() {
    let plain = Palette::new(false);
    let line = "Collecting pip-resolver dependencies from the lockfile and verifying hashes";
    let rows = wrap_gutter("stdout", line, 40, plain, 2);
    assert!(rows.len() >= 2, "{rows:?}");
    for row in &rows {
        assert!(
            row.starts_with("  │ "),
            "every row keeps the gutter: {row:?}"
        );
        assert!(crate::ui::visible_width(row) <= 40, "{row:?}");
    }
    let words: Vec<&str> = rows.iter().map(|row| &row["  │ ".len()..]).collect();
    assert_eq!(words.join(" "), line, "rows split only at spaces: {rows:?}");
}
