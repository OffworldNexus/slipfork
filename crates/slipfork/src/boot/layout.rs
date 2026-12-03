//! Pure phase-row layout text: identity columns, gutter lines, and the build-end row.
//!
//! Nothing here touches terminal state or an event frame, so [`super::build`] can own the state
//! machine while every byte it prints stays testable in isolation. A `NO_COLOR` palette returns
//! these same strings with zero escapes.

use crate::ui::report::{Palette, Row};

use super::render::{OuterWidths, completed_row};

/// The widest instruction/verb and target column painted for a build or outer boot step.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Columns {
    pub(super) verb: usize,
    pub(super) target: usize,
}

impl Columns {
    pub(super) const fn from_outer(widths: OuterWidths) -> Self {
        Self {
            verb: widths.kind,
            target: widths.target,
        }
    }

    pub(super) const fn as_outer(self) -> OuterWidths {
        OuterWidths {
            kind: self.verb,
            target: self.target,
            state: 0,
        }
    }

    #[cfg(test)]
    pub(super) fn observe(&mut self, verb: &str, target: &str) {
        self.verb = self.verb.max(verb.chars().count());
        self.target = self.target.max(target.chars().count());
    }
}

/// The narrowest budget a streamed line wraps into, so a degenerate width still makes progress.
const MIN_BUDGET: usize = 8;

/// One visible character with the zero-width escapes that style it.
struct Atom {
    text: String,
    cells: usize,
    space: bool,
}

/// Splits a styled line into one atom per visible character; escapes ride on the next character.
fn atoms(styled: &str) -> Vec<Atom> {
    let mut atoms = Vec::new();
    let mut escapes = String::new();
    for (slice, escape) in crate::ui::segments(styled) {
        if escape {
            escapes.push_str(slice);
            continue;
        }
        for ch in slice.chars() {
            let mut buffer = [0_u8; 4];
            let cells = console::measure_text_width(ch.encode_utf8(&mut buffer));
            let mut text = std::mem::take(&mut escapes);
            text.push(ch);
            atoms.push(Atom {
                text,
                cells,
                space: ch == ' ',
            });
        }
    }
    if !escapes.is_empty() {
        atoms.push(Atom {
            text: escapes,
            cells: 0,
            space: false,
        });
    }
    atoms
}

/// The rows built so far plus the row in progress, measured in visible cells.
struct Rows {
    done: Vec<String>,
    row: String,
    used: usize,
}

impl Rows {
    fn push(&mut self, text: &str, cells: usize) {
        self.row.push_str(text);
        self.used += cells;
    }

    /// Closes the row in progress when it holds anything, so the next word starts a fresh row.
    fn turn(&mut self) {
        if self.used > 0 {
            close_sgr(&mut self.row);
            self.done.push(std::mem::take(&mut self.row));
            self.used = 0;
        }
    }

    fn finish(mut self) -> Vec<String> {
        if !self.row.is_empty() || self.done.is_empty() {
            close_sgr(&mut self.row);
            self.done.push(self.row);
        }
        self.done
    }
}

/// One streamed child line in the gutter shape: `{indent}│ text` / `{indent}┃ text`.
///
/// The indent follows the level of the row that owns the output: `2` under an outer boot step,
/// `4` under an indented inner Dockerfile step.
///
/// The line wraps to `width` visible terminal columns, every row repeating the gutter. Rows break
/// only at spaces, so a word stays whole; a word wider than the row alone breaks inside itself.
/// Escape sequences are zero-width atoms, so a coloured word never splits, and a row that carried
/// SGR closes it before the next row, so colour never bleeds past its own line.
///
/// A pipe, CI log, or docs capture passes `usize::MAX`: nothing breaks, and one line stays one row.
pub(super) fn wrap_gutter(
    stream: &str,
    text: &str,
    width: usize,
    palette: Palette,
    indent: usize,
) -> Vec<String> {
    let budget = width.saturating_sub(indent + 2).max(MIN_BUDGET);
    let mut rows = Rows {
        done: Vec::new(),
        row: String::new(),
        used: 0,
    };
    let mut gap = String::new();
    let mut gap_cells = 0_usize;
    for run in atoms(text).chunk_by(|left, right| left.space == right.space) {
        if run[0].space {
            for atom in run {
                gap.push_str(&atom.text);
                gap_cells += atom.cells;
            }
            continue;
        }
        let cells: usize = run.iter().map(|atom| atom.cells).sum();
        if rows.used + gap_cells + cells <= budget {
            rows.push(&gap, gap_cells);
            for atom in run {
                rows.push(&atom.text, atom.cells);
            }
        } else if cells <= budget {
            rows.turn();
            for atom in run {
                rows.push(&atom.text, atom.cells);
            }
        } else {
            // A word wider than the whole row starts on its own row and breaks only inside itself.
            rows.turn();
            for atom in run {
                if rows.used + atom.cells > budget {
                    rows.turn();
                }
                rows.push(&atom.text, atom.cells);
            }
        }
        gap.clear();
        gap_cells = 0;
    }
    if rows.used + gap_cells <= budget {
        rows.push(&gap, gap_cells);
    }
    let glyph = palette.gutter(stream);
    let lead = " ".repeat(indent);
    rows.finish()
        .into_iter()
        .map(|content| format!("{lead}{glyph} {content}"))
        .collect()
}

/// Joins a styled `prefix`, plain `args`, and styled `suffix` into `width` visible cells.
///
/// Only `args` is ever shortened. When even `prefix + suffix` overflows — a degenerate width, or
/// a suffix wider than the row — the whole progress suffix wins over the identity columns, so the
/// cell that proves liveness is never the cell that disappears.
pub(super) fn compose_live(prefix: String, args: &str, suffix: String, width: usize) -> String {
    clamp_visible(&compose_live_unclamped(prefix, args, suffix, width), width)
}

/// Truncates any styled row to `width` visible cells without splitting an SGR sequence.
pub(super) fn clamp_visible(styled: &str, width: usize) -> String {
    if visible_width_escaped(styled) <= width {
        return styled.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0usize;
    'outer: for (slice, escape) in crate::ui::segments(styled) {
        if escape {
            out.push_str(slice);
            continue;
        }
        for ch in slice.chars() {
            let mut buffer = [0_u8; 4];
            let cell = console::measure_text_width(ch.encode_utf8(&mut buffer));
            if used + cell > width.saturating_sub(1) {
                break 'outer;
            }
            out.push(ch);
            used += cell;
        }
    }
    close_sgr(&mut out);
    out.push('…');
    out
}

fn visible_width_escaped(styled: &str) -> usize {
    crate::ui::visible_width(styled)
}

/// Closes an open SGR run (`ESC[0m`) before a row ends, so colour never bleeds past it.
fn close_sgr(out: &mut String) {
    if out.contains('\u{1b}') {
        out.push_str("\u{1b}[0m");
    }
}

fn compose_live_unclamped(prefix: String, args: &str, suffix: String, width: usize) -> String {
    let args = args.trim();
    let prefix_width = console::measure_text_width(&prefix);
    let suffix_width = console::measure_text_width(&suffix);
    if args.is_empty() {
        if prefix_width + suffix_width <= width {
            return format!("{prefix}{suffix}");
        }
        return keep_suffix(suffix);
    }
    if prefix_width + 2 + suffix_width > width {
        if prefix_width + suffix_width <= width {
            return format!("{prefix}{suffix}");
        }
        return keep_suffix(suffix);
    }
    let available = width - prefix_width - 2 - suffix_width;
    let fitted = fit_args(args, available);
    if fitted.is_empty() {
        format!("{prefix}{suffix}")
    } else {
        format!("{prefix}  {fitted}{suffix}")
    }
}

/// The suffix alone, without its leading gap: the last resort when nothing else fits.
fn keep_suffix(suffix: String) -> String {
    suffix.trim_start_matches(' ').to_owned()
}

/// The settled outer row of one finished step, fitted to `width` visible cells.
///
/// Over the width, `command` gives way with `…` while the state and elapsed time stay whole. An
/// empty `command` (a cached step ran none) or a row that already fits is returned as rendered.
pub(super) fn fit_completed_row(
    row: Row,
    command: &str,
    outer: &OuterWidths,
    palette: Palette,
    width: usize,
) -> String {
    let settled = completed_row(&row, outer, palette);
    let excess = visible_width_escaped(&settled).saturating_sub(width);
    if excess == 0 || command.is_empty() {
        return settled;
    }
    let fitted = fit_args(
        command,
        console::measure_text_width(command).saturating_sub(excess),
    );
    completed_row(&row.with_command(Some(fitted)), outer, palette)
}

/// Shortens `args` to `available` visible cells, ending in `…` when it had to be cut.
fn fit_args(args: &str, available: usize) -> String {
    if console::measure_text_width(args) <= available {
        return args.to_owned();
    }
    if available == 0 {
        return String::new();
    }
    let mut head = String::new();
    let mut used = 0usize;
    for ch in args.chars() {
        let width = console::measure_text_width(&ch.to_string());
        if used + width > available - 1 {
            break;
        }
        head.push(ch);
        used += width;
    }
    head.push('…');
    head
}

#[cfg(test)]
mod tests {
    use super::{clamp_visible, fit_args, fit_completed_row, wrap_gutter};
    use crate::boot::render::OuterWidths;
    use crate::ui::report::{Counter, Done, Outcome, Palette, Row};

    #[test]
    fn clamp_visible_cuts_at_the_real_edge_and_closes_its_colour() {
        assert_eq!(clamp_visible("abcdef", 4), "abc…");
        assert_eq!(clamp_visible("abc", 4), "abc");
        assert_eq!(clamp_visible("abcdef", 0), "");
        let styled = clamp_visible("\u{1b}[31mabcdef\u{1b}[0m", 4);
        assert_eq!(crate::ui::strip(&styled), "abc…");
        assert!(styled.ends_with("\u{1b}[0m…"), "{styled:?}");
    }

    #[test]
    fn fit_args_keeps_whole_args_and_ends_a_cut_in_an_ellipsis() {
        assert_eq!(fit_args("uv run granian", 40), "uv run granian");
        assert_eq!(fit_args("uv run granian", 8), "uv run …");
        assert_eq!(
            console::measure_text_width(&fit_args("uv run granian", 8)),
            8
        );
        assert_eq!(fit_args("uv run", 0), "");
    }

    #[test]
    fn a_settled_row_gives_its_command_to_the_edge_and_keeps_its_elapsed_time() {
        const COMMAND: &str = "uv run granian --interface asgi --host 127.0.0.1 --port 8080";
        let row = || {
            Row::settled(
                Some(Counter { index: 2, total: 2 }),
                "start",
                "web",
                Outcome::from_state("running").unwrap_or(Outcome::Ok(Done::Settled)),
                Some(1200),
            )
            .with_command(Some(COMMAND.to_owned()))
        };
        let plain = Palette::new(false);
        let outer = OuterWidths::default();
        let whole = fit_completed_row(row(), COMMAND, &outer, plain, usize::MAX);
        assert!(whole.contains(COMMAND), "{whole:?}");
        let fitted = fit_completed_row(row(), COMMAND, &outer, plain, 50);
        assert!(crate::ui::visible_width(&fitted) <= 50, "{fitted:?}");
        assert!(
            fitted.ends_with("1.2s"),
            "the elapsed time stays whole: {fitted:?}"
        );
        assert!(
            fitted.contains('…') && !fitted.contains(COMMAND),
            "{fitted:?}"
        );
        let cached = fit_completed_row(row(), "", &outer, plain, 10);
        assert!(
            cached.ends_with("1.2s"),
            "a cached step has no command to cut: {cached:?}"
        );
    }

    #[test]
    fn rows_break_only_at_spaces_and_each_repeats_the_gutter() {
        let plain = Palette::new(false);
        let rows = wrap_gutter(
            "stdout",
            "compare the backpressure of the streams",
            16,
            plain,
            2,
        );
        assert_eq!(
            rows,
            [
                "  │ compare the",
                "  │ backpressure",
                "  │ of the",
                "  │ streams",
            ]
        );
    }

    #[test]
    fn only_a_word_wider_than_the_row_breaks_inside_itself() {
        let plain = Palette::new(false);
        let rows = wrap_gutter("stdout", "supercalifragilistic is short", 14, plain, 2);
        assert_eq!(rows, ["  │ supercalif", "  │ ragilistic", "  │ is short"]);
    }

    #[test]
    fn an_unbounded_width_keeps_one_line_as_one_row() {
        let plain = Palette::new(false);
        let text = "a line that would overflow any terminal width ".repeat(4);
        assert_eq!(
            wrap_gutter("stdout", text.trim_end(), usize::MAX, plain, 2),
            [format!("  │ {}", text.trim_end())]
        );
    }
}
