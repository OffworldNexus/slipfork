//! Build context walking, `.dockerignore` filtering, and deterministic content hashing.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use slipfork_world::{FORKS_DIR, HeldEntry, HeldFolder, PROJECT_STATE_DIR, STORE_DIR};

use crate::digest::hex;
use crate::error::{Error, Result};
use crate::ignore::Dockerignore;

/// What one build reads from the host, opened once: the held context folder and the `Dockerfile`
/// text. Every `COPY`/`ADD`, key and digest reads beneath that folder, never through its path.
#[derive(Debug, Clone)]
pub struct BuildFiles {
    /// The context folder.
    pub context: HeldFolder,
    /// The `Dockerfile`'s text.
    pub dockerfile: String,
}

impl BuildFiles {
    /// Opens the folder `context` and reads `dockerfile`, which must name a file inside it, beneath
    /// the held folder: the text is read through the descriptor, never through the path.
    pub fn open(context: &Path, dockerfile: &Path) -> Result<Self> {
        let context_folder =
            HeldFolder::open(context).map_err(|source| Error::io("open", context, source))?;
        let rel = dockerfile.strip_prefix(context).map_err(|_| {
            Error::io(
                "read",
                dockerfile,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "the Dockerfile is not inside the build context",
                ),
            )
        })?;
        Ok(Self {
            dockerfile: context_folder
                .read_text(rel)
                .map_err(|source| Error::io("read", dockerfile, source))?,
            context: context_folder,
        })
    }
}

/// VCS metadata, reserved unconditionally at any depth: build-tool state, never user input.
/// `.dockerignore` cannot re-include it, and `COPY . .` deliberately diverges from Docker here so
/// a `fork` branch switch (HEAD/index/logs churn) can never invalidate an image.
const VCS_METADATA: &str = ".git";

/// One included file or directory, relative to the context root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextEntry {
    /// POSIX-style relative path used by `COPY`/`ADD` and cache keys.
    pub relative: PathBuf,
    /// Whether the entry is a directory.
    pub is_dir: bool,
}

/// A build context: the `.dockerignore` rules plus the files they let through.
#[derive(Debug, Clone)]
pub struct BuildContext {
    root: HeldFolder,
    ignore: Dockerignore,
    entries: Vec<ContextEntry>,
}

impl BuildContext {
    /// An empty context for `Dockerfile`s with zero host `COPY`/`ADD` instructions, avoiding
    /// unnecessary directory walks across mounted dev checkouts.
    #[must_use]
    pub fn empty(root: &HeldFolder) -> Self {
        Self {
            root: root.clone(),
            ignore: Dockerignore::default(),
            entries: Vec::new(),
        }
    }

    /// The context for one build walk: the full `.dockerignore`-filtered walk when a host
    /// `COPY`/`ADD` needs it, otherwise the empty context the builder keys against.
    pub fn for_walk(root: &HeldFolder, needs_context: bool) -> Result<Self> {
        if needs_context {
            Self::walked(root)
        } else {
            Ok(Self::empty(root))
        }
    }

    /// Opens the folder `root` and indexes the entries its `.dockerignore` lets through.
    pub fn load(root: &Path) -> Result<Self> {
        let held = HeldFolder::open(root).map_err(|source| Error::io("open", root, source))?;
        Self::walked(&held)
    }

    fn walked(root: &HeldFolder) -> Result<Self> {
        let mut context = Self::empty(root);
        let ignore = Path::new(".dockerignore");
        context.ignore = match root.read_text(ignore) {
            Ok(text) => Dockerignore::parse(&text),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Dockerignore::default(),
            Err(source) => return Err(Error::io("read", &context.shown(ignore), source)),
        };
        let mut entries = Vec::new();
        context.walk(&mut entries)?;
        entries.sort_by(|left, right| left.relative.cmp(&right.relative));
        context.entries = entries;
        Ok(context)
    }

    /// The held context root every source is read beneath.
    pub(crate) fn root(&self) -> &HeldFolder {
        &self.root
    }

    /// The path of `relative` as a message shows it.
    pub(crate) fn shown(&self, relative: &Path) -> PathBuf {
        self.root.path().join(relative)
    }

    /// Opens one walked entry beneath the context root: a link stays a link, and an entry that is
    /// now reached through one is refused.
    pub(crate) fn open(&self, entry: &ContextEntry) -> Result<HeldEntry> {
        self.root
            .entry(&entry.relative)
            .map_err(|source| Error::io("open", &self.shown(&entry.relative), source))
    }

    /// The bytes a content key hashes for one opened entry: file content, or a link's own target.
    pub(crate) fn bytes(&self, entry: &ContextEntry, opened: HeldEntry) -> Result<Vec<u8>> {
        opened
            .bytes()
            .map_err(|source| Error::io("read", &self.shown(&entry.relative), source))
    }

    /// Every entry that survived `.dockerignore`, sorted for determinism.
    #[must_use]
    pub fn entries(&self) -> &[ContextEntry] {
        &self.entries
    }

    /// Deterministic content hash of the whole included context.
    pub fn hash(&self) -> Result<String> {
        let mut hasher = Sha256::new();
        for entry in &self.entries {
            if entry.is_dir {
                continue;
            }
            hasher.update(entry.relative.to_string_lossy().as_bytes());
            hasher.update(b"\0");
            let bytes = self.bytes(entry, self.open(entry)?)?;
            hasher.update((bytes.len() as u64).to_be_bytes());
            hasher.update(&bytes);
        }
        Ok(hex(&hasher.finalize()))
    }

    fn walk(&self, entries: &mut Vec<ContextEntry>) -> Result<()> {
        let mut stack = vec![PathBuf::new()];
        while let Some(relative) = stack.pop() {
            let children = self
                .root
                .entries(&relative)
                .map_err(|source| Error::io("read", &self.shown(&relative), source))?;
            for (name, file_type) in children {
                let relative = relative.join(&name);
                if Self::reserved(&relative) || self.ignore.is_ignored(&relative) {
                    continue;
                }
                let is_dir = file_type.is_dir();
                entries.push(ContextEntry {
                    relative: relative.clone(),
                    is_dir,
                });
                if is_dir {
                    stack.push(relative);
                }
            }
        }
        Ok(())
    }

    /// The Dockerfile, `.dockerignore`, and VCS metadata are build-tool state, never image input.
    fn reserved(relative: &Path) -> bool {
        // Slipfork's own state (`world.json`, logs, CoW stores, forks) is never build input:
        // walking `.slipfork-store` would try to hash sealed image subvolumes as files.
        let managed = relative
            .components()
            .next()
            .and_then(|first| first.as_os_str().to_str())
            .is_some_and(|first| matches!(first, PROJECT_STATE_DIR | STORE_DIR | FORKS_DIR));
        // `.git` is build-tool state, never user input, so it is excluded at any depth.
        let vcs = relative
            .components()
            .any(|component| component.as_os_str() == std::ffi::OsStr::new(VCS_METADATA));
        managed
            || vcs
            || matches!(
                relative.to_str(),
                Some(".dockerignore") | Some("Dockerfile") | Some("dockerfile")
            )
            || relative
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".dockerignore"))
    }
}
