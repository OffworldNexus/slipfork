//! Native multi-stage `Dockerfile` evaluation into sealed snapshot nodes.
//!
//! [`NativeImageBuilder::build`] is a thin orchestrator: it parses the `Dockerfile`, plans every
//! content key through [`BuildPlanner`], then asks the world's [`SnapshotStore`] to reconcile one
//! graph per stage. The planner never writes disk; the store owns sealing, reuse, and GC.

mod diagnostics;
mod externals;
mod materialize;
mod rows;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use slipfork_world::{Cache, Node, Observed, SnapshotError, SnapshotStore, WorldEngine};

use crate::Architecture;
use crate::BaseImageBuilder;
use crate::cache_mounts::CacheMounts;
use crate::context::{BuildContext, BuildFiles};
use crate::dockerfile::{DockerfileParser, ImageConfig, Instruction, Stage};
use crate::error::{Error, Result};
use crate::inputs;
use crate::plan::{BuildPlanner, RefResolver, StepTask, stray_host_copies};
use crate::puller::{OciPuller, PulledImage};
use crate::reference::ImageReference;
use crate::runtime::{CrunStepRuntime, StepHost, StepLog};
use crate::step_log::StepPlace;

pub use crate::plan::StepTrace;
pub use externals::{ExternalFrom, ExternalImage, external_references};
pub(crate) use externals::{FromSource, classify_from};

pub(crate) use diagnostics::{at_from, at_line};
use materialize::TaskMaterializer;
use rows::StageRows;

/// Everything one `build` call needs; every path is absolute and caller-injected.
#[derive(Debug, Clone)]
pub struct BuildRequest {
    /// Directory the `Dockerfile` reads from (`COPY`/`ADD` sources).
    pub context: PathBuf,
    /// The `Dockerfile` itself (usually `<context>/Dockerfile`).
    pub dockerfile: PathBuf,
    /// Non-secret, compiler-validated `arg` values.
    pub args: crate::dockerfile::BuildArgs,
    /// Stop after this `AS` stage instead of building the final stage.
    pub target: Option<String>,
    /// Rootfs the composition root pulled for each `COPY --from=<image>` reference, keyed by the
    /// reference exactly as the `Dockerfile` wrote it.
    pub externals: BTreeMap<String, ExternalImage>,
}

/// One finished image plus cache statistics.
#[derive(Debug, Clone)]
pub struct BuildReport {
    /// Sealed rootfs of the target stage.
    pub rootfs: PathBuf,
    /// Content key of the final materialized node.
    pub key: slipfork_world::NodeKey,
    /// Accumulated `ENV`/`WORKDIR`/`USER`/`EXPOSE`/`CMD`/`ENTRYPOINT` metadata.
    pub config: ImageConfig,
    /// Steps served from sealed subvolumes.
    pub cache_hits: usize,
    /// Steps cloned and applied in this run.
    pub cache_misses: usize,
    /// Wall time spent inside the builder.
    pub build_time: Duration,
    /// The last instruction this walk applied; `None` when the `Dockerfile` applied none.
    pub last: Option<StepTrace>,
    /// Manifest digest of the final stage's `FROM` image, when it has one.
    pub base_digest: Option<String>,
    /// Host files a `COPY`/`ADD` copies in that usually stay out of an image, by name; reported
    /// on every build, cached or not, and never excluded.
    pub stray_copies: Vec<String>,
}

/// Declaration-ordered span of stages one build must evaluate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StageWalk {
    /// Index of the last stage to evaluate; its sealed state is the build report's result.
    pub end: usize,
}

/// Resolves real `--target` semantics: stages are evaluated in declaration order, the walk stops
/// after the requested stage, and a targetless build walks through the final stage.
pub fn stage_walk(stages: &[Stage], target: Option<&str>) -> Result<StageWalk> {
    let Some(target) = target else {
        return stages
            .len()
            .checked_sub(1)
            .map(|end| StageWalk { end })
            .ok_or_else(|| Error::UnknownStage {
                name: "final".to_owned(),
            });
    };
    let wanted = target.to_ascii_lowercase();
    stages
        .iter()
        .position(|stage| stage.alias.as_deref() == Some(wanted.as_str()))
        .map(|end| StageWalk { end })
        .ok_or_else(|| Error::UnknownStage {
            name: target.to_owned(),
        })
}

/// The widest instruction keyword in `stages`, so every step row in one image shares an args
/// column. `0` for an empty plan.
#[must_use]
pub fn instruction_width(stages: &[Stage]) -> usize {
    stages
        .iter()
        .flat_map(|stage| &stage.instructions)
        .map(|parsed| parsed.instruction.keyword().chars().count())
        .max()
        .unwrap_or(0)
}

/// The widest instruction keyword in the prefix `target` selects, using the build's own
/// `--target` walk so the caller never re-derives stage semantics.
pub fn planned_instruction_width(source: &str, target: Option<&str>) -> Result<usize> {
    let stages = DockerfileParser::parse(source)?;
    let walk = stage_walk(&stages, target)?;
    Ok(instruction_width(&stages[..=walk.end]))
}

/// Native `Dockerfile` builder behind the [`BaseImageBuilder`] port.
pub struct NativeImageBuilder {
    world: Arc<dyn WorldEngine>,
    puller: OciPuller,
    layout: slipfork_world::StoreLayout,
    architecture: Architecture,
    host: StepHost,
    cache: Cache,
}

impl NativeImageBuilder {
    /// Builds the builder from injected roots, the OCI puller, and host facts.
    #[must_use]
    pub fn new(
        world: Arc<dyn WorldEngine>,
        puller: OciPuller,
        layout: slipfork_world::StoreLayout,
        architecture: Architecture,
        host: StepHost,
    ) -> Self {
        Self {
            world,
            puller,
            layout,
            architecture,
            host,
            cache: Cache::Warm,
        }
    }

    /// Switches reconcile between reuse (`Warm`) and full re-execution (`Cold`).
    #[must_use]
    pub fn with_cache(mut self, cache: Cache) -> Self {
        self.cache = cache;
        self
    }

    /// The architecture every `FROM <image>` is resolved for.
    #[must_use]
    pub const fn architecture(&self) -> Architecture {
        self.architecture
    }

    /// Evaluates `request` from the files its own paths name; see [`Self::build_files`].
    pub fn build(
        &self,
        request: &BuildRequest,
        log: &mut StepLog<'_>,
        now_ms: u64,
    ) -> Result<BuildReport> {
        let files = BuildFiles::open(&request.context, &request.dockerfile)?;
        self.build_files(request, &files, log, now_ms)
    }

    /// Evaluates `request` over the already opened `files`, streaming `RUN` output to `log` and
    /// reusing sealed snapshot nodes. The request's own paths are never read.
    ///
    /// `now_ms` is the caller's wall clock; the build never reads ambient time itself.
    pub fn build_files(
        &self,
        request: &BuildRequest,
        files: &BuildFiles,
        log: &mut StepLog<'_>,
        now_ms: u64,
    ) -> Result<BuildReport> {
        let started = Instant::now();
        let source = files.dockerfile.as_str();
        let stages = DockerfileParser::parse(source)?;
        let walk = stage_walk(&stages, request.target.as_deref())?;
        let walked = &stages[..=walk.end];
        log.plan_width(instruction_width(walked));

        let runtime = CrunStepRuntime::new(self.host.clone());
        if walked
            .iter()
            .flat_map(|stage| &stage.instructions)
            .any(|parsed| matches!(parsed.instruction, Instruction::Run(_)))
        {
            runtime.ensure_crun()?;
        }
        let context = BuildContext::for_walk(&files.context, inputs::needs_context(walked))?;
        let stray_copies = stray_host_copies(&context, walked);
        let resolver = RefResolver::new(
            &self.puller,
            self.layout.images_root(),
            self.cache == Cache::Cold,
        );
        let planned =
            match BuildPlanner::new(request, walked, &context, &resolver, self.architecture)
                .plan(log)
            {
                Ok(planned) => planned,
                Err(error) => {
                    // A planner failure still names its instruction (a `COPY --from` missing stage, an
                    // illegal line): publish that one instruction row and settle it as failed, so the
                    // live view and the run capture both name what the engine rejected.
                    if let Some((place, keyword, args)) = error
                        .line()
                        .and_then(|line| instruction_at(walked, source, line))
                    {
                        log.started(place, keyword, &args);
                        log.failed(Duration::ZERO, error.exit_code());
                    }
                    return Err(error);
                }
            };

        let store = SnapshotStore::new(&self.layout, self.world.as_ref());
        let cache_mounts = CacheMounts::new(self.layout.images_root());
        let materializer = TaskMaterializer {
            world: self.world.as_ref(),
            puller: &self.puller,
            store: &store,
            context: &context,
            owner: self.host.owner(),
            runtime: &runtime,
            cache_mounts: &cache_mounts,
        };
        let log_cell = RefCell::new(log);
        let stash: RefCell<Option<Error>> = RefCell::new(None);
        let tasks = &planned.tasks;
        let mut counted: BTreeSet<slipfork_world::NodeKey> = BTreeSet::new();
        let mut hits = 0usize;
        let mut misses = 0usize;

        for stage in &planned.stages {
            debug_assert_eq!(stage.graph.head(), stage.head);
            let stage_keys: BTreeSet<slipfork_world::NodeKey> = stage.keyed_rows().collect();
            let mut rows = StageRows::default();
            let observer = |node: &Node, observed: Observed| {
                if !stage_keys.contains(&node.key) {
                    return;
                }
                let mut log = log_cell.borrow_mut();
                match observed {
                    Observed::Reused => rows.reused(stage, node.key, &mut log),
                    Observed::Tail { phase } => rows.tail(stage, node.key, phase, &mut log),
                    Observed::Building => rows.building(stage, node.key, &mut log),
                    Observed::Built { timing } => rows.built(node.key, timing, &mut log),
                    Observed::Failed { elapsed } => {
                        let code = stash.borrow().as_ref().and_then(Error::exit_code);
                        rows.failed(node.key, elapsed, code, &mut log);
                    }
                }
            };
            let outcome = store.reconcile_serial(
                &stage.graph,
                self.cache,
                now_ms,
                observer,
                |node, slot, _sink| {
                    let Some(task) = tasks.get(&node.key) else {
                        return Err(SnapshotError::Materialize(format!(
                            "no planned task for node {}",
                            node.key
                        )));
                    };
                    materializer
                        .apply(node, task, slot, &log_cell)
                        .map_err(|error| {
                            let message = error.cause();
                            *stash.borrow_mut() = Some(error);
                            SnapshotError::Materialize(message)
                        })
                },
            );
            match outcome {
                Ok(reconciled) => {
                    for key in &reconciled.built_keys {
                        if is_fs(tasks.get(key)) && counted.insert(*key) {
                            misses += 1;
                        }
                    }
                    for key in &reconciled.reused_keys {
                        if is_fs(tasks.get(key)) && counted.insert(*key) {
                            hits += 1;
                        }
                    }
                    let mut log = log_cell.borrow_mut();
                    stage.flush_metadata(rows.cursor, stage.rows.len(), &mut log);
                }
                Err(failure) => {
                    let code = stash.borrow().as_ref().and_then(Error::exit_code);
                    {
                        let mut log = log_cell.borrow_mut();
                        rows.close_open(Duration::ZERO, code, &mut log);
                    }
                    if let Some(error) = stash.into_inner() {
                        return Err(error);
                    }
                    return Err(Error::StepFailed {
                        line: usize::try_from(failure.line).unwrap_or(usize::MAX),
                        phase: "build",
                        instruction: failure.node.as_hex()[..12].to_owned().into(),
                        message: failure.cause.to_string(),
                        exit_code: None,
                        runtime: None,
                        os_errno: None,
                        next: "fix the failing Dockerfile step and re-run; sealed nodes are reused"
                            .to_owned(),
                    });
                }
            }
        }

        Ok(BuildReport {
            rootfs: store.node_dir(&planned.final_key),
            key: planned.final_key,
            config: planned.final_config,
            cache_hits: hits,
            cache_misses: misses,
            build_time: started.elapsed(),
            last: planned.last,
            base_digest: planned.base_digest,
            stray_copies,
        })
    }
}

impl BaseImageBuilder for NativeImageBuilder {
    fn pull(&self, reference: &ImageReference) -> Result<PulledImage> {
        self.puller.pull(reference)
    }
}

/// Whether `task` is the filesystem kind that counts toward cache hits/misses.
fn is_fs(task: Option<&StepTask>) -> bool {
    matches!(task, Some(StepTask::Fs { .. }))
}

/// The walked instruction starting on `line`, with the `FROM`-first place it occupies.
///
/// A planner failure carries only the `Dockerfile` line; this maps it back onto the same row
/// enumeration the build itself streams, so the rejected instruction can publish its row.
fn instruction_at<'a>(
    walked: &'a [Stage],
    source: &'a str,
    line: usize,
) -> Option<(StepPlace, &'static str, String)> {
    let total = walked
        .iter()
        .map(|stage| 1 + stage.instructions.len())
        .sum();
    let mut index = 0;
    for stage in walked {
        index += 1;
        if stage.line == line {
            let text = source
                .lines()
                .nth(line.checked_sub(1)?)
                .unwrap_or_default()
                .trim();
            let args = text
                .split_once(' ')
                .map_or_else(String::new, |(_, rest)| rest.trim().to_owned());
            return Some((StepPlace::new(index, total, line), "FROM", args));
        }
        for parsed in &stage.instructions {
            index += 1;
            if parsed.line == line {
                return Some((
                    StepPlace::new(index, total, line),
                    parsed.instruction.keyword(),
                    parsed.instruction.command_text(),
                ));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests;
