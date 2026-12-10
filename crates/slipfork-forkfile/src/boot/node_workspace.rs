//! The JS workspace packages a node install's lockfile directory declares. A `pnpm-workspace.yaml`
//! lists them under `packages:`; npm, yarn and bun list them under `package.json` `workspaces`, as an
//! array or as an object with a `packages` array. Each pattern is expanded over the real tree, never
//! by a guess: a pattern this owner cannot expand exactly fails closed with a one-line cause and a
//! `next:` remedy. A file that does not parse keeps its directory a plain project, as before.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

#[cfg(test)]
mod tests;

const PNPM_FILE: &str = "pnpm-workspace.yaml";
const PACKAGE_FILE: &str = "package.json";

/// The package directories one lockfile directory's workspace declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeWorkspace {
    /// The checkout-relative package directories, sorted and unique. Never the lockfile directory.
    packages: Vec<String>,
}

impl NodeWorkspace {
    /// Resolves the workspace `lockdir` (checkout-relative) declares under `project`. A lockfile
    /// directory that declares no workspace resolves to no packages: a plain project.
    ///
    /// `pnpm-workspace.yaml` is read first, then `package.json`. Patterns expand over the directory
    /// tree: symlinks are never followed, and `node_modules` and dot-directories are never descended
    /// into. A matched directory is a package only when it holds a `package.json`.
    ///
    /// # Errors
    ///
    /// A pattern that matches no package, a workspace whose packages are all excluded, a pattern that
    /// leaves `lockdir`, a symlinked package, a nested workspace, glob syntax this owner does not
    /// expand, a non-string entry, or a manifest that cannot be read. Each names its file and entry.
    pub fn resolve(project: &Path, lockdir: &str) -> Result<Self, String> {
        let lockdir = match lockdir.trim_matches('/') {
            "" => ".",
            dir => dir,
        };
        let root = project.join(lockdir);
        let (label, patterns) = declared(root.as_path(), lockdir)?;
        if patterns.is_empty() {
            return Ok(Self {
                packages: Vec::new(),
            });
        }
        let mut positives = Vec::new();
        let mut excludes = Vec::new();
        for raw in &patterns {
            let entry = Entry::parse(&label, lockdir, raw)?;
            if entry.exclude {
                excludes.push(entry);
            } else {
                positives.push(entry);
            }
        }
        let mut matched = BTreeSet::new();
        for entry in &positives {
            let walk = Walk {
                root: root.as_path(),
                lockdir,
                label: &label,
                entry: &entry.text,
            };
            let mut found = Vec::new();
            walk.expand("", &entry.segments, &mut found)?;
            if found.is_empty() {
                return Err(refusal(
                    format!(
                        "`{}` in `{label}` matches no package directory with a package.json",
                        entry.text
                    ),
                    &format!(
                        "create the package directory, or remove `{}` from `{label}`",
                        entry.text
                    ),
                ));
            }
            matched.extend(found);
        }
        let packages: BTreeSet<String> = matched
            .into_iter()
            .filter(|rel| !is_excluded(&excludes, rel))
            .collect();
        if packages.is_empty() {
            let (cause, next) = if positives.is_empty() {
                (
                    format!(
                        "`{label}` lists only exclusions, so `{lockdir}` has no workspace package"
                    ),
                    format!("list at least one package in `{label}`, or remove its workspace list"),
                )
            } else {
                (
                    format!(
                        "every package in `{label}` is excluded, so `{lockdir}` has no workspace package"
                    ),
                    format!("keep at least one package in `{label}`, or remove its workspace list"),
                )
            };
            return Err(refusal(cause, &next));
        }
        for rel in &packages {
            refuse_nested(root.as_path(), lockdir, rel)?;
        }
        Ok(Self {
            packages: packages
                .iter()
                .map(|rel| checkout_path(lockdir, rel))
                .collect(),
        })
    }

    /// The checkout-relative package directories, sorted and unique.
    #[must_use]
    pub fn packages(&self) -> &[String] {
        &self.packages
    }
}

/// Parses a manifest's workspace patterns from its text; `label` names the file in every error.
type Parse = fn(&str, &str) -> Result<Vec<String>, String>;

/// The label and the patterns of the lockfile directory's workspace: `pnpm-workspace.yaml` when it
/// lists packages, else `package.json` `workspaces`. No patterns at all means a plain project.
fn declared(root: &Path, lockdir: &str) -> Result<(String, Vec<String>), String> {
    let pnpm = checkout_path(lockdir, PNPM_FILE);
    let patterns = read_patterns(&root.join(PNPM_FILE), &pnpm, pnpm_patterns)?;
    if !patterns.is_empty() {
        return Ok((pnpm, patterns));
    }
    let package = checkout_path(lockdir, PACKAGE_FILE);
    let patterns = read_patterns(&root.join(PACKAGE_FILE), &package, package_patterns)?;
    Ok((package, patterns))
}

fn read_patterns(path: &Path, label: &str, parse: Parse) -> Result<Vec<String>, String> {
    match read_manifest(path, label, "")? {
        Some(text) => parse(&text, label),
        None => Ok(Vec::new()),
    }
}

/// The text of a manifest, `None` when the file is absent. A symlink is refused, never followed, and
/// so is a file that cannot be read. `reached_by` names the pattern that led here, or is empty.
fn read_manifest(path: &Path, shown: &str, reached_by: &str) -> Result<Option<String>, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(shown, reached_by, &error)),
    };
    if meta.file_type().is_symlink() {
        return Err(refusal(
            format!(
                "`{shown}` is a symlink{reached_by}, and slipfork never reads a manifest through one"
            ),
            &format!("replace `{shown}` with a real file"),
        ));
    }
    fs::read_to_string(path)
        .map(Some)
        .map_err(|error| unreadable(shown, reached_by, &error))
}

/// The `packages` patterns of a `pnpm-workspace.yaml`. Settings alone, or a file that does not
/// parse, list none: the pod's own install reports a broken file.
fn pnpm_patterns(text: &str, label: &str) -> Result<Vec<String>, String> {
    let Ok(value) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(text) else {
        return Ok(Vec::new());
    };
    let Some(entries) = value
        .get("packages")
        .and_then(serde_yaml_ng::Value::as_sequence)
    else {
        return Ok(Vec::new());
    };
    strings(
        entries.iter().map(serde_yaml_ng::Value::as_str).collect(),
        label,
    )
}

/// The `workspaces` patterns of a `package.json`: an array, or an object's `packages` array.
fn package_patterns(text: &str, label: &str) -> Result<Vec<String>, String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return Ok(Vec::new());
    };
    let entries = match value.get("workspaces") {
        Some(serde_json::Value::Array(entries)) => entries,
        Some(serde_json::Value::Object(map)) => match map.get("packages") {
            Some(serde_json::Value::Array(entries)) => entries,
            _ => return Ok(Vec::new()),
        },
        _ => return Ok(Vec::new()),
    };
    strings(
        entries.iter().map(serde_json::Value::as_str).collect(),
        label,
    )
}

/// Every workspace entry as a pattern; one entry that is not a string fails the whole file.
fn strings(entries: Vec<Option<&str>>, label: &str) -> Result<Vec<String>, String> {
    entries
        .into_iter()
        .map(|entry| {
            entry.map(str::to_owned).ok_or_else(|| {
                refusal(
                    format!("`{label}` lists a workspace entry that is not a string"),
                    &format!("write every workspace entry in `{label}` as a quoted pattern"),
                )
            })
        })
        .collect()
}

/// One pattern of a workspace list, split into its exclusion flag and its path segments.
struct Entry {
    /// Whether the entry excludes (`!…`) instead of adding packages.
    exclude: bool,
    /// The entry as written, named by every error it raises.
    text: String,
    /// The `/`-separated segments relative to the lockfile directory, `.` and empty ones dropped.
    segments: Vec<String>,
}

impl Entry {
    fn parse(label: &str, lockdir: &str, raw: &str) -> Result<Self, String> {
        let (exclude, body) = match raw.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, raw),
        };
        let syntax = refusal(
            format!("`{raw}` in `{label}` uses glob syntax this workspace does not expand"),
            &format!(
                "list packages with plain paths, `*`, `?` or whole `**` segments in `{label}`"
            ),
        );
        if body.contains(['{', '}', '[', ']', '(', ')', '\\', '!']) {
            return Err(syntax);
        }
        if body.starts_with('/') {
            return Err(refusal(
                format!("`{raw}` in `{label}` is an absolute path, so it leaves `{lockdir}`"),
                &format!("list only packages relative to `{lockdir}` in `{label}`"),
            ));
        }
        let segments: Vec<String> = body
            .split('/')
            .filter(|segment| !segment.is_empty() && *segment != ".")
            .map(str::to_owned)
            .collect();
        if segments.iter().any(|segment| segment == "..") {
            return Err(refusal(
                format!("`{raw}` in `{label}` climbs out of `{lockdir}` with `..`"),
                &format!("list only packages inside `{lockdir}` in `{label}`"),
            ));
        }
        if segments
            .iter()
            .any(|segment| segment != "**" && segment.contains("**"))
        {
            return Err(syntax);
        }
        Ok(Self {
            exclude,
            text: raw.to_owned(),
            segments,
        })
    }
}

/// Whether any exclusion matches the checkout-relative-to-lockdir package path `rel`.
fn is_excluded(excludes: &[Entry], rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    excludes
        .iter()
        .any(|entry| path_matches(&entry.segments, &parts))
}

/// Refuses a matched package that declares a workspace of its own: a workspace cannot nest.
fn refuse_nested(root: &Path, lockdir: &str, rel: &str) -> Result<(), String> {
    let package = checkout_path(lockdir, rel);
    let files: [(&str, Parse); 2] = [(PNPM_FILE, pnpm_patterns), (PACKAGE_FILE, package_patterns)];
    for (file, parse) in files {
        let manifest = format!("{package}/{file}");
        if !read_patterns(&root.join(rel).join(file), &manifest, parse)?.is_empty() {
            return Err(refusal(
                format!(
                    "`{package}` declares its own workspace in `{manifest}`, and a workspace cannot nest"
                ),
                &format!(
                    "remove the workspace list from `{manifest}`, so `{package}` is a plain package"
                ),
            ));
        }
    }
    Ok(())
}

/// One positive entry expanded over its lockfile directory. A literal segment is one
/// `symlink_metadata` lookup, a wildcard filters one `read_dir`, and `**` descends real directories.
struct Walk<'a> {
    /// The lockfile directory on disk.
    root: &'a Path,
    /// The lockfile directory, checkout-relative, that package paths are shown under.
    lockdir: &'a str,
    /// The manifest label, named by every error.
    label: &'a str,
    /// The entry text, named by every error.
    entry: &'a str,
}

impl Walk<'_> {
    /// Appends every package directory under `rel` (lockfile-relative, empty for the lockfile
    /// directory itself) that `segments` reaches. The lockfile directory is never a package.
    fn expand(
        &self,
        rel: &str,
        segments: &[String],
        found: &mut Vec<String>,
    ) -> Result<(), String> {
        let Some((head, rest)) = segments.split_first() else {
            if !rel.is_empty() {
                let manifest = join(rel, PACKAGE_FILE);
                let shown = checkout_path(self.lockdir, &manifest);
                if read_manifest(&self.root.join(&manifest), &shown, &self.reached_by())?.is_some()
                {
                    found.push(rel.to_owned());
                }
            }
            return Ok(());
        };
        let head = head.as_str();
        if head == "**" {
            self.expand(rel, rest, found)?;
            for (name, file_type) in self.entries(rel)? {
                if name == "node_modules" || name.starts_with('.') {
                    continue;
                }
                let child = join(rel, &name);
                if file_type.is_symlink() {
                    if self.root.join(&child).is_dir() {
                        return Err(self.symlinked(&child));
                    }
                } else if file_type.is_dir() {
                    self.expand(&child, segments, found)?;
                }
            }
            return Ok(());
        }
        if head.contains(['*', '?']) {
            for (name, file_type) in self.entries(rel)? {
                if !segment_matches(head, &name) {
                    continue;
                }
                let child = join(rel, &name);
                if file_type.is_symlink() {
                    if self.root.join(&child).is_dir() {
                        return Err(self.symlinked(&child));
                    }
                } else if file_type.is_dir() {
                    self.expand(&child, rest, found)?;
                }
            }
            return Ok(());
        }
        let child = join(rel, head);
        match fs::symlink_metadata(self.root.join(&child)) {
            Ok(meta) if meta.file_type().is_symlink() => Err(self.symlinked(&child)),
            Ok(meta) if meta.is_dir() => self.expand(&child, rest, found),
            Ok(_) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(unreadable(
                &checkout_path(self.lockdir, &child),
                &self.reached_by(),
                &error,
            )),
        }
    }

    /// The pattern and the manifest a read is reached through, named by every read refusal.
    fn reached_by(&self) -> String {
        format!(" while expanding `{}` in `{}`", self.entry, self.label)
    }

    /// The names and file types directly under `rel`, without following a symlink.
    fn entries(&self, rel: &str) -> Result<Vec<(String, fs::FileType)>, String> {
        let shown = checkout_path(self.lockdir, rel);
        let reached = self.reached_by();
        let read = match fs::read_dir(self.root.join(rel)) {
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(unreadable(&shown, &reached, &error)),
        };
        let mut entries = Vec::new();
        for entry in read {
            let entry = entry.map_err(|error| unreadable(&shown, &reached, &error))?;
            let file_type = entry
                .file_type()
                .map_err(|error| unreadable(&shown, &reached, &error))?;
            entries.push((entry.file_name().to_string_lossy().into_owned(), file_type));
        }
        Ok(entries)
    }

    /// The refusal for a matched symlink: slipfork never follows one, so it cannot be a package.
    fn symlinked(&self, child: &str) -> String {
        let shown = checkout_path(self.lockdir, child);
        refusal(
            format!(
                "`{}` in `{}` matches `{shown}`, a symlink, and slipfork never follows one",
                self.entry, self.label
            ),
            &format!(
                "replace `{shown}` with a real package directory, or exclude it with `!{child}` in `{}`",
                self.label
            ),
        )
    }
}

/// The checkout-relative path of `rel` under `lockdir`, as a manifest or an error shows it.
fn checkout_path(lockdir: &str, rel: &str) -> String {
    match (lockdir, rel) {
        (".", rel) => rel.to_owned(),
        (dir, "") => dir.to_owned(),
        (dir, rel) => format!("{dir}/{rel}"),
    }
}

fn join(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_owned()
    } else {
        format!("{rel}/{name}")
    }
}

/// Whether a package path (its segments) matches an exclusion. `**` spans zero or more segments.
fn path_matches(pattern: &[String], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((head, rest)) if head.as_str() == "**" => {
            (0..=path.len()).any(|skip| path_matches(rest, &path[skip..]))
        }
        Some((head, rest)) => path
            .split_first()
            .is_some_and(|(name, tail)| segment_matches(head, name) && path_matches(rest, tail)),
    }
}

/// Whether one name matches a wildcard segment: `*` any run of characters, `?` one character. As in a
/// shell glob, a leading `.` in the name needs a leading `.` in the pattern.
fn segment_matches(pattern: &str, name: &str) -> bool {
    if name.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut p, mut n) = (0, 0);
    // The last `*`: its pattern index after it, and the name index it currently spans up to.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if p < pattern.len() && pattern[p] == '*' {
            star = Some((p + 1, n));
            p += 1;
        } else if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
            p += 1;
            n += 1;
        } else if let Some((resume, seen)) = star {
            star = Some((resume, seen + 1));
            p = resume;
            n = seen + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// The refusal for a read that failed; `reached_by` names the workspace pattern that led to it.
fn unreadable(shown: &str, reached_by: &str, error: &io::Error) -> String {
    refusal(
        format!("read `{shown}`{reached_by}: {error}"),
        &format!("make `{shown}` a readable file, then run `slipfork up`"),
    )
}

/// A one-line cause, then the `next:` remedy on its own line.
fn refusal(cause: String, next: &str) -> String {
    format!("{cause}\nnext: {next}")
}
