//! `up` keeps `.slipfork/` and `.forks/` out of `git status` through the repository's exclude file.
//!
//! The write goes through the injected git adapter, and the entries are the layout owner's data.
//! A checkout outside git is untouched, and so is a host without `git`: there is no `git status`
//! to pollute. An exclude file that cannot be written never fails the boot: its refusal becomes
//! one line on the boot's narration, with the remedy.

use std::path::Path;

use slipfork_vcs::{VcsError, VcsWorkspace};
use slipfork_world::PROJECT_EXCLUDES;

/// The boot's one narration note: the log rotation note, the exclude refusal, or both joined.
pub(super) fn note(
    vcs: &dyn VcsWorkspace,
    project: &Path,
    log_note: Option<String>,
) -> Option<String> {
    let refusal = match vcs.ensure_excludes(project, &PROJECT_EXCLUDES) {
        Ok(_) | Err(VcsError::Unavailable { .. }) => None,
        Err(error) => Some(refusal_line(&error, project)),
    };
    let notes: Vec<String> = [log_note, refusal].into_iter().flatten().collect();
    (!notes.is_empty()).then(|| notes.join("; "))
}

/// One line: what failed and names the file, what stays visible, and a remedy that stands alone.
fn refusal_line(error: &VcsError, project: &Path) -> String {
    let next = match error {
        VcsError::ExcludeFile { path, .. } => format!("make `{}` writable", path.display()),
        _ => format!(
            "run `git -C {} status` to see the git error",
            project.display()
        ),
    };
    format!(
        "{error}; git status will list {}; next: {next}, then run `slipfork down && slipfork up`",
        listed_dirs()
    )
}

/// The layout owner's project directories as `git status` spells them: `.slipfork/ and .forks/`.
fn listed_dirs() -> String {
    PROJECT_EXCLUDES
        .iter()
        .map(|name| format!("{name}/"))
        .collect::<Vec<_>>()
        .join(" and ")
}
