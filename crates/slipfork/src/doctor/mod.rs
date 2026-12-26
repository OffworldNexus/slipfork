//! `slipfork doctor`: five plain-English host rows, the writable Btrfs mounts, and one verdict.
//!
//! Host facts come from the [`HostEnv`] probe methods the composition root owns
//! (`compose/host_probes.rs`). [`probe`] turns those injected facts into rows and remedies, and
//! this module only renders them and the machine-readable object. User copy never names kernel or
//! socket jargon.

mod limits;
pub mod probe;
mod remedy;
mod workspace;

use std::process::ExitCode;

use serde_json::{Value, json};

use crate::host::ProcessLimits;
use crate::ui::report::Palette;
use crate::ui::report::ReportRenderer;
use crate::ui::report::{Column, ColumnWidths, Table};
use crate::world::HostEnv;

pub use probe::{Doctor, Part};
pub(crate) use remedy::storage_remedy_for;

/// One host requirement: whether it passed, what was observed, and its remedy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// Stable plain-English row name (`Storage`, `Containers`, `Daemon`, `Domains`,
    /// `Process limits`).
    pub name: &'static str,
    /// The probe passed. A warning row passes too: only a failing row counts toward the verdict.
    pub ok: bool,
    /// The row passed but sits near a limit (`⚠`); always `ok` when set.
    pub(crate) warn: bool,
    /// One plain line of evidence, used verbatim by `--json`.
    pub detail: String,
    /// The exact remedy, only for a failing or warning row.
    pub next: Option<String>,
    /// Whether `next` is a documentation page rather than a command to run.
    pub(crate) next_is_page: bool,
    /// The raw numbers a `Process limits` row judged; `--json` carries them under `limits`.
    pub(crate) limits: Option<ProcessLimits>,
    /// The same evidence split into styled roles for a terminal.
    pub(crate) parts: Vec<Part>,
}

impl Check {
    /// Builds a row, deriving the plain `detail` from its styled parts.
    pub(crate) fn new(
        name: &'static str,
        ok: bool,
        parts: Vec<Part>,
        next: Option<String>,
    ) -> Self {
        Self::build(name, ok, false, parts, next, false, None)
    }

    /// A row that passes but asks the reader to look (`⚠`): it never counts toward the verdict.
    pub(crate) fn warned(name: &'static str, parts: Vec<Part>, next: Option<String>) -> Self {
        Self::build(name, true, true, parts, next, false, None)
    }

    /// The `Process limits` row: its warning level, its documentation-page remedy, and the raw
    /// numbers `--json` carries. Every field is decided here, never set afterwards.
    pub(crate) fn limits(
        name: &'static str,
        ok: bool,
        warn: bool,
        parts: Vec<Part>,
        next: Option<String>,
        limits: ProcessLimits,
    ) -> Self {
        Self::build(name, ok, warn, parts, next, true, Some(limits))
    }

    fn build(
        name: &'static str,
        ok: bool,
        warn: bool,
        parts: Vec<Part>,
        next: Option<String>,
        next_is_page: bool,
        limits: Option<ProcessLimits>,
    ) -> Self {
        let detail = parts.iter().map(Part::text).collect::<Vec<_>>().join(" · ");
        Self {
            name,
            ok,
            warn,
            detail,
            next,
            next_is_page,
            limits,
            parts,
        }
    }
}

/// Renders and prints the doctor verdict; exit 1 when any row fails.
pub fn run(
    host: &HostEnv,
    cwd: &std::path::Path,
    json: bool,
    renderer: &ReportRenderer,
) -> ExitCode {
    let doctor = Doctor::probe(host, cwd);
    let ready = doctor.is_ready();
    if json {
        let checks: Vec<_> = doctor
            .checks()
            .iter()
            .map(|check| check_json(check))
            .collect();
        let btrfs_mounts: Vec<String> = doctor
            .mounts
            .points()
            .iter()
            .map(|point| point.display().to_string())
            .collect();
        let status = renderer.json_exit(&json!({
            "ready": ready,
            "cwd_ok": doctor.storage.ok && !doctor.storage.warn,
            "btrfs_mounts": btrfs_mounts,
            "checks": checks,
        }));
        return if ready { status } else { ExitCode::FAILURE };
    }
    let palette = Palette::new(renderer.color());
    let widths = widths(&doctor);
    let table = Table::new(&CHECK).indent("  ");
    let mut lines = Vec::new();
    if ready {
        lines.push(if doctor.storage.warn {
            palette.warn("⚠ Ready, but not in this folder")
        } else {
            palette.headline_ok("✓ Ready")
        });
    } else {
        let failed = doctor.checks().iter().filter(|check| !check.ok).count();
        lines.push(palette.headline_bad(&format!("✗ {failed} issue(s) found")));
    }
    lines.push(check_row(&doctor.storage, palette, &table, &widths));
    // The writable Btrfs list is printed under the Storage row, before that row's remedy.
    lines.extend(doctor.mounts.line(palette, host.home.as_deref()));
    lines.extend(next_line(&doctor.storage, palette));
    for check in [
        &doctor.containers,
        &doctor.daemon,
        &doctor.domains,
        &doctor.limits,
    ] {
        lines.push(check_row(check, palette, &table, &widths));
        lines.extend(next_line(check, palette));
    }
    let status = renderer.emit_lines_exit(lines);
    if ready { status } else { ExitCode::FAILURE }
}

/// One `checks[]` entry. Every entry carries `warn`; the `Process limits` entry also carries its raw
/// `limits`.
fn check_json(check: &Check) -> Value {
    let mut entry = json!({
        "name": check.name,
        "ok": check.ok,
        "warn": check.warn,
        "detail": check.detail,
    });
    if let Some(next) = &check.next {
        entry["next"] = json!(next);
    }
    if let Some(facts) = &check.limits {
        entry["limits"] = limits::limits_json(facts);
    }
    entry
}

/// One table row: the mark, the plain-English row name, and the styled evidence.
fn check_row(check: &Check, palette: Palette, table: &Table, widths: &ColumnWidths) -> String {
    let mark = if check.warn {
        palette.icon_warn()
    } else if check.ok {
        palette.icon_ok()
    } else {
        palette.icon_bad()
    };
    let separator = palette.meta("·");
    let detail = check
        .parts
        .iter()
        .map(|part| part.render(&palette))
        .collect::<Vec<_>>()
        .join(&format!(" {separator} "));
    table.line(widths, &[mark, check.name.to_owned(), detail])
}

/// The remedy line under a failing row.
fn next_line(check: &Check, palette: Palette) -> Option<String> {
    check.next.as_ref().map(|next| {
        let remedy = if check.next_is_page {
            palette.meta(next)
        } else {
            palette.command(next)
        };
        format!("     {} {}", palette.kind("next:"), remedy)
    })
}

/// The three doctor columns: mark, plain-English row name, evidence.
const CHECK: [Column; 3] = [Column::left().at_least(1), Column::left(), Column::left()];

/// The one borderless grid shared by all four rows.
fn widths(doctor: &Doctor) -> ColumnWidths {
    let rows: Vec<Vec<String>> = doctor
        .checks()
        .iter()
        .map(|check| vec![String::new(), check.name.to_owned(), check.detail.clone()])
        .collect();
    Table::new(&CHECK).widths(&rows)
}

impl Doctor {
    /// The five rows in display order.
    #[must_use]
    pub fn checks(&self) -> [&Check; 5] {
        [
            &self.storage,
            &self.containers,
            &self.daemon,
            &self.domains,
            &self.limits,
        ]
    }

    /// Every row passed; a warning row still passes.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.checks().iter().all(|check| check.ok)
    }
}

#[cfg(test)]
mod tests {
    use super::workspace::BtrfsMounts;
    use super::{CHECK, Check, Doctor, Part, widths};
    use crate::ui::report::Palette;
    use crate::ui::report::Table;

    fn doctor() -> Doctor {
        Doctor {
            storage: Check::new(
                "Storage",
                true,
                vec![
                    Part::Bold("on Btrfs".to_owned()),
                    Part::Meta("this folder works".to_owned()),
                ],
                None,
            ),
            containers: Check::new(
                "Containers",
                false,
                vec![
                    Part::Bold("crun".to_owned()),
                    Part::Meta("not installed".to_owned()),
                ],
                Some("install crun".to_owned()),
            ),
            daemon: Check::new(
                "Daemon",
                true,
                vec![Part::Meta("socket present".to_owned())],
                None,
            ),
            domains: Check::new(
                "Domains",
                true,
                vec![Part::Url("http://*.localhost".to_owned())],
                None,
            ),
            limits: Check::new(
                "Process limits",
                true,
                vec![Part::Meta("312/20863 tasks".to_owned())],
                None,
            ),
            mounts: BtrfsMounts::default(),
        }
    }

    #[test]
    fn every_check_row_starts_its_evidence_on_one_column() {
        let doctor = doctor();
        let palette = Palette::new(false);
        let widths = widths(&doctor);
        let table = Table::new(&CHECK).indent("  ");
        let mut evidence_at = None;
        for check in doctor.checks() {
            let mark = if check.ok {
                palette.icon_ok()
            } else {
                palette.icon_bad()
            };
            let detail = check
                .parts
                .iter()
                .map(|part| part.render(&palette))
                .collect::<Vec<_>>()
                .join(" · ");
            let row = table.line(&widths, &[mark, check.name.to_owned(), detail.clone()]);
            assert!(
                !row.contains('\u{1b}'),
                "a plain doctor row stays pure: {row:?}"
            );
            assert!(row.starts_with("  "), "{row:?}");
            let at = row.rfind(detail.as_str()).expect("evidence is present");
            assert_eq!(*evidence_at.get_or_insert(at), at, "one evidence column");
            assert!(row.contains(check.name), "{row:?}");
        }
    }
}
