//! `slipfork owners [PATH]...`: may this fork change each path, or everything it changed?
//!
//! The answer comes from the fork's frozen owner record (`world/owned.rs`), never from a second
//! reading of `CODEOWNERS`. Outside a fork every path is allowed and the exit is `0`. People and
//! scripts run the verb; nothing runs it on each host `git` command.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::json;
use slipfork_vcs::{GitWorkspace, LockCheck, VcsError, Verdict, phrase, refusal};
use slipfork_world::ledger::ForkLedger;

use crate::commands::Session;
use crate::ui::report::Palette;
use crate::world::owned::{CheckError, check_project};

/// Parsed `slipfork owners` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnersArgs {
    /// Paths to check, relative to the working directory; empty checks everything the fork changed.
    pub paths: Vec<PathBuf>,
    /// Emit `{fork, identities, paths}`, or the `owned-path` error, with zero ANSI.
    pub json: bool,
}

impl Session {
    /// Answers whether this fork may change each path, or everything it changed. Exits `1` when one
    /// is refused and `0` otherwise.
    pub fn owners(&self, args: &OwnersArgs) -> ExitCode {
        let project = match self.require_project(args.json) {
            Ok(project) => project,
            Err(code) => return code,
        };
        let ledger = match ForkLedger::open_reader(self.host().state_dir.clone()) {
            Ok(ledger) => ledger,
            Err(error) => {
                return self.report(
                    "ledger",
                    &error.to_string(),
                    "run `slipfork doctor` and retry",
                    args.json,
                );
            }
        };
        let check = match check_project(&ledger, project) {
            Ok(check) => check,
            Err(error) => return self.report_check(error, args.json),
        };
        let vcs = GitWorkspace::new(self.host().tool("git").ok());
        let decided: Result<Vec<Verdict>, VcsError> = match &check {
            None => Ok(args
                .paths
                .iter()
                .map(|path| Verdict::free(path.to_string_lossy().into_owned()))
                .collect()),
            Some(check) if args.paths.is_empty() => check.changed(&vcs, project),
            Some(check) => args
                .paths
                .iter()
                .map(|path| check.fork.named(&vcs, project, self.cwd(), path))
                .collect(),
        };
        let verdicts = match decided {
            Ok(verdicts) => verdicts,
            Err(error) => {
                let line = error.to_string();
                let line = line.lines().next().unwrap_or("owners failed");
                return self.report(
                    "owners-git",
                    line,
                    "run `slipfork doctor` and retry",
                    args.json,
                );
            }
        };
        let refused: Vec<Verdict> = verdicts
            .iter()
            .filter(|verdict| !verdict.writable)
            .cloned()
            .collect();
        if args.json {
            if !refused.is_empty() {
                let (message, next) = refusal(&refused);
                return self.report("owned-path", &message, &next, true);
            }
            let value = json!({
                "fork": check.as_ref().map(|check| check.name.clone()),
                "identities": check.as_ref().map(|check| check.fork.identities().to_vec()).unwrap_or_default(),
                "paths": verdicts
                    .iter()
                    .map(|verdict| json!({
                        "path": verdict.path,
                        "owners": verdict.owners,
                        "writable": verdict.writable,
                    }))
                    .collect::<Vec<_>>(),
            });
            let _ = self.renderer().json_exit(&value);
            return ExitCode::SUCCESS;
        }
        let lines = if verdicts.is_empty() {
            vec![nothing_to_check(check.is_some()).to_owned()]
        } else {
            rows(&verdicts, Palette::new(self.color()))
        };
        let _ = self.renderer().emit_lines_exit(lines);
        if refused.is_empty() {
            return ExitCode::SUCCESS;
        }
        let (message, next) = refusal(&refused);
        self.report("owned-path", &message, &next, false)
    }

    /// Reports a fork whose owner state cannot be read, with the remedy for that cause.
    fn report_check(&self, error: CheckError, json: bool) -> ExitCode {
        match error {
            CheckError::Ledger(error) => self.report(
                "ledger",
                &error.to_string(),
                "run `slipfork doctor` and retry",
                json,
            ),
            CheckError::NoRecord(name) => self.report(
                "owners-record",
                &format!("fork `{name}` has no owner record yet"),
                "run `slipfork up` on this fork first",
                json,
            ),
            CheckError::Record(message) => {
                self.report("owners-record", &message, "report this as a bug", json)
            }
        }
    }

    /// The owner check of the fork at the project, which a failed step consults; `None` outside a
    /// fork, or when its state cannot be read (the hint is an aid, never a gate).
    pub(crate) fn lock_check(&self) -> Option<LockCheck> {
        let project = self.project()?;
        let ledger = ForkLedger::open_reader(self.host().state_dir.clone()).ok()?;
        let check = check_project(&ledger, project).ok()??;
        Some(LockCheck::new(check.fork.clone(), project.to_path_buf()))
    }

    /// Prints the owner hint for a failed `exec` that named a locked file, on stderr. Never printed
    /// under `--json`, where stderr must stay quiet.
    pub(crate) fn print_lock_hint(&self, lines: &[String], json: bool) {
        if json {
            return;
        }
        let Some((message, next)) = self.lock_check().and_then(|check| check.hint(lines)) else {
            return;
        };
        let mut stderr = std::io::stderr();
        let _ = writeln!(stderr, "  {message}\n  next: {next}");
    }
}

/// The line shown when there is no path to decide: outside a fork, or a fork that changed nothing.
fn nothing_to_check(in_fork: bool) -> &'static str {
    if in_fork {
        "✓ This fork changed no path that an owner holds"
    } else {
        "✓ Not a fork: every path may change"
    }
}

/// One `✓`/`✗` row per path, padded to the widest path by character count. The marks take the
/// palette: a refused path is red, and no colour is written when the palette is off.
fn rows(verdicts: &[Verdict], palette: Palette) -> Vec<String> {
    let width = verdicts
        .iter()
        .map(|verdict| verdict.path.chars().count())
        .max()
        .unwrap_or(0);
    verdicts
        .iter()
        .map(|verdict| {
            let mark = if verdict.writable {
                palette.icon_ok()
            } else {
                palette.icon_bad()
            };
            let state = match (verdict.note, verdict.owners.is_empty()) {
                (Some(note), _) => note.to_owned(),
                (None, true) => "no owner".to_owned(),
                (None, false) => format!("owned by {}", phrase(&verdict.owners)),
            };
            let suffix = if verdict.writable { "" } else { "  refused" };
            format!("{mark} {:<width$}  {state}{suffix}", verdict.path)
        })
        .collect()
}
