//! Maps the parsed `clap` tree onto the injected [`Session`], and renders usage errors.

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{ColorChoice, CommandFactory, FromArgMatches};

use crate::commands::{
    AuthArgs, DockerArgs, DockerVerb, EnvArgs, ExecArgs, FeaturesArgs, FmtArgs, LogsArgs,
    MigrateArgs, OpenArgs, SecretArgs, SecretVerb, Session, TargetArgs, emit,
};
use crate::ui::report::{Failure, Report, ReportRenderer};
use crate::world::{DownArgs, DropArgs, ForkArgs, GcArgs, RestartArgs, SuperviseArgs, UpArgs};

use super::verbs::{Cli, Command, DockerCommand, SecretCommand};

/// The one remedy every JSON usage rejection carries.
const USAGE_NEXT: &str = "run `slipfork --help` to see the available surface.";

/// Parses `argv` with clap, then dispatches the one parsed command.
pub fn run(argv: Vec<OsString>, session: Session) -> ExitCode {
    let renderer = session.renderer();
    let command = Cli::command().color(choice(session.color()));
    let matches = match command.try_get_matches_from(&argv) {
        Ok(matches) => matches,
        Err(error) => return usage_failure(error, &argv, &renderer),
    };
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(error) => return usage_failure(error, &argv, &renderer),
    };
    if cli.manpage {
        return emit(&super::manpage::render());
    }
    // clap is the source of truth once parsing succeeded; the raw scan only covers parse failures.
    let session = if cli.json {
        session.force_json()
    } else {
        session
    };
    dispatch(cli, session)
}

/// The tree the completion scripts are generated from: the visible verbs with the global flags.
///
/// clap_complete 4.6 ignores `hide` on subcommands, so hidden verbs are dropped here instead.
fn completion_command() -> clap::Command {
    let full = Cli::command();
    clap::Command::new("slipfork")
        .version(env!("CARGO_PKG_VERSION"))
        .disable_help_subcommand(true)
        .args(full.get_arguments().cloned())
        .subcommands(
            full.get_subcommands()
                .filter(|verb| !verb.is_hide_set())
                .cloned(),
        )
}

fn choice(color: bool) -> ColorChoice {
    if color {
        ColorChoice::Always
    } else {
        ColorChoice::Never
    }
}

fn dispatch(cli: Cli, session: Session) -> ExitCode {
    let json = cli.json;
    let verbose = cli.verbose;
    let session = session.with_verbose(verbose);
    let renderer = session.renderer();
    let Some(command) = cli.command else {
        return session.status(json, verbose);
    };
    match command {
        Command::Status => session.status(json, verbose),
        Command::Ps => session.ps(json, verbose),
        Command::Doctor => session.doctor(json),
        Command::Up {
            target,
            features,
            no_cache,
        } => session.up(&UpArgs {
            json,
            target,
            features: features.features,
            no_default_features: features.no_default_features,
            no_cache,
            verbose,
        }),
        Command::Down { target } => session.down(&DownArgs { json, target }),
        Command::Restart { target, service } => session.restart(&RestartArgs {
            target,
            service,
            json,
            verbose,
        }),
        Command::Fork {
            name,
            features,
            identities,
        } => session.fork(&ForkArgs {
            name,
            json,
            features: features.features,
            no_default_features: features.no_default_features,
            verbose,
            identities,
        }),
        Command::Owners { paths } => {
            session.owners(&crate::world::owners::OwnersArgs { paths, json })
        }
        Command::Drop { name, force } => session.drop(&DropArgs { name, force, json }),
        Command::Gc { dry_run } => session.gc(&GcArgs { dry_run, json }),
        Command::Logs {
            targets,
            follow,
            all,
            since,
            until,
            timestamps,
            run,
            last,
            runs,
        } => session.logs(&LogsArgs {
            follow,
            all,
            targets,
            since_ms: since,
            until_ms: until,
            timestamps,
            run,
            last,
            runs,
            json,
        }),
        Command::Shell { target } => session.shell(&TargetArgs { target, json }),
        Command::Exec {
            target,
            interactive,
            no_interactive,
            argv,
        } => {
            if argv.is_empty() {
                let (message, next) = exec_needs_command(target.as_deref());
                return usage_error(&message, &next, &renderer);
            }
            session.exec(&ExecArgs {
                target,
                json,
                argv,
                interactive,
                no_interactive,
            })
        }
        Command::Env {
            component,
            reveal,
            features,
        } => session.env(&EnvArgs {
            component,
            reveal,
            json,
            features: features.features,
            no_default_features: features.no_default_features,
        }),
        Command::Features { changes, features } => session.features(&FeaturesArgs {
            changes,
            features: features.features,
            no_default_features: features.no_default_features,
            json,
        }),
        Command::Secret { command } => {
            let (verb, target) = match command {
                SecretCommand::List => (SecretVerb::List, None),
                SecretCommand::Set { target } => (SecretVerb::Set, Some(target)),
                SecretCommand::Unset { target } => (SecretVerb::Unset, Some(target)),
            };
            session.secret(&SecretArgs { verb, target, json })
        }
        Command::Docker { command } => {
            let verb = match command {
                DockerCommand::Login {
                    host,
                    username,
                    password_stdin,
                } => DockerVerb::Login {
                    host,
                    username,
                    password_stdin,
                },
                DockerCommand::Logout { host } => DockerVerb::Logout { host },
                DockerCommand::List => DockerVerb::List,
                DockerCommand::Images => DockerVerb::Images,
                DockerCommand::Pull { reference } => DockerVerb::Pull { reference },
                DockerCommand::Build {
                    component,
                    target,
                    no_cache,
                } => DockerVerb::Build {
                    component,
                    target,
                    no_cache,
                },
            };
            session.docker(&DockerArgs {
                verb,
                json,
                verbose,
            })
        }
        Command::Open { service } => session.open(&OpenArgs { service, json }),
        Command::Auth { url, ospp_endpoint } => session.auth(&AuthArgs {
            endpoint: ospp_endpoint,
            positional: url,
            json,
        }),
        Command::Fmt { path, check } => session.fmt(&FmtArgs {
            check,
            json,
            path: path.unwrap_or_else(|| PathBuf::from("Forkfile")),
        }),
        Command::Migrate { path, write, force } => session.migrate(&MigrateArgs {
            write,
            force,
            json,
            path: path.unwrap_or_else(|| PathBuf::from("snow.yml")),
        }),
        Command::Completions { shell } => {
            let mut command = completion_command();
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut command, "slipfork", &mut script);
            // `slipfork completions bash | head` closes the pipe early; that is normal shell
            // usage, not a panic (clap_complete writes straight to stdout and unwraps).
            let mut stdout = std::io::stdout().lock();
            let result = stdout.write_all(&script).and_then(|()| stdout.flush());
            match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
                Err(error) => {
                    let _ = renderer.emit(&Report::failure(Failure::new(
                        "completions",
                        format!("could not write completions: {error}"),
                        format!("re-run `slipfork completions {shell}` with stdout open"),
                    )));
                    ExitCode::from(1)
                }
            }
        }
        Command::Help { command } => print_help(command.as_deref(), &renderer),
        Command::Version => emit(&format!("slipfork {}\n", env!("CARGO_PKG_VERSION"))),
        Command::Supervise {
            project,
            world,
            heads,
            store,
            no_cache,
            locks,
        } => session.supervise(&SuperviseArgs {
            project,
            world,
            heads,
            store,
            no_cache,
            locks,
        }),
    }
}

/// Prints the overview, or one verb's long help, with the invocation's colour decision.
fn print_help(topic: Option<&str>, renderer: &ReportRenderer) -> ExitCode {
    let mut command = Cli::command().color(choice(renderer.color()));
    let Some(topic) = topic else {
        let _ = command.print_long_help();
        renderer.blank_line();
        return ExitCode::SUCCESS;
    };
    match command.find_subcommand_mut(topic) {
        Some(subcommand) => {
            let _ = subcommand.print_long_help();
            renderer.blank_line();
            ExitCode::SUCCESS
        }
        None => usage_error(&format!("unknown command `{topic}`"), USAGE_NEXT, renderer),
    }
}

/// Renders one usage failure as `error:` plus exactly one `next:` (or one JSON error object).
fn usage_error(message: &str, next: &str, renderer: &ReportRenderer) -> ExitCode {
    let _ = renderer.emit(&Report::failure(Failure::new("usage", message, next)));
    ExitCode::from(2)
}

/// The refusal for `exec` without `--`: its message and `next:` remedy. A named target points at
/// `slipfork shell <target>`, the verb that opens an interactive shell in that same service.
fn exec_needs_command(target: Option<&str>) -> (String, String) {
    let message =
        "`exec` needs `--` before the command, e.g. `slipfork exec api -- pytest -q`".to_owned();
    let next = match target {
        Some(target) => format!("run `slipfork shell {target}` for an interactive shell"),
        None => "run `slipfork exec --help` to see the shipped form".to_owned(),
    };
    (message, next)
}

/// Names the argument clap found missing, with the one remedy for the invoked verb.
///
/// The placeholders come from clap's structured [`ContextKind::InvalidArg`] context; the generic
/// renderer path prints only clap's first `error:` line, which is the empty list this fixes.
fn missing_argument(error: &clap::Error, argv: &[OsString], renderer: &ReportRenderer) -> ExitCode {
    let argument = missing_arguments(error);
    let verb = invoked_verb(argv);
    let message = match (verb.as_deref(), argument.as_deref()) {
        (Some(verb), Some(argument)) => {
            format!("`{verb}` is missing a required argument: `{argument}`")
        }
        (_, Some(argument)) => format!("the `{argument}` argument is required"),
        _ => "a required argument was not provided".to_owned(),
    };
    let next = match verb.as_deref() {
        Some(verb) => format!("run `slipfork {verb} --help` to see the required arguments"),
        None => USAGE_NEXT.to_owned(),
    };
    usage_error(&message, &next, renderer)
}

/// Every placeholder clap marked missing, lowercased for the one-line message.
fn missing_arguments(error: &clap::Error) -> Option<String> {
    let names: Vec<String> = error
        .context()
        .filter(|(kind, _)| *kind == ContextKind::InvalidArg)
        .flat_map(|(_, value)| match value {
            ContextValue::String(name) => vec![name.to_lowercase()],
            ContextValue::Strings(names) => names.iter().map(|name| name.to_lowercase()).collect(),
            _ => Vec::new(),
        })
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// The subcommand the raw argv invokes, for a usage error clap could not parse.
fn invoked_verb(argv: &[OsString]) -> Option<String> {
    let command = Cli::command();
    argv.iter()
        .skip(1)
        .filter_map(|argument| argument.to_str())
        .find(|argument| command.find_subcommand(argument).is_some())
        .map(str::to_owned)
}

/// Renders clap's help/version output as-is, and every rejection as one line plus one remedy.
fn usage_failure(error: clap::Error, argv: &[OsString], renderer: &ReportRenderer) -> ExitCode {
    match error.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
            let _ = error.print();
            ExitCode::SUCCESS
        }
        _ => {
            if argv.iter().skip(1).any(|argument| argument == "lsp") {
                return usage_error(
                    "unknown argument `lsp` (the language server is now the standalone slipfork-lsp binary)",
                    "install `slipfork-lsp` and point your editor at it",
                    renderer,
                );
            }
            let rendered = error.to_string();
            if error.kind() == ErrorKind::MissingRequiredArgument {
                return missing_argument(&error, argv, renderer);
            }
            let first = rendered
                .lines()
                .find(|line| line.starts_with("error:"))
                .unwrap_or("error: invalid command line");
            usage_error(first, USAGE_NEXT, renderer)
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::Cli;

    /// A bare `shell` parses: its target is optional, and the cwd picks the image when it is omitted.
    #[test]
    fn a_bare_shell_parses_with_no_target() {
        Cli::command()
            .try_get_matches_from(["slipfork", "shell"])
            .expect("`shell` takes an optional target");
    }
}
