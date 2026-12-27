//! The boot planner: walks one document's enabled `image` hooks and services and synthesizes the
//! deduplicated `@<tool>` and `when changed(...)` setup nodes.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::ast::*;
use crate::eval::FeatureSet;
use crate::gate::each_enabled;

use super::{BootPlan, InputSource, PrequelTool, SetupNode, clean, stamp_inputs, stamp_of};

/// Walks one document under a fixed root and feature set, owning the nodes planned so far and the
/// identities already seen, so each setup step appears once.
pub(super) struct Planner<'a, R: InputSource + ?Sized> {
    root: &'a R,
    features: &'a FeatureSet,
    nodes: Vec<SetupNode>,
    seen: BTreeSet<(String, PathBuf, String, Vec<PathBuf>)>,
}

impl<'a, R: InputSource + ?Sized> Planner<'a, R> {
    /// Plans every enabled `image` of `doc`, in declaration order.
    pub(super) fn plan(doc: &Forkfile, root: &'a R, features: &'a FeatureSet) -> BootPlan {
        let mut planner = Self {
            root,
            features,
            nodes: Vec::new(),
            seen: BTreeSet::new(),
        };
        each_enabled(&doc.items.items, features, &mut |item| {
            if let TopItem::Image(image) = item {
                planner.image(image);
            }
        });
        BootPlan {
            nodes: planner.nodes,
        }
    }

    fn image(&mut self, image: &Image) {
        let directory = clean(&image.context_dir());
        self.image_items(&image.id, &directory, &image.body.items);
    }

    fn image_items(&mut self, image: &str, directory: &Path, items: &[ImageItem]) {
        let features = self.features;
        each_enabled(items, features, &mut |item| {
            self.image_item(image, directory, item);
        });
    }

    fn image_item(&mut self, image: &str, directory: &Path, item: &ImageItem) {
        match item {
            ImageItem::BeforeStart(hook)
            | ImageItem::PreDeploy(hook)
            | ImageItem::PostDeploy(hook)
            | ImageItem::FailedDeploy(hook) => self.hook(image, directory, hook, true),
            ImageItem::Service(service) => {
                self.service_items(image, directory, &service.body.items);
            }
            _ => {}
        }
    }

    fn service_items(&mut self, image: &str, directory: &Path, items: &[ServiceItem]) {
        let features = self.features;
        each_enabled(items, features, &mut |item| {
            self.service_item(image, directory, item);
        });
    }

    fn service_item(&mut self, image: &str, directory: &Path, item: &ServiceItem) {
        match item {
            ServiceItem::BeforeStart(hook)
            | ServiceItem::PreDeploy(hook)
            | ServiceItem::PostDeploy(hook)
            | ServiceItem::FailedDeploy(hook) => self.hook(image, directory, hook, true),
            ServiceItem::Run(hook) => self.hook(image, directory, hook, false),
            _ => {}
        }
    }

    fn hook(&mut self, image: &str, image_dir: &Path, hook: &Hook, always_due: bool) {
        let commands = hook.commands(self.features);
        let changed = hook.when_changed.as_deref().unwrap_or(&[]);
        for command in commands {
            let tool = command
                .tool
                .as_ref()
                .and_then(|tool| PrequelTool::lookup(&tool.name));
            if tool.is_none() && changed.is_empty() && !always_due {
                continue;
            }
            let mut patterns = Vec::new();
            let directory = match tool {
                Some(tool) => {
                    let (directory, lockfile) = workspace_dir(self.root, image_dir, tool);
                    patterns.push(lockfile);
                    directory
                }
                None => image_dir.to_path_buf(),
            };
            for pattern in changed {
                patterns.push(clean(&image_dir.join(pattern)));
            }
            patterns.dedup();
            let command = tool.map_or_else(|| command.text(), |tool| tool.install.to_string());
            let stamp = stamp_of(&stamp_inputs(
                self.root,
                &directory,
                tool.map(|tool| tool.name),
                &patterns,
            ));
            let key = (
                image.to_string(),
                directory.clone(),
                command.clone(),
                patterns.clone(),
            );
            if !self.seen.insert(key) {
                continue;
            }
            let rest = stamp_of(&stamp_inputs(
                self.root,
                &directory,
                tool.map(|tool| tool.name),
                &[],
            ));
            self.nodes.push(SetupNode {
                image: image.to_string(),
                directory,
                command,
                tool: tool.map(|tool| tool.name.to_string()),
                patterns,
                stamp,
                rest,
            });
        }
    }
}

/// The workspace `tool` installs in for `image_dir`: the nearest folder holding one of its lockfiles.
/// When no folder up to the root holds one (a fresh project), the workspace is `image_dir` and the
/// lockfile is the tool's preferred name there: the install writes that file, and every later boot
/// reads it. Both are root-relative.
fn workspace_dir<R: InputSource + ?Sized>(
    root: &R,
    image_dir: &Path,
    tool: &PrequelTool,
) -> (PathBuf, PathBuf) {
    tool.find_workspace(root, image_dir).unwrap_or_else(|| {
        (
            image_dir.to_path_buf(),
            clean(&image_dir.join(tool.lockfile)),
        )
    })
}
