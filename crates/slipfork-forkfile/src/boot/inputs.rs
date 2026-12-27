//! The input set a setup node's stamp covers: declared patterns plus the files its tool reads.

use std::fs;
use std::path::{Path, PathBuf};

use super::clean;
use super::node::{NODE_MANIFESTS, node_tool};
use super::uv::UV_MANIFEST;

/// Where a setup node's inputs are read from. A plain path reads the host beneath it; a folder the
/// caller holds open reads only what lies beneath that folder, so a checkout's inputs never reach
/// through a link.
pub trait InputSource {
    /// The bytes of the regular file `rel`, or `None` when it is absent, unreadable or not a file.
    fn read_input(&self, rel: &Path) -> Option<Vec<u8>>;
    /// Whether `rel` is a regular file.
    fn is_file_input(&self, rel: &Path) -> bool;
}

impl InputSource for Path {
    fn read_input(&self, rel: &Path) -> Option<Vec<u8>> {
        fs::read(self.join(rel)).ok()
    }

    fn is_file_input(&self, rel: &Path) -> bool {
        self.join(rel).is_file()
    }
}

impl InputSource for PathBuf {
    fn read_input(&self, rel: &Path) -> Option<Vec<u8>> {
        self.as_path().read_input(rel)
    }

    fn is_file_input(&self, rel: &Path) -> bool {
        self.as_path().is_file_input(rel)
    }
}

impl<T: InputSource + ?Sized> InputSource for &T {
    fn read_input(&self, rel: &Path) -> Option<Vec<u8>> {
        (**self).read_input(rel)
    }

    fn is_file_input(&self, rel: &Path) -> bool {
        (**self).is_file_input(rel)
    }
}

pub(super) fn read_inputs<R: InputSource + ?Sized>(
    root: &R,
    patterns: &[PathBuf],
) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    patterns
        .iter()
        .map(|pattern| (pattern.clone(), root.read_input(pattern)))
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
pub(super) fn stamp_inputs<R: InputSource + ?Sized>(
    root: &R,
    directory: &Path,
    tool: Option<&str>,
    patterns: &[PathBuf],
) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut inputs = read_inputs(root, patterns);
    for name in manifests_of(tool) {
        let manifest = clean(&directory.join(name));
        let bytes = root.read_input(&manifest);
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

    /// The node the planner records for a tool install over `patterns`, with its plan-time digests.
    fn planned_node(root: &Path, tool: Option<&str>, patterns: Vec<PathBuf>) -> SetupNode {
        let front = Path::new("front");
        SetupNode {
            image: "app".to_owned(),
            directory: front.to_path_buf(),
            command: "pnpm install".to_owned(),
            tool: tool.map(str::to_owned),
            stamp: stamp_of(&stamp_inputs(root, front, tool, &patterns)),
            rest: stamp_of(&stamp_inputs(root, front, tool, &[])),
            patterns,
        }
    }

    fn lab(prefix: &str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(crate::scratch_base())
            .expect("disk-backed root")
    }

    /// A tool install whose lockfile alone was rewritten is proved lock-only; a plain manifest edit
    /// mid-step, or a node that is not a tool, is not.
    #[test]
    fn only_a_tools_own_lockfile_may_move_mid_step() {
        let dir = lab("slipfork-lock-only-");
        let root = dir.path();
        fs::create_dir_all(root.join("front")).expect("front dir");
        fs::write(root.join("front/package.json"), b"{}").expect("manifest");
        let lock = PathBuf::from("front/pnpm-lock.yaml");
        let install = planned_node(root, Some("pnpm"), vec![lock.clone()]);
        fs::write(root.join(&lock), b"lock v1").expect("the install writes its lockfile");
        assert!(
            install.lock_only_moved(root),
            "a lockfile write alone is proved"
        );
        assert!(
            !planned_node(root, None, vec![lock]).lock_only_moved(root),
            "a node that is not a tool install is never proved"
        );
    }

    /// A manifest edit made while the install runs is not the lockfile's write: not proved.
    #[test]
    fn a_manifest_edit_mid_step_is_not_proved_lock_only() {
        let dir = lab("slipfork-lock-manifest-");
        let root = dir.path();
        fs::create_dir_all(root.join("front")).expect("front dir");
        fs::write(root.join("front/package.json"), b"{}").expect("manifest");
        let install = planned_node(
            root,
            Some("pnpm"),
            vec![PathBuf::from("front/pnpm-lock.yaml")],
        );
        fs::write(root.join("front/package.json"), b"{\"a\":1}").expect("edit the manifest");
        fs::write(root.join("front/pnpm-lock.yaml"), b"lock v1").expect("the install writes");
        assert!(
            !install.lock_only_moved(root),
            "a manifest edit mid-step is never excused"
        );
    }

    /// A `when changed(...)` input beside the lockfile makes the node more than its lockfile: an edit
    /// to that input, even with a lockfile write, is not proved lock-only.
    #[test]
    fn a_when_changed_input_edit_is_not_proved_lock_only() {
        let dir = lab("slipfork-lock-extra-");
        let root = dir.path();
        fs::create_dir_all(root.join("front")).expect("front dir");
        let install = planned_node(
            root,
            Some("pnpm"),
            vec![
                PathBuf::from("front/pnpm-lock.yaml"),
                PathBuf::from("front/notes.txt"),
            ],
        );
        fs::write(root.join("front/notes.txt"), b"user input").expect("the user's input");
        fs::write(root.join("front/pnpm-lock.yaml"), b"lock v1").expect("the install writes");
        assert!(
            !install.lock_only_moved(root),
            "a `when changed` input is never excused"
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
            rest: stamp_of(&stamp_inputs(root, front, Some("pnpm"), &[])),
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
