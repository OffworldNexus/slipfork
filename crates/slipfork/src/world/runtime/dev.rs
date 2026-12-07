//! Dev-only live mounts: each Dockerfile's target stage decides where its build context is bound.
//!
//! The derivation itself lives in `slipfork-image` (the Dockerfile owner); this module reads those
//! plain answers once per boot, exposes the refusal a dev world must fail closed with, and owns
//! every mapping between a pod path and the host directory behind it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use slipfork_forkfile::ast::Forkfile;
use slipfork_forkfile::{FeatureSet, node_mount_target};
use slipfork_image::{DockerfileParser, Stage, stage_walk};
use slipfork_world::ImageNode;

use crate::world::ImageHead;

/// The in-pod path of the checkout every dev world binds.
const CHECKOUT: &str = "/project";

/// The live build context a dev pod binds over its image directories.
#[derive(Debug, Clone)]
pub(super) struct DevMount {
    /// The image id, named in every refusal this mount raises.
    pub(super) image: String,
    /// The image's own `WORKDIR`, the single owner of the pod cwd.
    pub(super) workdir: String,
    /// Host build context bound at every [`Self::overlays`] entry.
    pub(super) context: PathBuf,
    /// The build context relative to the checkout root: `""` for a root-context image, `api` for
    /// `./api`.
    pub(super) context_rel: String,
    /// Container directories the whole build context must overlay: the image `WORKDIR`, plus the
    /// destination of its whole-context `COPY`/`ADD` when that differs. Never `/`.
    pub(super) overlays: Vec<String>,
}

impl DevMount {
    /// The pod path the checkout bind shows this context at when no overlay covers it.
    fn exposed(&self) -> String {
        exposed_at(&self.context_rel)
    }

    /// The pod path that shows the live context's root: the overlaid `WORKDIR`, or the checkout's
    /// own path for the context when no overlay covers it.
    fn context_at(&self) -> String {
        if self.overlays.contains(&self.workdir) {
            self.workdir.clone()
        } else {
            self.exposed()
        }
    }

    /// The in-pod `node_modules` of the install whose lockfile sits in `lockdir`, a
    /// checkout-relative directory (`.` for the root).
    ///
    /// A lockfile inside a subfolder context follows the context into the pod. A root context keeps
    /// the checkout path on purpose: its checkout bind already is the context, and the overlay rule
    /// never touches it. A lockfile above a subfolder context keeps its checkout path while no
    /// overlay hides that path; when one does, the install would land inside the context, so it is
    /// refused with a remedy.
    fn pod_node_target(&self, lockdir: &str) -> Result<String, String> {
        let checkout = node_mount_target(lockdir);
        if self.context_rel.is_empty() {
            return Ok(checkout);
        }
        let dir = match lockdir.trim_matches('/') {
            "." => "",
            dir => dir,
        };
        if let Some(inside) = strip_dir(dir, &self.context_rel) {
            let base = self.context_at();
            let dir = if inside.is_empty() {
                base
            } else {
                format!("{base}/{inside}")
            };
            return Ok(format!("{dir}/node_modules"));
        }
        if self
            .overlays
            .iter()
            .any(|dest| strip_dir(&checkout, dest).is_some())
        {
            return Err(format!(
                "node install in `{lockdir}` sits above image `{}`'s build context `{}`, which an overlay hides\nnext: move the lockfile into `{}` or point the image at the lockfile's directory",
                self.image, self.context_rel, self.context_rel
            ));
        }
        Ok(checkout)
    }
}

/// The in-pod `node_modules` of the install whose lockfile sits in `lockdir`: the dev mount's path,
/// or the checkout's own path without a dev mount.
pub(super) fn node_target(dev: Option<&DevMount>, lockdir: &str) -> Result<String, String> {
    dev.map_or_else(
        || Ok(node_mount_target(lockdir)),
        |mount| mount.pod_node_target(lockdir),
    )
}

/// The host directory a pod path resolves to, when this pod has one. An overlay backs its
/// destination and everything beneath it with the live context; the checkout bind backs `/project`
/// for the rest. A root context maps the checkout alone, on purpose: its checkout bind is the
/// context, and no overlay is ever consulted for it, so a root-context pod keeps exactly the mapping
/// it always had.
pub(super) fn host_path(dev: Option<&DevMount>, project: &Path, pod: &str) -> Option<PathBuf> {
    if let Some(mount) = dev.filter(|mount| !mount.context_rel.is_empty())
        && let Some(inside) = mount.overlays.iter().find_map(|dest| strip_dir(pod, dest))
    {
        return Some(under(&mount.context, inside));
    }
    strip_dir(pod, CHECKOUT).map(|inside| under(project, inside))
}

/// The per-image dev verdicts, derived once before the world boots.
#[derive(Debug)]
enum Plan {
    /// Mount the live build context at the image's own working directory.
    Mount {
        /// The build context relative to the checkout root.
        rel: String,
        /// Host build context (`<project>/<image build context>`).
        context: PathBuf,
        /// Destination of the stage's whole-context `COPY`/`ADD`, when it copied the context.
        context_dest: Option<String>,
        /// The image's fail-closed verdict, reused if its built workdir is unusable.
        refusal: String,
    },
    /// The stage's effective `WORKDIR` is `/`, which can never be overlaid, or the build context
    /// lies outside the checkout.
    Refuse(String),
}

/// Per-image dev verdicts, derived once before the world boots.
#[derive(Debug, Default)]
pub(super) struct DevMounts {
    plans: BTreeMap<String, Plan>,
}

impl DevMounts {
    /// Derives one verdict per Dockerfile-built image under the active feature set.
    ///
    /// A Dockerfile that does not parse, or a `stage` target that names no stage, gets no entry:
    /// the builder reports that error itself, and an absent key means image-copy semantics.
    pub(super) fn load(
        project: &Path,
        world: &str,
        scheme: &str,
        images: &[ImageNode],
        doc: &Forkfile,
        features: &FeatureSet,
    ) -> Self {
        let mut plans = BTreeMap::new();
        if !features.contains("dev") {
            return Self { plans };
        }
        for node in images {
            if node.from.is_some() {
                continue;
            }
            let paths = node.paths(project);
            let Some(rel) = relative_context(project, &paths.context) else {
                plans.insert(node.id.clone(), Plan::Refuse(outside_checkout(&node.id)));
                continue;
            };
            let Ok(source) = fs::read_to_string(&paths.dockerfile) else {
                continue;
            };
            let Ok(stages) = DockerfileParser::parse(&source) else {
                continue;
            };
            let target = doc.eval_image_stage_with(&node.id, features);
            let Ok(walk) = stage_walk(&stages, target.as_deref()) else {
                continue;
            };
            let args = crate::world::build_args(doc, world, scheme, &node.id, features);
            let plan = match DockerfileParser::dev_stage(&stages, target.as_deref(), &args) {
                Ok(Some((_, context_dest))) => Plan::Mount {
                    rel,
                    context: paths.context,
                    context_dest,
                    refusal: refusal(
                        &node.id,
                        project,
                        &paths.dockerfile,
                        &stages[walk.end],
                        walk.end,
                    ),
                },
                Ok(None) => Plan::Refuse(refusal(
                    &node.id,
                    project,
                    &paths.dockerfile,
                    &stages[walk.end],
                    walk.end,
                )),
                Err(_) => continue,
            };
            plans.insert(node.id.clone(), plan);
        }
        Self { plans }
    }

    /// Refuses a dev boot before any pod launches when any active Dockerfile-built image runs
    /// from `/` or builds from outside the checkout, whether or not one of its services is declared.
    pub(super) fn preflight(&self) -> Result<(), String> {
        for plan in self.plans.values() {
            if let Plan::Refuse(message) = plan {
                return Err(message.clone());
            }
        }
        Ok(())
    }

    /// The live mount for one image, derived from the image's own built `WORKDIR`.
    ///
    /// An absent plan is image copy (pulled image, `-F -dev`, or a build error the builder owns).
    /// A built workdir that is not an absolute live directory, or one the checkout bind does not
    /// expose and no overlay could carry, fails closed with the same one-line refusal.
    pub(super) fn dev_for(
        &self,
        image: &str,
        built: &ImageHead,
    ) -> Result<Option<DevMount>, String> {
        let (rel, context, context_dest, refusal) = match self.plans.get(image) {
            None => return Ok(None),
            Some(Plan::Refuse(message)) => return Err(message.clone()),
            Some(Plan::Mount {
                rel,
                context,
                context_dest,
                refusal,
            }) => (rel, context, context_dest.as_deref(), refusal),
        };
        let workdir = normalize(&built.workdir);
        if !workdir.starts_with('/') || workdir == "/" {
            return Err(refusal.clone());
        }
        let exposed = exposed_at(rel);
        let overlays = overlay_destinations(&workdir, context_dest, &exposed);
        if overlays.is_empty() && !exposed_by_checkout(&workdir, &exposed) {
            return Err(refusal.clone());
        }
        Ok(Some(DevMount {
            image: image.to_owned(),
            workdir,
            context: context.clone(),
            context_rel: rel.clone(),
            overlays,
        }))
    }
}

/// Container directories the live context overlays: the stage `WORKDIR` unless the checkout bind
/// already shows the context there, then the whole-context `COPY` destination when it is a
/// distinct, absolute, non-root path the checkout bind does not show. `exposed` is where the
/// checkout bind shows this context (`/project` for the root). Trailing slashes are normalised,
/// order is stable, duplicates are dropped, and relative/empty paths and `/` are never targets.
fn overlay_destinations(workdir: &str, context_dest: Option<&str>, exposed: &str) -> Vec<String> {
    let workdir = normalize(workdir);
    let mut overlays = Vec::new();
    if live_destination(&workdir) && !exposed_by_checkout(&workdir, exposed) {
        overlays.push(workdir.clone());
    }
    if let Some(dest) = context_dest.map(normalize)
        && live_destination(&dest)
        && dest != workdir
        && !exposed_by_checkout(&dest, exposed)
        && !overlays.contains(&dest)
    {
        overlays.push(dest);
    }
    overlays
}

/// The pod path the checkout bind shows a build context at: `/project` for the root context, and
/// `/project/<rel>` for a subfolder.
fn exposed_at(rel: &str) -> String {
    if rel.is_empty() {
        CHECKOUT.to_owned()
    } else {
        format!("{CHECKOUT}/{rel}")
    }
}

/// Whether the checkout bind already shows the live context at `path`: the exposed directory
/// itself or anything beneath it.
fn exposed_by_checkout(path: &str, exposed: &str) -> bool {
    strip_dir(path, exposed).is_some()
}

/// The build context relative to the checkout root: `""` for the root, `api` for `./api`. `None`
/// when the context is not a normalized descendant of the checkout, which is never mounted.
fn relative_context(project: &Path, context: &Path) -> Option<String> {
    let rel = context.strip_prefix(project).ok()?;
    let mut parts = Vec::new();
    for part in rel.components() {
        match part {
            Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.join("/"))
}

fn live_destination(path: &str) -> bool {
    path.starts_with('/') && path != "/"
}

/// `path` under `dir`, as a relative remainder (`""` for `dir` itself); `None` for a sibling or a
/// string-only prefix such as `dir_old`.
pub(super) fn strip_dir<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(dir)?;
    if rest.is_empty() {
        Some("")
    } else {
        rest.strip_prefix('/')
    }
}

fn under(base: &Path, inside: &str) -> PathBuf {
    if inside.is_empty() {
        base.to_path_buf()
    } else {
        base.join(inside)
    }
}

/// One spelling for comparisons and `/project` checks: absolute paths carry no trailing slash.
fn normalize(path: &str) -> String {
    if !path.starts_with('/') {
        return path.to_owned();
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// One line naming the image, project-relative Dockerfile, and stage, plus the only way forward.
fn refusal(image: &str, project: &Path, dockerfile: &Path, stage: &Stage, index: usize) -> String {
    let dockerfile = dockerfile.strip_prefix(project).unwrap_or(dockerfile);
    let stage = stage
        .alias
        .clone()
        .unwrap_or_else(|| format!("stage {}", index + 1));
    format!(
        "dev image `{image}` (`{}`, `{stage}`) has no WORKDIR (runs from `/`)\nnext: set WORKDIR to the directory that holds the copied context (e.g. WORKDIR /app) in the dev stage",
        dockerfile.display()
    )
}

/// One line naming an image whose build context lies outside the checkout, plus its only remedy.
fn outside_checkout(image: &str) -> String {
    format!(
        "dev image `{image}` has a build context outside the checkout\nnext: keep the image directory inside the project or run with -F -dev"
    )
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{DevMount, host_path, overlay_destinations, relative_context};

    fn mount(workdir: &str, rel: &str, context: &str, overlays: &[&str]) -> DevMount {
        DevMount {
            image: "api".to_owned(),
            workdir: workdir.to_owned(),
            context: PathBuf::from(context),
            context_rel: rel.to_owned(),
            overlays: overlays.iter().map(|dest| (*dest).to_owned()).collect(),
        }
    }

    /// A root context's checkout bind already shows `/project`, so only paths beside it overlay.
    #[test]
    fn the_root_context_keeps_the_checkout_bind_under_project() {
        assert_eq!(
            overlay_destinations("/app", Some("/srv"), "/project"),
            ["/app".to_owned(), "/srv".to_owned()]
        );
        assert_eq!(
            overlay_destinations("/app", Some("/app"), "/project"),
            ["/app".to_owned()]
        );
        assert_eq!(
            overlay_destinations("/app", Some("/"), "/project"),
            ["/app".to_owned()]
        );
        assert_eq!(
            overlay_destinations("/project/ai", Some("/srv"), "/project"),
            ["/srv".to_owned()]
        );
        assert!(overlay_destinations("/project", None, "/project").is_empty());
    }

    /// A subfolder context is overlaid at its `WORKDIR` even under `/project`, except where the
    /// checkout bind already shows the context itself (`/project/api`) or beneath it.
    #[test]
    fn a_subfolder_context_is_overlaid_at_its_workdir_even_under_project() {
        assert_eq!(
            overlay_destinations("/project", None, "/project/api"),
            ["/project".to_owned()]
        );
        assert!(overlay_destinations("/project/api", None, "/project/api").is_empty());
        assert!(overlay_destinations("/project/api/src", None, "/project/api").is_empty());
        assert_eq!(
            overlay_destinations("/project/apix", None, "/project/api"),
            ["/project/apix".to_owned()],
            "a string prefix is a sibling, not the context"
        );
    }

    #[test]
    fn trailing_slashes_relative_and_root_destinations_never_duplicate_or_escape() {
        assert_eq!(
            overlay_destinations("/app/", Some("/app"), "/project"),
            ["/app".to_owned()]
        );
        assert_eq!(
            overlay_destinations("/app", Some("/srv/"), "/project"),
            ["/app".to_owned(), "/srv".to_owned()]
        );
        assert!(overlay_destinations("app", Some("srv"), "/project").is_empty());
        assert_eq!(
            overlay_destinations("/app", Some(""), "/project"),
            ["/app".to_owned()]
        );
    }

    /// A subfolder context's lockfile directory installs at the context's pod path.
    #[test]
    fn a_subfolder_context_moves_its_node_install_to_the_context_pod_path() {
        let api = mount("/project", "api", "/var/tmp/demo/api", &["/project"]);
        assert_eq!(
            api.pod_node_target("api"),
            Ok("/project/node_modules".to_owned())
        );
        assert_eq!(
            api.pod_node_target("api/packages/web"),
            Ok("/project/packages/web/node_modules".to_owned())
        );
    }

    /// A lockfile above a subfolder context that an overlay hides has no pod path: its install would
    /// land inside the context, so it is refused with one line and a `next:` remedy.
    #[test]
    fn a_lockfile_above_a_hidden_context_is_refused_with_its_remedy() {
        let api = mount("/project", "api", "/var/tmp/demo/api", &["/project"]);
        let error = api
            .pod_node_target(".")
            .expect_err("a root lockfile under a hidden context has no pod path");
        assert_eq!(
            error.lines().count(),
            2,
            "one line + one `next:` line: {error}"
        );
        assert!(
            error.contains("node install in `.` sits above image `api`'s build context `api`"),
            "{error}"
        );
        assert!(
            error.contains("\nnext: move the lockfile into `api`"),
            "{error}"
        );
        assert!(
            api.pod_node_target("packages/other").is_err(),
            "any lockfile outside the context is refused the same way"
        );
    }

    /// Without an overlay over the checkout path, a lockfile above the context keeps its checkout
    /// path: the checkout bind still shows it, so nothing hides it.
    #[test]
    fn a_lockfile_above_an_exposed_context_keeps_the_checkout_path() {
        let exposed = mount("/project/api", "api", "/var/tmp/demo/api", &[]);
        assert_eq!(
            exposed.pod_node_target("."),
            Ok("/project/node_modules".to_owned())
        );
        assert_eq!(
            exposed.pod_node_target("api"),
            Ok("/project/api/node_modules".to_owned())
        );
    }

    #[test]
    fn a_root_context_keeps_the_checkout_path_for_every_lockdir() {
        let root = mount("/project", "", "/var/tmp/demo", &[]);
        assert_eq!(
            root.pod_node_target("front"),
            Ok("/project/front/node_modules".to_owned())
        );
        assert_eq!(
            root.pod_node_target("."),
            Ok("/project/node_modules".to_owned())
        );
        assert_eq!(
            super::node_target(None, "front"),
            Ok("/project/front/node_modules".to_owned()),
            "a non-dev world keeps the checkout path too"
        );
    }

    /// A pod path maps to the context it shows, or to the checkout beneath the bind; a root context
    /// maps only the checkout, exactly as it always did.
    #[test]
    fn a_pod_path_maps_to_the_context_it_shows_or_the_checkout_beneath_it() {
        let project = Path::new("/var/tmp/demo");
        let api = mount("/project", "api", "/var/tmp/demo/api", &["/project"]);
        assert_eq!(
            host_path(Some(&api), project, "/project/node_modules"),
            Some(PathBuf::from("/var/tmp/demo/api/node_modules"))
        );
        assert_eq!(
            host_path(Some(&api), project, "/project"),
            Some(PathBuf::from("/var/tmp/demo/api"))
        );
        let root = mount("/project", "", "/var/tmp/demo", &[]);
        assert_eq!(
            host_path(Some(&root), project, "/project/front"),
            Some(PathBuf::from("/var/tmp/demo/front"))
        );
        assert_eq!(
            host_path(Some(&root), project, "/app"),
            None,
            "a root context never backs a path the checkout does not show"
        );
        assert_eq!(
            host_path(None, project, "/project/front"),
            Some(PathBuf::from("/var/tmp/demo/front")),
            "a non-dev world still maps the checkout bind"
        );
    }

    /// A build context is a normalized descendant of the checkout or it is not mounted at all.
    #[test]
    fn a_context_outside_the_checkout_or_with_parent_steps_has_no_relative_path() {
        let project = Path::new("/var/tmp/demo");
        assert_eq!(
            relative_context(project, Path::new("/var/tmp/demo")),
            Some(String::new())
        );
        assert_eq!(
            relative_context(project, Path::new("/var/tmp/demo/./api/")),
            Some("api".to_owned())
        );
        assert_eq!(
            relative_context(project, Path::new("/var/tmp/demo/api/packages/web")),
            Some("api/packages/web".to_owned())
        );
        assert_eq!(
            relative_context(project, Path::new("/var/tmp/other/api")),
            None
        );
        assert_eq!(
            relative_context(project, Path::new("/var/tmp/demo/../other")),
            None
        );
        assert_eq!(
            relative_context(project, Path::new("/var/tmp/demo/api/../../x")),
            None
        );
    }
}
