//! `exec` with no target: the image whose build context holds the cwd names the target.
//!
//! The match is pure and component-wise over the cwd's folder under the project checkout, so the
//! context `front` holds `front/src` and never `frontend`, and the longest context wins. Only an
//! `image <id> <dir>` declaration carries a context, so a `from` image is never picked. Every
//! refusal carries its one `next:` line inside the message, which the renderers prefer.

use std::cmp::Ordering;
use std::ffi::OsStr;
use std::path::{Component, Path};

use super::ExecResolve;
use crate::daemon::Failure;
use crate::daemon::lifecycle::plan::ExecDecl;
use crate::ps::PsKind;
use crate::world::NO_PROJECT_NEXT;

impl ExecResolve {
    /// The target id the cwd picks when `exec` names none: the matched image's one service, or the
    /// image itself when it declares no service. Several services, a tie, and no match refuse.
    pub(super) fn pick_by_cwd(&self, cwd: &Path) -> Result<String, Failure> {
        // `project_dir` always returns an ancestor of the cwd, so a cwd outside the checkout is not
        // reachable from `exec`; it takes the in-project miss's shape rather than an absolute path.
        let Ok(relative) = cwd.strip_prefix(&self.project) else {
            return Err(self.no_match(Path::new("")));
        };
        let folder = normal_parts(relative);
        let mut depth = 0;
        let mut matches: Vec<&ExecDecl> = Vec::new();
        for decl in self.targetable().filter(|decl| decl.kind == PsKind::Image) {
            let Some(context) = decl.context.as_deref().map(normal_parts) else {
                continue;
            };
            if !folder.starts_with(&context) {
                continue;
            }
            match context.len().cmp(&depth) {
                Ordering::Greater => {
                    depth = context.len();
                    matches.clear();
                    matches.push(decl);
                }
                Ordering::Equal => matches.push(decl),
                Ordering::Less => {}
            }
        }
        let image = match matches.as_slice() {
            [] => return Err(self.no_match(relative)),
            [only] => *only,
            tied => {
                let images = sorted(tied.iter().map(|decl| decl.id.clone()).collect());
                return Err(refusal(
                    "ambiguous-target",
                    "several images share the build context of this folder",
                    &format!(
                        "run `slipfork exec <image> -- …` with one of: {}",
                        images.join(", ")
                    ),
                ));
            }
        };
        let services = sorted(
            self.targetable()
                .filter(|decl| {
                    decl.kind == PsKind::Service && decl.image.as_deref() == Some(image.id.as_str())
                })
                .map(|decl| decl.id.clone())
                .collect(),
        );
        match services.as_slice() {
            [] => Ok(image.id.clone()),
            [only] => Ok(only.clone()),
            _ => Err(refusal(
                "ambiguous-target",
                &format!(
                    "image `{}` declares several services, so this folder names none",
                    image.id
                ),
                &format!(
                    "run `slipfork exec <service> -- …` with one of: {}",
                    services.join(", ")
                ),
            )),
        }
    }

    /// The refusal for a cwd no image's build context holds: the valid targets, services then
    /// images, each sorted. A project without a `Forkfile` names the missing file's remedy instead.
    fn no_match(&self, here: &Path) -> Failure {
        if !self.project.join("Forkfile").is_file() {
            return refusal(
                "no-forkfile",
                &format!(
                    "`{}` has no Forkfile to pick an image from",
                    self.project.display()
                ),
                NO_PROJECT_NEXT,
            );
        }
        let spot = if here.as_os_str().is_empty() {
            "the project root".to_owned()
        } else {
            format!("`{}`", here.display())
        };
        let targets: Vec<String> = self
            .sorted_ids(PsKind::Service)
            .into_iter()
            .chain(self.sorted_ids(PsKind::Image))
            .collect();
        let next = if targets.is_empty() {
            "run `slipfork status` to inspect the world".to_owned()
        } else {
            format!(
                "run `slipfork exec <target> -- …` with one of: {}",
                targets.join(", ")
            )
        };
        refusal(
            "no-target",
            &format!("no image's build context holds {spot}"),
            &next,
        )
    }

    /// The ids of the targetable declarations of one kind, sorted.
    fn sorted_ids(&self, kind: PsKind) -> Vec<String> {
        sorted(
            self.targetable()
                .filter(|decl| decl.kind == kind)
                .map(|decl| decl.id.clone())
                .collect(),
        )
    }
}

/// One refusal whose message is `line`, then the single `next:` remedy on the following line.
fn refusal(code: &'static str, line: &str, next: &str) -> Failure {
    Failure::new(code, format!("{line}\nnext: {next}"))
}

/// The folder names of a path, with `.` and the root dropped, so contexts compare folder by folder.
fn normal_parts(path: &Path) -> Vec<&OsStr> {
    path.components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect()
}

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::super::{ANY, ExecResolve};
    use crate::daemon::lifecycle::plan::ExecDecl;
    use crate::ps::PsKind;
    use crate::world::NO_PROJECT_NEXT;

    fn image(id: &str, context: Option<&str>) -> ExecDecl {
        ExecDecl {
            kind: PsKind::Image,
            id: id.to_owned(),
            image: Some(id.to_owned()),
            context: context.map(PathBuf::from),
        }
    }

    fn service(id: &str, image: &str) -> ExecDecl {
        ExecDecl {
            kind: PsKind::Service,
            id: id.to_owned(),
            image: Some(image.to_owned()),
            context: None,
        }
    }

    fn resolve_over(project: &Path, declared: Vec<ExecDecl>) -> ExecResolve {
        ExecResolve {
            project: project.to_path_buf(),
            kinds: ANY,
            declared,
            running: Vec::new(),
        }
    }

    /// A real scratch folder on disk (never RAM `/tmp`), holding a `Forkfile` when asked.
    fn project(forkfile: bool) -> tempfile::TempDir {
        let dir = tempfile::Builder::new()
            .prefix("slipfork-cwd-pick")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        if forkfile {
            fs::write(dir.path().join("Forkfile"), "# forkfile: 0.1\n").expect("write a Forkfile");
        }
        dir
    }

    /// `front` holds `front/src` but never `frontend`, and the longest context beats the root's.
    #[test]
    fn the_longest_component_wise_context_wins() {
        let dir = project(true);
        let resolve = resolve_over(
            dir.path(),
            vec![
                image("root", Some(".")),
                image("front", Some("front")),
                image("frontend", Some("frontend")),
            ],
        );
        let at = |folder: &str| resolve.pick_by_cwd(&dir.path().join(folder)).ok();
        assert_eq!(at("front/src").as_deref(), Some("front"));
        assert_eq!(at("frontend").as_deref(), Some("frontend"));
        assert_eq!(at("fronts").as_deref(), Some("root"));
        assert_eq!(at("").as_deref(), Some("root"));
    }

    /// A `from` image carries no build context, so no folder picks it.
    #[test]
    fn a_from_image_is_never_picked() {
        let dir = project(true);
        let resolve = resolve_over(dir.path(), vec![image("base", None)]);
        let error = resolve
            .pick_by_cwd(dir.path())
            .expect_err("no folder picks a from image");
        assert_eq!(error.code, "no-target");
    }

    /// Two images at the same longest context refuse: one line, then the sorted image list.
    #[test]
    fn a_tie_at_the_longest_context_refuses_and_names_both_images_sorted() {
        let dir = project(true);
        let resolve = resolve_over(
            dir.path(),
            vec![image("right", Some("tie")), image("left", Some("tie"))],
        );
        let error = resolve
            .pick_by_cwd(&dir.path().join("tie"))
            .expect_err("a tie refuses");
        assert_eq!(error.code, "ambiguous-target");
        assert_eq!(error.message.lines().count(), 2, "{}", error.message);
        assert!(
            error
                .message
                .ends_with("\nnext: run `slipfork exec <image> -- …` with one of: left, right"),
            "{}",
            error.message
        );
    }

    /// Several services on the picked image refuse with them sorted; one service is the target.
    #[test]
    fn several_services_refuse_and_one_service_is_the_target() {
        let dir = project(true);
        let resolve = resolve_over(
            dir.path(),
            vec![
                image("multi", Some("multi")),
                service("two", "multi"),
                service("one", "multi"),
                image("front", Some("front")),
                service("web", "front"),
            ],
        );
        let error = resolve
            .pick_by_cwd(&dir.path().join("multi"))
            .expect_err("several services refuse");
        assert_eq!(error.code, "ambiguous-target");
        assert!(
            error
                .message
                .ends_with("\nnext: run `slipfork exec <service> -- …` with one of: one, two"),
            "{}",
            error.message
        );
        assert_eq!(
            resolve
                .pick_by_cwd(&dir.path().join("front"))
                .ok()
                .as_deref(),
            Some("web")
        );
    }

    /// An image that declares no service is its own target: a one-off pod of that image.
    #[test]
    fn an_image_without_a_service_is_its_own_target() {
        let dir = project(true);
        let resolve = resolve_over(dir.path(), vec![image("jobs", Some("jobs"))]);
        assert_eq!(
            resolve
                .pick_by_cwd(&dir.path().join("jobs"))
                .ok()
                .as_deref(),
            Some("jobs")
        );
    }

    /// No image covers the root: the valid targets list services first, then images, each sorted.
    #[test]
    fn no_match_names_services_then_images_each_sorted() {
        let dir = project(true);
        let resolve = resolve_over(
            dir.path(),
            vec![
                image("front", Some("front")),
                service("web", "front"),
                service("api", "front"),
                image("base", None),
            ],
        );
        let error = resolve
            .pick_by_cwd(dir.path())
            .expect_err("the root is in no context");
        assert_eq!(error.code, "no-target");
        assert!(
            error.message.ends_with(
                "\nnext: run `slipfork exec <target> -- …` with one of: api, web, base, front"
            ),
            "{}",
            error.message
        );
    }

    /// Without a `Forkfile` there is no image to pick: the existing no-Forkfile remedy answers.
    #[test]
    fn no_match_without_a_forkfile_names_the_forkfile_remedy() {
        let dir = project(false);
        let resolve = resolve_over(dir.path(), vec![image("front", Some("front"))]);
        let error = resolve
            .pick_by_cwd(dir.path())
            .expect_err("no Forkfile means no pick");
        assert_eq!(error.code, "no-forkfile");
        assert!(
            error
                .message
                .ends_with(&format!("\nnext: {NO_PROJECT_NEXT}")),
            "{}",
            error.message
        );
    }
}
