//! One reactive world boot DAG: images, resources, deduplicated setup, hooks, services.
//!
//! Planning is pure data: [`world_plan`] walks the checked syntax tree, [`graph`] emits nodes and
//! wires edges, and [`BootScheduler`] releases every node the instant its own upstream edges
//! resolve on an injected `tokio` runtime. Nothing here reads the environment or caches a global.

mod errno_note;
mod graph;
mod plan;
mod schedule;
mod stamp;

pub use errno_note::SlotsErrno;
pub use graph::BootGraph;
pub use plan::{world_plan, world_plan_with};
pub use schedule::{
    BootEvent, BootFailure, BootScheduler, BootState, EventSink, PlanRow, ServiceHealth,
    StepExecutor, StepOutcome, classify_service,
};
pub use stamp::{
    EpochState, PG_STAMP_FILE, StampStore, StepStamp, WORLD_STAMP_FILE, WorldStamp,
    WorldStampStore, epoch_for, plan_epoch, step_digest, write_pg_checkpoint, write_pg_checkpoints,
};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::layout::{ContextRefusal, HeldFolder};
use crate::resources::{ResourceKind, S3Bucket};

/// The kind of work one boot node performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootKind {
    /// Build or pull one `image`.
    Image,
    /// Start one backing resource pod (`postgres`, `valkey`, `s3`).
    Resource,
    /// One deduplicated `@<tool>` / `when changed(...)` / `before-start` step.
    Setup,
    /// A `pre-deploy` or `post-deploy` hook.
    Hook,
    /// One long-running `service` pod.
    Service,
}

impl BootKind {
    /// The one JSON/plan-frame spelling shared by the supervisor and the daemon's `plan` frame.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Resource => "resource",
            Self::Setup => "setup",
            Self::Hook => "hook",
            Self::Service => "service",
        }
    }
}

/// The lifecycle phase of a hook node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookPhase {
    /// Runs right after its image; may be stamped by `when changed(...)`.
    BeforeStart,
    /// Runs after setups and resources, before services.
    PreDeploy,
    /// Runs after every service is up.
    PostDeploy,
    /// Runs only when another node fails.
    FailedDeploy,
}

impl HookPhase {
    /// The `Forkfile` keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BeforeStart => "before-start",
            Self::PreDeploy => "pre-deploy",
            Self::PostDeploy => "post-deploy",
            Self::FailedDeploy => "failed-deploy",
        }
    }
}

/// One `image` declaration and where its rootfs comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageNode {
    /// Image id.
    pub id: String,
    /// Build context, relative to the project root.
    pub directory: PathBuf,
    /// Optional `dockerfile <path>`, relative to `directory`.
    pub dockerfile: Option<PathBuf>,
    /// The `from <ref>` OCI reference instead of a build context.
    pub from: Option<String>,
    /// `Forkfile` line of the `image` keyword.
    pub line: u32,
}

/// The on-disk build context and `Dockerfile` of one image, resolved against the project root.
///
/// Both paths are for display and planning; every read goes through [`Self::folder`] and
/// [`Self::read_dockerfile`], which land in the folders that were checked.
#[derive(Debug, Clone)]
pub struct ImagePaths {
    /// Absolute build-context root, as named by the project path.
    pub context: PathBuf,
    /// Absolute `Dockerfile` path, as named by the project path.
    pub dockerfile: PathBuf,
    project: HeldFolder,
    held: Option<HeldFolder>,
    /// The `Dockerfile`, relative to the project.
    dockerfile_rel: PathBuf,
}

impl ImagePaths {
    /// The held context folder a build reads; `NotFound` while it does not exist.
    pub fn folder(&self) -> std::io::Result<HeldFolder> {
        self.held
            .clone()
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
    }

    /// Reads the `Dockerfile` beneath the held project, refusing a link anywhere on the way.
    pub fn read_dockerfile(&self) -> std::io::Result<String> {
        self.project.read_text(&self.dockerfile_rel)
    }
}

impl ImageNode {
    /// Resolves this image's build context and `Dockerfile`; the single owner of the rule every
    /// builder, stamp, and staleness caller uses. A context that is a symlink, or resolves outside
    /// the project, is refused here, so no caller reads it.
    pub fn paths(&self, project: &Path) -> Result<ImagePaths, ContextRefusal> {
        let file = self.dockerfile_name();
        let root = HeldFolder::project(project)?;
        let held = root.build_context(&self.directory, &file)?;
        let context = project.join(&self.directory);
        Ok(ImagePaths {
            dockerfile: context.join(&file),
            context,
            project: root,
            held,
            dockerfile_rel: self.directory.join(file),
        })
    }

    /// The `Dockerfile`'s path as declared, with no check on the disk. For naming a file in a
    /// message or a progress event only: anything that reads it goes through [`Self::paths`].
    #[must_use]
    pub fn dockerfile_path(&self, project: &Path) -> PathBuf {
        project.join(&self.directory).join(self.dockerfile_name())
    }

    fn dockerfile_name(&self) -> PathBuf {
        self.dockerfile
            .clone()
            .unwrap_or_else(|| PathBuf::from("Dockerfile"))
    }
}

/// One backing-resource declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceNode {
    /// Resource id.
    pub id: String,
    /// Which real backend to start.
    pub resource: ResourceKind,
    /// Declared `version <n>` the image is pinned to; `None` runs the owner's default.
    pub version: Option<String>,
    /// Declared PostgreSQL child databases.
    pub databases: Vec<String>,
    /// Coalesced S3 buckets with private vs `public-read` policies.
    pub buckets: Vec<S3Bucket>,
    /// `Forkfile` line of the declaration.
    pub line: u32,
}

/// One service declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceNode {
    /// Service id (also its pod id).
    pub id: String,
    /// Enclosing image id.
    pub image: String,
    /// Public `port`, when declared.
    pub port: Option<u16>,
    /// Extra world-private `internal_ports`, when declared.
    pub internal_ports: Vec<u16>,
    /// The `run:` command with `$port` resolved, when declared.
    pub command: Option<String>,
    /// `Forkfile` line of the `service` keyword.
    pub line: u32,
}

/// A `failed-deploy` hook kept aside: it runs only when the boot actually fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedHook {
    /// Image or service that owns the hook.
    pub owner: String,
    /// Enclosing image id.
    pub image: String,
    /// The rendered command.
    pub command: String,
    /// `Forkfile` line.
    pub line: u32,
}

/// One node in the world boot DAG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootStep {
    /// What kind of work this node performs.
    pub kind: BootKind,
    /// Enclosing image id, when one applies.
    pub image: Option<String>,
    /// Image or service id the node belongs to.
    pub subject: String,
    /// Hook phase, when this node is a hook.
    pub phase: Option<HookPhase>,
    /// One-line `✓` label with no ANSI styling.
    pub label: String,
    /// Shell command for setup, hook, and service nodes.
    pub command: Option<String>,
    /// Conditional stamp for `@<tool>` / `when changed(...)` steps.
    pub stamp: Option<StepStamp>,
    /// `Forkfile` line used by the `error:`/`next:` output.
    pub line: u32,
    /// Indexes of nodes that must finish first.
    pub deps: Vec<usize>,
    /// Root-relative lockfile directory of a node-tool install (`pnpm install` and kin), which names
    /// the world-owned `node_modules` env it writes. `None` for every other step.
    pub setup_dir: Option<String>,
}

impl BootStep {
    /// Bare node name: the image/resource/service id, the hook's `subject:phase`, or the setup
    /// command. The kind is rendered as its own column, so the name never repeats it.
    #[must_use]
    pub fn node_name(&self) -> String {
        match self.kind {
            BootKind::Image | BootKind::Resource | BootKind::Service => self.subject.clone(),
            BootKind::Setup | BootKind::Hook => match self.phase {
                Some(phase) => format!("{}:{}", self.subject, phase.as_str()),
                None => self.command.clone().unwrap_or_else(|| self.subject.clone()),
            },
        }
    }
}

/// The whole world boot plan, flattened into dependency-indexed steps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorldPlan {
    /// Nodes in declaration order.
    pub steps: Vec<BootStep>,
    /// Hooks that run only after a failure.
    pub failed_deploy: Vec<FailedHook>,
    /// Image declarations in declaration order.
    pub images: Vec<ImageNode>,
    /// Resource declarations in declaration order.
    pub resources: Vec<ResourceNode>,
    /// Service declarations in declaration order.
    pub services: Vec<ServiceNode>,
    /// Upstream edges a node awaits **only** while its stamp is stale.
    ///
    /// `specs/03-under-the-hood.md` §3 rule 2: `pre-deploy` gates on `pg`/`valkey`/`s3` only when
    /// its `world_epoch`/digest is stale; a current stamp releases it (and every service after it)
    /// without waiting for the resources. Keeping the edges here — instead of silently dropping
    /// them — lets [`BootGraph`] still validate cycles over the full conditional DAG.
    pub gated: BTreeMap<usize, Vec<usize>>,
}

impl WorldPlan {
    /// The number of scheduled steps.
    #[must_use]
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    /// Whether the document declares no images, resources, hooks, or services.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// The `failed-deploy` hooks a boot failure at `failed_step` runs, in declaration order: none when
    /// the failing step is an image build (its rootfs never finished), otherwise the failing step's
    /// own image, or every hook when the failing step has no image (a resource) or the index names no
    /// step.
    #[must_use]
    pub fn failed_deploy_for(&self, failed_step: usize) -> Vec<&FailedHook> {
        if self
            .steps
            .get(failed_step)
            .is_some_and(|step| step.kind == BootKind::Image)
        {
            return Vec::new();
        }
        let scope = self
            .steps
            .get(failed_step)
            .and_then(|step| step.image.as_deref());
        self.failed_deploy
            .iter()
            .filter(|hook| scope.is_none_or(|image| hook.image == image))
            .collect()
    }
}
