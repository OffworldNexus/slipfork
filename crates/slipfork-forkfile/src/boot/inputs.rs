//! The input set a setup node's stamp covers: declared patterns plus the uv workspace manifest.

use std::fs;
use std::path::{Path, PathBuf};

use super::clean;
use super::uv::UV_MANIFEST;

pub(super) fn read_inputs(root: &Path, patterns: &[PathBuf]) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    patterns
        .iter()
        .map(|pattern| (pattern.clone(), fs::read(root.join(pattern)).ok()))
        .collect()
}

/// Every input a setup node's stamp covers: its declared `patterns`, then, for a `uv` install, the
/// workspace `pyproject.toml` beside the lockfile. `uv sync` reads that manifest, so an edit to it
/// alone must stale the install. Declared patterns stay the declared lockfile set, so callers that
/// list them are unaffected.
pub(super) fn stamp_inputs(
    root: &Path,
    directory: &Path,
    tool: Option<&str>,
    patterns: &[PathBuf],
) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut inputs = read_inputs(root, patterns);
    if tool == Some("uv") {
        let manifest = clean(&directory.join(UV_MANIFEST));
        let bytes = fs::read(root.join(&manifest)).ok();
        inputs.push((manifest, bytes));
    }
    inputs
}
