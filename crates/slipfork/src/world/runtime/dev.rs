//! Dev-only live mounts: each Dockerfile's target stage decides where its build context is bound.
//!
//! The derivation itself lives in `slipfork-image` (the Dockerfile owner); this module reads those
//! plain answers once per boot, exposes the refusal a dev world must fail closed with, and owns
//! every mapping between a pod path and the host directory behind it.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use slipfork_forkfile::ast::Forkfile;
use slipfork_forkfile::{FeatureSet, node_mount_target};
use slipfork_image::{DockerfileParser, Stage, stage_walk};
use slipfork_world::{ContextRefusal, HeldFolder, ImageNode};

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
    /// The part of `pod` beneath the overlay that holds it, `None` when no overlay does. Nested
    /// overlays back the same context, so the longest destination holding `pod` wins: `/app/src/x`
    /// under `/app` and `/app/src` is the context's `x`, never its `src/x`.
    fn overlay_remainder<'a>(&self, pod: &'a str) -> Option<&'a str> {
        self.overlays
            .iter()
            .filter_map(|dest| strip_dir(pod, dest).map(|inside| (dest.len(), inside)))
            .max_by_key(|&(len, _)| len)
            .map(|(_, inside)| inside)
    }

    /// Whether the live context is a subfolder overlaid at `/project` itself. That overlay is then
    /// all of `/project`, so the checkout bind beneath it is never shown and the pod does not list it.
    pub(super) fn owns_project(&self) -> bool {
        !self.context_rel.is_empty() && self.overlays.iter().any(|dest| dest == CHECKOUT)
    }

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

    /// The in-pod paths that show the live context's root: every overlay, plus the checkout bind's
    /// path for the context unless an overlay hides that path.
    fn context_roots(&self) -> Vec<String> {
        let exposed = self.exposed();
        let mut roots = self.overlays.clone();
        if !roots.iter().any(|dest| strip_dir(&exposed, dest).is_some()) {
            roots.push(exposed);
        }
        roots
    }

    /// The in-pod paths that show the live context's own `.venv`: one per context root.
    fn venv_targets(&self) -> Vec<String> {
        self.context_roots()
            .into_iter()
            .map(|root| format!("{root}/.venv"))
            .collect()
    }

    /// The lockfile directory's remainder inside the live context, `""` at the context root, or
    /// `None` when the lockfile sits above a subfolder context. `lockdir` is checkout-relative
    /// (`.` for the root).
    fn inside_context<'a>(&self, lockdir: &'a str) -> Option<&'a str> {
        let dir = match lockdir.trim_matches('/') {
            "." => "",
            dir => dir,
        };
        if self.context_rel.is_empty() {
            Some(dir)
        } else {
            strip_dir(dir, &self.context_rel)
        }
    }

    /// The in-pod `node_modules` of the install whose lockfile sits in `lockdir`, a
    /// checkout-relative directory (`.` for the root).
    ///
    /// A lockfile inside the context follows the context into the pod: at the overlaid `WORKDIR`
    /// when an overlay shows the context there (`/app` for a root context), at the checkout path
    /// otherwise. Every lockfile of a root context sits inside it. A lockfile above a subfolder
    /// context keeps its checkout path while no overlay hides that path; when one does, the install
    /// would land inside the context, so it is refused with a remedy.
    fn pod_node_target(&self, lockdir: &str) -> Result<String, String> {
        if let Some(inside) = self.inside_context(lockdir) {
            return Ok(node_modules_under(&self.context_at(), inside));
        }
        let checkout = node_mount_target(lockdir);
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

    /// Every in-pod `node_modules` of the install in `lockdir`: [`Self::pod_node_target`] first, then
    /// the same directory under each other context root when the lockfile lies inside the context.
    /// A lockfile above a subfolder context has only its checkout path.
    fn pod_node_targets(&self, lockdir: &str) -> Result<Vec<String>, String> {
        let primary = self.pod_node_target(lockdir)?;
        let Some(inside) = self.inside_context(lockdir) else {
            return Ok(vec![primary]);
        };
        let mut targets = vec![primary];
        for root in self.context_roots() {
            let target = node_modules_under(&root, inside);
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
        Ok(targets)
    }
}

/// `<base>/<inside>/node_modules`, or `<base>/node_modules` when `inside` is the context root.
fn node_modules_under(base: &str, inside: &str) -> String {
    if inside.is_empty() {
        format!("{base}/node_modules")
    } else {
        format!("{base}/{inside}/node_modules")
    }
}

/// Every in-pod `node_modules` of the install whose lockfile sits in `lockdir`, each path a pod
/// reaches the install's tree at. Without a dev mount it is the checkout's own path alone.
pub(super) fn node_targets(dev: Option<&DevMount>, lockdir: &str) -> Result<Vec<String>, String> {
    dev.map_or_else(
        || Ok(vec![node_mount_target(lockdir)]),
        |mount| mount.pod_node_targets(lockdir),
    )
}

/// Every in-pod path the live context's `.venv` shows at, or none without a dev mount: a pod's own
/// env is bound over each so it never reads or writes the host's.
pub(super) fn venv_targets(dev: Option<&DevMount>) -> Vec<String> {
    dev.map(DevMount::venv_targets).unwrap_or_default()
}

/// The host directory an overmount at the in-pod path `pod` covers, created empty when the checkout
/// has none. Fails when no host directory backs `pod` at all.
pub(super) fn overmount_point(
    dev: Option<&DevMount>,
    project: &Path,
    pod: &str,
) -> Result<PathBuf, String> {
    let rel = backing_rel(dev, pod)?;
    HeldFolder::open(project)
        .and_then(|project| project.ensure(&rel))
        .map_err(|error| beneath_refusal(&rel, &error))?;
    Ok(project.join(rel))
}

/// The host directory a venv mask at the in-pod path `pod` covers, or `None` when the checkout has no
/// `.venv` there. Nothing is ever created: a missing `.venv` is simply not masked. Fails when `pod`
/// has no host directory, or when what sits there is a symlink or a file.
pub(super) fn existing_mount_point(
    dev: Option<&DevMount>,
    project: &Path,
    pod: &str,
) -> Result<Option<PathBuf>, String> {
    let rel = backing_rel(dev, pod)?;
    match HeldFolder::open(project).and_then(|project| project.folder(&rel)) {
        Ok(_) => Ok(Some(project.join(rel))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(beneath_refusal(&rel, &error)),
    }
}

/// The project-relative folder an overmount or venv mask at the in-pod path `pod` covers.
fn backing_rel(dev: Option<&DevMount>, pod: &str) -> Result<PathBuf, String> {
    project_rel(dev, pod).ok_or_else(|| {
        format!("no host directory backs `{pod}`\nnext: keep the directory inside the checkout")
    })
}

/// [`host_path`] relative to the project, for an access beneath the project's own descriptor.
fn project_rel(dev: Option<&DevMount>, pod: &str) -> Option<PathBuf> {
    if let Some(mount) = dev
        && let Some(inside) = mount.overlay_remainder(pod)
    {
        return Some(Path::new(&mount.context_rel).join(inside));
    }
    strip_dir(pod, CHECKOUT).map(PathBuf::from)
}

fn beneath_refusal(rel: &Path, error: &std::io::Error) -> String {
    ContextRefusal::of("folder", rel, error).to_string()
}

/// The host directory a pod path resolves to, when this pod has one. An overlay backs its
/// destination and everything beneath it with the live context, resolved through the longest overlay
/// that holds the path so a nested destination never maps to its parent's directory (#230). A root
/// context's overlays sit beside `/project`, never over it; the checkout bind backs `/project` for
/// the rest.
pub(super) fn host_path(dev: Option<&DevMount>, project: &Path, pod: &str) -> Option<PathBuf> {
    if let Some(mount) = dev
        && let Some(inside) = mount.overlay_remainder(pod)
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
    /// The checkout every context is contained in; re-checked at each derivation, not only at boot.
    project: PathBuf,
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
            return Self {
                project: project.to_path_buf(),
                plans,
            };
        }
        for node in images {
            if node.from.is_some() {
                continue;
            }
            let paths = match node.paths(project) {
                Ok(paths) => paths,
                Err(refusal) => {
                    plans.insert(node.id.clone(), Plan::Refuse(refusal.to_string()));
                    continue;
                }
            };
            let Some(rel) = relative_context(project, &paths.context) else {
                plans.insert(node.id.clone(), Plan::Refuse(outside_checkout(&node.id)));
                continue;
            };
            let Ok(source) = paths.read_dockerfile() else {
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
        Self {
            project: project.to_path_buf(),
            plans,
        }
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
        // Every pod, one-off and setup derives its binds here, so the context is contained again at
        // each derivation: a context that is no longer a real folder inside the project is refused.
        HeldFolder::project(&self.project)
            .and_then(|project| project.build_context(Path::new(rel), Path::new("Dockerfile")))
            .map_err(|refusal| refusal.to_string())?;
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
mod tests;
