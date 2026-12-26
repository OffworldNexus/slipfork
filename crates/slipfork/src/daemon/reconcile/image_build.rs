//! One declared image's seal: a `from:` pull or a native Dockerfile build.
//!
//! [`ImageBuild`] borrows the loop-invariant values every image of one world build shares, so the
//! per-image call takes only the plan node and its progress attempt.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::Path;

use slipfork_forkfile::FeatureSet;
use slipfork_forkfile::ast::Forkfile;
use slipfork_image::{
    BuildFiles, BuildRequest, NativeImageBuilder, OciPuller, StepTrace, planned_instruction_width,
};
use slipfork_world::{ImageNode, WorldName};

use super::progress::{AttemptFailure, ImageAttempt, ImageSettle};
use super::{diagnosis, pulled_head};
use crate::daemon::image::{now_ms, pull_externals, stray_warning};
use crate::world::{HostEnv, ImageHead};

/// The values one world build's image seal shares across every declared image.
pub(super) struct ImageBuild<'a> {
    pub(super) host: &'a HostEnv,
    pub(super) project: &'a Path,
    pub(super) doc: &'a Forkfile,
    pub(super) features: &'a FeatureSet,
    pub(super) world: &'a WorldName,
    pub(super) arch: &'a str,
    pub(super) puller: &'a OciPuller,
    pub(super) builder: &'a NativeImageBuilder,
}

impl ImageBuild<'_> {
    /// The engine failure the daemon reports. A host that ran out of process slots names its
    /// slots instead of the step's cause, and keeps the raw OS error for `-v`.
    fn engine_failure(&self, message: String, error: &slipfork_image::Error) -> AttemptFailure {
        match crate::host::ProcessSlots::read(self.host).image(error) {
            Some(line) => AttemptFailure::slots(line.message, error, Some(line.runtime)),
            None => AttemptFailure::engine(message, error, None),
        }
    }

    /// Seals one image: a `from:` reference pulls, otherwise its Dockerfile builds natively.
    pub(super) fn build(
        &self,
        node: &ImageNode,
        attempt: &mut ImageAttempt<'_>,
    ) -> Result<(ImageHead, ImageSettle, Option<StepTrace>, usize), AttemptFailure> {
        match &node.from {
            Some(reference) => self.pull(reference, attempt),
            None => self.dockerfile(node, attempt),
        }
    }

    /// The `from:` arm: pulls the reference and seals its head; no build steps run.
    fn pull(
        &self,
        reference: &str,
        attempt: &mut ImageAttempt<'_>,
    ) -> Result<(ImageHead, ImageSettle, Option<StepTrace>, usize), AttemptFailure> {
        let pulled = attempt.pull(self.puller, reference).map_err(|error| {
            self.engine_failure(
                format!("pull `{reference}` failed: {}", error.cause()),
                &error,
            )
        })?;
        let settle = if pulled.cached {
            ImageSettle::Cached
        } else {
            ImageSettle::Pulled
        };
        Ok((pulled_head(pulled, self.arch), settle, None, 0))
    }

    /// The Dockerfile arm: reads the Dockerfile, builds it natively, and seals the built head.
    fn dockerfile(
        &self,
        node: &ImageNode,
        attempt: &mut ImageAttempt<'_>,
    ) -> Result<(ImageHead, ImageSettle, Option<StepTrace>, usize), AttemptFailure> {
        let paths = node.paths(self.project).map_err(|refusal| {
            AttemptFailure::bare(format!("build `{}` refused: {refusal}", node.id))
        })?;
        let dockerfile = paths.read_dockerfile().map_err(|error| {
            AttemptFailure::bare(format!(
                "build `{}` failed: cannot read `{}`: {error}\nnext: create the Dockerfile named by this image, then retry",
                node.id,
                paths.dockerfile.display()
            ))
        })?;
        let context = paths.folder().map_err(|error| {
            AttemptFailure::bare(format!(
                "build `{}` failed: cannot open `{}`: {error}\nnext: create the build context folder named by this image, then retry",
                node.id,
                paths.context.display()
            ))
        })?;
        let files = BuildFiles {
            context,
            dockerfile,
        };
        let args = crate::world::build_args(
            self.doc,
            self.world.as_str(),
            crate::world::INGRESS_SCHEME,
            &node.id,
            self.features,
        );
        let target = self.doc.eval_image_stage_with(&node.id, self.features);
        let request = BuildRequest {
            context: paths.context.clone(),
            dockerfile: paths.dockerfile.clone(),
            args,
            target: target.clone(),
            externals: BTreeMap::new(),
        };
        let width = planned_instruction_width(&files.dockerfile, target.as_deref()).unwrap_or(0);
        let report = attempt
            .events(|log| {
                log.plan_width(width);
                let externals = pull_externals(&files.dockerfile, target.as_deref(), self.puller, log)?;
                self.builder.build_files(
                    &BuildRequest {
                        externals,
                        ..request.clone()
                    },
                    &files,
                    log,
                    now_ms(),
                )
            })
            .map_err(|error| {
                let cause = error.cause();
                let instruction = attempt.instruction();
                let run_id = attempt.run_id().map(str::to_owned);
                match diagnosis::classify(&cause, instruction.as_deref(), run_id.as_deref()) {
                    Some(found) => self.engine_failure(
                        format!(
                            "build `{}` failed: {}\nnext: {}",
                            node.id, found.summary, found.next
                        ),
                        &error,
                    ),
                    None => {
                        let next = run_id.as_deref().map_or_else(
                            || "fix the failing Dockerfile instruction and retry".to_owned(),
                            |id| {
                                format!(
                                    "fix the failing Dockerfile instruction and retry, or run `slipfork logs -r {id}`"
                                )
                            },
                        );
                        self.engine_failure(
                            format!("build `{}` failed: {}\nnext: {next}", node.id, cause),
                            &error,
                        )
                    }
                }
            })?;
        if let Some(warning) = stray_warning(
            &node.id,
            &report.stray_copies,
            self.project,
            &request.context,
        ) {
            attempt.warn(&warning.text, &warning.dockerignore);
        }
        let last = report.last;
        let executed = report.cache_misses;
        let settle = if report.cache_misses == 0 {
            ImageSettle::Cached
        } else {
            ImageSettle::Built(
                NonZeroUsize::new(executed)
                    .expect("built implies at least one executed instruction"),
            )
        };
        let head = ImageHead {
            key: report.key,
            rootfs: report.rootfs,
            inherited_env: report
                .config
                .env
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect(),
            argv: report.config.exec_argv(),
            workdir: report.config.workdir,
            state: settle.as_str().to_owned(),
        };
        Ok((head, settle, last, executed))
    }
}
