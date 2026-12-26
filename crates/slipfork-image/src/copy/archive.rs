//! The local archive an `ADD` unpacks, opened once beneath the build context.

use std::fs::File;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

use super::{normalize, step_next};
use crate::context::BuildContext;
use crate::error::{Error, Result};

/// One local `ADD` archive, open at its first byte, and the decoder its magic selects.
pub(crate) struct AddArchive {
    file: File,
    shown: PathBuf,
    packing: Packing,
}

#[derive(Clone, Copy)]
enum Packing {
    Plain,
    Gzip,
    Zstd,
}

impl AddArchive {
    /// The archive's own bytes, as stored.
    pub(crate) fn into_file(self) -> File {
        self.file
    }

    /// The tar stream inside the archive.
    pub(super) fn reader(self) -> Result<Box<dyn Read>> {
        Ok(match self.packing {
            Packing::Plain => Box::new(self.file),
            Packing::Gzip => Box::new(flate2::read::GzDecoder::new(self.file)),
            Packing::Zstd => Box::new(
                zstd::stream::read::Decoder::new(self.file)
                    .map_err(|source| Error::io("open", &self.shown, source))?,
            ),
        })
    }
}

/// The archive an `ADD` source is read from straight off disk, or `None` when the source goes through
/// the context walk instead.
///
/// [`super::add_context`] unpacks exactly this file, ignoring `.dockerignore`, and a digest that needs the
/// bytes the builder reads asks here too, so it never refuses what `ADD` builds. A link that stays
/// inside the context is followed; one that leaves it is refused before its target is opened. The
/// one descriptor opened here is probed, hashed and unpacked, so all three see the same file.
pub(crate) fn add_archive(context: &BuildContext, source: &str) -> Result<Option<AddArchive>> {
    let relative = normalize(source);
    let shown = context.shown(Path::new(&relative));
    let mut file = match context.root().linked_file(Path::new(&relative)) {
        Ok(Some(file)) => file,
        Ok(None) => return Ok(None),
        Err(error) if slipfork_world::leaves_folder(&error) => {
            return Err(step_next(
                format!("`ADD {source}` leads outside the build context"),
                "use a real file inside the build context, or a relative link to one, then run `slipfork up`",
            ));
        }
        Err(error) => return Err(Error::io("open", &shown, error)),
    };
    let mut head = Vec::new();
    (&mut file)
        .take(512)
        .read_to_end(&mut head)
        .and_then(|_| file.rewind())
        .map_err(|error| Error::io("read", &shown, error))?;
    let packing = if head.starts_with(&[0x1f, 0x8b]) {
        Packing::Gzip
    } else if head.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        Packing::Zstd
    } else if head.get(257..262) == Some(b"ustar") {
        Packing::Plain
    } else {
        return Ok(None);
    };
    Ok(Some(AddArchive {
        file,
        shown,
        packing,
    }))
}
