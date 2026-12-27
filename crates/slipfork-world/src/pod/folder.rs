//! Where a pod starts inside the checkout: the checkout-relative folder its `WORKDIR` shows.
//!
//! The answer comes from the pod's own launch binds, never from a `Forkfile` or `Dockerfile`: a
//! `Context` bind is a checkout folder shown at its destination, and the `Checkout` bind shows the
//! whole checkout at `/project`. The longest destination covering the workdir decides.

use std::path::{Component, Path, PathBuf};

use super::{Bind, BindSource};

/// The in-pod `/project` the checkout bind shows.
const CHECKOUT_DEST: &str = "/project";

/// The checkout-relative folder the pod's `workdir` shows, or `None` when no checkout is mounted
/// there, or the folder is not a plain path beneath the checkout. A root checkout answers `.`. The
/// longest destination covering `workdir` wins, so a subfolder overlay beats the `/project` checkout
/// bind.
#[must_use]
pub fn checkout_folder(workdir: &str, binds: &[Bind]) -> Option<String> {
    let workdir = normalize(workdir);
    let (_, folder) = binds
        .iter()
        .filter_map(|bind| {
            let destination = normalize(&bind.destination);
            let rest = remainder(&workdir, &destination)?;
            let base = match &bind.source {
                BindSource::Context { rel, .. } => rel.clone(),
                BindSource::Checkout if destination == CHECKOUT_DEST => PathBuf::new(),
                _ => return None,
            };
            Some((destination.len(), base.join(rest)))
        })
        .max_by_key(|(len, _)| *len)?;
    relative_path_string(&folder)
}

/// Renders a checkout-relative path with `/` separators; the checkout root is `.`. A `.` segment
/// names the same folder and is dropped. Any other component that is not a plain name (`..`, a root,
/// a prefix, a non-UTF-8 name) names no folder in the checkout, so the answer is `None`.
#[must_use]
pub fn relative_path_string(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_str()?.to_owned()),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    })
}

/// The absolute path without trailing slashes; `/` stays `/`.
fn normalize(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// The part of `path` beneath `destination`, `Some("")` when they are the same folder.
fn remainder<'a>(path: &'a str, destination: &str) -> Option<&'a str> {
    if destination == "/" {
        return Some(path.trim_start_matches('/'));
    }
    if path == destination {
        return Some("");
    }
    path.strip_prefix(destination)?.strip_prefix('/')
}

#[cfg(test)]
mod tests {
    use super::{checkout_folder, relative_path_string};
    use crate::pod::{Bind, BindSource};
    use std::path::{Path, PathBuf};

    fn checkout() -> Bind {
        Bind {
            source: BindSource::Checkout,
            destination: "/project".to_owned(),
            read_only: false,
        }
    }

    fn context(rel: &str, destination: &str) -> Bind {
        Bind {
            source: BindSource::Context {
                project: PathBuf::from("/checkout"),
                rel: PathBuf::from(rel),
            },
            destination: destination.to_owned(),
            read_only: false,
        }
    }

    /// A root checkout shows the whole project at `/project`, so the pod starts in `.`.
    #[test]
    fn a_root_checkout_is_the_dot_folder() {
        assert_eq!(
            checkout_folder("/project", &[checkout()]).as_deref(),
            Some(".")
        );
    }

    /// A subfolder build context overlaid at its `WORKDIR` names that folder, and the checkout
    /// bind at `/project` never wins over the overlay.
    #[test]
    fn a_subfolder_overlay_names_its_checkout_folder() {
        let binds = [checkout(), context("api", "/project")];
        assert_eq!(checkout_folder("/project", &binds).as_deref(), Some("api"));
    }

    /// A workdir beneath an overlay adds the remainder to the overlay's folder.
    #[test]
    fn a_workdir_beneath_an_overlay_adds_the_remainder() {
        let binds = [context("", "/app"), context("api", "/app/src")];
        assert_eq!(checkout_folder("/app/src", &binds).as_deref(), Some("api"));
        assert_eq!(checkout_folder("/app/lib", &binds).as_deref(), Some("lib"));
        assert_eq!(
            checkout_folder("/project/web", &[checkout()]).as_deref(),
            Some("web")
        );
    }

    /// No checkout bind or overlay covering the workdir means no checkout is mounted there.
    #[test]
    fn a_workdir_with_no_checkout_mount_has_no_folder() {
        assert_eq!(checkout_folder("/", &[checkout()]), None);
        assert_eq!(checkout_folder("/srv", &[checkout()]), None);
        assert_eq!(checkout_folder("/project", &[]), None);
        let host = Bind {
            source: BindSource::Host(PathBuf::from("/var/tmp/data")),
            destination: "/project".to_owned(),
            read_only: false,
        };
        assert_eq!(checkout_folder("/project", &[host]), None);
    }

    /// One folder helper for every answer: a `.` segment is the same folder, while `..`, an absolute
    /// root or a folder that escapes the checkout names no folder at all.
    #[test]
    fn a_non_normal_component_names_no_folder() {
        assert_eq!(
            relative_path_string(Path::new("api/src")).as_deref(),
            Some("api/src")
        );
        assert_eq!(
            relative_path_string(Path::new("./api")).as_deref(),
            Some("api")
        );
        assert_eq!(relative_path_string(Path::new("")).as_deref(), Some("."));
        assert_eq!(relative_path_string(Path::new("api/../etc")), None);
        assert_eq!(relative_path_string(Path::new("/etc")), None);
        assert_eq!(
            checkout_folder("/project", &[context("../escape", "/project")]),
            None
        );
    }
}
