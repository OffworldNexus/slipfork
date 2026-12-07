//! The one refusal for a project verb run outside every project.
//!
//! The composition root never resolves a project: [`crate::commands::Session`] resolves it once
//! through `slipfork_world::project_dir`, and every verb asks that session for it.

use std::path::Path;

/// The one remedy when no `Forkfile` or `.slipfork` record encloses the working directory.
pub(crate) const NO_PROJECT_NEXT: &str =
    "create a `Forkfile` in your project folder, then run `slipfork up`";

/// Names the folder a verb started in and every ancestor searched for a `Forkfile`, nearest first.
#[must_use]
pub(crate) fn no_project_message(cwd: &Path) -> String {
    let searched: Vec<String> = cwd
        .ancestors()
        .map(|dir| dir.display().to_string())
        .collect();
    format!(
        "no Forkfile in {} or any parent folder (searched: {})",
        cwd.display(),
        searched.join(", ")
    )
}
