//! The one append-only boot narrative shared by `up`, `restart`, `fork`, `down`, and `drop`.
//!
//! Completed rows are ordinary newline-terminated scrollback lines in event order; a colour TTY
//! additionally owns one in-place status line (`\r\x1b[2K` + the rendered line) — its prefix
//! written only by `ui::report::live::Pane` — carrying the spinner, counter, verb/target, elapsed
//! clock, and tail phase. A pipe, `NO_COLOR` terminal, or
//! unmeasurable terminal gets plain newline-terminated lines with zero escapes and zero `\r`.
//!
//! The daemon's `plan` frame latches the plan positions before row 1; `--json` passes through.

mod build;
mod layout;
mod phase;
mod progress;
mod render;
mod status;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::Value;

use crate::ui::UiMode;
use crate::ui::normalize_size;
use crate::ui::report::Palette;
use crate::ui::report::Pane;

use self::build::Narrative;
use self::layout::clamp_visible;
use self::progress::BootProgress;
use self::render as text;
use self::status::{Append, StatusLine, Ticker};

// The curated boot surface. The library crate's integration tests consume these; the binary
// target compiles the same module tree but imports none of them, hence the scoped allowance.
#[allow(unused_imports)]
pub use self::render::{
    BarProgress, OuterWidths, completed_row, dropped_root_row, dropped_row, outer_verb,
    outer_widths, pane_geometry, panel_line,
};

/// One live boot pane; drop it (via [`BootTui::finish`]) before printing the final result.
pub struct BootTui {
    mode: UiMode,
    /// The injected column source: rows read its cell, and the status ticker re-samples it.
    columns: ColumnSource,
    started: Instant,
    status: Option<Arc<Mutex<StatusLine>>>,
    ticker: Option<Ticker>,
    failed: bool,
    /// The final verdict rows held until the status line is erased.
    verdict: Vec<String>,
    /// The verdict envelope held for stderr: `✗ …`, optional `runtime:`, one `next:`.
    diagnosis: Vec<String>,
    /// The plan-derived outer `kind` and `target` column widths.
    widths: OuterWidths,
    /// The announced plan, both progress levels, and the bar label.
    progress: BootProgress,
    /// The live build/hook narrative: phase rows, collapse, and the failure block.
    narrative: Narrative,
    /// The plain append sink used whenever no status line owns the cursor.
    append: Append,
}

/// The terminal's visible columns as one injected value.
///
/// The composition root builds it around the one ambient probe ([`crate::compose`]); this type only
/// holds the probe and the last column count it measured. Every row reads [`Self::cols`], a plain
/// cell, and only a successful [`Self::sample`] (the pane's start and the status ticker) refills it.
#[derive(Clone)]
pub struct ColumnSource {
    probe: Arc<dyn Fn() -> Option<(usize, usize)> + Send + Sync>,
    cols: Arc<AtomicUsize>,
}

impl ColumnSource {
    /// A source over `probe` (`(cols, rows)`, `None` when unmeasurable), reading `fallback` columns
    /// until the first successful sample.
    pub fn new(
        fallback: usize,
        probe: impl Fn() -> Option<(usize, usize)> + Send + Sync + 'static,
    ) -> Self {
        Self {
            probe: Arc::new(probe),
            cols: Arc::new(AtomicUsize::new(fallback)),
        }
    }

    /// The last measured column count, or the fallback before any successful sample.
    #[must_use]
    pub fn cols(&self) -> usize {
        self.cols.load(Ordering::Relaxed)
    }

    /// Re-samples the injected probe and refills the cell; `None` when it cannot be measured
    /// (zero rows included, which every caller reads as "no anchored region").
    fn sample(&self) -> Option<(usize, usize)> {
        let (cols, rows) = (self.probe)()?;
        let (cols, rows) = normalize_size(cols, rows);
        if rows == 0 {
            return None;
        }
        self.cols.store(cols, Ordering::Relaxed);
        Some((cols, rows))
    }
}

impl std::fmt::Debug for ColumnSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ColumnSource")
            .field("cols", &self.cols())
            .finish_non_exhaustive()
    }
}

impl BootTui {
    /// A pane with the anchored progress bar (`up`, `restart`, `fork`).
    /// Hands the boot the fork's owner check, so a failed step that printed a locked file names its owner.
    pub fn set_locks(&mut self, locks: Option<slipfork_vcs::LockCheck>) {
        self.narrative.locks = locks;
    }

    #[must_use]
    pub fn boot(mode: UiMode, columns: ColumnSource, title: &str, verbose: bool) -> Self {
        Self::new(mode, columns, title, true, verbose)
    }

    /// Rows only, no status line (`down`, `drop`).
    #[must_use]
    pub fn rows(mode: UiMode, columns: ColumnSource, title: &str) -> Self {
        Self::new(mode, columns, title, false, false)
    }

    fn new(mode: UiMode, columns: ColumnSource, title: &str, summary: bool, verbose: bool) -> Self {
        let progress = BootProgress::new(title);
        let narrative = Narrative::new(verbose);
        // The only ambient-terminal probe lives at the composition root; a pane samples only the
        // injected source, and a pipe never samples it at all.
        let measured = mode.interactive().then(|| columns.sample()).flatten();
        let live = summary && mode.color() && measured.is_some();
        let status = live.then(|| {
            Arc::new(Mutex::new(StatusLine::new(
                progress.clone(),
                narrative.steps(),
                Pane::new(columns.cols()),
            )))
        });
        let ticker = status.clone().map(|status| {
            let source = columns.clone();
            Ticker::start(status, move || source.sample().map(|(cols, _)| cols))
        });
        Self {
            mode,
            columns,
            started: Instant::now(),
            status,
            ticker,
            failed: false,
            verdict: Vec::new(),
            diagnosis: Vec::new(),
            widths: OuterWidths::default(),
            progress,
            narrative,
            append: Append,
        }
    }

    /// Whether a `failed` frame has been rendered.
    #[must_use]
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// The visible width one streamed row may fill: the injected column cell on a TTY, so a resize
    /// applies to the next line once the ticker re-samples. A pipe, CI log, or docs capture has no
    /// column edge: it is unbounded, so nothing wraps or clips and one line stays one row.
    fn row_width(&self) -> usize {
        if !self.mode.interactive() {
            return usize::MAX;
        }
        self.columns.cols()
    }

    /// Renders one typed daemon `event` frame; `--json` frames never reach the renderer.
    pub fn observe(&mut self, event: &Value) {
        if self.mode.json() {
            return;
        }
        let palette = Palette::new(self.mode.color());
        let width = self.row_width();
        self.narrative.set_width(width);
        match event["event"].as_str().unwrap_or_default() {
            "plan" => self.plan_event(event),
            "started" => self.started_node(event, palette),
            "step" => {
                self.progress.observe_step(event);
                let actions = self.narrative.step(event, palette);
                self.sync_status(actions.is_empty());
                self.apply(actions, palette);
            }
            "log" => {
                let actions = self.narrative.log(event, width, palette);
                self.apply(actions, palette);
            }
            "note" => {
                let actions = self.narrative.note(event, palette);
                self.apply(actions, palette);
            }
            "warning" => {
                let text = event["text"].as_str().unwrap_or_default();
                self.line(&match event["next"].as_str() {
                    Some(next) => palette.warning_next(text, next),
                    None => palette
                        .warning_block(text, event["dockerignore"].as_str().unwrap_or_default()),
                });
            }
            "finished" | "up-to-date" => self.finished_node(event, palette),
            "failed" => self.failed_node(event, palette),
            "ready" => self.ready_event(event),
            "stopped" => self.stopped_event(event),
            _ => {}
        }
    }

    /// Prints one styled free-form line through the active driver.
    pub fn line(&self, text: &str) {
        if self.mode.json() {
            return;
        }
        if let Some(status) = &self.status
            && let Ok(mut status) = status.lock()
        {
            status.emit(&[text.to_owned()]);
            return;
        }
        self.append.row(text);
    }

    /// Stops the ticker, erases the status line, then prints the held verdict rows.
    pub fn finish(&mut self) {
        self.ticker = None;
        if let Some(status) = &self.status
            && let Ok(mut status) = status.lock()
        {
            status.erase();
        }
        self.status = None;
        self.append.rows(&std::mem::take(&mut self.verdict));
        self.append.diagnoses(std::mem::take(&mut self.diagnosis));
    }

    /// Routes one narrative action through the one status-line emitter or plain stdout.
    fn apply(&mut self, actions: Vec<build::Action>, palette: Palette) {
        let width = self.row_width();
        for action in actions {
            match action {
                build::Action::Output {
                    stream,
                    text,
                    indent,
                } => {
                    let rows = build::wrap_gutter(&stream, &text, width, palette, indent);
                    self.emit_rows(&rows);
                }
                // A settled or printed row never soft-wraps in the terminal: over the real width it
                // is cut at the edge (a pipe is unbounded, so it passes through unchanged).
                build::Action::Settle(row) | build::Action::Print(row) => {
                    self.emit_rows(&[clamp_visible(&row, width)]);
                }
                build::Action::Diagnose(row) => {
                    if self.status.is_some() {
                        self.diagnosis.push(row);
                    } else {
                        self.append.diagnose(&row);
                    }
                }
            }
        }
    }

    /// Emits completed rows as ordinary lines (repainting the status line when one is painted).
    fn emit_rows(&mut self, rows: &[String]) {
        if rows.is_empty() {
            return;
        }
        if let Some(status) = &self.status
            && let Ok(mut status) = status.lock()
        {
            status.emit(rows);
            return;
        }
        self.append.rows(rows);
    }

    /// Latches the announced rows and their plan positions from the one `plan` frame.
    fn plan_event(&mut self, event: &Value) {
        if self.progress.announced() {
            return;
        }
        let Some(rows) = event["rows"].as_array() else {
            return;
        };
        let announced: Vec<(String, String)> = rows
            .iter()
            .filter_map(|row| {
                Some((
                    row["kind"].as_str()?.to_owned(),
                    row["name"].as_str()?.to_owned(),
                ))
            })
            .collect();
        if announced.is_empty() {
            return;
        }
        let total = event["total"]
            .as_u64()
            .and_then(|total| usize::try_from(total).ok())
            .unwrap_or(announced.len());
        self.progress.announce(&announced, total);
        self.refresh_widths();
        self.sync_status(true);
    }

    fn refresh_widths(&mut self) {
        self.widths = text::outer_widths(self.progress.plan());
        self.narrative.set_outer(self.widths);
    }

    fn sync_status(&self, redraw: bool) {
        if let Some(status) = &self.status
            && let Ok(mut status) = status.lock()
        {
            status.set_progress(self.progress.clone());
            if redraw {
                status.paint();
            }
        }
    }

    fn started_node(&mut self, event: &Value, palette: Palette) {
        let kind = event["kind"].as_str().unwrap_or("step").to_owned();
        let name = event["name"]
            .as_str()
            .or_else(|| event["label"].as_str())
            .unwrap_or("step")
            .to_owned();
        let step = event["step"].as_u64().unwrap_or(0);
        if !self.progress.announced() {
            self.progress.remember(&kind, &name);
            self.refresh_widths();
        }
        let (index, outer_total) =
            self.progress
                .position_at(&kind, &name, usize::try_from(step).unwrap_or(0));
        let position = (index > 0 && outer_total > 0).then_some((index, outer_total));
        if kind != "image" && index > 0 {
            self.progress
                .set_active(index, outer_total, text::outer_verb(&kind), &name);
        }
        let actions = self.narrative.started(event, position);
        // No eager `→` row: an outer step that streams nothing earns only its later verdict, and a
        // streaming one earns its single header from the first `log` line.
        self.sync_status(true);
        self.apply(actions, palette);
    }

    fn finished_node(&mut self, event: &Value, palette: Palette) {
        let Some(kind) = event["kind"].as_str() else {
            return;
        };
        let Some(name) = event["name"].as_str().or_else(|| event["label"].as_str()) else {
            return;
        };
        let Some(millis) = event["duration_ms"]
            .as_u64()
            .or_else(|| event["elapsed_ms"].as_u64())
        else {
            return;
        };
        self.progress.advance(kind, name);
        if kind == "image" {
            self.progress.finish_build();
        } else {
            self.progress.clear_active();
        }
        if !self.progress.announced() {
            self.progress.remember(kind, name);
            self.refresh_widths();
        }
        if let Some(actions) = self.narrative.finish_node(kind, name, event, palette) {
            self.sync_status(actions.is_empty());
            self.apply(actions, palette);
            return;
        }
        let frame = build::counter(event).unwrap_or((0, 0));
        let (index, total) = self.progress.settled(kind, name, frame);
        let row = self
            .narrative
            .settled_row(event, kind, name, millis, (index, total));
        self.emit_rows(&[completed_row(&row, &self.widths, palette)]);
    }

    fn failed_node(&mut self, event: &Value, palette: Palette) {
        self.failed = true;
        // Stop the repaint thread first, so no tick can restore a live status after the verdict.
        self.ticker = None;
        self.progress.clear_active();
        self.progress.finish_build();
        let actions = self.narrative.failed(event, palette);
        self.sync_status(true);
        self.apply(actions, palette);
    }

    fn ready_event(&mut self, event: &Value) {
        let url = event["url"].as_str().unwrap_or_default();
        let color = self.mode.color();
        let text = match event["fork"].as_str() {
            Some(fork) => text::forked_row(
                fork,
                u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
                url,
                color,
            ),
            None => text::ready_row(url, color),
        };
        if self.status.is_some() {
            self.verdict.push(text);
            return;
        }
        self.append.row(&text);
    }

    fn stopped_event(&mut self, event: &Value) {
        let world = event["world"].as_str().unwrap_or("world");
        let color = self.mode.color();
        if event["removed"].as_bool() == Some(true) {
            self.line(&text::removed_row(world, color));
            return;
        }
        let row = text::stopped_row(world, event["elapsed_ms"].as_u64().unwrap_or(0), color);
        self.line(&row);
        if let Some(next) = event["next"].as_str() {
            self.line(&text::next_line(next, color));
        }
    }
}

impl Drop for BootTui {
    fn drop(&mut self) {
        self.finish();
    }
}
