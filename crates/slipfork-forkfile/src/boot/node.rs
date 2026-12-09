//! The `node` pod contract: the world-owned `node_modules` every dev pod overmounts over its
//! checkout's, the marker files that prove an install really landed, and the store-level cache every
//! node pod of that image shares.

use super::PrequelTool;

/// The fixed in-pod path of the store-level package-manager caches. Bound read-write from
/// `<store>/cache/node` in every dev pod that runs a node install.
pub const NODE_CACHE_DIR: &str = "/opt/slipfork/cache/node";

/// The package-manager environment every node pod of a dev world pins. Stores and caches live in the
/// store-level cache, never in a pod's ephemeral `$HOME`. The import method is explicit so pnpm
/// never falls back to a silent hardlink attempt.
pub const NODE_POD_ENV: &[(&str, &str)] = &[
    ("PNPM_CONFIG_STORE_DIR", "/opt/slipfork/cache/node/pnpm"),
    ("PNPM_CONFIG_PACKAGE_IMPORT_METHOD", "copy"),
    ("npm_config_cache", "/opt/slipfork/cache/node/npm"),
    ("YARN_CACHE_FOLDER", "/opt/slipfork/cache/node/yarn"),
    ("BUN_INSTALL_CACHE_DIR", "/opt/slipfork/cache/node/bun"),
];

/// The in-pod path of the checkout a dev world binds. Every overmount lives under it.
const CHECKOUT_DIR: &str = "/project";

/// One package manager whose install fills a `node_modules` a dev pod overmounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeTool {
    /// The `@` tool name (`pnpm`, `npm`, `yarn`, `bun`).
    pub name: &'static str,
    /// Files the manager leaves in `node_modules` once an install completed; any one present proves
    /// it. Empty when the manager leaves none, and then a non-empty directory is the proof.
    pub markers: &'static [&'static str],
}

/// The node package managers, in the order `specs/03` documents them.
pub const NODE_TOOLS: &[NodeTool] = &[
    NodeTool {
        name: "pnpm",
        markers: &[".modules.yaml"],
    },
    NodeTool {
        name: "npm",
        markers: &[".package-lock.json"],
    },
    NodeTool {
        name: "yarn",
        markers: &[".yarn-state.yml", ".yarn-integrity"],
    },
    NodeTool {
        name: "bun",
        markers: &[],
    },
];

/// The files a node install reads beside its lockfile, whose bytes its stamp covers: the package
/// manifest, the workspace file that carries settings such as `allowBuilds`, and the `.npmrc` that
/// carries registry and auth settings. An edit to any one of them alone must re-run the install.
pub(crate) const NODE_MANIFESTS: &[&str] = &["package.json", "pnpm-workspace.yaml", ".npmrc"];

/// The workspace file a lockfile directory declares its packages in, given the text of its
/// `pnpm-workspace.yaml` and `package.json` (`None` when a file is absent). `None` is a plain project.
pub fn declared_workspace(
    pnpm_workspace: Option<&str>,
    package_json: Option<&str>,
) -> Option<&'static str> {
    if pnpm_workspace.is_some_and(pnpm_workspace_lists_packages) {
        return Some("pnpm-workspace.yaml");
    }
    if package_json.is_some_and(package_json_declares_workspaces) {
        return Some("package.json");
    }
    None
}

/// Whether a `pnpm-workspace.yaml` lists workspace packages: a non-empty top-level `packages`
/// sequence. A file that carries only settings such as `allowBuilds` is not a workspace.
pub fn pnpm_workspace_lists_packages(text: &str) -> bool {
    let Ok(value) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(text) else {
        return false;
    };
    value
        .get("packages")
        .and_then(serde_yaml_ng::Value::as_sequence)
        .is_some_and(|packages| !packages.is_empty())
}

/// Whether a `package.json` declares npm, yarn or bun workspaces: a non-empty `workspaces` array, or a
/// `workspaces` object whose `packages` array is non-empty.
pub fn package_json_declares_workspaces(text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    match value.get("workspaces") {
        Some(serde_json::Value::Array(entries)) => !entries.is_empty(),
        Some(serde_json::Value::Object(map)) => map
            .get("packages")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|entries| !entries.is_empty()),
        _ => false,
    }
}

/// The node tool named `name`, when it is one.
#[must_use]
pub fn node_tool(name: &str) -> Option<&'static NodeTool> {
    NODE_TOOLS.iter().find(|tool| tool.name == name)
}

/// The node tool whose install command `command` is (`pnpm install`, `npm install`, ...), when the
/// command is one. Other setup commands, including `uv sync`, never match.
#[must_use]
pub fn node_tool_for_command(command: &str) -> Option<&'static NodeTool> {
    NODE_TOOLS
        .iter()
        .find(|tool| PrequelTool::lookup(tool.name).is_some_and(|row| row.install == command))
}

/// The in-pod path of the overmount for the install whose lockfile sits in `lockdir`, a
/// root-relative directory (`.` for the checkout root). The path is the same one the host uses
/// under the checkout, so Node resolution and `node_modules/.bin` need no rewriting.
#[must_use]
pub fn node_mount_target(lockdir: &str) -> String {
    let relative = lockdir.trim_matches('/');
    if relative.is_empty() || relative == "." {
        format!("{CHECKOUT_DIR}/node_modules")
    } else {
        format!("{CHECKOUT_DIR}/{relative}/node_modules")
    }
}

/// The world-owned env directory name of `image`'s install in `lockdir`: `<image>.node` at the root,
/// `<image>.node.<lockdir>` below it. The lockdir is escaped injectively: `%` becomes `%25`, `.`
/// becomes `%2e`, and `/` becomes `.`, so `a/b` and `a.b` never name the same env. Image ids never
/// hold a `.`, so no image's own `uv` env (named by the bare image id) can collide with it.
#[must_use]
pub fn node_env_name(image: &str, lockdir: &str) -> String {
    let relative = lockdir.trim_matches('/');
    if relative.is_empty() || relative == "." {
        format!("{image}.node")
    } else {
        let escaped = relative.replace('%', "%25").replace('.', "%2e");
        format!("{image}.node.{}", escaped.replace('/', "."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pnpm_file_is_a_workspace_only_when_it_lists_packages() {
        assert!(pnpm_workspace_lists_packages(
            "packages:\n  - 'packages/*'\n"
        ));
        assert!(pnpm_workspace_lists_packages(
            "packages: ['packages/*']\nallowBuilds:\n  esbuild: true\n"
        ));
        assert!(
            !pnpm_workspace_lists_packages("allowBuilds:\n  esbuild: true\n"),
            "settings alone are not a workspace"
        );
        assert!(!pnpm_workspace_lists_packages("packages: []\n"));
        assert!(!pnpm_workspace_lists_packages(""));
        assert!(
            !pnpm_workspace_lists_packages("packages: [\n"),
            "an unparsable file is not a workspace"
        );
    }

    #[test]
    fn a_package_json_is_a_workspace_with_workspace_entries() {
        assert!(package_json_declares_workspaces(
            r#"{"name":"root","workspaces":["packages/*"]}"#
        ));
        assert!(package_json_declares_workspaces(
            r#"{"workspaces":{"packages":["apps/*"]}}"#
        ));
        assert!(!package_json_declares_workspaces(r#"{"workspaces":[]}"#));
        assert!(!package_json_declares_workspaces(
            r#"{"workspaces":{"nohoist":["x"]}}"#
        ));
        assert!(!package_json_declares_workspaces(
            r#"{"name":"front","private":true}"#
        ));
        assert!(!package_json_declares_workspaces("not json"));
    }

    #[test]
    fn the_declared_workspace_names_the_file_that_declares_it() {
        assert_eq!(
            declared_workspace(Some("packages:\n  - 'p/*'\n"), None),
            Some("pnpm-workspace.yaml")
        );
        assert_eq!(
            declared_workspace(None, Some(r#"{"workspaces":["p/*"]}"#)),
            Some("package.json")
        );
        assert_eq!(
            declared_workspace(
                Some("allowBuilds:\n  esbuild: true\n"),
                Some(r#"{"name":"front"}"#)
            ),
            None
        );
        assert_eq!(declared_workspace(None, None), None);
    }

    #[test]
    fn the_overmount_sits_at_the_checkout_path_of_its_lockfile_directory() {
        assert_eq!(node_mount_target("."), "/project/node_modules");
        assert_eq!(node_mount_target(""), "/project/node_modules");
        assert_eq!(node_mount_target("front"), "/project/front/node_modules");
        assert_eq!(
            node_mount_target("packages/web"),
            "/project/packages/web/node_modules"
        );
    }

    #[test]
    fn the_env_name_is_one_path_component_that_no_uv_env_can_take() {
        assert_eq!(node_env_name("app", "."), "app.node");
        assert_eq!(node_env_name("app", "front"), "app.node.front");
        assert_eq!(
            node_env_name("app", "packages/web"),
            "app.node.packages.web"
        );
        for lockdir in [".", "front", "packages/web"] {
            let name = node_env_name("app", lockdir);
            assert!(
                !name.contains('/') && name != "app",
                "`{name}` is one component"
            );
        }
    }

    /// A dotted lockdir and a nested one never share an env, and neither does a literal `%` name.
    #[test]
    fn a_dotted_lockdir_and_a_nested_one_never_share_an_env() {
        let nested = node_env_name("app", "a/b");
        let dotted = node_env_name("app", "a.b");
        assert_ne!(nested, dotted, "`a/b` and `a.b` must name different envs");
        assert_ne!(node_env_name("app", "a%2eb"), dotted);
        assert_eq!(nested, "app.node.a.b");
        assert_eq!(dotted, "app.node.a%2eb");
        for lockdir in ["a/b", "a.b", "a%2eb", "a..b", "a/.b", "front"] {
            let name = node_env_name("app", lockdir);
            assert!(
                !name.contains('/') && name.starts_with("app.node"),
                "`{name}`"
            );
        }
    }

    #[test]
    fn only_the_node_install_commands_select_a_node_tool() {
        assert_eq!(
            node_tool_for_command("pnpm install").map(|t| t.name),
            Some("pnpm")
        );
        assert_eq!(
            node_tool_for_command("npm install").map(|t| t.name),
            Some("npm")
        );
        assert_eq!(
            node_tool_for_command("bun install").map(|t| t.name),
            Some("bun")
        );
        assert!(node_tool_for_command("uv sync").is_none());
        assert!(node_tool_for_command("pnpm install --frozen-lockfile").is_none());
    }

    /// Every node pod's cache variable points inside the one store-level cache the runtime binds.
    #[test]
    fn every_cache_variable_lives_under_the_bound_node_cache() {
        let pins: Vec<(&str, &str)> = NODE_POD_ENV
            .iter()
            .copied()
            .filter(|(_, value)| value.starts_with('/'))
            .collect();
        assert!(!pins.is_empty());
        for (key, value) in pins {
            assert!(
                value.starts_with(&format!("{NODE_CACHE_DIR}/")),
                "{key}={value} must stay under {NODE_CACHE_DIR}"
            );
        }
        assert!(
            NODE_POD_ENV
                .iter()
                .any(|(key, value)| *key == "PNPM_CONFIG_PACKAGE_IMPORT_METHOD" && *value == "copy"),
            "pnpm's import method is pinned explicitly"
        );
    }

    #[test]
    fn a_manager_with_no_marker_is_proven_by_its_directory_alone() {
        assert!(node_tool("bun").is_some_and(|tool| tool.markers.is_empty()));
        assert!(node_tool("pnpm").is_some_and(|tool| tool.markers == [".modules.yaml"]));
    }
}
