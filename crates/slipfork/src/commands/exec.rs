//! `shell` and `exec`: one real-PTY relay plus the plain duplex frame path.
//!
//! A terminal gets the world's `/dev/pts/N` master through [`Session::relay_pty`], shared by both
//! verbs; a pipe, `--no-interactive`, or `--json` stays on typed `event` frames. The CLI never
//! builds argv: the daemon resolves targets against its live roster, and the cwd sent with every
//! request is what picks the image when no target is named.

use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use super::pty;
use super::streams::{INTERRUPTED, install_sigint, refusal_next};
use crate::commands::Session;
use crate::daemon::{DaemonClient, DaemonError};
use crate::ui::report::StreamRenderer;

/// Parsed `shell` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetArgs {
    /// Service, image, postgres, database, or valkey id. `None` lets the cwd pick the image.
    pub target: Option<String>,
    /// Emit events and a final `{"exit":n}` instead of human output.
    pub json: bool,
}

/// Parsed `slipfork exec` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecArgs {
    /// Explicit service/image id, when given.
    pub target: Option<String>,
    /// Emit events and a final `{"exit":n}` instead of human output.
    pub json: bool,
    /// Command and arguments after `--`.
    pub argv: Vec<String>,
    /// Demand a real PTY; fails closed without an interactive terminal.
    pub interactive: bool,
    /// Keep plain piped stdio even when stdin is a terminal.
    pub no_interactive: bool,
}

impl Session {
    /// `slipfork shell [target]`: a real PTY on a terminal, a plain pipe otherwise. Without a
    /// target the cwd picks the image, exactly as `exec` does.
    pub fn shell(&self, args: &TargetArgs) -> ExitCode {
        let project = match self.require_project(args.json) {
            Ok(project) => project,
            Err(code) => return code,
        };
        install_sigint();
        let Some(mut client) = self.existing_daemon(args.json) else {
            return ExitCode::FAILURE;
        };
        let mut params = target_request(self.cwd(), project, args.target.as_deref());
        if !args.json && self.interactive() && self.stdin_is_terminal() {
            let (cols, rows) = pty::geometry();
            params["tty"] = json!(true);
            params["cols"] = json!(cols);
            params["rows"] = json!(rows);
            return self.relay_pty(&mut client, "shell", params, args.json);
        }
        params["tty"] = json!(false);
        let mut renderer = StreamRenderer::verbatim(self.renderer());
        let stdin = std::io::stdin();
        let input_fd = stdin.as_raw_fd();
        let mut input = stdin.lock();
        let outcome = client.call_duplex("shell", params, &mut input, input_fd, &mut |event| {
            renderer.event(event)
        });
        match outcome {
            Ok(value) => {
                let code = value.get("exit").and_then(Value::as_i64).unwrap_or(0);
                renderer.finish(code);
                exit_status(code)
            }
            Err(_) if INTERRUPTED.load(Ordering::SeqCst) => {
                renderer.finish(130);
                ExitCode::from(130)
            }
            Err(error) => self.exact_fail(&error, "shell", args.json),
        }
    }

    /// `slipfork exec [service|image] -- <cmd>`: auto-PTY on a terminal, exit code forwarded.
    pub fn exec(&self, args: &ExecArgs) -> ExitCode {
        let project = match self.require_project(args.json) {
            Ok(project) => project,
            Err(code) => return code,
        };
        let stdin_tty = self.stdin_is_terminal();
        let has_tty = self.interactive() && stdin_tty;
        if args.interactive && !has_tty {
            return self.report(
                "no-tty",
                "`--interactive` requires an interactive terminal",
                "run with stdin and stdout on a terminal, or omit `-i` / pass `--no-interactive`",
                args.json,
            );
        }
        let use_pty = !args.json && !args.no_interactive && (args.interactive || has_tty);
        if use_pty {
            install_sigint();
            let Some(mut client) = self.existing_daemon(args.json) else {
                return ExitCode::FAILURE;
            };
            let (cols, rows) = pty::geometry();
            let mut params = exec_request(self.cwd(), project, args);
            params["tty"] = json!(true);
            params["cols"] = json!(cols);
            params["rows"] = json!(rows);
            return self.relay_pty(&mut client, "exec", params, args.json);
        }
        let mut params = exec_request(self.cwd(), project, args);
        params["stdin"] = json!(!(args.no_interactive && stdin_tty));
        self.exec_like("exec", params, args.json, "exec")
    }

    /// The one PTY relay shared by `shell` and `exec`: attach, then collect the child's exit.
    fn relay_pty(
        &self,
        client: &mut DaemonClient,
        method: &str,
        params: Value,
        json: bool,
    ) -> ExitCode {
        let (id, master, note) = match client.call_pty(method, params) {
            Ok(received) => received,
            Err(error) => return self.exact_fail(&error, method, json),
        };
        if let Some(note) = note {
            let _ = self.renderer().write_note(0, &note, &mut std::io::stderr());
        }
        if let Err(error) = pty::attach(client, &id, &master) {
            drop(master);
            let next = format!("retry `slipfork {method}` from a real terminal");
            return self.report("pty", &error.to_string(), &next, json);
        }
        drop(master);
        let mut renderer = StreamRenderer::verbatim(self.renderer());
        match client.finish_pty(&id, method, &mut |event| renderer.event(event)) {
            Ok(value) => match value.get("exit").and_then(Value::as_i64) {
                Some(code) => exit_status(code),
                None => self.report(
                    "protocol",
                    "the daemon's PTY reply carried no exit status",
                    "retry the command; run `slipfork doctor` if it repeats",
                    json,
                ),
            },
            Err(error) => self.exact_fail(&error, method, json),
        }
    }

    fn exec_like(&self, method: &str, params: Value, json: bool, verb: &str) -> ExitCode {
        install_sigint();
        let Some(mut client) = self.existing_daemon(json) else {
            return ExitCode::FAILURE;
        };
        let mut renderer = StreamRenderer::passthrough(self.renderer());
        let stdin = std::io::stdin();
        let input_fd = stdin.as_raw_fd();
        let mut input = stdin.lock();
        let mut locked: Vec<String> = Vec::new();
        let outcome = client.call_duplex(method, params, &mut input, input_fd, &mut |event| {
            if let Some(line) = event["line"].as_str()
                && slipfork_vcs::mentions_lock(line)
            {
                locked.push(line.to_owned());
            }
            renderer.event(event)
        });
        match outcome {
            Ok(value) => {
                let code = value.get("exit").and_then(Value::as_i64).unwrap_or(0);
                renderer.finish(code);
                if code != 0 {
                    self.print_lock_hint(&locked, json);
                }
                exit_status(code)
            }
            Err(_) if INTERRUPTED.load(Ordering::SeqCst) => {
                renderer.finish(130);
                ExitCode::from(130)
            }
            Err(error) => self.stream_fail(&error, verb, json),
        }
    }

    /// Renders a `shell-refused` payload verbatim and everything else through [`Session::stream_fail`].
    pub(crate) fn exact_fail(&self, error: &DaemonError, verb: &str, json: bool) -> ExitCode {
        if json {
            let next = refusal_next(error, verb);
            return self.report_with_runtime(
                &error.code,
                &error.message,
                &next,
                error.runtime.as_deref(),
                true,
            );
        }
        if error.code == "shell-refused" {
            let next = refusal_next(error, verb);
            return self.report_with_runtime(
                &error.code,
                &error.message,
                &next,
                error.runtime.as_deref(),
                false,
            );
        }
        self.stream_fail(error, verb, false)
    }
}

/// The request fields `shell` and `exec` share: the project, the named target (or none), and the
/// cwd, which is what picks the image when no target is named.
fn target_request(cwd: &Path, project: &Path, target: Option<&str>) -> Value {
    json!({
        "project": project,
        "target": target,
        "cwd": cwd.to_string_lossy(),
    })
}

/// The `exec` request both paths share, so the daemon sees the same target, argv, and cwd whether
/// the command runs on a PTY or a pipe.
fn exec_request(cwd: &Path, project: &Path, args: &ExecArgs) -> Value {
    let mut request = target_request(cwd, project, args.target.as_deref());
    request["argv"] = json!(args.argv);
    request["select"] = json!("any");
    request
}

fn exit_status(code: i64) -> ExitCode {
    ExitCode::from(u8::try_from(code.clamp(0, 255)).unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{ExecArgs, exec_request, target_request};

    /// Both paths build their request here, so a pipe carries the cwd the pick needs, like a PTY.
    #[test]
    fn the_exec_request_always_carries_the_cwd_the_pick_needs() {
        let args = ExecArgs {
            target: None,
            json: false,
            argv: vec!["pwd".to_owned()],
            interactive: false,
            no_interactive: false,
        };
        let request = exec_request(
            Path::new("/var/tmp/notes/front"),
            Path::new("/var/tmp/notes"),
            &args,
        );
        assert_eq!(request["cwd"], "/var/tmp/notes/front");
        assert_eq!(request["project"], "/var/tmp/notes");
        assert!(request["target"].is_null());
        assert_eq!(request["select"], "any");
    }

    /// `shell` with no target sends the same cwd the pick reads, and a null target; no argv.
    #[test]
    fn the_shell_request_carries_the_cwd_without_a_target() {
        let request = target_request(
            Path::new("/var/tmp/notes/front"),
            Path::new("/var/tmp/notes"),
            None,
        );
        assert_eq!(request["cwd"], "/var/tmp/notes/front");
        assert!(request["target"].is_null());
        assert!(request.get("argv").is_none());
    }
}
