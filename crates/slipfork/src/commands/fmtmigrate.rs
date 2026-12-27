//! `fmt` and `migrate`: `Forkfile` formatting and legacy-manifest conversion.
//!
//! Both verbs share one session-injected working directory and one failure renderer; the module
//! never re-probes the environment or the terminal.

use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use slipfork_forkfile::Diagnostics;
use slipfork_world::HeldFolder;

use crate::ui::report::{DiffRole, Palette};
use crate::ui::report::{Failure, Report, StreamKind};

use super::Session;

/// Parsed `slipfork fmt` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FmtArgs {
    /// Report only; never rewrite the file.
    pub check: bool,
    /// Emit the machine-readable object instead of human text.
    pub json: bool,
    /// The `Forkfile` path, relative to the working directory.
    pub path: PathBuf,
}

/// Parsed `slipfork migrate` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrateArgs {
    /// Save the result as `Forkfile` next to the input.
    pub write: bool,
    /// Overwrite an existing `Forkfile`.
    pub force: bool,
    /// Emit the machine-readable object instead of the `Forkfile` text.
    pub json: bool,
    /// The legacy manifest path, relative to the working directory.
    pub path: PathBuf,
}

impl Session {
    /// Formats a `Forkfile` in place, or reports whether it needs formatting.
    pub fn fmt(&self, args: &FmtArgs) -> ExitCode {
        let path = self.cwd.join(&args.path);
        let label = args.path.display().to_string();
        let source = match read_held(&path) {
            Ok(source) => source,
            Err(error) => {
                let message = format!("cannot read {label}: {error}");
                let next = format!("create {label} or pass the path of an existing Forkfile");
                return self.failure(
                    Failure::new("io", message, next).with_details(json!({ "path": label })),
                );
            }
        };
        // `fmt` formats the text it was handed and never reads a project folder, so it checks the buffer only.
        let checked = match slipfork_forkfile::compile_unrooted(&source) {
            Ok(checked) => checked,
            Err(diagnostics) => {
                return self.fmt_failure(&label, &diagnostics, &source, args.json);
            }
        };
        let formatted = slipfork_forkfile::format(&checked.document);
        let canonical = formatted == source;
        let changed = !canonical;
        if !args.check
            && changed
            && let Err(error) = write_held(&path, formatted.as_bytes())
        {
            let message = format!("cannot write {label}: {error}");
            let next = format!("check that {} is writable", path.display());
            return self
                .failure(Failure::new("io", message, next).with_details(json!({ "path": label })));
        }
        if args.json {
            let status = self
                .renderer()
                .json_exit(&json!({ "path": label, "formatted": canonical, "changed": changed }));
            return if args.check && changed {
                ExitCode::FAILURE
            } else {
                status
            };
        }
        if args.check {
            if canonical {
                return self.renderer().emit_exit(&Report::notice(format!(
                    "{} {label} is formatted",
                    Palette::new(self.color()).icon_ok()
                )));
            }
            let diff = slipfork_forkfile::fmt::render_diff(&source, &formatted, &label);
            let _ = self
                .renderer()
                .emit_text(StreamKind::Stderr, &tint_diff(&diff, self.color()));
            let _ = self
                .renderer()
                .emit_notice(StreamKind::Stderr, &format!("next: slipfork fmt {label}"));
            return ExitCode::FAILURE;
        }
        if changed {
            self.renderer().emit_exit(&Report::notice(format!(
                "{} formatted {label}",
                Palette::new(self.color()).icon_ok()
            )))
        } else {
            self.renderer().emit_exit(&Report::notice(format!(
                "{} {label} is already formatted",
                Palette::new(self.color()).icon_ok()
            )))
        }
    }

    /// Renders the compiler's first diagnostic for `fmt`, as a caret block or one JSON object.
    fn fmt_failure(
        &self,
        label: &str,
        diagnostics: &Diagnostics,
        source: &str,
        json: bool,
    ) -> ExitCode {
        if json {
            let first = diagnostics.first();
            return self.failure(
                Failure::new(
                    "forkfile",
                    first.map_or("invalid Forkfile", |item| item.message.as_str()),
                    first.map_or("fix the Forkfile", |item| item.next.as_str()),
                )
                .with_details(json!({
                    "path": label,
                    "line": first.map(|item| item.span.line()),
                    "col": first.map(|item| item.span.col()),
                })),
            );
        }
        let _ = self
            .renderer()
            .emit_notice(StreamKind::Stderr, &diagnostics.render_as(source, label));
        ExitCode::FAILURE
    }

    /// Converts a legacy `snow.yml` manifest into a canonical `Forkfile`.
    pub fn migrate(&self, args: &MigrateArgs) -> ExitCode {
        let path = self.cwd.join(&args.path);
        let label = args.path.display().to_string();
        let source = match read_held(&path) {
            Ok(source) => source,
            Err(error) => {
                let message = format!("cannot read {label}: {error}");
                let next = format!("create {label} or pass the path of an existing snow.yml");
                return self.failure(
                    Failure::new("io", message, next).with_details(json!({ "path": label })),
                );
            }
        };
        let forkfile = match slipfork_forkfile::migrate(&source) {
            Ok(forkfile) => forkfile,
            Err(diags) => {
                if args.json {
                    let first = diags.first();
                    return self.failure(
                        Failure::new(
                            "forkfile",
                            first.map_or("invalid snow.yml", |item| item.message.as_str()),
                            first.map_or("fix the manifest", |item| item.next.as_str()),
                        )
                        .with_details(json!({
                            "path": label,
                            "line": first.map(|item| item.span.line()),
                            "col": first.map(|item| item.span.col()),
                        })),
                    );
                }
                let _ = self
                    .renderer()
                    .emit_notice(StreamKind::Stderr, &diags.render_as(&source, &label));
                return ExitCode::FAILURE;
            }
        };
        let output = path.with_file_name("Forkfile");
        // A link at `Forkfile` is refused, never replaced: the write would drop a link the user placed.
        let linked = held_file(&output)
            .and_then(|(folder, name)| folder.entry(Path::new(&name)))
            .is_ok_and(|entry| entry.metadata.file_type().is_symlink());
        if args.write && linked {
            let message = "refusing to replace a linked Forkfile".to_string();
            let next = format!(
                "remove the link at {} and run `slipfork migrate --write` again",
                output.display()
            );
            return self.failure(
                Failure::new("usage", message, next).with_details(json!({ "path": label })),
            );
        }
        let existed = held_file(&output)
            .and_then(|(folder, name)| folder.entry(Path::new(&name)).map(drop))
            .is_ok();
        if args.write && existed && !args.force {
            let message = "refusing to overwrite an existing Forkfile".to_string();
            let next = format!("mv Forkfile {}", "Forkfile.old");
            return self.failure(
                Failure::new("usage", message, next).with_details(json!({ "path": label })),
            );
        }
        if args.write {
            if let Err(error) = write_held(&output, forkfile.as_bytes()) {
                let message = format!("cannot write {}: {error}", output.display());
                let next = format!("check that {} is writable", output.display());
                return self.failure(
                    Failure::new("io", message, next).with_details(json!({ "path": label })),
                );
            }
            if existed {
                let _ = self
                    .renderer()
                    .emit_notice(StreamKind::Stderr, "overwriting Forkfile (--force)");
            }
        }
        if args.json {
            let status = self
                .renderer()
                .json_exit(&json!({ "path": label, "written": args.write, "forkfile": forkfile }));
            if args.write {
                let _ = self
                    .renderer()
                    .emit_notice(StreamKind::Stderr, "next: slipfork fmt --check Forkfile");
            }
            return status;
        }
        let status = self
            .renderer()
            .emit_text_exit(StreamKind::Stdout, &forkfile);
        if args.write {
            let _ = self
                .renderer()
                .emit_notice(StreamKind::Stderr, "next: slipfork fmt --check Forkfile");
        }
        status
    }
}

/// Holds the folder `path` lies in and the file name it ends in, so every read and write of that
/// file lands beneath the held folder.
fn held_file(path: &Path) -> io::Result<(HeldFolder, String)> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file name"))?;
    let folder = HeldFolder::open(path.parent().unwrap_or(Path::new(".")))?;
    Ok((folder, name.to_owned()))
}

/// Reads the regular file `path` as text. A link at its name is refused, never followed.
fn read_held(path: &Path) -> io::Result<String> {
    let (folder, name) = held_file(path)?;
    folder.read_text(Path::new(&name))
}

/// Replaces the file `path`, keeping its mode when it already is a regular file. A link at its
/// name is replaced, never written through.
fn write_held(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (folder, name) = held_file(path)?;
    let name_path = Path::new(&name);
    let mode = folder
        .entry(name_path)
        .ok()
        .filter(|entry| entry.metadata.is_file())
        .map(|entry| entry.metadata.permissions());
    folder.replace(&name, bytes)?;
    if let Some(mode) = mode {
        folder.file(name_path)?.set_permissions(mode)?;
    }
    Ok(())
}

/// Tints diff removals red and additions green; never emits an escape otherwise.
fn tint_diff(diff: &str, color: bool) -> String {
    let palette = Palette::new(color);
    let mut out = String::new();
    for line in diff.lines() {
        match DiffRole::of(line) {
            Some(role) => out.push_str(&palette.diff(role, line)),
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}
