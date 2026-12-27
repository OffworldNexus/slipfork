//! `fmt` and `migrate`: file I/O and rendering around the `Forkfile` compiler.
//!
//! The composition root hands this session the working directory and the color
//! decision; nothing here reads the environment or probes the terminal.

use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::json;

use crate::boot::ColumnSource;
use crate::daemon::{DaemonClient, DaemonError};
use crate::ui::report::{Failure, Report, ReportRenderer, StreamKind, WallZone};
use crate::ui::{Terminal, UiMode};
use crate::world::{HostEnv, NO_PROJECT_NEXT, no_project_message};
use crate::{doctor, status};

pub(crate) use crate::ui::report::emit_stdout as emit;

mod auth;
mod docker;
mod env;
mod exec;
mod features;
mod fmtmigrate;
mod open;
mod pty;
mod secret;
mod streams;
mod timeparse;
pub use auth::AuthArgs;
pub use docker::{DockerArgs, DockerVerb};
pub use env::EnvArgs;
pub use exec::{ExecArgs, TargetArgs};
pub use features::FeaturesArgs;
pub use fmtmigrate::{FmtArgs, MigrateArgs};
pub use open::OpenArgs;
pub use secret::{SecretArgs, SecretVerb};
pub use streams::LogsArgs;
pub use timeparse::{parse_since, parse_until};

/// One CLI invocation's environment, injected by the composition root.
///
/// The wall zone is resolved exactly once here and shared by every human surface through
/// [`Self::renderer`]; no handler below reads `TZ` or re-probes stdio.
#[derive(Debug, Clone)]
pub struct Session {
    cwd: PathBuf,
    /// The project every verb acts on, resolved once from `cwd` when the session is built.
    project: Option<PathBuf>,
    terminal: Terminal,
    columns: ColumnSource,
    host: HostEnv,
    wall: WallZone,
    /// `-v`: every renderer this session builds shows the verbose-only rows.
    verbose: bool,
    /// The machine name `auth` pairs under; the composition root injects it once.
    machine: String,
}

impl Session {
    /// The injected working directory.
    #[must_use]
    pub(crate) fn cwd(&self) -> &std::path::Path {
        &self.cwd
    }

    /// The project every verb acts on, or `None` outside every project.
    #[must_use]
    pub(crate) fn project(&self) -> Option<&std::path::Path> {
        self.project.as_deref()
    }

    /// The resolved project, or the one `forkfile` refusal when no project encloses the cwd.
    pub(crate) fn require_project(&self, json: bool) -> Result<&std::path::Path, ExitCode> {
        self.project().ok_or_else(|| self.no_project(json))
    }

    /// The one refusal for a project verb run outside every project.
    pub(crate) fn no_project(&self, json: bool) -> ExitCode {
        self.report(
            "forkfile",
            &no_project_message(&self.cwd),
            NO_PROJECT_NEXT,
            json,
        )
    }

    /// The host state resolved once by the composition root.
    #[must_use]
    pub(crate) fn host(&self) -> &HostEnv {
        &self.host
    }

    /// Builds a session from the injected working directory, terminal, host state, and wall clock.
    /// No handler below ever re-probes stdio or reads the environment.
    #[must_use]
    pub fn new(
        cwd: PathBuf,
        terminal: Terminal,
        columns: ColumnSource,
        host: HostEnv,
        wall: WallZone,
    ) -> Self {
        let project = slipfork_world::project_dir(&cwd);
        Self {
            cwd,
            project,
            terminal,
            columns,
            host,
            wall,
            verbose: false,
            machine: String::new(),
        }
    }

    /// The one report renderer for this invocation.
    #[must_use]
    pub(crate) fn renderer(&self) -> ReportRenderer {
        ReportRenderer::new(self.terminal, self.wall.clone()).with_verbose(self.verbose)
    }

    /// Carries the global `-v` flag into every renderer this session builds.
    #[must_use]
    pub(crate) fn with_verbose(mut self, verbose: bool) -> Self {
        self.verbose = verbose;
        self
    }

    /// Carries the machine name the composition root read once into `auth`.
    #[must_use]
    pub fn with_machine(mut self, machine: String) -> Self {
        self.machine = machine;
        self
    }

    /// The one daemon connect sink: the ephemeral hint prints here exactly once.
    pub(crate) fn connect(&self) -> Result<DaemonClient, DaemonError> {
        let renderer = self.renderer();
        DaemonClient::connect(self.host(), &mut |notice| {
            let _ = renderer.emit_notice(StreamKind::Stderr, &notice.to_string());
        })
    }

    /// The output mode resolved once by the composition root.
    #[must_use]
    pub(crate) fn ui(&self) -> UiMode {
        self.terminal.mode
    }

    /// The injected column source every live boot pane draws its rows from.
    #[must_use]
    pub(crate) fn columns(&self) -> ColumnSource {
        self.columns.clone()
    }

    /// Whether ANSI styling is allowed for this invocation.
    #[must_use]
    pub fn color(&self) -> bool {
        self.terminal.mode.color()
    }

    /// Switches to `--json` once clap has confirmed the flag was really typed.
    #[must_use]
    pub fn force_json(mut self) -> Self {
        self.terminal.mode = UiMode::Json;
        self
    }

    /// Whether stdout is a real terminal, independent of the colour decision.
    #[must_use]
    pub fn interactive(&self) -> bool {
        self.terminal.mode.interactive()
    }

    /// Whether stdin is a real terminal, resolved once by the composition root.
    #[must_use]
    pub fn stdin_is_terminal(&self) -> bool {
        self.terminal.stdin_tty
    }

    /// Renders every running world as the `specs/02` status tree.
    pub fn status(&self, json: bool, verbose: bool) -> ExitCode {
        self.render_status(json, verbose, false)
    }

    /// Renders only the project's world or fork.
    pub fn ps(&self, json: bool, verbose: bool) -> ExitCode {
        self.render_status(json, verbose, true)
    }

    fn render_status(&self, json: bool, verbose: bool, scoped: bool) -> ExitCode {
        let reply = match DaemonClient::connect_existing(&self.host) {
            Ok(Some(mut client)) => {
                match client.call_streaming("ps", json!({ "scan": json }), &mut |_| {}) {
                    Ok(value) => match status::parse(&value) {
                        Ok(reply) => reply,
                        Err(error) => {
                            return self.report(
                                "status-reply",
                                &format!("cannot decode the daemon's ps reply: {error}"),
                                "run `slipfork status --json` and report the payload",
                                json,
                            );
                        }
                    },
                    Err(error) => {
                        return self.report(
                            &error.code,
                            &error.message,
                            "start it with `slipfork up` and retry",
                            json,
                        );
                    }
                }
            }
            // No daemon answers: read `state.db` read-only and never converge or write.
            Ok(None) => match status::offline(&self.host.state_dir) {
                Ok(reply) => reply,
                Err(error) => {
                    return self.report(
                        "status-ledger",
                        &format!(
                            "cannot read {}/state.db: {error}",
                            self.host.state_dir.display()
                        ),
                        "run `slipfork doctor` and check the state directory",
                        json,
                    );
                }
            },
            Err(error) => {
                return self.report(
                    &error.code,
                    &error.message,
                    "check that XDG_RUNTIME_DIR is readable and retry",
                    json,
                );
            }
        };
        let other_worlds = !reply.worlds.is_empty();
        // The session resolved its project once; this only classifies that project's layout, so
        // the renderer only ever receives the resulting value struct.
        let scope = scoped.then(|| {
            self.project().map_or(
                slipfork_world::ProjectScope::None,
                slipfork_world::ProjectScope::from_project,
            )
        });
        let in_fork = matches!(scope, Some(slipfork_world::ProjectScope::Fork { .. }));
        let reply = match &scope {
            Some(scope) => status::scope(&reply, scope),
            None => reply,
        };
        if json {
            return match serde_json::to_string(&reply) {
                Ok(text) => emit(&format!("{text}\n")),
                Err(error) => self.report(
                    "ps",
                    &format!("cannot encode the ps reply: {error}"),
                    "run `slipfork status --json` and report the payload",
                    false,
                ),
            };
        }
        if scoped && other_worlds && reply.worlds.is_empty() {
            let text = status::no_world_line(&self.cwd, self.host.home.as_deref(), self.color());
            return self.renderer().emit_text_exit(StreamKind::Stdout, &text);
        }
        let options = status::Options::new(self.color())
            .with_home(self.host.home.clone())
            .with_verbose(verbose)
            .with_world_ids(in_fork);
        let text = status::render(&reply, &options);
        self.renderer().emit_text_exit(StreamKind::Stdout, &text)
    }

    /// Prints the three host requirements and their remedies.
    pub fn doctor(&self, json: bool) -> ExitCode {
        doctor::run(&self.host, &self.cwd, json, &self.renderer())
    }

    /// The one refusal for a host verb that never reached the daemon.
    fn daemon_failure(&self, error: &DaemonError, json: bool) -> ExitCode {
        self.report_with_runtime(
            &error.code,
            &error.message,
            "start it with `slipfork up` and retry",
            error.runtime.as_deref(),
            json,
        )
    }

    /// The one refusal renderer for `env`/`secret` control-plane failures.
    fn env_failure(&self, error: &DaemonError, json: bool) -> ExitCode {
        let next = match error.code.as_str() {
            "no-forkfile" => NO_PROJECT_NEXT,
            "invalid-forkfile" => "fix the Forkfile, then retry",
            "unknown-component" => "run `slipfork env` to list this Forkfile's components",
            "unknown-secret" => "run `slipfork secret list` to see declared keys",
            "no-secret" => "run `slipfork secret list` to see stored keys",
            "vault" => "make the state directory writable",
            "feature" => crate::world::features::WorldFeatures::REMEDY,
            _ => "run `slipfork status` to inspect the daemon",
        };
        self.report_with_runtime(
            &error.code,
            &error.message,
            next,
            error.runtime.as_deref(),
            json,
        )
    }

    /// One failure renderer: a JSON object under `--json`, `error:`/`next:` lines otherwise.
    pub(crate) fn report(&self, code: &str, message: &str, next: &str, json: bool) -> ExitCode {
        self.report_with_runtime(code, message, next, None, json)
    }

    /// One failure renderer that also carries the raw OS error `-v` shows (`runtime`).
    pub(crate) fn report_with_runtime(
        &self,
        code: &str,
        message: &str,
        next: &str,
        runtime: Option<&str>,
        json: bool,
    ) -> ExitCode {
        let (message, next) = message_and_next(message, next);
        let failure = Failure::new(code, message, next).with_runtime(runtime.map(str::to_owned));
        if json {
            let _ = self.renderer().json_exit(&failure.json());
        } else {
            let _ = self.renderer().emit(&Report::failure(failure));
        }
        ExitCode::FAILURE
    }

    /// Renders one typed failure through the report layer, in either mode.
    pub(crate) fn failure(&self, failure: Failure) -> ExitCode {
        let _ = self.renderer().emit(&Report::failure(failure));
        ExitCode::FAILURE
    }

    /// Renders one feature diagnostic as `Forkfile:<line>: <message>`, plus its single `next:`.
    pub(crate) fn feature_failure(
        &self,
        diagnostic: &slipfork_forkfile::Diagnostic,
        json: bool,
    ) -> ExitCode {
        self.report(
            "feature",
            &format!(
                "Forkfile:{}: {}",
                diagnostic.span.line(),
                diagnostic.message
            ),
            &diagnostic.next,
            json,
        )
    }
}

/// Splits a daemon message at its trailing `next: …` line; the message's own remedy wins.
pub(crate) fn message_and_next(message: &str, fallback: &str) -> (String, String) {
    let (body, embedded) = crate::ui::report::split_remedy(message);
    (body, embedded.unwrap_or_else(|| fallback.to_owned()))
}
