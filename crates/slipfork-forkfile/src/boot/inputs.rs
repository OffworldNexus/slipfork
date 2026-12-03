//! The input set a setup node's stamp covers: declared patterns plus the files its tool reads.

use std::fs;
use std::path::{Path, PathBuf};

use super::clean;
use super::node::{NODE_MANIFESTS, node_tool};
use super::uv::UV_MANIFEST;

pub(super) fn read_inputs(root: &Path, patterns: &[PathBuf]) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    patterns
        .iter()
        .map(|pattern| (pattern.clone(), fs::read(root.join(pattern)).ok()))
        .collect()
}

/// The files a tool reads beside its lockfile, which the stamp covers too.
fn manifests_of(tool: Option<&str>) -> &'static [&'static str] {
    match tool {
        Some("uv") => &[UV_MANIFEST],
        Some(name) if node_tool(name).is_some() => NODE_MANIFESTS,
        _ => &[],
    }
}

/// Every input a setup node's stamp covers: its declared `patterns`, then the files its tool reads
/// beside the lockfile (`pyproject.toml` for `uv`; `package.json`, `pnpm-workspace.yaml` and
/// `.npmrc` for a node install). Each is hashed whether present or absent, so an edit to any one
/// alone stales the install. Declared patterns stay the declared lockfile set, so callers that list
/// them are unaffected.
pub(super) fn stamp_inputs(
    root: &Path,
    directory: &Path,
    tool: Option<&str>,
    patterns: &[PathBuf],
) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut inputs = read_inputs(root, patterns);
    for name in manifests_of(tool) {
        let manifest = clean(&directory.join(name));
        let bytes = fs::read(root.join(&manifest)).ok();
        inputs.push((manifest, bytes));
    }
    inputs
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::stamp_inputs;
    use crate::boot::{SetupNode, stamp_of};

    /// A node install's stamp moves with its `package.json` alone, and with its lockfile. A
    /// missing manifest hashes as absent, so adding one moves it too.
    #[test]
    fn a_node_stamp_covers_the_manifest_beside_the_lockfile() {
        let dir = tempfile::Builder::new()
            .prefix("slipfork-node-stamp-")
            .tempdir_in(crate::scratch_base())
            .expect("disk-backed root");
        let root = dir.path();
        let front = Path::new("front");
        fs::create_dir_all(root.join(front)).expect("front dir");
        fs::write(root.join(front).join("pnpm-lock.yaml"), b"lock v1").expect("lockfile");
        let lock = vec![PathBuf::from("front/pnpm-lock.yaml")];
        let stamp = |root: &Path| stamp_of(&stamp_inputs(root, front, Some("pnpm"), &lock));

        let without_manifest = stamp(root);
        fs::write(root.join(front).join("package.json"), b"{}").expect("manifest");
        let with_manifest = stamp(root);
        assert_ne!(
            without_manifest, with_manifest,
            "adding a manifest re-runs the install"
        );
        fs::write(root.join(front).join("package.json"), b"{\"a\":1}").expect("edit");
        assert_ne!(
            with_manifest,
            stamp(root),
            "editing the manifest alone re-runs it"
        );

        let bare = stamp_of(&stamp_inputs(root, front, None, &lock));
        assert_ne!(
            with_manifest, bare,
            "a node install reads its manifest; an install with no tool does not"
        );
    }

    /// Editing only `pnpm-workspace.yaml` (its `allowBuilds`) or only `.npmrc` must stale a recorded
    /// node stamp, whether the file is created or changed, because pnpm reads both beside the lockfile
    /// and the pod's install result depends on them. An unrelated file in the same directory must not.
    #[test]
    fn an_edit_to_a_file_the_node_install_reads_stales_its_recorded_stamp() {
        let dir = tempfile::Builder::new()
            .prefix("slipfork-node-stale-")
            .tempdir_in(crate::scratch_base())
            .expect("disk-backed root");
        let root = dir.path();
        let front = Path::new("front");
        fs::create_dir_all(root.join(front)).expect("front dir");
        fs::write(root.join(front).join("pnpm-lock.yaml"), b"lock v1").expect("lockfile");
        fs::write(root.join(front).join("package.json"), b"{}").expect("manifest");
        let lock = vec![PathBuf::from("front/pnpm-lock.yaml")];
        // The node a boot would record right now: its stamp is the tree's current digest.
        let record = |root: &Path| SetupNode {
            image: "app".to_owned(),
            directory: front.to_path_buf(),
            command: "pnpm install".to_owned(),
            tool: Some("pnpm".to_owned()),
            patterns: lock.clone(),
            stamp: stamp_of(&stamp_inputs(root, front, Some("pnpm"), &lock)),
        };

        let unrelated = record(root);
        fs::write(root.join(front).join("index.html"), b"<p>x</p>").expect("unrelated file");
        assert!(
            unrelated.is_current(root),
            "a file the install never reads must not stale the install"
        );

        for (name, first, second) in [
            (
                "pnpm-workspace.yaml",
                "allowBuilds:\n  esbuild: true\n",
                "allowBuilds:\n  esbuild: false\n",
            ),
            (
                ".npmrc",
                "registry=https://example.invalid/\n",
                "registry=https://example.test/\n",
            ),
        ] {
            let path = root.join(front).join(name);
            let baseline = record(root);
            assert!(
                baseline.is_current(root),
                "a fresh record is current: {name}"
            );
            fs::write(&path, first).expect("create the file");
            assert!(
                !baseline.is_current(root),
                "creating `{name}` alone must stale the recorded install"
            );

            let baseline = record(root);
            assert!(
                baseline.is_current(root),
                "a record after `{name}` is current"
            );
            fs::write(&path, second).expect("edit the file");
            assert!(
                !baseline.is_current(root),
                "editing `{name}` alone must stale the recorded install"
            );
            fs::remove_file(&path).expect("reset the tree for the next file");
        }
    }
}
