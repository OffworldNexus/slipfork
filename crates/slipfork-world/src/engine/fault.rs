//! The lab's crash point inside a fork deletion, inert in every real run.
//!
//! The composition root arms [`DropFault`] from the lab environment, and this crate only acts on the
//! value, so no environment read lives below the entry point. Nothing documents it on the CLI.

use super::BtrfsEngine;
/// A deliberate crash point the lab arms to prove a half-finished deletion resumes.
///
/// The composition root sets it from the lab environment and this crate only acts on the value, so
/// no environment read lives below the entry point. Nothing documents it on the CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropFault {
    /// Abort the process right after a fork's first subvolume is destroyed.
    AbortAfterSubvolume,
}

impl BtrfsEngine {
    /// Arms, or with `None` disarms, the lab crash point of [`DropFault`].
    #[must_use]
    pub fn with_drop_fault(mut self, fault: Option<DropFault>) -> Self {
        self.drop_fault = fault;
        self
    }

    /// Aborts the process when the lab armed [`DropFault::AbortAfterSubvolume`]: a half-destroyed
    /// fork is then left behind exactly as a real crash would leave it.
    pub(super) fn after_subvolume_fault(&self) {
        if self.drop_fault == Some(DropFault::AbortAfterSubvolume) {
            std::process::abort();
        }
    }
}
