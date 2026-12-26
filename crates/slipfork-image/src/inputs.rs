//! Canonical digest of one image's on-disk build inputs, shared by the builder, stamps, and `up`.
//!
//! The digest folds the `Dockerfile` bytes, the resolved build `arg` values, and the build-context
//! bytes the walked stages' host `COPY`/`ADD` instructions select. It is the single owner of "did
//! this image's inputs change", so the daemon never re-walks a context with rules of its own. A file
//! no copy selects (a hook's or a service's own writes into the checkout, say) never moves it.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::builder::stage_walk;
use crate::context::BuildContext;
use crate::copy;
use crate::digest::hex;
use crate::dockerfile::{BuildArgs, DockerfileParser, Instruction, Stage};
use crate::error::{Error, Result};
use crate::fetch;
use crate::plan::source_merkle;

/// Whether evaluating `stages` reads the host build context (`COPY`/`ADD` without `--from`).
pub(crate) fn needs_context(stages: &[Stage]) -> bool {
    stages
        .iter()
        .flat_map(|stage| &stage.instructions)
        .any(|parsed| {
            matches!(
                &parsed.instruction,
                Instruction::Copy(spec) | Instruction::Add(spec) if spec.from.is_none()
            )
        })
}

/// One literal host `COPY`/`ADD` source, and whether its instruction is an `ADD`.
#[derive(Debug, PartialEq, Eq)]
struct HostSource {
    path: String,
    add: bool,
}

/// The host `COPY`/`ADD` sources the walked stages name, or `None` when one of them is not a
/// literal path this digest can name on its own.
///
/// The planner expands `$` against `ARG`/`ENV` before it selects, and a glob, a heredoc or a URL is
/// not a literal path either. Any of those keeps the whole-context digest, which can only over-hash:
/// it never leaves a file a copy reads out of the digest.
fn selected_sources(stages: &[Stage]) -> Option<Vec<HostSource>> {
    let mut sources = Vec::new();
    for parsed in stages.iter().flat_map(|stage| &stage.instructions) {
        let (Instruction::Copy(spec) | Instruction::Add(spec)) = &parsed.instruction else {
            continue;
        };
        if spec.from.is_some() {
            continue;
        }
        let add = matches!(&parsed.instruction, Instruction::Add(_));
        for source in &spec.sources {
            if !is_literal(source) {
                return None;
            }
            sources.push(HostSource {
                path: source.clone(),
                add,
            });
        }
    }
    Some(sources)
}

/// Whether `source` names its files without expansion, globbing, escaping, or a remote fetch.
fn is_literal(source: &str) -> bool {
    fetch::scheme(source).is_none()
        && !source.contains(|character: char| {
            matches!(
                character,
                '$' | '*' | '?' | '[' | ']' | '{' | '}' | '\\' | '<'
            )
        })
}

/// The digest of the context bytes the walked host sources select.
///
/// A plain source is hashed the way the builder keys it: [`source_merkle`] over the entries its walk
/// matches. An `ADD` source that the builder unpacks straight from disk is not walked at all (it
/// ignores `.dockerignore` and follows symlinks), so its archive bytes are folded in directly. The
/// digest therefore never refuses an archive the builder would build.
fn selected_digest(context: &BuildContext, sources: &[HostSource]) -> Result<String> {
    let mut plain = Vec::new();
    let mut archives: BTreeMap<String, PathBuf> = BTreeMap::new();
    for source in sources {
        let archive = if source.add {
            copy::add_archive(context, &source.path)?
        } else {
            None
        };
        match archive {
            Some(path) => {
                archives.insert(source.path.clone(), path);
            }
            None => plain.push(source.path.clone()),
        }
    }
    let mut hasher = Sha256::new();
    hasher.update(source_merkle(context, &plain)?.as_bytes());
    for (name, path) in &archives {
        hasher.update(b"\0archive\0");
        hasher.update(name.as_bytes());
        hasher.update(b"\0");
        hasher.update(file_digest(path)?.as_bytes());
    }
    Ok(hex(&hasher.finalize()))
}

/// The sha256 of one file's bytes, streamed so a large archive never sits in memory.
///
/// `fs::File::open` follows a symlink, so a symlinked archive hashes its target's bytes.
fn file_digest(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).map_err(|source| Error::io("open", path, source))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|source| Error::io("read", path, source))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

/// The canonical content digest of one image's build inputs.
///
/// The `Dockerfile` bytes and the resolved build `arg` values always count. The context is only
/// walked when the walked stages have a host `COPY`/`ADD`, exactly like the builder, so editing
/// bind-mounted app sources never invalidates an image whose `Dockerfile` copies nothing from the
/// context. When every host source is a literal path, only the bytes those sources select are
/// hashed (see [`selected_digest`]); otherwise the whole `.dockerignore`-filtered context is hashed.
/// A service port or domain folded into an `arg` moves the digest even when no file moves.
///
/// # Errors
///
/// Propagates a missing/unreadable `Dockerfile`, a parse error, or a context walk failure.
pub fn build_inputs_digest(
    context: &Path,
    dockerfile: &Path,
    target: Option<&str>,
    args: &BuildArgs,
) -> Result<String> {
    let source =
        fs::read_to_string(dockerfile).map_err(|source| Error::io("read", dockerfile, source))?;
    let stages = DockerfileParser::parse(&source)?;
    let walk = stage_walk(&stages, target)?;
    let walked = &stages[..=walk.end];
    let build_context = BuildContext::for_walk(context, needs_context(walked))?;
    let context_hash = match selected_sources(walked) {
        Some(sources) if !sources.is_empty() => selected_digest(&build_context, &sources)?,
        // No host source: the context is the empty one, so its hash is the empty digest.
        _ => build_context.hash()?,
    };
    let mut hasher = Sha256::new();
    hasher.update(b"slipfork-build-inputs-v1\0");
    hasher.update((source.len() as u64).to_be_bytes());
    hasher.update(source.as_bytes());
    hasher.update(b"\0");
    hasher.update(b"\0args\0");
    hasher.update(args.fingerprint().as_bytes());
    hasher.update(context_hash.as_bytes());
    Ok(hex(&hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::build_inputs_digest;
    use crate::dockerfile::BuildArgs;

    /// A real checkout under `/var/tmp` (never RAM `/tmp`), removed when the test ends.
    struct Lab {
        root: PathBuf,
    }

    impl Lab {
        fn new(name: &str, dockerfile: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos());
            let root = PathBuf::from("/var/tmp").join(format!(
                "slipfork-inputs-{name}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&root).expect("the inputs lab needs real disk");
            let lab = Self { root };
            lab.write("Dockerfile", dockerfile);
            lab
        }

        fn write(&self, relative: &str, bytes: impl AsRef<[u8]>) {
            let target = self.root.join(relative);
            fs::create_dir_all(target.parent().unwrap_or(&self.root))
                .expect("create the context directory");
            fs::write(target, bytes).expect("write a context file");
        }

        fn symlink(&self, target: &str, link: &str) {
            std::os::unix::fs::symlink(target, self.root.join(link)).expect("link a context file");
        }

        fn remove(&self, relative: &str) {
            fs::remove_file(self.root.join(relative)).expect("remove a context file");
        }

        fn digest(&self) -> String {
            build_inputs_digest(
                &self.root,
                &self.root.join("Dockerfile"),
                None,
                &BuildArgs::new(),
            )
            .expect("digest the inputs")
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// A real gzip tar holding one file, as `ADD` would unpack it.
    fn tar_gz(name: &str, body: &str) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_path(name).expect("tar entry path");
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append(&header, body.as_bytes())
            .expect("append the tar entry");
        let raw = tar.into_inner().expect("finish the tar");
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gzip.write_all(&raw).expect("gzip the tar");
        gzip.finish().expect("finish the gzip")
    }

    /// A file no `COPY` selects, written during a boot, never moves the digest.
    #[test]
    fn an_unselected_checkout_write_keeps_the_digest() {
        let lab = Lab::new("unselected", "FROM scratch\nCOPY seed.txt /seed.txt\n");
        lab.write("seed.txt", "seed\n");
        lab.write("order.txt", "pre");
        let before = lab.digest();
        lab.write("order.txt", "presvc");
        lab.write("scratch/new.log", "boot");
        assert_eq!(
            lab.digest(),
            before,
            "a file no COPY selects must not move the image digest"
        );
    }

    /// Editing, adding or removing a file a `COPY` selects still moves the digest: no stale image.
    #[test]
    fn a_selected_file_edit_add_or_remove_moves_the_digest() {
        let lab = Lab::new("selected", "FROM scratch\nCOPY app /app\n");
        lab.write("app/main.py", "print(1)\n");
        let before = lab.digest();
        lab.write("app/main.py", "print(2)\n");
        let edited = lab.digest();
        assert_ne!(
            edited, before,
            "an edited selected file must move the digest"
        );
        lab.write("app/extra.py", "x\n");
        let added = lab.digest();
        assert_ne!(added, edited, "an added selected file must move the digest");
        lab.remove("app/main.py");
        assert_ne!(
            lab.digest(),
            added,
            "a removed selected file must move the digest"
        );
    }

    /// A source the digest cannot name alone (a variable, a glob, a remote URL) keeps the whole
    /// filtered context, so even an unselected write moves the digest: over-hashing is the safe side.
    #[test]
    fn a_source_the_digest_cannot_name_keeps_the_whole_context() {
        for (name, dockerfile) in [
            (
                "variable",
                "FROM scratch\nARG SRC=seed.txt\nCOPY $SRC /seed.txt\n",
            ),
            ("glob", "FROM scratch\nCOPY seed*.txt /seeds/\n"),
            (
                "remote",
                "FROM scratch\nADD https://example.invalid/seed.txt /seed.txt\n",
            ),
        ] {
            let lab = Lab::new(name, dockerfile);
            lab.write("seed.txt", "seed\n");
            lab.write("order.txt", "pre");
            let before = lab.digest();
            lab.write("order.txt", "presvc");
            assert_ne!(
                lab.digest(),
                before,
                "`{name}` must keep the whole-context digest"
            );
        }
    }

    /// A `COPY --from` stage reads no host file, so no context write moves the digest.
    #[test]
    fn a_copy_from_a_stage_reads_no_context() {
        let lab = Lab::new(
            "from",
            "FROM scratch AS base\nFROM scratch\nCOPY --from=base /x /y\n",
        );
        lab.write("seed.txt", "seed\n");
        let before = lab.digest();
        lab.write("seed.txt", "changed\n");
        lab.write("order.txt", "pre");
        assert_eq!(
            lab.digest(),
            before,
            "a stage copy must not read the context"
        );
    }

    /// An `ADD` archive is unpacked from disk, so `.dockerignore` never makes the digest refuse it,
    /// and an edit to it moves the digest, both directly and through a symlink to its target.
    #[test]
    fn an_add_archive_is_hashed_from_disk_whatever_dockerignore_says() {
        let ignored = Lab::new("add-ignored", "FROM scratch\nADD bundle.tar.gz /bundle/\n");
        ignored.write(".dockerignore", "bundle.tar.gz\n");
        ignored.write("bundle.tar.gz", tar_gz("a.txt", "one\n"));
        let before = ignored.digest();
        ignored.write("bundle.tar.gz", tar_gz("a.txt", "two\n"));
        assert_ne!(
            ignored.digest(),
            before,
            "an ignored ADD archive must still move the digest when edited"
        );

        let linked = Lab::new("add-symlink", "FROM scratch\nADD link.tar.gz /bundle/\n");
        linked.write("real.tar.gz", tar_gz("a.txt", "one\n"));
        linked.symlink("real.tar.gz", "link.tar.gz");
        let before = linked.digest();
        linked.write("real.tar.gz", tar_gz("a.txt", "two\n"));
        assert_ne!(
            linked.digest(),
            before,
            "editing a symlinked ADD archive's target must move the digest"
        );
    }
}
