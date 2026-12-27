//! `fork` and `drop`: snapshot a live world into its own CoW checkout, or delete one.
//!
//! The daemon owns the Btrfs snapshot, the branch switch, and the fork's boot; this module only
//! validates the request's features against the parent's `Forkfile`, streams the typed events
//! into [`BootTui`], and prints exactly one `next:` remedy (or one `specs/02` JSON object).

use std::process::ExitCode;

use serde_json::{Value, json};

use crate::boot::{BootTui, dropped_root_row, dropped_row};
use crate::commands::Session;
use crate::doctor::storage_remedy_for;
use crate::ui::report::Palette;

use super::emit::{emit_json, emit_stream};
use super::features::WorldFeatures;
use super::{DropArgs, ForkArgs};

impl Session {
    /// Forks the running world into its own CoW snapshots and boots it behind its own URL.
    pub fn fork(&self, args: &ForkArgs) -> ExitCode {
        let project = match self.require_project(args.json) {
            Ok(project) => project,
            Err(code) => return code,
        };
        let typed = !args.features.is_empty() || args.no_default_features;
        let request = WorldFeatures::new(args.no_default_features, args.features.clone());
        // Prove the fork's inherited configuration plus this request resolves before snapshotting.
        if typed && let Err(code) = self.project_features(project, &request, args.json) {
            return code;
        }
        let params = if typed {
            json!({
                "project": project,
                "name": args.name,
                "features": args.features,
                "no_default_features": args.no_default_features,
                "env": self.host().env,
                "identities": args.identities,
            })
        } else {
            json!({
                "project": project,
                "name": args.name,
                "env": self.host().env,
                "identities": args.identities,
            })
        };
        let mut client = match self.connect() {
            Ok(client) => client,
            Err(error) => {
                return self.lifecycle_failure(
                    error.failure("run `slipfork up` first"),
                    args.json,
                    false,
                );
            }
        };
        let mut tui = BootTui::boot(
            self.ui(),
            self.columns(),
            &format!("Forking {}", args.name.as_deref().unwrap_or("fork")),
            args.verbose,
        );
        tui.set_locks(self.lock_check());
        let outcome = client.call_streaming("fork", params, &mut |event| {
            emit_stream(args.json, args.verbose, event);
            tui.observe(event);
        });
        match outcome {
            Ok(reply) => {
                tui.finish();
                self.owner_notices(&reply);
                if args.json {
                    return emit_json(&json!({
                        "fork": reply["fork"],
                        "world": reply["world"],
                        "project": reply["project"],
                        "url": reply["url"],
                        "elapsed_ms": reply["elapsed_ms"],
                        "snapshot_ms": reply["snapshot_ms"],
                        "identities": reply["identities"].as_array().cloned().unwrap_or_default(),
                    }));
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                tui.finish();
                let next = match error.code.as_str() {
                    "not-btrfs" => storage_remedy_for(self.host(), "slipfork fork"),
                    "nested-mount" => {
                        "unmount the nested mount, then retry `slipfork fork`".to_owned()
                    }
                    "unsupported-entry" => {
                        "remove the FIFO, socket, or device node from the checkout, then retry `slipfork fork`".to_owned()
                    }
                    "not-subvolume" => {
                        "remove or move aside the entry that is not a Slipfork subvolume, then retry `slipfork fork`".to_owned()
                    }
                    "git-branch" | "git-missing" | "invalid-fork" => {
                        "pass a fork name: `slipfork fork <name>`".to_owned()
                    }
                    "bad-identity" => {
                        "pass `--as @user`, `--as @org/team` or `--as name@example.com`".to_owned()
                    }
                    "owners-read" => {
                        "make the CODEOWNERS file readable UTF-8 text, then retry `slipfork fork`"
                            .to_owned()
                    }
                    "fork-hooks" => {
                        "fix the permissions of the checkout's `.git`, or free disk space there, then retry `slipfork fork`".to_owned()
                    }
                    "git-private" => {
                        "free disk space or fix permissions under the repository's git directory, then retry `slipfork fork`".to_owned()
                    }
                    "no-world" => "run `slipfork up` first".to_owned(),
                    "world-booting" => {
                        "wait for `slipfork up` to finish, then retry `slipfork fork`".to_owned()
                    }
                    "pg-checkpoint" => {
                        "run `slipfork logs pg` if PostgreSQL stays unhealthy, then retry `slipfork fork`".to_owned()
                    }
                    "world-running" => {
                        "pick another name, or drop the existing fork first".to_owned()
                    }
                    "forkfile" => "restore the file, then retry `slipfork fork`".to_owned(),
                    "boot-failed" => {
                        "run `slipfork logs` for the failing step, then retry `slipfork up`"
                            .to_owned()
                    }
                    _ => "run `slipfork status` to inspect the world".to_owned(),
                };
                self.lifecycle_failure(error.failure(next), args.json, tui.failed())
            }
        }
    }

    /// Prints each owner notice the daemon sent on stderr: a warning as `⚠ owners`, a fact as `• owners`.
    fn owner_notices(&self, reply: &Value) {
        let palette = Palette::new(self.color());
        let lines: String = reply["notices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|notice| {
                let text = notice["text"].as_str()?;
                let line = if notice["warn"].as_bool() == Some(true) {
                    palette.warn(&format!("⚠ owners  {text}"))
                } else {
                    palette.meta(&format!("• owners  {text}"))
                };
                Some(format!("{line}\n"))
            })
            .collect();
        if !lines.is_empty() {
            let _ = self
                .renderer()
                .emit_text(crate::ui::report::StreamKind::Stderr, &lines);
        }
    }

    /// Stops a fork and deletes both of its snapshots.
    pub fn drop(&self, args: &DropArgs) -> ExitCode {
        // A named fork or root resolves through the daemon's registry from any folder, as a named
        // `up`/`down` target does, so outside a project the physical cwd is sent as before #74.
        let project = self.project().unwrap_or_else(|| self.cwd());
        let mut client = match self.connect() {
            Ok(client) => client,
            Err(error) => {
                return self.lifecycle_failure(
                    error.failure("run `slipfork status` to inspect the world"),
                    args.json,
                    false,
                );
            }
        };
        let mut tui = BootTui::rows(
            self.ui(),
            self.columns(),
            &format!("Dropping {}", args.name),
        );
        let outcome = client.call_streaming(
            "drop",
            json!({ "project": project, "name": args.name, "force": args.force }),
            &mut |event| {
                emit_stream(args.json, false, event);
                tui.observe(event);
            },
        );
        match outcome {
            Ok(reply) => {
                let elapsed = reply["elapsed_ms"].as_u64().unwrap_or(0);
                if args.json {
                    tui.finish();
                    return emit_json(
                        &json!({ "dropped": reply["dropped"], "elapsed_ms": elapsed }),
                    );
                }
                let verdict = if reply["root"].as_bool() == Some(true) {
                    dropped_root_row(&args.name, self.color())
                } else {
                    dropped_row(&args.name, elapsed, self.color())
                };
                tui.line(&verdict);
                tui.finish();
                ExitCode::SUCCESS
            }
            Err(error) => {
                tui.finish();
                let next = match error.code.as_str() {
                    "dirty-fork" => format!("slipfork drop {} -f", args.name),
                    "no-fork" => "run `slipfork ps` to list this world's forks".to_owned(),
                    _ => "run `slipfork status` to inspect the world".to_owned(),
                };
                self.lifecycle_failure(error.failure(next), args.json, tui.failed())
            }
        }
    }
}
