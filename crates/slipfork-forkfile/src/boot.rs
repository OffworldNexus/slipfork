//! `@<tool>` auto-prequel synthesis and `when changed(...)` content stamps.
//!
//! Planning is pure data: callers pass the project root, the plan walks up from
//! each `image` directory for workspace-root lockfiles and hashes the matched
//! inputs against per-node stamps. No ambient process state, no globals.

use std::path::{Component, Path, PathBuf};

use crate::ast::Forkfile;
use crate::eval::FeatureSet;

mod uv;
pub use uv::{UV_POD_ENV, UV_PROJECT_VENV, uv_interpreter_mismatch};
mod node;
pub use node::{
    NODE_CACHE_DIR, NODE_POD_ENV, NODE_TOOLS, NodeTool, PNPM_LEGACY_POD_ENV, node_env_name,
    node_mount_target, node_tool, node_tool_for_command, pnpm_store_moved,
};
mod node_workspace;
pub use node_workspace::NodeWorkspace;
mod prequel;
pub use prequel::{DirectBin, PREQUEL_TOOLS, PrequelTool, ToolExec, direct_bin};
mod inputs;
pub use inputs::InputSource;
use inputs::stamp_inputs;
mod planner;
use planner::Planner;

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
    pub fn lock_only_moved<R: InputSource + ?Sized>(&self, root: &R) -> bool {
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
    pub fn is_current<R: InputSource + ?Sized>(&self, root: &R) -> bool {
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
    pub fn settled<R: InputSource + ?Sized>(&self, root: &R) -> Self {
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
pub fn boot_plan_with<R: InputSource + ?Sized>(
    doc: &Forkfile,
    root: &R,
    features: &FeatureSet,
) -> BootPlan {
    Planner::plan(doc, root, features)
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

pub(crate) fn clean(path: &Path) -> PathBuf {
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
