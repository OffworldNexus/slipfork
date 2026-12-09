//! The world-owned `node_modules` a dev pod overmounts over its checkout's, and the store-level
//! package-manager cache every node pod of that image shares.
//!
//! A dev world binds the live checkout at `/project`, and a root context also at its overlaid
//! `WORKDIR` and whole-context `COPY` destination, so a pod's `pnpm install` would write the host's
//! `node_modules` through any of them. Each node install therefore gets its own world-owned
//! subvolume, bound at every path the context shows over that `node_modules`: pods see their own
//! tree wherever they look, the host's is never read or written by a pod, and every path stays
//! identical for Node resolution.

use std::fs;
use std::path::{Path, PathBuf};

use slipfork_forkfile::{NODE_CACHE_DIR, NODE_POD_ENV, node_env_name, node_tool_for_command};
use slipfork_world::{Bind, BindSource, BootStep, PodEnv, StoreLayout, WorldEngine, WorldName};

use super::WorldRuntime;
use super::dev::{DevMount, node_targets, overmount_point};
use super::helpers::upsert_env;

/// The fix for a node install pnpm refused because a dependency's build script is not allowed. pnpm
/// 12 reads the allowance from `pnpm-workspace.yaml`, and `pnpm approve-builds` lists the packages.
pub(crate) const NODE_BUILD_REMEDY: &str = "allow the build in pnpm-workspace.yaml (`allowBuilds: {<package>: true}`) or run `pnpm approve-builds`, then `slipfork up`";

/// The remedy for a failed node install whose captured tail names pnpm's ignored-builds error, and
/// `None` for every other command or failure. ANSI styling is stripped before matching.
pub(super) fn node_build_remedy(command: &str, tail: &[String]) -> Option<&'static str> {
    let install = node_tool_for_command(command).is_some();
    let refused = tail
        .iter()
        .any(|line| crate::ui::strip(line).contains("ERR_PNPM_IGNORED_BUILDS"));
    (install && refused).then_some(NODE_BUILD_REMEDY)
}

/// Whether a world-owned `node_modules` holds a finished install: one of the manager's markers is
/// present, or, for a manager that leaves none, the directory has an entry. A deleted or emptied
/// env is never finished, so its install runs again.
pub(super) fn node_env_ready(env: &Path, markers: &[&str]) -> bool {
    if markers.is_empty() {
        return fs::read_dir(env).is_ok_and(|mut entries| entries.next().is_some());
    }
    markers.iter().any(|marker| env.join(marker).is_file())
}

/// The idle gate's node check: every node install step in `steps` has a finished env on disk.
/// Steps that install nothing, or that carry no lockfile directory, are ready by definition.
pub(crate) fn node_envs_ready(layout: &StoreLayout, world: &WorldName, steps: &[BootStep]) -> bool {
    steps.iter().all(|step| {
        let (Some(command), Some(image), Some(dir)) = (
            step.command.as_deref(),
            step.image.as_deref(),
            step.setup_dir.as_deref(),
        ) else {
            return true;
        };
        let Some(tool) = node_tool_for_command(command) else {
            return true;
        };
        let env = layout.world_env(world, &node_env_name(image, dir));
        node_env_ready(&env, tool.markers)
    })
}

/// One overmount a pod of an image gets: an in-pod path of a lockfile directory's `node_modules`
/// and the host subvolume that backs it. Path arithmetic only; nothing is created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeMount {
    /// The in-pod `node_modules` path: the checkout's own, or a path the build context shows.
    pub(crate) target: String,
    /// The world-owned `envs/<world>/<image>.node…` subvolume that backs it.
    pub(crate) env: PathBuf,
}

/// The `(image, lockdir)` pairs the plan installs a node tool into, in plan order, once each. Only
/// a node install step carries a lockfile directory, so every other step is skipped.
pub(super) fn node_install_dirs(steps: &[BootStep]) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for step in steps {
        let (Some(image), Some(dir), Some(command)) = (
            step.image.as_deref(),
            step.setup_dir.as_deref(),
            step.command.as_deref(),
        ) else {
            continue;
        };
        if slipfork_forkfile::node_tool_for_command(command).is_none() {
            continue;
        }
        let pair = (image.to_owned(), dir.to_owned());
        if !pairs.contains(&pair) {
            pairs.push(pair);
        }
    }
    pairs
}

/// Refuses a dev world whose node install sits in a workspace root (#229). Each package of a workspace
/// keeps its own `node_modules` beside the host's, and no overmount covers those, so a pod would read
/// and write the host's tree through them. Only the lockdirs' manifests are read, before anything runs.
pub(super) fn refuse_workspace_installs(
    project: &Path,
    dirs: &[(String, String)],
) -> Result<(), String> {
    for (_, lockdir) in dirs {
        let dir = project.join(lockdir);
        let pnpm = read_manifest(&dir.join("pnpm-workspace.yaml"))?;
        let package = read_manifest(&dir.join("package.json"))?;
        if let Some(file) =
            slipfork_forkfile::declared_workspace(pnpm.as_deref(), package.as_deref())
        {
            return Err(format!(
                "node install in `{lockdir}` is a workspace (`{}` declares its packages), so its per-package `node_modules` would be shared with the host checkout\nnext: keep each package in its own lockfile directory with no workspace file, or run with `-F -dev`",
                Path::new(lockdir).join(file).display()
            ));
        }
    }
    Ok(())
}

/// The text of a manifest beside a lockfile, `None` when the file is absent.
fn read_manifest(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "read `{}`: {error}\nnext: make the manifest readable, then run `slipfork up`",
            path.display()
        )),
    }
}

/// The `NODE_POD_ENV` entries a node pod pins, owner-set so no `Forkfile` `env` entry overrides them.
pub(super) fn node_pod_env() -> Vec<PodEnv> {
    NODE_POD_ENV
        .iter()
        .map(|(key, value)| PodEnv::new(key, value))
        .collect()
}

impl WorldRuntime {
    /// Whether `image` has at least one node install this dev world overmounts.
    pub(super) fn has_node(&self, image: Option<&str>) -> bool {
        image.is_some_and(|image| self.node_dirs.iter().any(|(owner, _)| owner == image))
    }

    /// The overmounts of `image`'s pods, computed from the plan alone: one per in-pod path of each
    /// install, so a path lookup sees every tree a pod sees. A non-dev world has one per install.
    pub(super) fn node_mounts(
        &self,
        image: Option<&str>,
        dev: Option<&DevMount>,
    ) -> Result<Vec<NodeMount>, String> {
        let Some(image) = image else {
            return Ok(Vec::new());
        };
        let mut mounts = Vec::new();
        for (owner, dir) in self.node_dirs.iter().filter(|(owner, _)| owner == image) {
            let env = self
                .layout
                .world_env(&self.world, &node_env_name(owner, dir));
            for target in node_targets(dev, dir)? {
                mounts.push(NodeMount {
                    target,
                    env: env.clone(),
                });
            }
        }
        Ok(mounts)
    }

    /// The binds `image`'s dev pods get for node: the store-level cache, then one overmount per
    /// in-pod install path, each backed by the same env. Each env subvolume is created here, and a
    /// checkout with no `node_modules` gets an empty mount point, the only thing this ever adds to
    /// the checkout.
    pub(super) fn node_binds(
        &self,
        image: Option<&str>,
        dev: Option<&DevMount>,
    ) -> Result<Vec<Bind>, String> {
        let Some(image) = image else {
            return Ok(Vec::new());
        };
        if !self.has_node(Some(image)) {
            return Ok(Vec::new());
        }
        let cache = self.layout.node_cache();
        fs::create_dir_all(&cache)
            .map_err(|error| format!("create `{}`: {error}", cache.display()))?;
        let mut binds = vec![Bind {
            source: BindSource::Host(cache),
            destination: NODE_CACHE_DIR.to_owned(),
            read_only: false,
        }];
        for (owner, dir) in self.node_dirs.iter().filter(|(owner, _)| owner == image) {
            let env = self
                .engine
                .ensure_env(&self.world, &node_env_name(owner, dir))
                .map_err(|error| error.to_string())?;
            for target in node_targets(dev, dir)? {
                overmount_point(dev, &self.project, &target)?;
                binds.push(Bind {
                    source: BindSource::Host(env.clone()),
                    destination: target,
                    read_only: false,
                });
            }
        }
        Ok(binds)
    }

    /// Pins the node cache environment on a pod of an image that installs node packages.
    pub(super) fn pin_node_env(&self, env: &mut Vec<PodEnv>, image: Option<&str>) {
        if self.has_node(image) {
            upsert_env(env, node_pod_env());
        }
    }
}

/// The host path that backs `container_path` when an overmount covers it. A path under an
/// overmount's `node_modules` resolves inside that env, which is the tree the pod actually sees.
pub(crate) fn overmount_backing(nodes: &[NodeMount], container_path: &str) -> Option<PathBuf> {
    nodes.iter().find_map(|mount| {
        let rest = container_path.strip_prefix(&mount.target)?;
        if rest.is_empty() {
            Some(mount.env.clone())
        } else {
            rest.strip_prefix('/').map(|rest| mount.env.join(rest))
        }
    })
}

/// The host directory of a node tool's shims when an overmount holds that bin directory, given
/// its container path (`<workdir>/node_modules/.bin`). `None` leaves the caller on the host
/// checkout, which is exactly what a pod sees under a directory no overmount covers.
pub(crate) fn overmount_bin_backing(nodes: &[NodeMount], bin_dir: &str) -> Option<PathBuf> {
    let target = bin_dir.strip_suffix("/.bin")?;
    nodes
        .iter()
        .find(|mount| mount.target == target)
        .map(|mount| mount.env.join(".bin"))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{
        NodeMount, node_build_remedy, node_env_ready, overmount_backing, overmount_bin_backing,
    };

    /// A refused build names its own fix, and only for a node install; any other failure keeps the
    /// generic replay remedy. The match survives the terminal styling pods force on pnpm's output.
    #[test]
    fn a_refused_node_build_gets_its_own_remedy_and_nothing_else_does() {
        let refused = vec![
            "\u{1b}[31m ERR_PNPM_IGNORED_BUILDS\u{1b}[0m".to_owned(),
            "Ignored build scripts: esbuild@0.25.12".to_owned(),
        ];
        let remedy = node_build_remedy("pnpm install", &refused).expect("refused build");
        assert!(remedy.contains("allowBuilds"), "{remedy}");
        assert!(remedy.contains("pnpm approve-builds"), "{remedy}");
        assert!(!remedy.contains('\u{1b}'), "plain text only");
        assert!(node_build_remedy("pnpm install", &["exited with 1".to_owned()]).is_none());
        assert!(
            node_build_remedy("npm test", &refused).is_none(),
            "only a node install owns this remedy"
        );
    }

    /// A node env is finished only while its manager's marker is on disk: an emptied, deleted, or
    /// half-written `node_modules` re-installs, while a managed marker-less env counts by content.
    #[test]
    fn a_node_env_is_finished_only_while_its_marker_holds() {
        let root = tempfile::Builder::new()
            .prefix("slipfork-node-ready-")
            .tempdir_in("/var/tmp")
            .expect("disk-backed root");
        let dir = root.path();
        assert!(
            !node_env_ready(dir, &[".modules.yaml"]),
            "an empty env is stale"
        );
        std::fs::write(dir.join("is-odd"), b"pkg").expect("a package, no marker yet");
        assert!(
            !node_env_ready(dir, &[".modules.yaml"]),
            "packages without the marker are an unfinished install"
        );
        std::fs::write(dir.join(".modules.yaml"), b"layoutVersion: 5").expect("marker");
        assert!(node_env_ready(dir, &[".modules.yaml"]));
        assert!(
            !node_env_ready(&dir.join("gone"), &[".modules.yaml"]),
            "a deleted env is stale"
        );
        assert!(
            !node_env_ready(&dir.join("gone"), &[]),
            "a deleted env is stale without a marker"
        );
        assert!(
            node_env_ready(dir, &[]),
            "a marker-less manager is proven by content"
        );
    }

    fn mount(target: &str, env: &str) -> NodeMount {
        NodeMount {
            target: target.to_owned(),
            env: PathBuf::from(env),
        }
    }

    /// A path at or under an overmount resolves inside its env; a sibling path, or a prefix that is
    /// only a string prefix (`node_modules_old`), never does.
    #[test]
    fn a_path_under_an_overmount_resolves_inside_its_env() {
        let nodes = [mount(
            "/project/front/node_modules",
            "/store/envs/w/app.node.front",
        )];
        assert_eq!(
            overmount_backing(&nodes, "/project/front/node_modules"),
            Some(PathBuf::from("/store/envs/w/app.node.front"))
        );
        assert_eq!(
            overmount_backing(&nodes, "/project/front/node_modules/.bin/vite"),
            Some(PathBuf::from("/store/envs/w/app.node.front/.bin/vite"))
        );
        assert_eq!(
            overmount_backing(&nodes, "/project/front/src/main.ts"),
            None
        );
        assert_eq!(
            overmount_backing(&nodes, "/project/front/node_modules_old/x"),
            None
        );
    }

    #[test]
    fn a_bin_dir_maps_only_when_it_is_the_overmounted_node_modules() {
        let nodes = [mount("/project/node_modules", "/store/envs/w/app.node")];
        assert_eq!(
            overmount_bin_backing(&nodes, "/project/node_modules/.bin"),
            Some(PathBuf::from("/store/envs/w/app.node/.bin"))
        );
        assert_eq!(
            overmount_bin_backing(&nodes, "/project/front/node_modules/.bin"),
            None,
            "a bin dir no overmount holds stays on the host, as the pod sees it"
        );
        assert_eq!(overmount_bin_backing(&nodes, "/project/node_modules"), None);
    }
}
