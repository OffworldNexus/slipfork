//! What changed in a running service's checkout since it started, for `status --json`.
//!
//! Code files under the service's folder are measured against the pod's own launch time, so a
//! relaunch clears them. The `Forkfile` and every `Dockerfile` under the folder are measured against
//! the world's last successful `up` (or a `restart` that applied a changed plan), so an edit that
//! `up` has applied stops showing. A service whose run command reloads on its own never reports a
//! code change, because its server already picked the edit up; its config still counts.
//!
//! The rules here are pure. The listing and the file stats live in `scan`, which the caller runs only
//! for a `status --json` request, after the daemon lock is released.

use std::path::Path;

use slipfork_vcs::VcsWorkspace;
use slipfork_world::PodStatus;

use super::scan;
use crate::ps::PsService;

/// Run commands whose server reloads by itself on a code edit. Each entry is a run of words; a
/// `--flag` also matches its `--flag=value` form, and a command word matches by its basename.
const RELOADING_RUNS: &[&[&str]] = &[
    &["--reload"],
    &["--watch"],
    &["vite"],
    &["next", "dev"],
    &["nodemon"],
    &["cargo", "watch"],
];

/// Folders never counted: VCS and Slipfork state, dependency installs, tool caches and build output.
const SKIPPED_DIRS: &[&str] = &[
    ".git",
    ".forks",
    ".slipfork",
    "node_modules",
    ".venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".cache",
    ".next",
    ".svelte-kit",
    ".turbo",
    "target",
    "build",
    "dist",
    "out",
];

/// The `Forkfile` at the checkout root; it is config for every service.
pub(super) const FORKFILE: &str = "Forkfile";
/// The Dockerfile name a build context carries; it is config for the services under its folder.
const DOCKERFILE: &str = "Dockerfile";

/// The two answers one running service reports. `None` is either "unchanged" or "unknown".
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Changes {
    /// The newest code file under the folder, changed since the service started.
    pub(super) code: Option<String>,
    /// The newest `Forkfile` or `Dockerfile`, changed since the last successful `up`.
    pub(super) config: Option<String>,
}

/// One service's freshness question: which folder to measure, and the two times to beat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Question {
    /// The index of the service in its world's `services`.
    pub(super) service: usize,
    /// The checkout-relative folder the service starts in.
    pub(super) folder: String,
    /// The pod's launch time, or `None` when its run command reloads by itself.
    pub(super) code_since: Option<u64>,
    /// The world's last successful `up`, or `None` when there is none to compare with.
    pub(super) config_since: Option<u64>,
}

/// The world-level facts the service rows are measured against, read under the daemon lock.
pub(super) struct Freshness<'a> {
    pub(super) world: &'a str,
    /// When the world's ledger row started, the fallback when no `up` marker exists.
    pub(super) world_started_ms: u64,
    /// The world's last successful `up`, from its marker.
    pub(super) last_up_ms: Option<u64>,
}

impl Freshness<'_> {
    /// Fills the pure per-service fields (`url`, `folder`, `workdir`, `started_at_ms`) and returns
    /// the freshness questions the running services ask of their checkout. Nothing here reads disk.
    #[must_use]
    pub(super) fn annotate(&self, services: &mut [PsService], pods: &[PodStatus]) -> Vec<Question> {
        let up_ms = self
            .last_up_ms
            .or((self.world_started_ms > 0).then_some(self.world_started_ms));
        let mut questions = Vec::new();
        for (index, service) in services.iter_mut().enumerate() {
            service.url = service
                .routes
                .first()
                .map(|route| route_url(self.world, &route.prefix));
            let Some(pod) = pods.iter().find(|pod| pod.id == service.id) else {
                continue;
            };
            service.folder = pod.folder.clone();
            service.workdir = pod.folder.as_ref().and(pod.workdir.clone());
            if !service.running {
                continue;
            }
            service.started_at_ms = pod.started_at_ms;
            let Some(folder) = service.folder.clone() else {
                continue;
            };
            let reloads = reloads_by_itself(service.command.as_deref());
            let code_since = pod.started_at_ms.filter(|_| !reloads);
            if code_since.is_none() && up_ms.is_none() {
                continue;
            }
            questions.push(Question {
                service: index,
                folder,
                code_since,
                config_since: up_ms,
            });
        }
        questions
    }
}

/// Answers every question about one checkout from a single listing of it. No question means no
/// listing at all; an unknown listing answers `null` for each question.
#[must_use]
pub(super) fn measure(
    vcs: &dyn VcsWorkspace,
    project: &Path,
    questions: &[Question],
) -> Vec<Changes> {
    if questions.is_empty() {
        return Vec::new();
    }
    let mut scopes: Vec<String> = questions
        .iter()
        .map(|question| question.folder.clone())
        .collect();
    scopes.push(FORKFILE.to_owned());
    scopes.sort();
    scopes.dedup();
    match scan::stat_scope(vcs, project, &scopes) {
        Some(files) => questions
            .iter()
            .map(|question| answer(&files, question))
            .collect(),
        None => vec![Changes::default(); questions.len()],
    }
}

/// One question's answers from the stat'd files of its checkout.
fn answer(files: &[(String, u64)], question: &Question) -> Changes {
    let folder = question.folder.as_str();
    let scoped = files
        .iter()
        .filter(|(path, _)| within(path, folder) || path == FORKFILE)
        .cloned();
    let (config, code): (Vec<_>, Vec<_>) = scoped.partition(|(path, _)| is_config(path, folder));
    Changes {
        code: question.code_since.and_then(|since| newest(&code, since)),
        config: question
            .config_since
            .and_then(|since| newest(&config, since)),
    }
}

/// Whether a run command's server reloads on its own when a code file changes.
#[must_use]
pub(super) fn reloads_by_itself(command: Option<&str>) -> bool {
    let Some(command) = command else {
        return false;
    };
    let words: Vec<&str> = command
        .split_whitespace()
        .map(|word| {
            let word = word.trim_matches(|c| c == '\'' || c == '"');
            word.rsplit('/').next().unwrap_or(word)
        })
        .collect();
    RELOADING_RUNS.iter().any(|run| {
        words.windows(run.len()).any(|window| {
            run.iter()
                .zip(window)
                .all(|(want, got)| same_word(got, want))
        })
    })
}

fn same_word(got: &str, want: &str) -> bool {
    got == want
        || got
            .strip_prefix(want)
            .is_some_and(|rest| rest.starts_with('='))
}

/// Whether a checkout-relative path is config: the `Forkfile`, or a `Dockerfile` under `folder`.
#[must_use]
pub(super) fn is_config(path: &str, folder: &str) -> bool {
    if path == FORKFILE {
        return true;
    }
    Path::new(path).file_name().and_then(|name| name.to_str()) == Some(DOCKERFILE)
        && within(path, folder)
}

/// Whether a checkout-relative path is `scope` itself or lies beneath it (`.` is the whole checkout).
#[must_use]
pub(super) fn within(path: &str, scope: &str) -> bool {
    scope == "."
        || path == scope
        || path
            .strip_prefix(scope)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether any component of a checkout-relative path is a skipped folder.
#[must_use]
pub(super) fn is_skipped(path: &str) -> bool {
    path.split('/').any(|part| SKIPPED_DIRS.contains(&part))
}

/// The file with the newest modification time strictly after `since_ms`; ties go to the smaller path.
#[must_use]
fn newest(files: &[(String, u64)], since_ms: u64) -> Option<String> {
    files
        .iter()
        .filter(|(_, mtime)| *mtime > since_ms)
        .max_by(|left, right| left.1.cmp(&right.1).then_with(|| right.0.cmp(&left.0)))
        .map(|(path, _)| path.clone())
}

/// The primary world URL, plus the route prefix unless it is the root.
fn route_url(world: &str, prefix: &str) -> String {
    let base = format!("http://{world}.localhost");
    if prefix.is_empty() || prefix == "/" {
        base
    } else {
        format!("{base}{prefix}")
    }
}

#[cfg(test)]
mod tests {
    use super::{Changes, Question, is_skipped, measure, reloads_by_itself};
    use slipfork_vcs::GitWorkspace;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, UNIX_EPOCH};

    /// A checkout with a `Forkfile`, an api folder, a log and a build output. A git checkout is
    /// `git init`ed with a `.gitignore` that hides the log; a plain folder has none, so it is walked.
    fn checkout(is_git: bool) -> tempfile::TempDir {
        let dir = tempfile::Builder::new()
            .prefix("ps-changed")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        if is_git {
            let status = Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(["init", "-q"])
                .status()
                .expect("run git init");
            assert!(status.success(), "git init must succeed");
            fs::write(dir.path().join(".gitignore"), "*.log\n").expect("write .gitignore");
        }
        file_at(dir.path(), "Forkfile", 2_000_000);
        file_at(dir.path(), "api/app.py", 1_000_000);
        file_at(dir.path(), "api/Dockerfile", 3_000_000);
        file_at(dir.path(), "api/run.log", 5_000_000);
        file_at(dir.path(), "api/target/out.bin", 6_000_000);
        dir
    }

    /// Writes a file and sets its modification time, so the newest file is never a race.
    fn file_at(root: &Path, rel: &str, mtime_ms: u64) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().expect("a file has a folder")).expect("create the folder");
        fs::write(&path, "x\n").expect("write the file");
        let when = UNIX_EPOCH + Duration::from_millis(mtime_ms);
        fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(when))
            .expect("set the mtime");
    }

    fn api(code_since: Option<u64>, config_since: Option<u64>) -> Question {
        Question {
            service: 0,
            folder: "api".to_owned(),
            code_since,
            config_since,
        }
    }

    fn changes(code: Option<&str>, config: Option<&str>) -> Changes {
        Changes {
            code: code.map(str::to_owned),
            config: config.map(str::to_owned),
        }
    }

    /// Each service's answers come from one listing of its checkout, and the freshness rules hold:
    /// a git-ignored log never counts in a git checkout, a build output never counts, a reloading
    /// server never reports code, config is the newest file since the last `up`, and a checkout
    /// git cannot list answers null. A plain folder is walked, so it counts the log it cannot hide.
    #[test]
    fn freshness_answers_come_from_the_checkout_listing() {
        let git = GitWorkspace::new(Some(PathBuf::from("git")));
        let repo = checkout(true);
        assert_eq!(
            measure(
                &git,
                repo.path(),
                &[api(Some(0), Some(0)), api(None, Some(3_500_000))]
            ),
            vec![
                changes(Some("api/app.py"), Some("api/Dockerfile")),
                changes(None, None),
            ],
            "the ignored log and the target output never count; config is newest since the up"
        );
        assert_eq!(
            measure(
                &GitWorkspace::new(None),
                repo.path(),
                &[api(Some(0), Some(0))]
            ),
            vec![Changes::default()],
            "a checkout git cannot list is unknown, never walked"
        );
        let plain = checkout(false);
        assert_eq!(
            measure(&git, plain.path(), &[api(Some(0), Some(0))]),
            vec![changes(Some("api/run.log"), Some("api/Dockerfile"))],
            "a folder with no `.git` is walked: the build output is skipped, the log is not"
        );
        assert!(
            measure(&git, plain.path(), &[]).is_empty(),
            "no question means no listing"
        );
        assert!(reloads_by_itself(Some("uvicorn app --reload")));
        assert!(!reloads_by_itself(Some("python3 -m http.server 8101")));
        assert!(is_skipped("api/target/out.bin"));
        assert!(is_skipped("front/node_modules/vite/index.js"));
        assert!(!is_skipped("api/app.py"));
    }
}
