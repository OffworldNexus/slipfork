use clap::Parser;

use super::{Cli, Command};

fn fork_identities(argv: &[&str]) -> Vec<String> {
    let cli = Cli::try_parse_from(argv).expect("the fork argv parses");
    match cli.command.expect("fork is a command") {
        Command::Fork { identities, .. } => identities,
        other => panic!("expected fork, parsed {other:?}"),
    }
}

/// `--as` takes a comma list or repeats, and both forms store the same list.
#[test]
fn fork_as_takes_a_comma_list_or_repeats_to_the_same_list() {
    let comma = fork_identities(&[
        "slipfork",
        "fork",
        "add-search",
        "--as",
        "@xowap,@acme/platform",
    ]);
    let repeated = fork_identities(&[
        "slipfork",
        "fork",
        "add-search",
        "--as",
        "@xowap",
        "--as",
        "@acme/platform",
    ]);
    assert_eq!(
        comma,
        vec!["@xowap".to_owned(), "@acme/platform".to_owned()]
    );
    assert_eq!(comma, repeated);
    assert!(fork_identities(&["slipfork", "fork", "add-search"]).is_empty());
}

fn logs(argv: &[&str]) -> (Option<String>, Vec<String>) {
    let cli = Cli::try_parse_from(argv).expect("the logs argv parses");
    match cli.command.expect("logs is a command") {
        Command::Logs { run, targets, .. } => (run, targets),
        other => panic!("expected logs, parsed {other:?}"),
    }
}

/// Bare `-r` defaults to `failed`; explicit values and `-r=<id> <target>` stay unambiguous.
#[test]
fn bare_run_defaults_to_failed_and_explicit_forms_parse_cleanly() {
    assert_eq!(
        logs(&["slipfork", "logs", "-r"]),
        (Some("failed".to_owned()), Vec::new())
    );
    assert_eq!(
        logs(&["slipfork", "logs", "-r", "last"]),
        (Some("last".to_owned()), Vec::new())
    );
    assert_eq!(
        logs(&["slipfork", "logs", "-r", "5be421"]),
        (Some("5be421".to_owned()), Vec::new())
    );
    assert_eq!(
        logs(&["slipfork", "logs", "-r=5be421", "api"]),
        (Some("5be421".to_owned()), vec!["api".to_owned()])
    );
    assert_eq!(
        logs(&["slipfork", "logs", "api", "-r"]),
        (Some("failed".to_owned()), vec!["api".to_owned()])
    );
}
