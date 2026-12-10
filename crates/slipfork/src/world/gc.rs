//! `gc`: delete every gone-checkout world and clear the image nodes no running world uses, or
//! list both with `--dry-run`. The daemon decides; this module streams progress and renders the
//! reply. Column widths are measured from the visible text, so no identifier is ever sheared.

use std::process::ExitCode;

use serde_json::{Value, json};

use crate::boot::BootTui;
use crate::commands::Session;
use crate::ui::report::{Failure, Palette, StreamKind};
use crate::ui::visible_width;
use slipfork_world::snapshot::LOCKED_REASON;

use super::GcArgs;
use super::emit::{emit_json, emit_stream};

/// How many image nodes a human listing names before it summarises the rest.
const NODE_LIST_LIMIT: usize = 20;

impl Session {
    /// Deletes every gone-checkout world and clears the unused image cache, or lists both.
    pub fn gc(&self, args: &GcArgs) -> ExitCode {
        let mut client = match self.connect() {
            Ok(client) => client,
            Err(error) => {
                return self.lifecycle_failure(
                    Failure::remedied(
                        error.code.clone(),
                        error.message.clone(),
                        "run `slipfork status` to inspect the world",
                    )
                    .with_runtime(error.runtime.clone()),
                    args.json,
                    false,
                );
            }
        };
        let mut tui = BootTui::rows(self.ui(), self.columns(), "Collecting garbage");
        // A dry run and `--json` print no progress rows: they are the report, not a stream.
        let stream = !args.json && !args.dry_run;
        let outcome =
            client.call_streaming("gc", json!({ "dry_run": args.dry_run }), &mut |event| {
                if stream {
                    emit_stream(false, false, event);
                    tui.observe(event);
                }
            });
        match outcome {
            Ok(reply) => {
                tui.finish();
                if args.json {
                    return emit_json(&reply);
                }
                let renderer = self.renderer();
                for line in render_gc(&reply, args.dry_run, Palette::new(self.color())) {
                    let _ = renderer.emit_notice(StreamKind::Stdout, &line);
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                tui.finish();
                let next = "run `slipfork gc` to retry, or `slipfork status` to inspect the worlds";
                self.lifecycle_failure(
                    Failure::remedied(error.code.clone(), error.message.clone(), next.to_owned())
                        .with_runtime(error.runtime.clone()),
                    args.json,
                    tui.failed(),
                )
            }
        }
    }
}

/// One table cell: its plain text measures the column, its styled text is what prints.
struct Cell {
    plain: String,
    styled: String,
}

impl Cell {
    fn plain(text: &str) -> Self {
        Self {
            plain: text.to_owned(),
            styled: text.to_owned(),
        }
    }

    fn styled(plain: &str, styled: String) -> Self {
        Self {
            plain: plain.to_owned(),
            styled,
        }
    }
}

/// Aligns every row's cells to the widest visible text in each column.
fn table(rows: &[Vec<Cell>]) -> Vec<String> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|column| {
            rows.iter()
                .filter_map(|row| row.get(column))
                .map(|cell| visible_width(&cell.plain))
                .max()
                .unwrap_or(0)
        })
        .collect();
    rows.iter()
        .map(|row| {
            let mut line = String::new();
            for (index, cell) in row.iter().enumerate() {
                line.push_str(&cell.styled);
                if index + 1 < row.len() {
                    let pad = widths[index].saturating_sub(visible_width(&cell.plain));
                    line.push_str(&" ".repeat(pad + 2));
                }
            }
            line
        })
        .collect()
}

fn array<'a>(reply: &'a Value, key: &str) -> &'a [Value] {
    reply[key].as_array().map_or(&[], Vec::as_slice)
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("{count} {one}")
    } else {
        format!("{count} {many}")
    }
}

/// The human report from one `gc` reply: the sections, the one verdict, and its `next:` remedy.
pub(crate) fn render_gc(reply: &Value, dry_run: bool, palette: Palette) -> Vec<String> {
    let worlds = array(reply, "worlds");
    let nodes = array(reply, "nodes");
    let cold = array(reply, "cold");
    let kept = array(reply, "kept");
    let mut lines = Vec::new();

    // The per-world, per-node, and `cold` lists are the dry run's preview. A real run reports its
    // phase rows, the `kept` lines, and the verdict only.
    if dry_run && !worlds.is_empty() {
        lines.push(format!("• would delete worlds ({})", worlds.len()));
        let rows: Vec<Vec<Cell>> = worlds
            .iter()
            .map(|world| {
                let name = str_of(world, "world");
                let forks = world["forks"].as_u64().unwrap_or(0);
                let detail = if forks > 0 {
                    format!(
                        "checkout missing, {}",
                        plural(forks as usize, "fork", "forks")
                    )
                } else {
                    "checkout missing".to_owned()
                };
                vec![
                    Cell::styled(&format!("○ {name}"), format!("○ {}", palette.value(name))),
                    Cell::plain(str_of(world, "kind")),
                    Cell::styled(
                        str_of(world, "checkout"),
                        palette.path(str_of(world, "checkout")),
                    ),
                    Cell::styled(&detail, palette.warn(&detail)),
                ]
            })
            .collect();
        lines.extend(table(&rows).into_iter().map(|line| format!("  {line}")));
    }

    if dry_run && !nodes.is_empty() {
        lines.push(format!("• would clear image nodes ({})", nodes.len()));
        let rows: Vec<Vec<Cell>> = nodes
            .iter()
            .take(NODE_LIST_LIMIT)
            .map(|node| {
                let digest: String = str_of(node, "key").chars().take(12).collect();
                vec![
                    Cell::styled(&format!("#{digest}"), palette.meta(&format!("#{digest}"))),
                    Cell::plain(str_of(node, "kind")),
                ]
            })
            .collect();
        lines.extend(table(&rows).into_iter().map(|line| format!("  {line}")));
        if nodes.len() > NODE_LIST_LIMIT {
            lines.push(format!("  … and {} more", nodes.len() - NODE_LIST_LIMIT));
        }
    }

    if dry_run && !cold.is_empty() {
        lines.push(format!("• would restart cold ({})", cold.len()));
        let rows: Vec<Vec<Cell>> = cold
            .iter()
            .map(|world| {
                let name = str_of(world, "world");
                let note = "stopped, its image nodes are cleared";
                vec![
                    Cell::styled(&format!("○ {name}"), format!("○ {}", palette.value(name))),
                    Cell::plain(str_of(world, "kind")),
                    Cell::styled(
                        str_of(world, "checkout"),
                        palette.path(str_of(world, "checkout")),
                    ),
                    Cell::styled(note, palette.meta(note)),
                ]
            })
            .collect();
        lines.extend(table(&rows).into_iter().map(|line| format!("  {line}")));
    }

    if !kept.is_empty() {
        lines.push(format!("• kept ({})", kept.len()));
        let rows: Vec<Vec<Cell>> = kept
            .iter()
            .map(|entry| {
                let world = str_of(entry, "world");
                let reason = str_of(entry, "reason");
                let styled_reason = if reason == "running" {
                    palette.ok(reason)
                } else {
                    palette.warn(reason)
                };
                vec![
                    Cell::styled(&format!("● {world}"), format!("● {}", palette.value(world))),
                    Cell::styled(reason, styled_reason),
                ]
            })
            .collect();
        // A store refusal names its cause and its `next:` under its own row; every other row is one line.
        for (entry, line) in kept.iter().zip(table(&rows)) {
            lines.push(format!("  {line}"));
            if let Some(detail) = entry["detail"].as_str() {
                lines.push(format!("    {}", palette.warn(detail)));
                lines.push(format!(
                    "    {} {}",
                    palette.meta("next:"),
                    palette.next(str_of(entry, "next"))
                ));
            }
        }
    }

    // The reason is the daemon's own words. A held lock ends when the boot does; any other reason
    // is an unreadable lease, which only its file can clear.
    if let Some(reason) = reply["nodes_skipped_reason"].as_str() {
        lines.push(format!(
            "• {}",
            palette.warn(&format!("image nodes skipped: {reason}"))
        ));
        let next = if reason == LOCKED_REASON {
            "slipfork gc, once the boot ends".to_owned()
        } else {
            "repair or delete the lease named above, then run `slipfork gc`".to_owned()
        };
        lines.push(format!(
            "  {} {}",
            palette.meta("next:"),
            palette.next(&next)
        ));
    }

    let (worlds_n, nodes_n) = (worlds.len(), nodes.len());
    if worlds_n == 0 && nodes_n == 0 {
        lines.push(format!(
            "{} {}",
            palette.icon_ok(),
            palette.ok("Nothing to collect")
        ));
    } else if dry_run {
        lines.push(format!(
            "{} {} {} and {} would go; nothing was changed",
            palette.icon_ok(),
            palette.ok("Dry run:"),
            plural(worlds_n, "world", "worlds"),
            plural(nodes_n, "image node", "image nodes"),
        ));
        lines.push(format!(
            "  {} {}",
            palette.meta("next:"),
            palette.next("slipfork gc")
        ));
    } else {
        lines.push(format!(
            "{} {} {} and {}",
            palette.icon_ok(),
            palette.ok("Collected"),
            plural(worlds_n, "world", "worlds"),
            plural(nodes_n, "image node", "image nodes"),
        ));
    }
    lines
}
