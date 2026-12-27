//! `COPY`/`ADD` filesystem application inside a writable step snapshot.

use std::fs::{self, File, Metadata};
use std::io;
use std::os::unix::fs::{chown, lchown, symlink};
use std::path::{Path, PathBuf};

use slipfork_world::{HeldEntry, HeldFolder, HeldKind};

use crate::context::{BuildContext, ContextEntry};
use crate::dockerfile::CopyOptions;
use crate::error::{Error, Result};
use crate::fetch;
use crate::ignore::SourcePattern;
use crate::metadata::{Mtime, set_mode, set_mtime};

mod archive;

pub(crate) use archive::{AddArchive, add_archive};

/// Where a `COPY`/`ADD` destination lands: the writable step rootfs plus the stage's current
/// `WORKDIR`, so a relative destination resolves exactly as Docker resolves it. Every destination is
/// resolved beneath the rootfs, so a link inside the image is followed as the image would follow it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Destination<'a> {
    rootfs: &'a Path,
    workdir: &'a str,
}

impl<'a> Destination<'a> {
    /// Binds the writable rootfs to the stage's current working directory.
    pub(crate) fn new(rootfs: &'a Path, workdir: &'a str) -> Self {
        Self { rootfs, workdir }
    }

    /// The image path `dest` names, relative to the rootfs: an absolute destination roots at `/`, a
    /// relative one joins `WORKDIR`, empty and `.` segments collapse, and any `..` is refused.
    pub(crate) fn relative(&self, dest: &str) -> Result<PathBuf> {
        if dest.split('/').any(|segment| segment == "..") {
            return Err(step(format!("destination `{dest}` escapes the image root")));
        }
        let joined = if dest.starts_with('/') {
            dest.to_owned()
        } else {
            format!("{}/{dest}", self.workdir)
        };
        let mut path = PathBuf::new();
        for segment in joined.split('/') {
            if !segment.is_empty() && segment != "." {
                path.push(segment);
            }
        }
        Ok(path)
    }

    /// The rootfs, held open. A destination is resolved once beneath this descriptor (`in_root_dir`
    /// or `in_root_entry`), and the write then uses the host path that resolution returned. Nothing
    /// re-checks that path before the write, so the guarantee assumes no other process writes the
    /// rootfs between the two; the build materializes one node at a time.
    pub(crate) fn root(&self) -> Result<HeldFolder> {
        HeldFolder::open(self.rootfs).map_err(|source| Error::io("open", self.rootfs, source))
    }

    /// Whether `dest` names a directory given the full instruction's source count: a trailing
    /// slash, more than one source, or an already-existing directory makes every source keep its
    /// own file name inside `dest`.
    pub(crate) fn is_directory(&self, dest: &str, source_count: usize) -> Result<bool> {
        Ok(dest.ends_with('/')
            || source_count > 1
            || self.root()?.in_root_is_dir(&self.relative(dest)?))
    }
}

/// Applies `COPY` from the build context.
pub(crate) fn copy_context(
    context: &BuildContext,
    sources: &[String],
    dest: &str,
    destination: Destination<'_>,
    options: CopyOptions,
) -> Result<()> {
    for source in sources {
        if let Some(scheme) = fetch::scheme(source) {
            return Err(step_next(
                format!("`COPY {source}` uses the `{scheme}:` scheme; `COPY` cannot fetch a URL"),
                "use `ADD` for remote sources, or copy a path from the build context",
            ));
        }
    }
    let sources: Vec<String> = sources.iter().map(|source| normalize(source)).collect();
    let root = destination.root()?;
    let dest_rel = destination.relative(dest)?;
    let dest_is_dir = destination.is_directory(dest, sources.len())? || {
        let single = sources.first().map(String::as_str).unwrap_or(".");
        is_dir(context.entries(), single) || single == "."
    };

    let mut directories: Vec<(PathBuf, Mtime)> = Vec::new();
    for source in &sources {
        let matches = select(context.entries(), source)?;
        if matches.is_empty() {
            return Err(step(format!(
                "`{source}` matched no file in the build context"
            )));
        }
        let source_is_file =
            matches.len() == 1 && !matches[0].is_dir && matches[0].relative == Path::new(source);
        for entry in matches {
            let target = if source_is_file && !dest_is_dir {
                dest_rel.clone()
            } else if source_is_file {
                dest_rel.join(entry.relative.file_name().unwrap_or_default())
            } else {
                let stripped = entry
                    .relative
                    .strip_prefix(source)
                    .unwrap_or(&entry.relative);
                dest_rel.join(stripped)
            };
            let source = context.shown(&entry.relative);
            copy_entry(
                context.open(entry)?,
                &source,
                &root,
                &target,
                options,
                &mut directories,
            )?;
        }
    }
    // A directory's mtime lands after every child: writing a child re-stamps its parent.
    for (directory, mtime) in directories.iter().rev() {
        apply_chmod(directory, options.mode)?;
        set_mtime(directory, *mtime, true)?;
    }
    Ok(())
}

/// Applies `COPY --from=<stage>` from another stage's sealed rootfs.
pub(crate) fn copy_rootfs(
    source_root: &Path,
    sources: &[String],
    dest: &str,
    destination: Destination<'_>,
    options: CopyOptions,
) -> Result<()> {
    let sources: Vec<String> = sources.iter().map(|source| normalize(source)).collect();
    let stage =
        HeldFolder::open(source_root).map_err(|source| Error::io("open", source_root, source))?;
    let root = destination.root()?;
    let dest_rel = destination.relative(dest)?;
    let dest_is_dir = destination.is_directory(dest, sources.len())? || {
        let first = sources.first().map(String::as_str).unwrap_or("/");
        stage.in_root_is_dir(stage_rel(first))
    };
    let mut directories: Vec<(PathBuf, Mtime)> = Vec::new();
    // An existing destination directory keeps its own mode; only directories this copy creates
    // receive `--chmod`.
    let dest_existed = root.in_root_dir(&dest_rel, false).is_ok();
    for source in &sources {
        let source_abs = stage_source(&stage, source)?;
        let metadata = fs::symlink_metadata(&source_abs)
            .map_err(|_| step(format!("`{source}` does not exist in the source stage")))?;
        if metadata.is_dir() {
            let mut collected = Vec::new();
            walk(&source_abs, Path::new(""), &mut collected)?;
            if !dest_existed {
                let dest_dir = root
                    .in_root_dir(&dest_rel, true)
                    .map_err(|error| Error::io("create", &root.path().join(&dest_rel), error))?;
                directories.push((dest_dir, source_mtime(&metadata, &source_abs)?));
            }
            for (relative, absolute) in collected {
                let entry = stage_entry(&absolute)?;
                let target = dest_rel.join(&relative);
                copy_entry(entry, &absolute, &root, &target, options, &mut directories)?;
            }
        } else {
            let target = if dest_is_dir {
                dest_rel.join(source_abs.file_name().unwrap_or_default())
            } else {
                dest_rel.clone()
            };
            let entry = stage_entry(&source_abs)?;
            copy_entry(
                entry,
                &source_abs,
                &root,
                &target,
                options,
                &mut directories,
            )?;
        }
    }
    for (directory, mtime) in directories.iter().rev() {
        apply_chmod(directory, options.mode)?;
        set_mtime(directory, *mtime, true)?;
    }
    Ok(())
}

/// Applies `ADD`: local copies with tar archives extracted, plus streamed `http(s)://` sources.
///
/// Local archives keep their extraction semantics; a URL payload is written verbatim (never
/// unpacked). A URL layer is cached by instruction text alone — there is no checksum flag yet, so
/// an unchanged `ADD <url>` line reuses the sealed step even when the remote bytes change.
pub(crate) fn add_context(
    context: &BuildContext,
    sources: &[String],
    dest: &str,
    destination: Destination<'_>,
    options: CopyOptions,
) -> Result<()> {
    let mut plain = Vec::new();
    let mut urls = Vec::new();
    for source in sources {
        if fetch::is_http(source) {
            urls.push(source.as_str());
            continue;
        }
        if let Some(scheme) = fetch::scheme(source) {
            return Err(step_next(
                format!(
                    "`ADD {source}` uses the `{scheme}:` scheme, which the native builder cannot fetch"
                ),
                "use an `http://` or `https://` URL, or a path inside the build context",
            ));
        }
        if let Some(archive) = add_archive(context, source)? {
            let root = destination.root()?;
            let dest_rel = destination.relative(dest)?;
            let created = root.in_root_dir(&dest_rel, false).is_err();
            let dest_abs = root
                .in_root_dir(&dest_rel, true)
                .map_err(|error| Error::io("create", &root.path().join(&dest_rel), error))?;
            let mut archive = tar::Archive::new(archive.reader()?);
            // The `tar` crate restores header mtimes by default (`preserve_mtime: true`), so the
            // `ADD` archive path needs no metadata pass of its own.
            archive
                .unpack(&dest_abs)
                .map_err(|source| Error::io("extract", &dest_abs, source))?;
            chown(&dest_abs, Some(options.owner.uid), Some(options.owner.gid))
                .map_err(|source| Error::io("chown", &dest_abs, source))?;
            // A destination directory that already existed keeps its mode; every entry the
            // archive materialized still takes `--chmod`.
            apply_chmod_tree(&dest_abs, options.mode, created)?;
        } else {
            plain.push(source.clone());
        }
    }
    let dest_is_dir = destination.is_directory(dest, sources.len())?;
    if !plain.is_empty() {
        // A multi-source `ADD` (say one context file plus one URL) must treat `dest` as a
        // directory for the local copy too, even without a trailing slash.
        let local_dest = if dest_is_dir && !dest.ends_with('/') {
            format!("{dest}/")
        } else {
            dest.to_owned()
        };
        copy_context(context, &plain, &local_dest, destination, options)?;
    }
    if !urls.is_empty() {
        let root = destination.root()?;
        let dest_rel = destination.relative(dest)?;
        for url in urls {
            let target = if dest_is_dir {
                let dir = root
                    .in_root_dir(&dest_rel, true)
                    .map_err(|error| Error::io("create", &root.path().join(&dest_rel), error))?;
                dir.join(fetch::remote_name(url)?)
            } else {
                root.in_root_entry(&dest_rel, true)
                    .map_err(|error| Error::io("create", &root.path().join(&dest_rel), error))?
            };
            // A link at the name is replaced, never written through.
            let _ = fs::remove_file(&target);
            fetch::fetch(url, &target, options)?;
        }
    }
    Ok(())
}

/// The canonical source resolution shared by `COPY`/`ADD` and per-instruction source keys.
///
/// The same `normalize` + wildcard/prefix + `.dockerignore`-filtered entry walk as
/// [`copy_context`], so a source Merkle can never disagree with what a copy actually writes.
pub(crate) fn matched_entries<'a>(
    context: &'a BuildContext,
    source: &str,
) -> Result<Vec<&'a ContextEntry>> {
    let source = normalize(source);
    let matches = select(context.entries(), &source)?;
    if matches.is_empty() {
        return Err(step(format!(
            "`{source}` matched no file in the build context"
        )));
    }
    Ok(matches)
}

fn select<'a>(entries: &'a [ContextEntry], source: &str) -> Result<Vec<&'a ContextEntry>> {
    if source == "." || source == "./" {
        return Ok(entries.iter().collect());
    }
    if let Some(pattern) = SourcePattern::parse(source)
        && pattern.is_glob()
    {
        return Ok(entries
            .iter()
            .filter(|entry| pattern.matches(&entry.relative))
            .collect());
    }
    Ok(entries
        .iter()
        .filter(|entry| {
            entry.relative == Path::new(source) || entry.relative.starts_with(format!("{source}/"))
        })
        .collect())
}

fn is_dir(entries: &[ContextEntry], source: &str) -> bool {
    entries
        .iter()
        .any(|entry| entry.relative == Path::new(source) && entry.is_dir)
}

/// The path, relative to a stage rootfs, that a `COPY --from` source names.
fn stage_rel(source: &str) -> &Path {
    Path::new(source.trim_start_matches('/'))
}

/// The stage path `source` names, with its parent resolved inside the stage and its last component
/// left unfollowed, so a link is copied as a link. The stage root names itself.
fn stage_source(stage: &HeldFolder, source: &str) -> Result<PathBuf> {
    let rel = stage_rel(source);
    let found = if rel.file_name().is_some() {
        stage.in_root_entry(rel, false)
    } else {
        stage.in_root_dir(rel, false)
    };
    found.map_err(|_| step(format!("`{source}` does not exist in the source stage")))
}

/// Opens one entry of a sealed stage rootfs; its own name is never followed when it is a link.
fn stage_entry(path: &Path) -> Result<HeldEntry> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(step(format!("`{}` names no stage entry", path.display())));
    };
    HeldFolder::open(parent)
        .and_then(|parent| parent.entry(Path::new(name)))
        .map_err(|source| Error::io("open", path, source))
}

/// Writes one opened entry at `rel` beneath the held `root`; `source` names it in a failure. The
/// entry's parents are made inside the root, and a link or file already at the name is replaced,
/// never written through. A folder is queued on `directories` with its source mtime: its mode and
/// mtime are applied by the caller once its children are written, so a `--chmod=555` directory
/// never blocks its own contents and a child never re-stamps it.
fn copy_entry(
    entry: HeldEntry,
    source: &Path,
    root: &HeldFolder,
    rel: &Path,
    options: CopyOptions,
    directories: &mut Vec<(PathBuf, Mtime)>,
) -> Result<()> {
    let owner = options.owner;
    // Docker `COPY` preserves the source mtime; a fresh file or link is stamped `now`, so the
    // source timestamp is restored explicitly (on a symlink without following it).
    let mtime = source_mtime(&entry.metadata, source)?;
    let shown = root.path().join(rel);
    if matches!(entry.kind, HeldKind::Folder) {
        let dest = root
            .in_root_dir(rel, true)
            .map_err(|error| Error::io("create", &shown, error))?;
        chown(&dest, Some(owner.uid), Some(owner.gid))
            .map_err(|source| Error::io("chown", &dest, source))?;
        directories.push((dest, mtime));
        return Ok(());
    }
    let dest = root
        .in_root_entry(rel, true)
        .map_err(|error| Error::io("create", &shown, error))?;
    let is_link = match entry.kind {
        HeldKind::Link(target) => {
            let _ = fs::remove_file(&dest);
            symlink(&target, &dest).map_err(|error| Error::io("symlink", &dest, error))?;
            true
        }
        HeldKind::File(mut input) => {
            let _ = fs::remove_file(&dest);
            let mut output =
                File::create(&dest).map_err(|error| Error::io("create", &dest, error))?;
            io::copy(&mut input, &mut output).map_err(|error| Error::io("copy", &dest, error))?;
            output
                .set_permissions(entry.metadata.permissions())
                .map_err(|error| Error::io("chmod", &dest, error))?;
            false
        }
        HeldKind::Folder | HeldKind::Other => {
            return Err(step(format!(
                "`{}` is not a file, folder or symlink",
                source.display()
            )));
        }
    };
    lchown(&dest, Some(owner.uid), Some(owner.gid))
        .map_err(|source| Error::io("chown", &dest, source))?;
    if !is_link {
        apply_chmod(&dest, options.mode)?;
    }
    set_mtime(&dest, mtime, !is_link)
}

/// The mtime a `COPY` must carry from the entry `metadata` describes onto its destination.
fn source_mtime(metadata: &Metadata, source: &Path) -> Result<Mtime> {
    let modified = metadata
        .modified()
        .map_err(|error| Error::io("read the mtime of", source, error))?;
    Mtime::from_system_time(modified, source)
}

/// Applies a `--chmod` mode to one written entry; `None` leaves the copied mode alone.
fn apply_chmod(path: &Path, mode: Option<u32>) -> Result<()> {
    if let Some(mode) = mode {
        set_mode(path, mode)?;
    }
    Ok(())
}

/// Applies `--chmod` to every entry an archive extraction materialized, never through a symlink.
///
/// `root_is_new` is false when the destination directory predated the extraction, which keeps that
/// directory's own mode; its extracted children still take `--chmod`.
fn apply_chmod_tree(root: &Path, mode: Option<u32>, root_is_new: bool) -> Result<()> {
    if mode.is_none() {
        return Ok(());
    }
    if root_is_new {
        apply_chmod(root, mode)?;
    }
    let mut collected = Vec::new();
    walk(root, Path::new(""), &mut collected)?;
    for (_, absolute) in collected {
        let metadata = fs::symlink_metadata(&absolute)
            .map_err(|source| Error::io("inspect", &absolute, source))?;
        if !metadata.file_type().is_symlink() {
            apply_chmod(&absolute, mode)?;
        }
    }
    Ok(())
}

fn walk(root: &Path, relative: &Path, out: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
    let directory = root.join(relative);
    for child in fs::read_dir(&directory).map_err(|source| Error::io("read", &directory, source))? {
        let child = child.map_err(|source| Error::io("read", &directory, source))?;
        let relative = relative.join(child.file_name());
        let absolute = child.path();
        let metadata = fs::symlink_metadata(&absolute)
            .map_err(|source| Error::io("inspect", &absolute, source))?;
        let is_dir = metadata.is_dir();
        out.push((relative.clone(), absolute));
        if is_dir {
            walk(root, &relative, out)?;
        }
    }
    Ok(())
}

fn normalize(source: &str) -> String {
    let source = source.trim_start_matches("./");
    let source = source.trim_end_matches('/');
    if source.is_empty() {
        ".".to_owned()
    } else {
        source.to_owned()
    }
}

fn step(message: String) -> Error {
    step_next(
        message,
        "check the source path and the `.dockerignore` rules",
    )
}

fn step_next(message: String, next: impl Into<String>) -> Error {
    Error::StepFailed {
        line: 0,
        phase: "copy",
        instruction: String::new().into(),
        message,
        exit_code: None,
        runtime: None,
        os_errno: None,
        next: next.into(),
    }
}

#[cfg(test)]
mod tests;
