//! Project-root housekeeping beside a checkout: the `.forks/` directory `drop` leaves empty, and
//! the project entries `up` keeps out of git. The git exclude file itself is written by
//! `slipfork-vcs`, which receives [`PROJECT_EXCLUDES`] as data.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

use super::{FORKS_DIR, project_forks_dir};

/// The per-project state directory Slipfork keeps beside the checkout.
const PROJECT_STATE_DIR: &str = ".slipfork";

/// The project-root entries `up` keeps out of git: the state directory and the fork trees.
pub const PROJECT_EXCLUDES: [&str; 2] = [PROJECT_STATE_DIR, FORKS_DIR];

/// Removes `<project>/.forks/` when it holds no entry at all.
///
/// `remove_dir` only deletes an empty directory, so a directory with any fork left stays, and so
/// does any file a user put there. Returns whether the directory was removed. A refusal names the
/// directory in its error.
pub fn remove_empty_forks_dir(project: &Path) -> io::Result<bool> {
    let forks = project_forks_dir(project);
    match fs::remove_dir(&forks) {
        Ok(()) => Ok(true),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!("{}: {error}", forks.display()),
        )),
    }
}
