//! The containment rule of a build context, and the one refusal every caller shows (specs/03 §7.7).

use std::fmt;
use std::io;
use std::path::Path;

use super::held::{HeldFolder, leaves_folder};

/// The remedy every containment refusal names.
pub const CONTEXT_REMEDY: &str =
    "keep it a real folder or file inside the project, then run `slipfork up`";

/// A build context, build file or folder that does not resolve inside the project. Its `Display` is
/// the one-line refusal followed by a `next:` line, the shape every boot refusal uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextRefusal {
    /// What was refused, named by its project-relative path.
    pub message: String,
    /// The remedy the user can run.
    pub next: String,
}

impl fmt::Display for ContextRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\nnext: {}", self.message, self.next)
    }
}

impl ContextRefusal {
    /// The refusal for `what` at the project-relative `path`, from the error its open raised.
    #[must_use]
    pub fn of(what: &str, path: &Path, error: &io::Error) -> Self {
        let path = if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        };
        let why = if leaves_folder(error) {
            "is a symlink or resolves outside the project".to_owned()
        } else if error.raw_os_error() == Some(libc::ENOTDIR) {
            "is not a directory".to_owned()
        } else {
            format!("cannot be opened inside the project: {error}")
        };
        Self {
            message: format!("{what} `{}` {why}", path.display()),
            next: CONTEXT_REMEDY.to_owned(),
        }
    }
}

impl HeldFolder {
    /// Holds the project root `path`, resolved with an ordinary open.
    pub fn project(path: &Path) -> Result<Self, ContextRefusal> {
        Self::open(path).map_err(|error| ContextRefusal {
            message: format!("cannot open the project `{}`: {error}", path.display()),
            next: "run the command from inside the project folder".to_owned(),
        })
    }

    /// Holds the build context `directory` of this project, once it is proved to be a real folder
    /// inside it and `dockerfile` and the context's `.dockerignore`, when they exist, are reached
    /// through no link. `None` when the folder does not exist yet (the builder reports that).
    pub fn build_context(
        &self,
        directory: &Path,
        dockerfile: &Path,
    ) -> Result<Option<Self>, ContextRefusal> {
        let context = match self.folder(directory) {
            Ok(context) => context,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(ContextRefusal::of("build context", directory, &error)),
        };
        for file in [dockerfile, Path::new(".dockerignore")] {
            let path = directory.join(file);
            match self.probe(&path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(ContextRefusal::of("build file", &path, &error));
                }
                _ => {}
            }
        }
        Ok(Some(context))
    }
}
