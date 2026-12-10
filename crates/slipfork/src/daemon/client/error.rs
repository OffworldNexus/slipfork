//! The one typed daemon failure every local verb renders.

use std::fmt;

/// One typed daemon failure; `message` may carry its own trailing `next:` remedy, which every
/// renderer prefers over its call site's generic fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonError {
    pub code: String,
    pub message: String,
    /// Container-runtime plumbing (the raw OS error text), shown only under `-v`.
    pub runtime: Option<String>,
}

impl DaemonError {
    pub(crate) fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            runtime: None,
        }
    }

    /// Attaches the raw OS error text that only `-v` shows.
    #[must_use]
    pub(crate) fn with_runtime(mut self, runtime: impl Into<String>) -> Self {
        self.runtime = Some(runtime.into());
        self
    }
}

impl fmt::Display for DaemonError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for DaemonError {}
