//! The files a checkout's folders hold, as git lists them for `status --json`.
//!
//! `git ls-files --cached --others --exclude-standard` lists what git tracks or would add, so
//! `.gitignore` decides what counts. Every scope is a literal pathspec, so a folder whose name holds a
//! glob character matches only itself. The call is bounded: git that fails, is missing, or runs past
//! [`LISTING_BUDGET`] is `Unknown`, and the caller never walks the disk in its place.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::GitWorkspace;
use crate::keep;

/// The longest one listing may run. Past it the git child is killed and the answer is unknown.
const LISTING_BUDGET: Duration = Duration::from_secs(2);

/// What git says about one checkout's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileListing {
    /// The checkout has no `.git` of its own, so git has nothing to list: the caller reads the disk.
    Plain,
    /// The checkout's files under the scopes, root-relative with `/` separators.
    Listed(Vec<String>),
    /// Git failed, is missing, or ran past its budget: the files are unknown.
    Unknown,
}

impl GitWorkspace {
    /// Lists the tracked and untracked-but-not-ignored files under `scopes` in `project`.
    pub(crate) fn listed_files(&self, project: &Path, scopes: &[String]) -> FileListing {
        match keep::has_own_git(project) {
            Ok(true) => {}
            Ok(false) => return FileListing::Plain,
            Err(_) => return FileListing::Unknown,
        }
        let mut args = vec![
            "--literal-pathspecs",
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
        ];
        args.extend(scopes.iter().map(String::as_str));
        match self.run_bounded(project, &args, LISTING_BUDGET) {
            Some(bytes) => FileListing::Listed(
                bytes
                    .split(|byte| *byte == 0)
                    .filter(|raw| !raw.is_empty())
                    .map(|raw| String::from_utf8_lossy(raw).into_owned())
                    .collect(),
            ),
            None => FileListing::Unknown,
        }
    }

    /// Runs one git call with the same environment policy as `run`, stdin closed and a hard
    /// `budget`. `None` when git cannot start, exits non-zero, or is killed at the budget.
    fn run_bounded(&self, project: &Path, args: &[&str], budget: Duration) -> Option<Vec<u8>> {
        let git = self.git.as_ref()?;
        let mut child = Command::new(git)
            .env_clear()
            .arg("-C")
            .arg(project)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;
        // Drained while git runs, so a long listing never blocks git on a full pipe.
        let reader = thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdout.read_to_end(&mut bytes);
            bytes
        });
        let deadline = Instant::now() + budget;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(2)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return None;
                }
            }
        };
        let bytes = reader.join().ok()?;
        status.success().then_some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::{FileListing, GitWorkspace};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn git_checkout() -> tempfile::TempDir {
        let dir = tempfile::Builder::new()
            .prefix("vcs-files")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        let status = Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["init", "-q"])
            .status()
            .expect("run git init");
        assert!(status.success(), "git init must succeed");
        write(dir.path(), ".gitignore", "*.log\n");
        write(dir.path(), "api/app.py", "print(1)\n");
        write(dir.path(), "api/run.log", "noise\n");
        dir
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().expect("a file has a folder")).expect("create the folder");
        fs::write(path, text).expect("write the file");
    }

    /// Git lists the untracked file under a scope and never the one `.gitignore` hides. A scope is a
    /// literal path, so a glob matches nothing. A folder with no `.git` is `Plain`, and a checkout git
    /// cannot run for is `Unknown`, never a walk.
    #[test]
    fn git_lists_what_gitignore_keeps_and_literal_scopes_only() {
        let dir = git_checkout();
        let git = GitWorkspace::new(Some(PathBuf::from("git")));
        let scopes = ["api".to_owned(), "Forkfile".to_owned()];
        assert_eq!(
            git.listed_files(dir.path(), &scopes),
            FileListing::Listed(vec!["api/app.py".to_owned()])
        );
        assert_eq!(
            git.listed_files(dir.path(), &["a*".to_owned()]),
            FileListing::Listed(Vec::new())
        );
        let plain = tempfile::Builder::new()
            .prefix("vcs-plain")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        assert_eq!(git.listed_files(plain.path(), &scopes), FileListing::Plain);
        assert_eq!(
            GitWorkspace::new(None).listed_files(dir.path(), &scopes),
            FileListing::Unknown
        );
    }
}
