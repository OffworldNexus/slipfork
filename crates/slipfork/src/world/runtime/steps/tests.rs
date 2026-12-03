use slipfork_forkfile::uv_interpreter_mismatch;

use super::UvHintBlock;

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
