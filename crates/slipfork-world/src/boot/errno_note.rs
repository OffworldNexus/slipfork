//! The typed side file a supervisor leaves when its boot ran out of process slots.
//!
//! The supervisor's stdout closes before the daemon could learn the errno any other way, and its
//! stderr is text. So the one number crosses as this JSON note, beside the host boot log. The daemon
//! classifies it through `ProcessSlots`, and nothing reads the note's text.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// The raw OS error number of a boot whose spawn ran out of process slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotsErrno {
    /// The `errno` the failing spawn returned.
    pub os_errno: i32,
}

impl SlotsErrno {
    /// Writes this note to `path`, replacing any earlier one.
    pub fn write(&self, path: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        fs::write(path, bytes)
    }

    /// Reads and removes the note at `path`, returning its errno.
    ///
    /// A missing note and a malformed one are both `Ok(None)`. Any other read error is returned, so
    /// the caller can say why the boot has no note. The file is removed in every case, so a later
    /// boot never reads a stale note.
    pub fn take(path: &Path) -> io::Result<Option<i32>> {
        let read = fs::read(path);
        let _ = fs::remove_file(path);
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(serde_json::from_slice::<Self>(&bytes)
            .ok()
            .map(|note| note.os_errno))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::SlotsErrno;

    /// The supervisor writes one typed JSON object; the daemon takes it once, and it is gone after.
    #[test]
    fn the_note_round_trips_through_disk_exactly_once() {
        let dir = TempDir::new_in("/var/tmp").expect("disk-backed note dir");
        let path = dir.path().join("host.boot.errno.json");
        SlotsErrno { os_errno: 11 }
            .write(&path)
            .expect("write the note");
        assert_eq!(
            fs::read_to_string(&path).expect("read the note"),
            r#"{"os_errno":11}"#
        );
        assert_eq!(SlotsErrno::take(&path).expect("take the note"), Some(11));
        assert!(!path.exists(), "taking the note consumes it");
        assert_eq!(
            SlotsErrno::take(&path).expect("a second take"),
            None,
            "a second take finds nothing"
        );
    }

    /// A note that is not the typed object reads as no errno, and it is still removed.
    #[test]
    fn a_malformed_note_reads_as_none_and_is_removed() {
        let dir = TempDir::new_in("/var/tmp").expect("disk-backed note dir");
        let path = dir.path().join("host.boot.errno.json");
        fs::write(&path, "Resource temporarily unavailable (os error 11)\n").expect("seed");
        assert_eq!(SlotsErrno::take(&path).expect("take the note"), None);
        assert!(!path.exists(), "a malformed note is removed too");
    }

    /// A note that cannot be read at all is an error, never the same as a note that was never written.
    #[test]
    fn an_unreadable_note_is_an_error_not_an_absent_one() {
        let dir = TempDir::new_in("/var/tmp").expect("disk-backed note dir");
        let path = dir.path().join("host.boot.errno.json");
        fs::create_dir(&path).expect("a directory where the note should be");
        assert!(SlotsErrno::take(&path).is_err());
        assert_eq!(
            SlotsErrno::take(&dir.path().join("never-written.json")).expect("a missing note"),
            None
        );
    }
}
