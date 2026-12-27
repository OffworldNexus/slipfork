//! The desired head: the canonical spec digest every `up` compares against the leased head, and the
//! named parts that digest is built from.

use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use slipfork_forkfile::FeatureSet;
use slipfork_forkfile::ast::Forkfile;
use slipfork_world::{
    ContextRefusal, HeldFolder, NodeKey, WorldName, WorldPlan, leaves_folder, plan_epoch,
};

use super::{Head, Parts};
use crate::daemon::Failure;

/// Hashes the canonical `Forkfile`, the resolved features, the compiled world plan, and every
/// image's `Dockerfile` + copied-context digest into one lowercase hex sha256. The same inputs are
/// also returned as named parts, so a boot can tell which input moved.
///
/// # Errors
///
/// Fails when a uv workspace manifest exists but cannot be read: an unreadable input must never
/// hash as "absent", or a broken checkout would keep a head that no longer describes it.
pub(super) fn spec_head(
    project: &Path,
    world: &WorldName,
    doc: &Forkfile,
    features: &FeatureSet,
    plan: &WorldPlan,
) -> Result<Head, Failure> {
    let inputs = crate::world::image_inputs(project, world, doc, &plan.images, features);
    let world_epoch = plan_epoch(plan, features, &inputs);
    let canonical = slipfork_forkfile::format(doc);
    let mut seed = format!(
        "slipfork-world-head-v1\0world={}\0epoch={world_epoch}\0canonical={canonical}\0",
        world.as_str()
    );
    let mut parts = Parts::new();
    parts.insert("epoch".to_owned(), world_epoch.clone());
    parts.insert("canonical".to_owned(), canonical.clone());
    for (image, digest) in &inputs {
        seed.push_str(&format!("image|{image}|{digest}\n"));
        parts.insert(format!("image|{image}"), digest.clone());
    }
    // A checkout's `uv.lock` / `pyproject.toml` are not image inputs, but a host `uv add` must
    // still move the head, so `up` reconciles instead of taking the Idle path.
    let held = HeldFolder::open(project).map_err(|error| {
        Failure::new(
            "checkout-unreadable",
            format!(
                "cannot read `{}`: {error}\nnext: make `{}` readable, then run `slipfork up` again",
                project.display(),
                project.display()
            ),
        )
    })?;
    for node in &slipfork_forkfile::boot_plan_with(doc, &held, features).nodes {
        seed.push_str(&format!(
            "setup|{}|{}|{}|{}\n",
            node.image,
            node.directory.display(),
            node.command,
            node.stamp
        ));
        parts.insert(node.head_part_key(), node.stamp.clone());
        // `uv sync` also reads the workspace manifest beside `uv.lock`: a host edit to it moves the
        // head, so `up` reconciles instead of taking the Idle path.
        if node.tool.as_deref() == Some("uv") {
            let manifest = project.join(&node.directory).join("pyproject.toml");
            // Read beneath the project, never through a link: a manifest reached through one is refused
            // before any byte of it is hashed.
            let rel = node.directory.join("pyproject.toml");
            let bytes = match HeldFolder::open(project).and_then(|project| project.read(&rel)) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) if leaves_folder(&error) => {
                    let refusal = ContextRefusal::of("uv manifest", &rel, &error);
                    return Err(Failure::new("lease-head", refusal.to_string()));
                }
                Err(error) => {
                    return Err(Failure::new(
                        "lease-head",
                        format!(
                            "cannot read `{}`: {error}\nnext: restore read access to `{}`, then retry",
                            manifest.display(),
                            manifest.display()
                        ),
                    ));
                }
            };
            let digest =
                slipfork_forkfile::boot::stamp_of(&[(PathBuf::from("pyproject.toml"), bytes)]);
            seed.push_str(&format!("manifest|{}|{digest}\n", node.directory.display()));
            parts.insert(format!("manifest|{}", node.directory.display()), digest);
        }
    }
    let spec = hex::encode(Sha256::digest(seed.as_bytes()));
    Ok(Head {
        head: NodeKey::world(&[], &spec),
        spec,
        world_epoch,
        parts,
    })
}
