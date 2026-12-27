//! What changed in a running service's checkout since it started, for `status --json`.
//!
//! Code files under the service's folder are measured against the pod's own launch time, so a
//! relaunch clears them. The `Forkfile` and every `Dockerfile` under the folder are measured against
//! the world's last successful `up`, so an edit that `up` has applied stops showing. A service whose
//! run command reloads on its own never reports a code change, because its server already picked the
//! edit up; its config still counts.
//!
//! A git checkout is scanned with `git ls-files --cached --others --exclude-standard`, so `.gitignore`
//! decides. Any other folder is walked. Neither reads `.git`, `.forks`, `.slipfork`, dependency
//! installs or tool caches, so a test run that writes caches never sets the field.

use std::fs;
use std::io::Read;
use std::path::{Component, Path};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use slipfork_world::PodStatus;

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

/// Folders the scan never descends into: VCS and Slipfork state, dependency installs and tool caches.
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
];

/// The `Forkfile` at the checkout root; it is config for every service.
const FORKFILE: &str = "Forkfile";
/// The Dockerfile name a build context carries; it is config for the services under its folder.
const DOCKERFILE: &str = "Dockerfile";

/// The two answers one running service reports.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Changes {
    /// The newest code file under the folder, changed since the service started.
    pub(super) code: Option<String>,
    /// The newest `Forkfile` or `Dockerfile`, changed since the last successful `up`.
    pub(super) config: Option<String>,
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

/// Whether a checkout-relative path is config (the `Forkfile`, or a `Dockerfile` under `folder`).
#[must_use]
pub(super) fn is_config(path: &str, folder: &str) -> bool {
    if path == FORKFILE {
        return true;
    }
    Path::new(path).file_name().and_then(|name| name.to_str()) == Some(DOCKERFILE)
        && under(path, folder)
}

/// Whether a checkout-relative path lies beneath `folder` (`.` is the whole checkout).
fn under(path: &str, folder: &str) -> bool {
    folder == "."
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether any component of a checkout-relative path is a skipped folder.
#[must_use]
pub(super) fn is_skipped(path: &str) -> bool {
    path.split('/').any(|part| SKIPPED_DIRS.contains(&part))
}

/// The file with the newest modification time strictly after `since_ms`; ties go to the smaller path.
#[must_use]
pub(super) fn newest(files: &[(String, u64)], since_ms: u64) -> Option<String> {
    files
        .iter()
        .filter(|(_, mtime)| *mtime > since_ms)
        .max_by(|left, right| left.1.cmp(&right.1).then_with(|| right.0.cmp(&left.0)))
        .map(|(path, _)| path.clone())
}

/// Measures one running service's checkout. `started_ms` is the pod's launch time and `up_ms` the
/// world's last successful `up`; a `None` on either leaves that answer null.
#[must_use]
pub(super) fn measure(
    project: &Path,
    folder: &str,
    command: Option<&str>,
    started_ms: Option<u64>,
    up_ms: Option<u64>,
) -> Changes {
    let (config, code): (Vec<_>, Vec<_>) = candidates(project, folder)
        .into_iter()
        .partition(|(path, _)| is_config(path, folder));
    let mut changes = Changes::default();
    if let Some(since) = started_ms
        && !reloads_by_itself(command)
    {
        changes.code = newest(&code, since);
    }
    if let Some(since) = up_ms {
        changes.config = newest(&config, since);
    }
    changes
}

/// Fills the per-service `ps` fields that only the live pods and the `Forkfile` know: the pod's
/// launch time, its folder and WORKDIR, the route URL, and the two change answers.
pub(super) fn annotate(
    services: &mut [PsService],
    pods: &[PodStatus],
    project: &Path,
    world: &str,
    world_started_ms: u64,
    last_up_ms: Option<u64>,
) {
    for service in services.iter_mut() {
        service.url = service
            .routes
            .first()
            .map(|route| route_url(world, &route.prefix));
        let Some(pod) = pods.iter().find(|pod| pod.id == service.id) else {
            continue;
        };
        service.folder = pod.folder.clone();
        service.workdir = pod.folder.as_ref().and(pod.workdir.clone());
        if !service.running {
            continue;
        }
        service.started_at_ms = pod.started_at_ms;
        let up_ms = last_up_ms.or((world_started_ms > 0).then_some(world_started_ms));
        if let Some(folder) = service.folder.clone() {
            let changes = measure(
                project,
                &folder,
                service.command.as_deref(),
                service.started_at_ms,
                up_ms,
            );
            service.changed_since_start = changes.code;
            service.config_changed_since_up = changes.config;
        }
    }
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

/// Every candidate file as (checkout-relative path, mtime ms): the files under `folder` plus the
/// `Forkfile`, minus skipped folders. A path that no longer exists is not a candidate.
fn candidates(project: &Path, folder: &str) -> Vec<(String, u64)> {
    let listed = if project.join(".git").exists() {
        git_paths(project, folder)
    } else {
        None
    };
    let mut paths = listed.unwrap_or_else(|| walk(project, folder));
    paths.push(FORKFILE.to_owned());
    paths.retain(|path| !is_skipped(path) && (under(path, folder) || path == FORKFILE));
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .filter_map(|path| mtime_ms(&project.join(&path)).map(|ms| (path, ms)))
        .collect()
}

/// The longest a `git ls-files` may run inside `ps`, which holds the daemon's lock while it scans.
/// Past it the git child is killed and the folder is walked instead, so one stuck git never stalls
/// every `status`, `up` and readiness poll behind it.
const GIT_BUDGET: Duration = Duration::from_secs(2);

/// Tracked and untracked-but-not-ignored paths under `folder`, from git itself. `None` when git
/// fails or runs past [`GIT_BUDGET`]; the caller then walks the folder.
fn git_paths(project: &Path, folder: &str) -> Option<Vec<String>> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(project)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            folder,
        ])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // The reader drains the pipe while git runs, so a long listing never blocks git on a full pipe.
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let deadline = Instant::now() + GIT_BUDGET;
    let status = loop {
        if let Some(status) = child.try_wait().ok()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return None;
        }
        thread::sleep(Duration::from_millis(5));
    };
    let bytes = reader.join().ok()?;
    if !status.success() {
        return None;
    }
    Some(
        bytes
            .split(|byte| *byte == 0)
            .filter(|raw| !raw.is_empty())
            .map(|raw| String::from_utf8_lossy(raw).into_owned())
            .collect(),
    )
}

/// Every regular file and symlink beneath `folder` when the checkout is not a git repository.
fn walk(project: &Path, folder: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![if folder == "." {
        project.to_path_buf()
    } else {
        project.join(folder)
    }];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                let name = entry.file_name();
                if !SKIPPED_DIRS.contains(&name.to_string_lossy().as_ref()) {
                    pending.push(path);
                }
            } else if (kind.is_file() || kind.is_symlink())
                && let Ok(rel) = path.strip_prefix(project)
            {
                found.push(rel_string(rel));
            }
        }
    }
    found
}

/// A relative path with `/` separators.
fn rel_string(rel: &Path) -> String {
    rel.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// The modification time in epoch milliseconds of an existing regular file.
fn mtime_ms(path: &Path) -> Option<u64> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let since = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(since.as_millis()).ok()
}

#[cfg(test)]
mod tests {
    use super::{is_config, is_skipped, measure, newest, reloads_by_itself};
    use std::fs;
    use std::path::Path;

    /// Only a server that reloads on its own is exempt from the code answer; the words may sit
    /// anywhere in the command, a path prefix does not hide them, and a longer word is not a flag.
    #[test]
    fn reloading_runs_are_recognised_by_their_words() {
        for command in [
            "uvicorn app:app --host 127.0.0.1 --reload",
            "uv run uvicorn app:app --reload=true",
            "npx vite dev --host 0.0.0.0",
            "node_modules/.bin/vite --port 5173",
            "next dev -p 3000",
            "nodemon server.js",
            "cargo watch -x run",
            "sh -c 'sleep 3600' --reload",
            "bun --watch index.ts",
        ] {
            assert!(reloads_by_itself(Some(command)), "{command}");
        }
        for command in [
            "python3 -m http.server 8101",
            "next build",
            "reloader --port 9",
            "sleep 3600",
        ] {
            assert!(!reloads_by_itself(Some(command)), "{command}");
        }
        assert!(!reloads_by_itself(None));
    }

    /// The `Forkfile` is config for every service; a `Dockerfile` is config only beneath its folder.
    #[test]
    fn config_is_the_forkfile_and_dockerfiles_under_the_folder() {
        assert!(is_config("Forkfile", "api"));
        assert!(is_config("api/Dockerfile", "api"));
        assert!(!is_config("Dockerfile", "api"));
        assert!(is_config("web/Dockerfile", "."));
        assert!(!is_config("apiX/Dockerfile", "api"));
        assert!(!is_config("api/app.py", "api"));
    }

    /// Caches, dependency installs and Slipfork state never count as a change.
    #[test]
    fn skipped_folders_never_count() {
        assert!(is_skipped("api/.venv/lib/site.py"));
        assert!(is_skipped("front/node_modules/vite/index.js"));
        assert!(is_skipped("api/.pytest_cache/v/cache"));
        assert!(is_skipped(".forks/feat/app.py"));
        assert!(!is_skipped("api/app.py"));
    }

    /// The newest file strictly after the start wins; equal times go to the smaller path.
    #[test]
    fn the_newest_file_after_the_start_wins() {
        let files = [
            ("a.py".to_owned(), 5),
            ("b.py".to_owned(), 9),
            ("c.py".to_owned(), 9),
        ];
        assert_eq!(newest(&files, 4).as_deref(), Some("b.py"));
        assert_eq!(newest(&files, 5).as_deref(), Some("b.py"));
        assert_eq!(newest(&files, 9), None);
        assert_eq!(newest(&[], 0), None);
    }

    /// Real disk: a plain (non-git) folder reports its code edit, a skipped cache write does not,
    /// and a reloading command clears the code answer while its `Forkfile` still counts.
    #[test]
    fn a_plain_checkout_measures_code_and_config_separately() {
        let dir = tempfile::Builder::new()
            .prefix("ps-changed")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        let project = dir.path();
        fs::create_dir_all(project.join("api/.pytest_cache")).expect("create the api folder");
        fs::write(project.join("Forkfile"), "# forkfile: 0.1\n").expect("write the Forkfile");
        fs::write(project.join("api/app.py"), "print(1)\n").expect("write app.py");
        fs::write(project.join("api/.pytest_cache/cache"), "x").expect("write a cache");
        assert_changes(project, Some("python3 -m http.server"), None, None);
        assert_eq!(
            measure(project, "api", None, Some(0), None).code.as_deref(),
            Some("api/app.py"),
            "a code file newer than the start is reported"
        );
        assert_eq!(
            measure(project, "api", None, Some(0), Some(0))
                .config
                .as_deref(),
            Some("Forkfile"),
            "the Forkfile is newer than the last up"
        );
        assert_eq!(
            measure(
                project,
                "api",
                Some("uvicorn app --reload"),
                Some(0),
                Some(0)
            ),
            super::Changes {
                code: None,
                config: Some("Forkfile".to_owned()),
            },
            "a reloading server never reports its code"
        );
        let future = u64::MAX / 2;
        assert_eq!(
            measure(project, "api", None, Some(future), Some(future)),
            super::Changes::default(),
            "nothing is newer than a start in the future"
        );
    }

    /// A real git checkout lists its untracked files and drops what `.gitignore` hides, within the
    /// bounded git call; the ignored log never counts.
    #[test]
    fn a_git_checkout_lists_untracked_files_and_honours_gitignore() {
        let dir = tempfile::Builder::new()
            .prefix("ps-changed-git")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        let project = dir.path();
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(project)
            .args(["init", "-q"])
            .status()
            .expect("run git init");
        assert!(status.success(), "git init must succeed");
        fs::create_dir_all(project.join("api")).expect("create the api folder");
        fs::write(project.join(".gitignore"), "*.log\n").expect("write .gitignore");
        fs::write(project.join("api/app.py"), "print(1)\n").expect("write app.py");
        fs::write(project.join("api/run.log"), "noise\n").expect("write the ignored log");
        let listed = super::git_paths(project, "api").expect("git lists the checkout");
        assert!(listed.contains(&"api/app.py".to_owned()), "{listed:?}");
        assert!(!listed.contains(&"api/run.log".to_owned()), "{listed:?}");
    }

    fn assert_changes(
        project: &Path,
        command: Option<&str>,
        started: Option<u64>,
        up: Option<u64>,
    ) {
        let changes = measure(project, "api", command, started, up);
        assert_eq!(changes.code, None);
        assert_eq!(changes.config, None);
    }
}
