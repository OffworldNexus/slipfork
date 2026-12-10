//! The JS workspace resolver's refusals over real disk layouts, with no daemon, Btrfs or VM. Each
//! refused layout names its offending file or pattern in one cause line, followed by a `next:` remedy.
//!
//! `NodeWorkspace::resolve` is the one owner of these rules. The `slipfork up` binary reaches it only
//! inside the daemon's boot, so the binary-level refusals live in the live suite
//! (`node_modules_live/refusals.rs`), which runs the same layouts through `slipfork up`.

#[path = "support/workspace_layouts.rs"]
mod workspace_layouts;

use slipfork_forkfile::NodeWorkspace;
use workspace_layouts::{LAYOUTS, LOCKDIR, two_packages};

/// A fresh scratch project on disk, removed when the test ends.
fn scratch() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("node-workspace-")
        .tempdir_in("/var/tmp")
        .expect("create a scratch project under /var/tmp")
}

#[test]
fn each_refused_workspace_layout_names_its_cause_and_a_remedy() {
    for layout in LAYOUTS {
        let project = scratch();
        (layout.write)(project.path());

        let error = NodeWorkspace::resolve(project.path(), LOCKDIR).expect_err(layout.name);
        let cause = error.lines().next().unwrap_or_default();
        assert!(
            cause.starts_with(layout.cause),
            "{}: the cause must name the offending file or pattern.\nexpected: {}\ngot: {error}",
            layout.name,
            layout.cause
        );
        assert!(
            error
                .lines()
                .filter(|line| line.starts_with("next: "))
                .count()
                == 1,
            "{}: the refusal must end in exactly one `next:` remedy: {error}",
            layout.name
        );
        assert_eq!(
            error.lines().count(),
            2,
            "{}: one cause line, then one `next:` line: {error}",
            layout.name
        );
    }
}

#[test]
fn a_two_package_workspace_resolves_to_its_packages() {
    let project = scratch();
    two_packages(project.path());

    let workspace =
        NodeWorkspace::resolve(project.path(), LOCKDIR).expect("two real packages resolve");
    assert_eq!(
        workspace.packages(),
        ["front/packages/a".to_owned(), "front/packages/b".to_owned()]
    );
}
