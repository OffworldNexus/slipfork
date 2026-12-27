//! What one checkout projects to, decided once from disk: its `Forkfile` read, compiled and resolved.

use std::fs;
use std::path::Path;

/// What one checkout projects to, decided once from disk by [`Projection::evaluate`].
pub(super) enum Projection {
    /// The checkout directory is gone; its `!` problem is the checkout remedy.
    CheckoutMissing(String),
    /// The checkout has no `Forkfile`: a stopped row is a bare header, a live row names the read.
    ForkfileMissing(String),
    /// The `Forkfile` exists but does not read, compile or load: the one problem a stopped row names.
    Invalid(String),
    /// The `Forkfile` compiled and its `on` features resolved.
    Projected {
        document: Box<slipfork_forkfile::Forkfile>,
        features: Box<slipfork_forkfile::FeatureSet>,
    },
}

impl Projection {
    /// Reads and compiles the project's `Forkfile` once, naming the one honest problem when it
    /// cannot. Every later decision reads this value; nothing re-probes the disk.
    pub(super) fn evaluate(project: &Path, fork: Option<&str>, world: &str) -> Self {
        if !project.is_dir() {
            return Self::CheckoutMissing(crate::ps::checkout_problem(fork, world));
        }
        let path = project.join("Forkfile");
        let source = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) => {
                let problem = format!("Forkfile invalid: cannot read Forkfile: {error}");
                return if error.kind() == std::io::ErrorKind::NotFound {
                    Self::ForkfileMissing(problem)
                } else {
                    Self::Invalid(problem)
                };
            }
        };
        let document = match slipfork_forkfile::compile_in(&source, project) {
            Ok(checked) => *checked.document,
            Err(diagnostics) => return Self::Invalid(diagnostics.refusal_line()),
        };
        match crate::world::features::WorldFeatures::load_resolved(project, &document) {
            Ok(features) => Self::Projected {
                document: Box::new(document),
                features: Box::new(features),
            },
            Err(error) => Self::Invalid(error),
        }
    }

    /// The live row's problem: every state that projects nothing names why.
    pub(super) fn problem(&self) -> Option<&str> {
        match self {
            Self::Projected { .. } => None,
            Self::CheckoutMissing(problem)
            | Self::ForkfileMissing(problem)
            | Self::Invalid(problem) => Some(problem.as_str()),
        }
    }

    /// The stopped row's problem: only a `Forkfile` that is present and cannot project names one.
    pub(super) fn stopped_problem(&self) -> Option<&str> {
        match self {
            Self::Invalid(problem) => Some(problem.as_str()),
            Self::CheckoutMissing(_) | Self::ForkfileMissing(_) | Self::Projected { .. } => None,
        }
    }
}
