//! `@<tool>` auto-prequel synthesis and `when changed(...)` content stamps.
//!
//! Planning is pure data: callers pass the project root, the plan walks up from
//! each `image` directory for workspace-root lockfiles and hashes the matched
//! inputs against per-node stamps. No ambient process state, no globals.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use crate::ast::*;
use crate::eval::FeatureSet;
use crate::gate::each_enabled;

/// The direct-binary rewrite one tool documents in `specs/03`: the subcommand that precedes the
/// installed binary and the project-relative directory that holds its shims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolExec {
    /// The subcommand that precedes the binary (`run` for `uv`, `exec` for node managers).
    pub subcommand: &'static str,
    /// Project-relative directory holding the installed shims.
    pub bin_dir: &'static str,
}

/// One auto-prequel tool, its install command, its workspace-root lockfile, and the direct-bin
/// grammar it supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrequelTool {
    /// The `@` tool name (`uv`, `pnpm`, ...).
    pub name: &'static str,
    /// The deduplicated install command.
    pub install: &'static str,
    /// The lockfile that marks a workspace root.
    pub lockfile: &'static str,
    /// The direct-bin rewrite this tool supports, if `specs/03` documents one.
    pub exec: Option<ToolExec>,
    /// Pod environment the owner pins on every pod of a world that uses this tool. Owner-set, so
    /// a `Forkfile` `env` entry never overrides it.
    pub pod_env: &'static [(&'static str, &'static str)],
}

mod uv;
pub use uv::{UV_POD_ENV, UV_PROJECT_VENV, uv_interpreter_mismatch};
mod node;
pub use node::{
    NODE_CACHE_DIR, NODE_POD_ENV, NODE_TOOLS, NodeTool, node_env_name, node_mount_target,
    node_tool, node_tool_for_command,
};
mod inputs;
use inputs::stamp_inputs;

/// The complete `@<tool>` table, in diagnostic order.
pub const PREQUEL_TOOLS: &[PrequelTool] = &[
    PrequelTool {
        name: "uv",
        install: "uv sync",
        lockfile: "uv.lock",
        exec: Some(ToolExec {
            subcommand: "run",
            bin_dir: "/opt/slipfork/venv/bin",
        }),
        pod_env: UV_POD_ENV,
    },
    PrequelTool {
        name: "poetry",
        install: "poetry install",
        lockfile: "poetry.lock",
        exec: None,
        pod_env: &[],
    },
    PrequelTool {
        name: "pnpm",
        install: "pnpm install",
        lockfile: "pnpm-lock.yaml",
        exec: Some(ToolExec {
            subcommand: "exec",
            bin_dir: "node_modules/.bin",
        }),
        pod_env: &[],
    },
    PrequelTool {
        name: "npm",
        install: "npm install",
        lockfile: "package-lock.json",
        exec: Some(ToolExec {
            subcommand: "exec",
            bin_dir: "node_modules/.bin",
        }),
        pod_env: &[],
    },
    PrequelTool {
        name: "yarn",
        install: "yarn install",
        lockfile: "yarn.lock",
        exec: Some(ToolExec {
            subcommand: "exec",
            bin_dir: "node_modules/.bin",
        }),
        pod_env: &[],
    },
    PrequelTool {
        name: "bun",
        install: "bun install",
        lockfile: "bun.lockb",
        exec: None,
        pod_env: &[],
    },
    PrequelTool {
        name: "composer",
        install: "composer install",
        lockfile: "composer.lock",
        exec: None,
        pod_env: &[],
    },
    PrequelTool {
        name: "bundle",
        install: "bundle install",
        lockfile: "Gemfile.lock",
        exec: None,
        pod_env: &[],
    },
    PrequelTool {
        name: "go",
        install: "go mod download",
        lockfile: "go.sum",
        exec: None,
        pod_env: &[],
    },
    PrequelTool {
        name: "cargo",
        install: "cargo fetch",
        lockfile: "Cargo.lock",
        exec: None,
        pod_env: &[],
    },
];

impl PrequelTool {
    /// Looks a tool up by its `@` name.
    #[must_use]
    pub fn lookup(name: &str) -> Option<&'static Self> {
        PREQUEL_TOOLS.iter().find(|tool| tool.name == name)
    }
}

/// One documented `@<tool> run|exec <bin> …` command split at its installed binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectBin<'a> {
    /// The owning tool row.
    pub tool: &'static PrequelTool,
    /// The direct-bin grammar `self.tool` documents.
    pub exec: ToolExec,
    /// The installed binary token, never starting with `-`.
    pub bin: &'a str,
    /// Verbatim remainder after the binary token, including its leading separator.
    pub rest: &'a str,
}

impl DirectBin<'_> {
    /// The container path of the installed binary under `workdir`.
    #[must_use]
    pub fn program(&self, workdir: &str) -> String {
        format!("{}/{}", self.bin_dir(workdir), self.bin)
    }

    /// The container directory that holds the installed shims. An absolute `bin_dir` (the
    /// world-owned `uv` venv) is container-fixed and never joins the workdir.
    #[must_use]
    pub fn bin_dir(&self, workdir: &str) -> String {
        if self.exec.bin_dir.starts_with('/') {
            self.exec.bin_dir.to_owned()
        } else {
            format!("{workdir}/{}", self.exec.bin_dir)
        }
    }
}

/// Splits a documented `@<tool> run|exec <bin> …` command into its installed binary plus the
/// verbatim remainder.
///
/// This is the **only** tokenizer of the direct-bin grammar: callers never re-scan argv for
/// `run`/`exec`, and tools without a documented `exec` row (`bun`, `poetry`, `cargo`, …) never
/// match.
#[must_use]
pub fn direct_bin(command: &str) -> Option<DirectBin<'_>> {
    let (name, rest) = crate::expr::tool_prefix(command)?;
    let tool = PrequelTool::lookup(name)?;
    let exec = tool.exec?;
    let (sub_start, sub_end) = nth_token(rest, 0)?;
    if &rest[sub_start..sub_end] != exec.subcommand {
        return None;
    }
    let (bin_start, bin_end) = nth_token(rest, 1)?;
    let bin = &rest[bin_start..bin_end];
    if bin.starts_with('-') {
        return None;
    }
    Some(DirectBin {
        tool,
        exec,
        bin,
        rest: &rest[bin_end..],
    })
}

/// Byte range of the `n`-th whitespace-separated token, used to splice a prefix without
/// rewriting the remainder.
fn nth_token(text: &str, n: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut count = 0;
    while index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            return None;
        }
        let start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if count == n {
            return Some((start, index));
        }
        count += 1;
    }
    None
}

/// One deduplicated setup step in the boot DAG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupNode {
    /// Owning image id.
    pub image: String,
    /// Workspace directory, relative to the project root.
    pub directory: PathBuf,
    /// The install/prep command line.
    pub command: String,
    /// The `@<tool>` that produced this node, when it is an auto-prequel.
    pub tool: Option<String>,
    /// Input files (root-relative) whose contents feed the stamp.
    pub patterns: Vec<PathBuf>,
    /// Content hash of `patterns` when the plan was built.
    pub stamp: String,
    /// Content hash of the manifests beside the lockfile when the plan was built: the inputs a
    /// lockfile write never moves, so a change to one is never excused as a setup write.
    pub rest: String,
}

/// The prefix of every setup node's head part.
const SETUP_PART: &str = "setup|";

impl SetupNode {
    /// The head part this node contributes, named by its identity, so a journal entry excuses exactly
    /// this node.
    #[must_use]
    pub fn head_part_key(&self) -> String {
        format!(
            "{SETUP_PART}{}|{}|{}",
            self.image,
            self.directory.display(),
            self.command
        )
    }

    /// Whether `key` names a setup node's head part (see [`SetupNode::head_part_key`]).
    #[must_use]
    pub fn is_setup_part(key: &str) -> bool {
        key.starts_with(SETUP_PART)
    }

    /// Whether only this tool's own lockfile moved since the plan: the node is a tool install whose
    /// sole declared input is that lockfile, and the manifests beside it still hash as planned.
    #[must_use]
    pub fn lock_only_moved(&self, root: &Path) -> bool {
        let [_lockfile] = self.patterns.as_slice() else {
            return false;
        };
        self.tool.is_some()
            && self.rest
                == stamp_of(&stamp_inputs(
                    root,
                    &self.directory,
                    self.tool.as_deref(),
                    &[],
                ))
    }

    /// Whether every input exists and still hashes to this node's stamp.
    ///
    /// Nodes with no patterns are always due, and a missing or unreadable input
    /// can never be current.
    #[must_use]
    pub fn is_current(&self, root: &Path) -> bool {
        if self.patterns.is_empty() {
            return false;
        }
        let inputs = stamp_inputs(root, &self.directory, self.tool.as_deref(), &self.patterns);
        // Only the declared patterns must exist: the optional manifest hashes as absent when missing.
        if inputs[..self.patterns.len()]
            .iter()
            .any(|(_, bytes)| bytes.is_none())
        {
            return false;
        }
        self.stamp == stamp_of(&inputs)
    }

    /// This node with its stamp recomputed from the checkout now: the stamp a fresh plan computes
    /// once the step has run and its lockfile exists. The runtime records this digest, so the next
    /// plan and any fork cloned from this checkout read the install as current.
    #[must_use]
    pub fn settled(&self, root: &Path) -> Self {
        let inputs = stamp_inputs(root, &self.directory, self.tool.as_deref(), &self.patterns);
        Self {
            stamp: stamp_of(&inputs),
            ..self.clone()
        }
    }
}

/// Every deduplicated setup step for one document, in declaration order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BootPlan {
    /// Setup nodes in boot order.
    pub nodes: Vec<SetupNode>,
}

impl BootPlan {
    /// The number of setup nodes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether the document needs no setup step at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

/// Synthesizes the deduplicated `@<tool>` / `when changed(...)` setup nodes under `features`.
#[must_use]
pub fn boot_plan_with(doc: &Forkfile, root: &Path, features: &FeatureSet) -> BootPlan {
    let mut planner = Planner {
        root,
        features,
        seen: BTreeSet::new(),
        nodes: Vec::new(),
    };
    each_enabled(&doc.items.items, features, &mut |item| {
        if let TopItem::Image(image) = item {
            planner.image(image);
        }
    });
    BootPlan {
        nodes: planner.nodes,
    }
}

/// Synthesizes the deduplicated `@<tool>` / `when changed(...)` setup nodes under default features.
#[must_use]
pub fn boot_plan(doc: &Forkfile, root: &Path) -> BootPlan {
    boot_plan_with(doc, root, &doc.default_features())
}

/// Hashes input paths and their contents with a stable FNV-1a 64 mix.
///
/// Pure: the same inputs always produce the same stamp, and any content change
/// produces a different one.
#[must_use]
pub fn stamp_of(inputs: &[(PathBuf, Option<Vec<u8>>)]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for (path, bytes) in inputs {
        hash = mix(hash, path.to_string_lossy().as_bytes());
        match bytes {
            Some(bytes) => hash = mix(hash, bytes),
            None => hash = mix(hash, b"<missing>"),
        }
    }
    format!("{hash:016x}")
}

fn mix(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in (bytes.len() as u64).to_le_bytes().iter().chain(bytes) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

struct Planner<'a> {
    root: &'a Path,
    features: &'a FeatureSet,
    nodes: Vec<SetupNode>,
    seen: BTreeSet<(String, PathBuf, String, Vec<PathBuf>)>,
}

impl Planner<'_> {
    fn image(&mut self, image: &Image) {
        let directory = match &image.source {
            ImageSource::Dir(dir) => clean(Path::new(dir)),
            ImageSource::From(_) => PathBuf::from("."),
        };
        self.image_items(&image.id, &directory, &image.body.items);
    }

    fn image_items(&mut self, image: &str, directory: &Path, items: &[ImageItem]) {
        let features = self.features;
        each_enabled(items, features, &mut |item| {
            self.image_item(image, directory, item);
        });
    }

    fn image_item(&mut self, image: &str, directory: &Path, item: &ImageItem) {
        match item {
            ImageItem::BeforeStart(hook)
            | ImageItem::PreDeploy(hook)
            | ImageItem::PostDeploy(hook)
            | ImageItem::FailedDeploy(hook) => self.hook(image, directory, hook, true),
            ImageItem::Service(service) => {
                self.service_items(image, directory, &service.body.items);
            }
            _ => {}
        }
    }

    fn service_items(&mut self, image: &str, directory: &Path, items: &[ServiceItem]) {
        let features = self.features;
        each_enabled(items, features, &mut |item| {
            self.service_item(image, directory, item);
        });
    }

    fn service_item(&mut self, image: &str, directory: &Path, item: &ServiceItem) {
        match item {
            ServiceItem::BeforeStart(hook)
            | ServiceItem::PreDeploy(hook)
            | ServiceItem::PostDeploy(hook)
            | ServiceItem::FailedDeploy(hook) => self.hook(image, directory, hook, true),
            ServiceItem::Run(hook) => self.hook(image, directory, hook, false),
            _ => {}
        }
    }

    fn hook(&mut self, image: &str, image_dir: &Path, hook: &Hook, always_due: bool) {
        let commands = hook.commands(self.features);
        let changed = hook.when_changed.as_deref().unwrap_or(&[]);
        for command in commands {
            let tool = command
                .tool
                .as_ref()
                .and_then(|tool| PrequelTool::lookup(&tool.name));
            if tool.is_none() && changed.is_empty() && !always_due {
                continue;
            }
            let mut patterns = Vec::new();
            let directory = match tool {
                Some(tool) => {
                    let (directory, lockfile) = workspace_dir(self.root, image_dir, tool.lockfile);
                    patterns.push(lockfile);
                    directory
                }
                None => image_dir.to_path_buf(),
            };
            for pattern in changed {
                patterns.push(clean(&image_dir.join(pattern)));
            }
            patterns.dedup();
            let command = tool.map_or_else(|| command.text(), |tool| tool.install.to_string());
            let stamp = stamp_of(&stamp_inputs(
                self.root,
                &directory,
                tool.map(|tool| tool.name),
                &patterns,
            ));
            let key = (
                image.to_string(),
                directory.clone(),
                command.clone(),
                patterns.clone(),
            );
            if !self.seen.insert(key) {
                continue;
            }
            let rest = stamp_of(&stamp_inputs(
                self.root,
                &directory,
                tool.map(|tool| tool.name),
                &[],
            ));
            self.nodes.push(SetupNode {
                image: image.to_string(),
                directory,
                command,
                tool: tool.map(|tool| tool.name.to_string()),
                patterns,
                stamp,
                rest,
            });
        }
    }
}

/// Walks up from `image_dir` for `lockfile`, returning the workspace directory
/// (root-relative) and the root-relative lockfile path.
fn workspace_dir(root: &Path, image_dir: &Path, lockfile: &str) -> (PathBuf, PathBuf) {
    let start = root.join(image_dir);
    let mut cursor = start.as_path();
    loop {
        if cursor.join(lockfile).is_file() {
            return (
                relative(root, cursor),
                relative(root, &cursor.join(lockfile)),
            );
        }
        if cursor == root {
            break;
        }
        match cursor.parent() {
            Some(parent) => cursor = parent,
            None => break,
        }
    }
    (image_dir.to_path_buf(), clean(&image_dir.join(lockfile)))
}

fn relative(root: &Path, path: &Path) -> PathBuf {
    match path.strip_prefix(root) {
        Ok(rest) if rest.as_os_str().is_empty() => PathBuf::from("."),
        Ok(rest) => rest.to_path_buf(),
        Err(_) => path.to_path_buf(),
    }
}

fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

#[cfg(test)]
mod tests;
