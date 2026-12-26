//! Per-`COPY`/`ADD` source Merkle over the paths an instruction really matches.
//!
//! The canonical owner of source resolution is [`crate::copy::matched_entries`], so a source key
//! always agrees with the bytes a copy writes: `.dockerignore` pruning, wildcard expansion, and
//! directory prefixes all come from one walk. A file a `COPY` never names cannot move its step key.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::context::{BuildContext, ContextEntry};
use crate::copy;
use crate::digest::hex;
use crate::dockerfile::{Instruction, Stage};
use crate::error::{Error, Result};
use crate::fetch;

/// The inputs a `COPY` step hashes: one source Merkle over every matched entry.
pub(crate) fn copy_inputs(
    context: &BuildContext,
    sources: &[String],
) -> Result<Vec<(String, String)>> {
    Ok(vec![(
        "sources".to_owned(),
        source_merkle(context, sources)?,
    )])
}

/// The inputs an `ADD` step hashes: its local source Merkle plus the remote URLs it streams.
///
/// Docker's `--checksum` is not parsed by this builder, so the URL itself is the remote identity:
/// an unchanged `ADD <url>` line stays sealed even when the remote bytes change.
pub(crate) fn add_inputs(
    context: &BuildContext,
    sources: &[String],
) -> Result<Vec<(String, String)>> {
    let mut local = Vec::new();
    let mut remote = Vec::new();
    for source in sources {
        if fetch::is_http(source) {
            remote.push(source.clone());
        } else {
            local.push(source.clone());
        }
    }
    let mut inputs = Vec::new();
    if !local.is_empty() {
        inputs.push(("sources".to_owned(), source_merkle(context, &local)?));
    }
    if !remote.is_empty() {
        inputs.push(("remote".to_owned(), remote.join("\n")));
    }
    Ok(inputs)
}

/// `sha256` over `(relative path, mode, file bytes or symlink target)` for every matched entry.
pub(crate) fn source_merkle(context: &BuildContext, sources: &[String]) -> Result<String> {
    let mut selected: BTreeMap<PathBuf, &ContextEntry> = BTreeMap::new();
    for source in sources {
        for entry in copy::matched_entries(context, source)? {
            selected.insert(entry.relative.clone(), entry);
        }
    }
    let mut hasher = Sha256::new();
    for entry in selected.values() {
        let metadata = fs::symlink_metadata(&entry.absolute)
            .map_err(|source| Error::io("inspect", &entry.absolute, source))?;
        hasher.update(entry.relative.to_string_lossy().as_bytes());
        hasher.update([0]);
        hasher.update(metadata.mode().to_be_bytes());
        hasher.update([0]);
        if entry.is_dir {
            continue;
        }
        let bytes = if metadata.file_type().is_symlink() {
            fs::read_link(&entry.absolute)
                .map_err(|source| Error::io("readlink", &entry.absolute, source))?
                .as_os_str()
                .as_encoded_bytes()
                .to_vec()
        } else {
            fs::read(&entry.absolute)
                .map_err(|source| Error::io("read", &entry.absolute, source))?
        };
        hasher.update((bytes.len() as u64).to_be_bytes());
        hasher.update(&bytes);
    }
    Ok(hex(&hasher.finalize()))
}

/// Host entries a `COPY`/`ADD` copies in that usually stay out of an image, by name, sorted.
///
/// Only a host copy counts (`COPY --from` and remote `ADD` URLs bring in no host file), and only
/// entries a copy really matches: `.dockerignore` already pruned the walk, so an excluded file is
/// never named. A stray file is reported, never excluded: the copy still writes what it matched.
pub(crate) fn stray_host_copies(context: &BuildContext, stages: &[Stage]) -> Vec<String> {
    let mut names = BTreeSet::new();
    for parsed in stages.iter().flat_map(|stage| &stage.instructions) {
        let (Instruction::Copy(spec) | Instruction::Add(spec)) = &parsed.instruction else {
            continue;
        };
        if spec.from.is_some() {
            continue;
        }
        for source in spec.sources.iter().filter(|source| !fetch::is_http(source)) {
            let Ok(matches) = copy::matched_entries(context, source) else {
                continue;
            };
            names.extend(matches.into_iter().filter_map(stray_name));
        }
    }
    names.into_iter().collect()
}

/// The name a stray entry is reported under, or `None` for an ordinary entry.
fn stray_name(entry: &ContextEntry) -> Option<String> {
    let inside = entry.relative.components().find_map(|component| {
        let name = component.as_os_str().to_str()?;
        matches!(name, ".venv" | "node_modules" | "__pycache__").then(|| name.to_owned())
    });
    if inside.is_some() {
        return inside;
    }
    let name = entry.relative.file_name()?.to_str()?;
    let stray = !entry.is_dir && (is_env_file(name) || is_private_key(name, &entry.absolute));
    stray.then(|| name.to_owned())
}

/// `.env` and `.env.<name>`, except the templates that document a file and hold no secret.
fn is_env_file(name: &str) -> bool {
    name == ".env"
        || name
            .strip_prefix(".env.")
            .is_some_and(|suffix| !matches!(suffix, "example" | "sample" | "template" | "dist"))
}

/// Well-known SSH private key names, or a `.pem`/`.key` file whose first bytes carry a private key
/// header. The header is the test, so a `.pub` file or a certificate never matches.
fn is_private_key(name: &str, path: &Path) -> bool {
    if matches!(name, "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519") {
        return true;
    }
    if !(name.ends_with(".pem") || name.ends_with(".key")) {
        return false;
    }
    // Only a regular file is opened: a symlink (which may point at a key elsewhere) or a FIFO that
    // would block the read is never a key this copy carries.
    if !fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file()) {
        return false;
    }
    let mut head = Vec::new();
    let read =
        fs::File::open(path).and_then(|file| file.take(PRIVATE_KEY_PROBE).read_to_end(&mut head));
    read.is_ok() && String::from_utf8_lossy(&head).contains("PRIVATE KEY-----")
}

/// How many leading bytes of a key-looking file are read: a PEM header always sits at the top.
const PRIVATE_KEY_PROBE: u64 = 8192;

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{copy_inputs, source_merkle, stray_host_copies};
    use crate::context::BuildContext;

    fn lab(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let root = PathBuf::from("/var/tmp").join(format!(
            "slipfork-sources-{prefix}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("the source lab needs real disk");
        root
    }

    fn merkle(root: &std::path::Path, sources: &[&str]) -> String {
        let context = BuildContext::load(root).expect("load the real context");
        let sources: Vec<String> = sources.iter().map(|source| (*source).to_owned()).collect();
        source_merkle(&context, &sources).expect("hash the matched entries")
    }

    #[test]
    fn only_matched_files_move_the_merkle() {
        let root = lab("matched");
        std::fs::create_dir_all(root.join("app")).expect("create app");
        std::fs::write(root.join("app/copied.txt"), "one").expect("write copied");
        std::fs::write(root.join("other.txt"), "outside").expect("write other");
        let first = merkle(&root, &["app"]);
        std::fs::write(root.join("other.txt"), "edited outside the COPY").expect("edit other");
        assert_eq!(
            first,
            merkle(&root, &["app"]),
            "an edited non-COPY'd file never moves the source key"
        );
        std::fs::write(root.join("app/copied.txt"), "two").expect("edit copied");
        assert_ne!(first, merkle(&root, &["app"]));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn symlink_targets_and_dockerignore_are_hashed() {
        let root = lab("symlink");
        std::fs::create_dir_all(root.join("app")).expect("create app");
        std::fs::write(root.join("app/real.txt"), "real").expect("write real");
        symlink("real.txt", root.join("app/link")).expect("plant a symlink");
        std::fs::write(root.join("app/ignored.log"), "noise").expect("write ignored");
        std::fs::write(root.join(".dockerignore"), "*.log\n").expect("write ignore");
        let first = merkle(&root, &["app"]);
        std::fs::remove_file(root.join("app/link")).expect("drop the link");
        symlink("other.txt", root.join("app/link")).expect("retarget the symlink");
        assert_ne!(first, merkle(&root, &["app"]), "a symlink target is hashed");
        let retargeted = merkle(&root, &["app"]);
        std::fs::write(root.join("app/ignored.log"), "more noise").expect("edit ignored");
        assert_eq!(
            retargeted,
            merkle(&root, &["app"]),
            "`.dockerignore` keeps the log out of the key"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stray_host_copies_name_only_what_a_copy_really_brings_in() {
        use crate::dockerfile::DockerfileParser;
        let root = lab("stray");
        std::fs::create_dir_all(root.join(".venv/bin")).expect("create the venv");
        std::fs::write(root.join(".venv/bin/python"), "py").expect("write the venv");
        std::fs::write(root.join(".env"), "SECRET=1").expect("write .env");
        std::fs::write(root.join(".env.example"), "TEMPLATE=1").expect("write .env.example");
        std::fs::write(root.join("id_ed25519.pub"), "public").expect("write the public key");
        std::fs::write(root.join("cert.pem"), "-----BEGIN CERTIFICATE-----\n").expect("cert");
        std::fs::write(root.join("server.pem"), "-----BEGIN PRIVATE KEY-----\n").expect("key");
        std::os::unix::fs::symlink(root.join("server.pem"), root.join("alias.pem")).expect("link");
        std::fs::write(root.join("app.py"), "print(1)").expect("write app");
        let stages = DockerfileParser::parse("FROM scratch\nCOPY . /app\n").expect("parse");
        let context = BuildContext::load(&root).expect("load the context");
        assert_eq!(
            stray_host_copies(&context, &stages),
            [".env", ".venv", "server.pem"]
        );
        std::fs::write(root.join(".dockerignore"), ".venv\n.env\nserver.pem\n").expect("ignore");
        let ignored = BuildContext::load(&root).expect("reload the context");
        assert!(
            stray_host_copies(&ignored, &stages).is_empty(),
            "`.dockerignore` prunes them before any copy names them"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stray_host_copies_skip_stage_copies() {
        use crate::dockerfile::DockerfileParser;
        let root = lab("stage");
        std::fs::create_dir_all(root.join(".venv")).expect("create the venv");
        let stages = DockerfileParser::parse(
            "FROM scratch AS base\nFROM scratch\nCOPY --from=base .venv /x\n",
        )
        .expect("parse");
        let context = BuildContext::load(&root).expect("load the context");
        assert!(
            stray_host_copies(&context, &stages).is_empty(),
            "`COPY --from` is no host copy"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_inputs_carry_one_sources_pair() {
        let root = lab("inputs");
        std::fs::write(root.join("a.txt"), "a").expect("write a");
        let context = BuildContext::load(&root).expect("load the context");
        let inputs = copy_inputs(&context, &["a.txt".to_owned()]).expect("hash inputs");
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].0, "sources");
        assert_eq!(inputs[0].1.len(), 64);
        let _ = std::fs::remove_dir_all(&root);
    }
}
