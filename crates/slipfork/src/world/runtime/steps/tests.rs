use slipfork_forkfile::uv_interpreter_mismatch;

use super::{UvHintBlock, visible_tail};

/// A `uv sync` transcript from a pod whose Python is older than `requires-python`, coloured as pods
/// force it. The `hint:` row and its indented continuation must stay out of the gutter, while the
/// `error:` cause still reaches the matcher from the same tail.
#[test]
fn uv_hint_block_stays_out_of_the_gutter_and_the_cause_survives() {
    let transcript = [
        "Using CPython 3.13.5 interpreter at: /usr/bin/python3.13",
        "\u{1b}[1m\u{1b}[31merror\u{1b}[39m\u{1b}[0m: No interpreter found for Python >=3.14 in search path",
        "\u{1b}[1m\u{1b}[33mhint\u{1b}[39m\u{1b}[0m: A managed Python download is available for Python >=3.14, but Python downloads are set to 'never'",
        "      Set UV_PYTHON_DOWNLOADS=automatic to allow the download",
        "Resolved 1 package in 5ms",
    ];
    let mut block = UvHintBlock::default();
    let shown: Vec<&str> = transcript
        .iter()
        .copied()
        .filter(|line| !block.hides(line))
        .collect();
    assert_eq!(shown, [transcript[0], transcript[1], transcript[4]]);

    let tail: Vec<String> = transcript.iter().map(|line| (*line).to_owned()).collect();
    assert_eq!(
        uv_interpreter_mismatch(&tail).as_deref(),
        Some("No interpreter found for Python >=3.14 in search path")
    );
}

/// An unrelated error closes an open hint block, so a later indented line is shown again.
#[test]
fn an_error_row_ends_the_hint_block() {
    let mut block = UvHintBlock::default();
    assert!(block.hides("hint: download with --python-downloads"));
    assert!(block.hides("      the rest of the advice"));
    assert!(!block.hides("error: network unreachable"));
    assert!(!block.hides("    indented but no longer hinted"));
}

/// A `hint:` block followed by an unindented `error:` mismatch: the mismatch still classifies to its
/// one line, and the generic body keeps that cause while dropping the hint rows.
#[test]
fn an_unindented_error_after_a_hint_block_keeps_its_cause() {
    let transcript: Vec<String> = [
        "hint: A managed Python download is available for Python >=3.14",
        "      Set UV_PYTHON_DOWNLOADS=automatic to allow the download",
        "error: No interpreter found for Python >=3.14 in search path",
        "Resolved 1 package in 5ms",
    ]
    .iter()
    .map(|line| (*line).to_owned())
    .collect();
    assert_eq!(
        uv_interpreter_mismatch(&transcript).as_deref(),
        Some("No interpreter found for Python >=3.14 in search path")
    );
    assert_eq!(
        visible_tail(transcript.clone(), true),
        [
            "error: No interpreter found for Python >=3.14 in search path",
            "Resolved 1 package in 5ms",
        ]
    );
    assert_eq!(
        visible_tail(transcript.clone(), false),
        transcript,
        "a non-uv step keeps every line"
    );
}

/// A kept line that carries terminal escapes comes back as plain text in the failure body.
#[test]
fn a_kept_error_line_loses_its_escapes() {
    let tail = vec!["\u{1b}[1m\u{1b}[31merror\u{1b}[39m\u{1b}[0m: network unreachable".to_owned()];
    assert_eq!(visible_tail(tail, true), ["error: network unreachable"]);
}
