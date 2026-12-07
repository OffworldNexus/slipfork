//! Git's exclude file for a project's own directories: the one place Slipfork writes outside a
//! checkout. The entries arrive as data from the layout owner, so this crate names no layout entry.
//!
//! Only the repository's exclude file is ever written. `.gitignore` belongs to the user, and an
//! entry the work tree already ignores (through any ignore file) is never duplicated.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use crate::{GitWorkspace, VcsError};

/// What [`crate::VcsWorkspace::ensure_excludes`] did to the repository's exclude file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitExclude {
    /// The project is outside any git work tree, so there is nothing to exclude.
    NotInRepo,
    /// Every entry is already excluded or ignored: the file was not touched.
    Unchanged,
    /// These exact lines were appended to the exclude file.
    Added(Vec<String>),
}

/// Where a project sits in its work tree and which exclude file git reads for it.
struct ExcludeFacts {
    /// The project's path below the repository root, with a trailing `/`, or empty at the root.
    prefix: String,
    /// The exclude file: relative to the project, or absolute for a linked worktree.
    file: PathBuf,
}

impl GitWorkspace {
    /// Reads the work-tree facts in one `rev-parse`, or `None` when `project` is not in a work tree.
    fn git_exclude_facts(&self, project: &Path) -> Result<Option<ExcludeFacts>, VcsError> {
        let output = self.run(
            project,
            &[
                "rev-parse",
                "--is-inside-work-tree",
                "--show-prefix",
                "--git-path",
                "info/exclude",
            ],
        )?;
        if !output.status.success() {
            // Only git's own "not a repository" answer means a plain checkout; any other refusal
            // (an unreadable `.git`, a project path that is not a directory) is surfaced as is.
            if String::from_utf8_lossy(&output.stderr)
                .to_ascii_lowercase()
                .contains("not a git repository")
            {
                return Ok(None);
            }
            return Err(VcsError::Command {
                action: "rev-parse",
                reason: GitWorkspace::refusal(&output),
            });
        }
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let mut lines = text.lines();
        if lines.next() != Some("true") {
            return Ok(None);
        }
        let prefix = lines.next().unwrap_or_default().to_owned();
        let file = lines.next().unwrap_or_default();
        if file.is_empty() {
            return Ok(None);
        }
        Ok(Some(ExcludeFacts {
            prefix,
            file: project.join(file),
        }))
    }

    /// Whether git ignores `name/` as a directory through any ignore file in the work tree.
    fn ignores_directory(&self, project: &Path, name: &str) -> Result<bool, VcsError> {
        let target = format!("{name}/");
        let output = self.run(
            project,
            &["check-ignore", "-q", "--no-index", "--", &target],
        )?;
        Ok(output.status.success())
    }

    /// Appends `/<name>/` for each entry the exclude file and the work tree do not already cover.
    ///
    /// Each entry is anchored to the repository root through the project's prefix, so a project
    /// below the root excludes its own `<prefix>/<name>/` and nothing above it.
    pub(crate) fn ensure_excludes(
        &self,
        project: &Path,
        entries: &[&str],
    ) -> Result<GitExclude, VcsError> {
        let Some(facts) = self.git_exclude_facts(project)? else {
            return Ok(GitExclude::NotInRepo);
        };
        let existing = match fs::read_to_string(&facts.file) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            Err(error) => return Err(refused(&facts.file, &error)),
        };
        let present: Vec<&str> = existing.lines().map(str::trim).collect();
        let mut missing = Vec::new();
        for &name in entries {
            let line = format!("/{}{name}/", facts.prefix);
            if present.contains(&line.as_str()) || self.ignores_directory(project, name)? {
                continue;
            }
            missing.push(line);
        }
        if missing.is_empty() {
            return Ok(GitExclude::Unchanged);
        }
        append_lines(&facts.file, &existing, &missing)
            .map_err(|error| refused(&facts.file, &error))?;
        Ok(GitExclude::Added(missing))
    }
}

/// The typed refusal for an exclude file that could not be read or appended to, one line long.
fn refused(path: &Path, error: &io::Error) -> VcsError {
    VcsError::ExcludeFile {
        path: path.to_path_buf(),
        reason: error
            .to_string()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned(),
    }
}

/// Appends `lines` to `path`, starting a new line first when the file does not end with one.
fn append_lines(path: &Path, existing: &str, lines: &[String]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut block = String::new();
    if !existing.is_empty() && !existing.ends_with('\n') {
        block.push('\n');
    }
    for line in lines {
        block.push_str(line);
        block.push('\n');
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(block.as_bytes())
}
