//! The `exec` targets the world plan declares, and the build context each image contributes to
//! the cwd pick. `ExecResolve` (`daemon/lifecycle/stream/cwd.rs`) reads these; nothing else does.

use std::path::{Component, Path, PathBuf};

use slipfork_world::ResourceKind;

use super::world_plan_for;
use crate::ps::PsKind;

/// One `exec` target the world plan declares: its kind, the id it is addressed by (the pod id a
/// running service or resource answers to, or the image id), and the image it runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExecDecl {
    pub(crate) kind: PsKind,
    pub(crate) id: String,
    /// The enclosing image of a service, the image itself, or `None` for a resource.
    pub(crate) image: Option<String>,
    /// The build context of an `image <id> <dir>` declaration inside the checkout. `None` for a
    /// `from` image, a service, and a resource, so only a build context can match the cwd.
    pub(crate) context: Option<PathBuf>,
}

/// Every `exec` target `project`'s world plan declares: services, then resources, then images,
/// each in declaration order. That is the order a candidate list has always named them in, so the
/// `N candidates` text stays the same. Empty when the `Forkfile` does not compile, as
/// [`world_rows`] is.
pub(crate) fn exec_targets(project: &Path) -> Vec<ExecDecl> {
    let Some(plan) = world_plan_for(project, None) else {
        return Vec::new();
    };
    let services = plan.services.iter().map(|service| ExecDecl {
        kind: PsKind::Service,
        id: service.id.clone(),
        image: Some(service.image.clone()),
        context: None,
    });
    let resources = plan.resources.iter().map(|resource| ExecDecl {
        kind: resource_kind(&resource.resource),
        id: resource.id.clone(),
        image: None,
        context: None,
    });
    let images = plan.images.iter().map(|image| ExecDecl {
        kind: PsKind::Image,
        id: image.id.clone(),
        image: Some(image.id.clone()),
        context: build_context(&image.directory, image.from.is_some()),
    });
    services.chain(resources).chain(images).collect()
}

/// The build context of an `image <id> <dir>` declaration inside the checkout. A `from` image has
/// none, and a directory that climbs out with `..` or names an absolute path is never eligible.
fn build_context(directory: &Path, is_from: bool) -> Option<PathBuf> {
    let inside = directory
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    (!is_from && inside).then(|| directory.to_path_buf())
}

/// The `exec` kind a declared backing resource is targeted as.
fn resource_kind(kind: &ResourceKind) -> PsKind {
    match kind {
        ResourceKind::Postgres => PsKind::Postgres,
        ResourceKind::Valkey => PsKind::Valkey,
        ResourceKind::S3 => PsKind::S3,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    /// The `exec` owner reads the declared images and services with their kind and image, and a
    /// bad `Forkfile` declares none (the same fail-closed rule as the plan rows).
    #[test]
    fn exec_targets_declare_each_image_and_service_with_its_kind_and_image() {
        let root = tempfile::Builder::new()
            .prefix("slipfork-plan-exec")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        fs::write(
            root.path().join("Forkfile"),
            "# forkfile: 0.1\nimage base from python:3.13-slim {\n  service api {\n    run: sleep 3600\n  }\n}\n",
        )
        .expect("write a Forkfile");
        assert_eq!(
            super::exec_targets(root.path()),
            vec![
                super::ExecDecl {
                    kind: crate::ps::PsKind::Service,
                    id: "api".to_owned(),
                    image: Some("base".to_owned()),
                    context: None,
                },
                super::ExecDecl {
                    kind: crate::ps::PsKind::Image,
                    id: "base".to_owned(),
                    image: Some("base".to_owned()),
                    context: None,
                },
            ]
        );

        fs::write(root.path().join("Forkfile"), "not a forkfile\n").expect("write garbage");
        assert!(super::exec_targets(root.path()).is_empty());
    }

    /// The implicit `image api { … }` form builds `./api`, so its context is its own folder and a
    /// cwd under `api/` picks it, exactly as the explicit `image api api { … }` form would.
    #[test]
    fn an_implicit_image_context_is_its_own_folder() {
        let root = tempfile::Builder::new()
            .prefix("slipfork-plan-implicit")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        fs::create_dir_all(root.path().join("api")).expect("the implicit build context");
        fs::write(
            root.path().join("Forkfile"),
            "# forkfile: 0.1\nimage api {\n  service web {\n    run: sleep 3600\n  }\n}\n",
        )
        .expect("write a Forkfile");
        let image = super::exec_targets(root.path())
            .into_iter()
            .find(|decl| decl.kind == crate::ps::PsKind::Image)
            .expect("the implicit image is an exec target");
        assert_eq!(image.id, "api");
        assert_eq!(
            image.context.as_deref().map(|path| path.ends_with("api")),
            Some(true),
            "the context is the `api` folder: {:?}",
            image.context
        );
    }

    /// Only an in-checkout `image <id> <dir>` directory is a build context: a `from` image and any
    /// directory that climbs out of the checkout are never eligible for a cwd match.
    #[test]
    fn build_context_is_the_in_checkout_directory_of_a_dir_image() {
        use std::path::{Path, PathBuf};

        assert_eq!(
            super::build_context(Path::new("front"), false),
            Some(PathBuf::from("front"))
        );
        assert_eq!(
            super::build_context(Path::new("."), false),
            Some(PathBuf::from("."))
        );
        assert_eq!(super::build_context(Path::new("front"), true), None);
        assert_eq!(super::build_context(Path::new("../shared"), false), None);
        assert_eq!(super::build_context(Path::new("/abs"), false), None);
    }
}
