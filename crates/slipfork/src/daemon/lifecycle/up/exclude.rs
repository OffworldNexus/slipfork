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
        Err(error) => Some(refusal_line(&error)),
    };
    let notes: Vec<String> = [log_note, refusal].into_iter().flatten().collect();
    (!notes.is_empty()).then(|| notes.join("; "))
}

/// One line: what failed and names the file, what stays visible, and the remedy.
fn refusal_line(error: &VcsError) -> String {
    let next = match error {
        VcsError::ExcludeFile { path, .. } => format!("make `{}` writable", path.display()),
        _ => "fix the git error above".to_owned(),
    };
    format!(
        "{error}; git status will list .slipfork/ and .forks/; next: {next}, then run `slipfork down && slipfork up`"
    )
}
