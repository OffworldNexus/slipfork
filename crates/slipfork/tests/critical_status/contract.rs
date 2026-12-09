//! Append-only boot contract: bar and panel maths, zero-escape assertions, completed-row order.

/// Every maximal run of panel cells, so a sheared or multi-width bar cannot pass unnoticed.
pub(super) fn bar_runs(text: &str) -> Vec<usize> {
    let mut runs = Vec::new();
    let mut run = 0;
    for character in text.chars() {
        if matches!(character, '█' | '░') {
            run += 1;
        } else if run > 0 {
            runs.push(run);
            run = 0;
        }
    }
    if run > 0 {
        runs.push(run);
    }
    runs
}

/// Every complete `[<24 cells>]  <done>/<total>` draw: `(filled, done, total)`.
pub(super) fn panel_fills(text: &str) -> Vec<(usize, usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let mut draws = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '[' {
            let start = index + 1;
            let end = start + BAR_CELLS;
            if end < chars.len()
                && chars[start..end]
                    .iter()
                    .all(|cell| matches!(cell, '█' | '░'))
                && chars[end] == ']'
            {
                let filled = chars[start..end]
                    .iter()
                    .filter(|cell| **cell == '█')
                    .count();
                let rest: String = chars[end + 1..].iter().take(16).collect();
                if let Some((done, total)) = counter(&rest)
                    && total > 0
                {
                    draws.push((filled, done, total));
                }
            }
        }
        index += 1;
    }
    draws
}

/// Parses `  <done>/<total>` after a panel bar.
pub(super) fn counter(rest: &str) -> Option<(usize, usize)> {
    let (counts, _) = rest.trim_start().split_once(' ')?;
    let (done, total) = counts.split_once('/')?;
    Some((done.parse().ok()?, total.parse().ok()?))
}

/// The one width every panel draw must occupy (`specs/02` §3).
pub(super) const BAR_CELLS: usize = 24;

/// Removes every escape sequence so rows can be asserted exactly as a user reads them.
pub(super) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        if character != '\u{1b}' {
            out.push(character);
            continue;
        }
        if chars.clone().next() == Some('[') {
            let _ = chars.next();
            for byte in chars.by_ref() {
                if ('\u{40}'..='\u{7e}').contains(&byte) {
                    break;
                }
            }
        } else {
            let _ = chars.next();
        }
    }
    out
}

/// Asserts the shipped append-only boot contract over one raw colour-PTY capture.
///
/// One-for-one replacement for the removed widget pins (`DECSTBM`, `ESC[r`, `ESC[{row};1H`, DSR,
/// and the park): zero cursor addressing (`ESC[r`, `ESC[<row>;<col>H|f`, `ESC[J`, `ESC c`,
/// alt-screen, DSR); a bare `\r` is only ever the `\r\x1b[2K` status-line prefix (or a PTY `\r\n`);
/// and the capture ends on a newline, so every completed row is a real scrollback line.
pub(super) fn assert_append_only(output: &str, surface: &str) {
    for forbidden in [
        "\u{1b}[r",
        "\u{1b}[2J",
        "\u{1b}[J",
        "\u{1b}[K",
        "\u{1b}c",
        "\u{1b}[?1049",
        "\u{1b}[?1047",
        "\u{1b}[?47",
        "\u{1b}[6n",
    ] {
        assert!(
            !output.contains(forbidden),
            "{surface} carried the removed widget escape {forbidden:?}: {output:?}"
        );
    }
    // The only legal clear-line sequence is the status prefix; a standalone `ESC[2K` is not.
    let mut search = 0;
    while let Some(position) = output[search..].find("\u{1b}[2K") {
        let absolute = search + position;
        assert!(
            absolute > 0 && output.as_bytes()[absolute - 1] == b'\r',
            "{surface} wrote `ESC[2K` outside the one `\\r\\x1b[2K` status prefix: {output:?}"
        );
        search = absolute + 4;
    }
    let bytes = output.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\r' {
            assert!(
                output[index + 1..].starts_with('\n')
                    || output[index + 1..].starts_with("\u{1b}[2K"),
                "{surface} wrote a bare `\\r` outside the one status line: {:?}",
                &output[index..]
            );
            // Skip the verified status prefix so its `K` is never read as an addressed cell.
            index += if output[index + 1..].starts_with('\n') {
                1
            } else {
                5
            };
            continue;
        }
        if bytes[index] == 0x1b && matches!(bytes.get(index + 1), Some(b'7') | Some(b'8')) {
            panic!("{surface} saved/restored the cursor: {output:?}");
        }
        if bytes[index] == 0x1b && bytes.get(index + 1) == Some(&b'[') {
            let mut end = index + 2;
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b';') {
                end += 1;
            }
            if end < bytes.len()
                && matches!(
                    bytes[end],
                    b'A' | b'B'
                        | b'C'
                        | b'D'
                        | b'E'
                        | b'F'
                        | b'G'
                        | b'H'
                        | b'f'
                        | b'r'
                        | b'J'
                        | b'K'
                        | b'S'
                        | b'T'
                        | b'L'
                        | b'M'
                )
            {
                panic!("{surface} addressed a screen cell: {output:?}");
            }
            index = end;
            continue;
        }
        index += 1;
    }
    assert!(
        output.ends_with('\n'),
        "{surface} must finish every completed row with a newline: {output:?}"
    );
}

/// The plain visible text of every status frame in `text` (the `\r\x1b[2K`-owned lines).
pub(super) fn status_frames(text: &str) -> Vec<String> {
    text.split("\r\u{1b}[2K")
        .skip(1)
        .map(|frame| plain(frame.lines().next().unwrap_or_default()))
        .collect()
}

/// The capture with its status frames and SGR removed: exactly the completed scrollback rows.
pub(super) fn completed_rows(output: &str) -> String {
    let mut out = String::new();
    let mut rest = output;
    while let Some(position) = rest.find("\r\u{1b}[2K") {
        out.push_str(&rest[..position]);
        let after = &rest[position + 5..];
        match (after.find('\r'), after.find('\n')) {
            (Some(cr), _) if after[cr..].starts_with("\r\n") => {
                // A completed row shares the same clear prefix before its `\r\n`.
                out.push_str(&after[..cr]);
                out.push('\n');
                rest = &after[cr + 2..];
            }
            (Some(cr), _) => rest = &after[cr..],
            (_, Some(nl)) => {
                out.push_str(&after[..nl]);
                out.push('\n');
                rest = &after[nl + 1..];
            }
            (None, None) => rest = "",
        }
    }
    out.push_str(rest);
    plain(&out).replace("\r\n", "\n").replace('\r', "\n")
}

/// Each needle appears exactly once, in the given order, in the completed rows.
pub(super) fn assert_rows_once_in_order(text: &str, needles: &[String], surface: &str) {
    let mut cursor = 0;
    for needle in needles {
        assert_eq!(
            text.matches(needle).count(),
            1,
            "{surface}: {needle:?} must appear exactly once:\n{text}"
        );
        let found = text[cursor..]
            .find(needle)
            .unwrap_or_else(|| panic!("{surface}: {needle:?} is out of order:\n{text}"));
        cursor += found + needle.len();
    }
}

/// A stopped header is followed only by what `specs/02-cli-ux.md` §3 allows: an invalid-`Forkfile`
/// `!` row, then its `support` group holding stopped postgres rows and their grey database
/// children. A domain, route, worker, valkey, s3 or `orphaned` row never prints under it.
pub(super) fn assert_stopped_rows_have_no_sub_rows(human: &str) {
    let lines: Vec<&str> = human.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if !line.starts_with("○ ") {
            continue;
        }
        let block = lines[index + 1..].iter().take_while(|sub| {
            !sub.trim().is_empty() && !sub.starts_with('○') && !sub.starts_with('●')
        });
        let mut previous = "";
        for sub in block {
            // #239: a `!` row's remedy prints as one indented `next:` row directly under it.
            let remedy = previous.starts_with("! ") && sub.starts_with("  next: ");
            assert!(
                remedy || stopped_subtree_line(sub),
                "a stopped row may print only its `support` postgres subtree, got `{sub}`:\n{human}"
            );
            previous = *sub;
        }
    }
}

/// Whether one line under a stopped header belongs to the allowed stopped subtree.
fn stopped_subtree_line(line: &str) -> bool {
    if line == "  └─ support" || line.starts_with("! ") {
        return true;
    }
    let Some(rest) = line.strip_prefix("     ") else {
        return false;
    };
    // A resource row: only a postgres resource, and only while it prints `stopped`.
    if let Some(row) = rest
        .strip_prefix("├─ ")
        .or_else(|| rest.strip_prefix("└─ "))
    {
        return row.starts_with("postgres ") && row.ends_with(" stopped");
    }
    // A database child: its resource's trunk (`│  ` or `   `), then one name and no state word.
    let child = rest
        .strip_prefix("│  ")
        .or_else(|| rest.strip_prefix("   "))
        .and_then(|rest| {
            rest.strip_prefix("├─ ")
                .or_else(|| rest.strip_prefix("└─ "))
        });
    child.is_some_and(|name| !name.is_empty() && !name.contains(char::is_whitespace))
}
