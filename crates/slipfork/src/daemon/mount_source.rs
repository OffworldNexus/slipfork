//! The host mount table as the daemon re-reads it: one injected reader, asked on every request.
//!
//! The composition root builds the reader around `/proc/self/mountinfo`; this type only holds it.
//! A Btrfs mount made after the daemon started therefore decides the next request without a
//! restart, instead of the start-time snapshot deriving a store the mount never provided.

use std::sync::Arc;

use crate::mounts::MountEntry;

/// A re-readable host mount table.
#[derive(Clone)]
pub struct MountSource {
    read: Arc<dyn Fn() -> Vec<MountEntry> + Send + Sync>,
}

impl MountSource {
    /// A source over `read`, which returns the whole mount table each time it is called.
    pub fn new(read: impl Fn() -> Vec<MountEntry> + Send + Sync + 'static) -> Self {
        Self {
            read: Arc::new(read),
        }
    }

    /// The mount table as it is now.
    pub fn read(&self) -> Vec<MountEntry> {
        (self.read)()
    }
}
