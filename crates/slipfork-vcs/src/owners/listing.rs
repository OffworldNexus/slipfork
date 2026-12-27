//! The files a checkout holds for the lock plan, read from git, and which probed paths exist.
//!
//! `specs/03` §7.7 locks what git tracks or would add, so `node_modules` is never walked. A pattern
//! with no wildcard matches its path even when git ignores it, so the ignored files such a pattern
//! names are listed too. Only a checkout with its own `.git` is listed: a subfolder checkout would
//! otherwise read the files of the enclosing repository.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use super::LiteralPath;
use crate::keep;
use crate::{GitWorkspace, VcsError};

/// The files and paths the lock plan reads from one checkout.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CheckoutListing {
    /// Root-relative files that git tracks or would add, plus the ignored files each literal names.
    /// Each one is on disk, behind real folders only; a link is listed as itself.
    pub files: Vec<String>,
    /// Root-relative folders of the submodules, checked out or not. Git lists no file inside one.
    pub submodules: Vec<String>,
    /// Root-relative `.git` files of the submodules checked out here.
    pub submodule_git: Vec<String>,
    /// The probed paths that exist on disk, `.git` among them.
    pub present: BTreeSet<String>,
    /// Whether the checkout is a repository of its own. A checkout inside another repository has no
    /// `.git` to lock, and must not get an empty one reserved for it.
    pub own_git: bool,
}

impl GitWorkspace {
    /// Lists `root`'s files for a lock plan and reports which of `probes` exist on disk.
    pub(crate) fn checkout_listing(
        &self,
        root: &Path,
        literals: &[LiteralPath],
        probes: &[String],
    ) -> Result<CheckoutListing, VcsError> {
        let mut listing = CheckoutListing::default();
        for probe in probes.iter().map(String::as_str).chain([".git"]) {
            if holds_entry(&root.join(probe)) {
                listing.present.insert(probe.to_owned());
            }
        }
        listing.own_git = keep::has_own_git(root)?;
        if !listing.own_git {
            return Ok(listing);
        }
        let mut entries = Entries::new(root);
        let tracked = self.list_paths(
            root,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ],
        )?;
        for path in tracked {
            entries.admit(path);
        }
        if !literals.is_empty() {
            let specs = pathspecs(literals);
            let mut args = vec![
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--",
            ];
            args.extend(specs.iter().map(String::as_str));
            for path in self.list_paths(root, &args)? {
                entries.admit(path);
            }
        }
        listing.files = entries.files.into_iter().collect();
        listing.submodules = entries.submodules.into_iter().collect();
        listing.submodule_git = entries.submodule_git.into_iter().collect();
        Ok(listing)
    }

    /// The newest commit of `fork`'s history that `root`'s history also holds: the baseline a fork
    /// starts from. Each history is listed in its own repository, because the root may have commits
    /// the fork's object store never received. `None` when either has no commit, or the two share
    /// no history.
    pub(crate) fn merge_base(&self, fork: &Path, root: &Path) -> Result<Option<String>, VcsError> {
        let Some(root_head) = self.head_commit(root)? else {
            return Ok(None);
        };
        if self.head_commit(fork)?.is_none() {
            return Ok(None);
        }
        let root_history: BTreeSet<String> = self
            .commit_list(root, &["rev-list", root_head.as_str()])?
            .into_iter()
            .collect();
        Ok(self
            .commit_list(fork, &["rev-list", "--topo-order", "HEAD"])?
            .into_iter()
            .find(|commit| root_history.contains(commit)))
    }

    /// The commits one `rev-list` call prints, one per line, in the order git lists them.
    fn commit_list(&self, dir: &Path, args: &[&str]) -> Result<Vec<String>, VcsError> {
        let output = self.run(dir, args)?;
        if !output.status.success() {
            return Err(VcsError::Command {
                action: "rev-list",
                reason: Self::refusal(&output),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::to_owned)
            .collect())
    }

    /// The HEAD commit of the repository at `dir`, or `None` when it has none yet.
    fn head_commit(&self, dir: &Path) -> Result<Option<String>, VcsError> {
        let output = self.run(dir, &["rev-parse", "--verify", "-q", "HEAD"])?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned()))
    }

    /// The NUL-separated paths one `ls-files` call prints.
    fn list_paths(&self, root: &Path, args: &[&str]) -> Result<Vec<String>, VcsError> {
        let output = self.run(root, args)?;
        if !output.status.success() {
            return Err(VcsError::Command {
                action: "ls-files",
                reason: Self::refusal(&output),
            });
        }
        Ok(output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| String::from_utf8_lossy(entry).into_owned())
            .collect())
    }
}

/// The entries git printed, sorted by what each one is on disk.
struct Entries<'a> {
    root: &'a Path,
    /// Each folder looked at so far, and whether it and every folder above it is a real folder.
    real: BTreeMap<String, bool>,
    files: BTreeSet<String>,
    submodules: BTreeSet<String>,
    submodule_git: BTreeSet<String>,
}

impl<'a> Entries<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            real: BTreeMap::new(),
            files: BTreeSet::new(),
            submodules: BTreeSet::new(),
            submodule_git: BTreeSet::new(),
        }
    }

    /// Sorts one listed entry. A tracked path that is a folder is a submodule, an untracked nested
    /// repository is not listed, and every other path is a file. A tracked path that is gone, or that
    /// lies behind a link, is not in this checkout, so there is nothing to lock.
    fn admit(&mut self, path: String) {
        if path.ends_with('/') || !self.behind_real_folders(&path) {
            return;
        }
        let Ok(meta) = fs::symlink_metadata(self.root.join(&path)) else {
            return;
        };
        if !meta.is_dir() {
            self.files.insert(path);
            return;
        }
        let git = format!("{path}/.git");
        if fs::symlink_metadata(self.root.join(&git)).is_ok() {
            self.submodule_git.insert(git);
        }
        self.submodules.insert(path);
    }

    fn behind_real_folders(&mut self, path: &str) -> bool {
        let Some((dir, _)) = path.rsplit_once('/') else {
            return true;
        };
        if let Some(real) = self.real.get(dir) {
            return *real;
        }
        let real = self.behind_real_folders(dir)
            && fs::symlink_metadata(self.root.join(dir)).is_ok_and(|meta| meta.is_dir());
        self.real.insert(dir.to_owned(), real);
        real
    }
}

/// Whether `path` is on disk as something a checkout holds: a file or a link, or a folder with one at
/// some depth. An empty folder is a reservation, not a holding: git lists nothing in it, so it is not
/// present. Links are never followed.
fn holds_entry(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_dir() {
        return true;
    }
    fs::read_dir(path)
        .is_ok_and(|entries| entries.flatten().any(|entry| holds_entry(&entry.path())))
}

/// The git pathspecs that select each literal's ignored files: an anchored path matches itself and
/// everything under it, and an unanchored name matches at any depth.
fn pathspecs(literals: &[LiteralPath]) -> Vec<String> {
    let mut specs = Vec::new();
    for literal in literals {
        if literal.anchored {
            specs.push(format!(":(literal){}", literal.path));
        } else {
            specs.push(format!(":(glob)**/{}", literal.path));
            specs.push(format!(":(glob)**/{}/**", literal.path));
        }
    }
    specs
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::super::LiteralPath;
    use crate::GitWorkspace;

    /// One git call in `dir` with pinned identities, returning its trimmed stdout.
    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "slipfork lab")
            .env("GIT_AUTHOR_EMAIL", "lab@slipfork.invalid")
            .env("GIT_COMMITTER_NAME", "slipfork lab")
            .env("GIT_COMMITTER_EMAIL", "lab@slipfork.invalid")
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn workspace() -> GitWorkspace {
        GitWorkspace::new(Some(PathBuf::from("git")))
    }

    /// A real repository under `/var/tmp` (never RAM `/tmp`) with one commit on `main`.
    fn repository() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::Builder::new()
            .prefix("slipfork-owners-listing-")
            .tempdir_in("/var/tmp")
            .expect("a disk lab directory");
        let root = dir.path().join("repo");
        fs::create_dir_all(&root).expect("repo dir");
        git(&root, &["init", "-q", "-b", "main"]);
        (dir, root)
    }

    fn literal(path: &str, anchored: bool) -> LiteralPath {
        LiteralPath {
            path: path.to_owned(),
            anchored,
            folder: false,
        }
    }

    #[test]
    fn a_literal_pattern_lists_its_ignored_file_and_other_ignored_files_stay_unlisted() {
        let (_dir, root) = repository();
        fs::write(root.join(".gitignore"), "secret.env\nbuild/\n").expect("ignore rules");
        fs::write(root.join("tracked.txt"), "a\n").expect("tracked");
        fs::create_dir_all(root.join("build")).expect("ignored folder");
        fs::write(root.join("build/out.o"), "x\n").expect("ignored object");
        fs::write(root.join("secret.env"), "s\n").expect("ignored secret");
        fs::write(root.join("new.rs"), "n\n").expect("a new file");
        git(&root, &["add", "--", ".gitignore", "tracked.txt"]);
        git(&root, &["commit", "-q", "-m", "seed"]);

        let listing = workspace()
            .checkout_listing(
                &root,
                &[literal("secret.env", true)],
                &["secret.env".to_owned(), "absent".to_owned()],
            )
            .expect("the listing");
        assert_eq!(
            listing.files,
            vec![
                ".gitignore".to_owned(),
                "new.rs".to_owned(),
                "secret.env".to_owned(),
                "tracked.txt".to_owned(),
            ]
        );
        assert!(listing.present.contains(".git"));
        assert!(listing.present.contains("secret.env"));
        assert!(!listing.present.contains("absent"));
    }

    /// A link is listed as itself. A tracked file that is gone, or that a linked folder now hides, is
    /// not listed. A submodule is listed as a folder, and none of its files are.
    #[test]
    fn links_missing_files_and_submodules_are_listed_as_what_they_are_on_disk() {
        let (dir, root) = repository();
        fs::write(root.join("AGENTS.md"), "a\n").expect("the link's target");
        std::os::unix::fs::symlink("AGENTS.md", root.join("CLAUDE.md")).expect("a tracked link");
        fs::write(root.join("gone.txt"), "g\n").expect("a file");
        fs::create_dir_all(root.join("moved")).expect("a folder");
        fs::write(root.join("moved/in.txt"), "m\n").expect("a file in it");
        let library = dir.path().join("library");
        fs::create_dir_all(&library).expect("library dir");
        git(&library, &["init", "-q", "-b", "main"]);
        fs::write(library.join("lib.c"), "l\n").expect("a library file");
        git(&library, &["add", "--", "lib.c"]);
        git(&library, &["commit", "-q", "-m", "library"]);
        let source = library.to_str().expect("utf-8");
        git(
            &root,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "--quiet",
                "add",
                source,
                "vendor/lib",
            ],
        );
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "seed"]);
        fs::remove_file(root.join("gone.txt")).expect("delete a tracked file");
        fs::rename(root.join("moved"), dir.path().join("moved")).expect("move the folder away");
        std::os::unix::fs::symlink(dir.path().join("moved"), root.join("moved"))
            .expect("a link in its place");

        let listing = workspace()
            .checkout_listing(&root, &[], &[])
            .expect("the listing");
        assert_eq!(
            listing.files,
            [".gitmodules", "AGENTS.md", "CLAUDE.md", "moved"]
        );
        assert_eq!(listing.submodules, ["vendor/lib"]);
        assert_eq!(listing.submodule_git, ["vendor/lib/.git"]);
    }

    /// A probed folder that holds no file at any depth is a reservation, not a holding, so it is not
    /// present; a folder with a file deep inside it is, and so is a file.
    #[test]
    fn a_probed_folder_with_no_file_at_any_depth_is_not_present() {
        let (_dir, root) = repository();
        fs::write(root.join("seed.txt"), "s\n").expect("seed");
        git(&root, &["add", "--", "seed.txt"]);
        git(&root, &["commit", "-q", "-m", "seed"]);
        fs::create_dir_all(root.join(".github/CODEOWNERS/nested")).expect("an empty placeholder");
        fs::create_dir_all(root.join("docs/deep")).expect("a folder");
        fs::write(root.join("docs/deep/a.md"), "a\n").expect("a file deep inside");
        let probes = [".github/CODEOWNERS", "docs", "seed.txt"].map(str::to_owned);

        let listing = workspace()
            .checkout_listing(&root, &[], &probes)
            .expect("the listing");
        assert!(
            !listing.present.contains(".github/CODEOWNERS"),
            "{listing:?}"
        );
        assert!(listing.present.contains("docs"), "{listing:?}");
        assert!(listing.present.contains("seed.txt"), "{listing:?}");
        assert!(listing.files.contains(&"docs/deep/a.md".to_owned()));
    }

    #[test]
    fn a_subfolder_without_its_own_git_lists_no_files_of_the_enclosing_repository() {
        let (_dir, root) = repository();
        fs::write(root.join("seed.txt"), "s\n").expect("seed");
        git(&root, &["add", "--", "seed.txt"]);
        git(&root, &["commit", "-q", "-m", "seed"]);
        let sub = root.join("sub");
        fs::create_dir_all(&sub).expect("subfolder");
        fs::write(sub.join("inner.txt"), "i\n").expect("inner");

        let listing = workspace()
            .checkout_listing(&sub, &[], &["inner.txt".to_owned()])
            .expect("the listing");
        assert!(listing.files.is_empty(), "{listing:?}");
        assert!(listing.present.contains("inner.txt"));
        assert!(!listing.present.contains(".git"));
    }

    #[test]
    fn the_merge_base_of_a_clone_and_its_root_is_the_last_shared_commit() {
        let (dir, root) = repository();
        fs::write(root.join("shared.txt"), "one\n").expect("shared");
        git(&root, &["add", "--", "shared.txt"]);
        git(&root, &["commit", "-q", "-m", "shared"]);
        let shared = git(&root, &["rev-parse", "HEAD"]);
        let fork = dir.path().join("fork");
        git(
            dir.path(),
            &["clone", "-q", root.to_str().expect("utf-8"), "fork"],
        );
        fs::write(fork.join("fork.txt"), "f\n").expect("fork work");
        git(&fork, &["add", "--", "fork.txt"]);
        git(&fork, &["commit", "-q", "-m", "fork"]);
        fs::write(root.join("root.txt"), "r\n").expect("root work");
        git(&root, &["add", "--", "root.txt"]);
        git(&root, &["commit", "-q", "-m", "root"]);

        let base = workspace().merge_base(&fork, &root).expect("merge base");
        assert_eq!(base.as_deref(), Some(shared.as_str()));
    }
}
