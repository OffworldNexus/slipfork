//! Setup/hook pods and long-lived service pods, staged with zero supervisor lock held.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::Ordering;

use slipfork_forkfile::{PrequelTool, node_env_name, pnpm_store_moved, uv_interpreter_mismatch};
use slipfork_world::{BootFailure, BootState, BootStep, HeldFolder, PodSpec, StepOutcome, Stream};

use super::WorldRuntime;
use super::exit_line;
use super::helpers::{LaunchRoots, ServiceLaunch, merge_path, shell_command, upsert_env};
use super::nodes::{is_pnpm_install, node_build_remedy, node_manifest_remedy};
use super::ready::{Staged, service_ready};
use crate::world::supervise::BootSink;

/// The fix for a `requires-python` the image's own Python cannot satisfy; pods never download one.
const UV_INTERPRETER_REMEDY: &str = "use a base image whose Python satisfies `requires-python` (e.g. `FROM python:3.14-slim`), or lower `requires-python` in pyproject.toml";

#[cfg(test)]
mod tests;

/// uv's `hint:` advice under an error, plus its indented continuation rows. It is written for a
/// terminal user, so the step gutter skips it while the run capture keeps every line.
#[derive(Default)]
struct UvHintBlock {
    open: bool,
}

impl UvHintBlock {
    /// Whether `line` belongs to a `hint:` block. Feed the transcript's lines in order.
    fn hides(&mut self, line: &str) -> bool {
        // uv colours its labels (`CLICOLOR_FORCE=1`), so match on the visible text only.
        let plain: String = crate::ui::segments(line)
            .filter(|(_, escape)| !escape)
            .map(|(slice, _)| slice)
            .collect();
        let trimmed = plain.trim_start();
        if trimmed.starts_with("hint:") {
            self.open = true;
            return true;
        }
        if self.open && plain.starts_with(char::is_whitespace) && !trimmed.is_empty() {
            return true;
        }
        self.open = false;
        false
    }
}

/// The tail lines a failed step's error body keeps. For uv, the `hint:` advice and its indented rows
/// are terminal-only, so the body drops them; every other line, the `error:` cause included, stays
/// in order. Kept lines lose their terminal escapes: the body is plain text in every surface.
fn visible_tail(tail: Vec<String>, is_uv_install: bool) -> Vec<String> {
    let mut hints = UvHintBlock::default();
    tail.into_iter()
        .filter(|line| !(is_uv_install && hints.hides(line)))
        .map(|line| crate::ui::strip(&line).into_owned())
        .collect()
}

impl WorldRuntime {
    pub(super) fn run_once(
        &self,
        step: &BootStep,
        log: &mut BootSink,
    ) -> Result<String, BootFailure> {
        let command = step
            .command
            .clone()
            .ok_or_else(|| BootFailure::new(format!("`{}` has no command", step.label)))?;
        let (command, env_refs) = self.bind_env_refs(&command)?;
        let built = self
            .built_for(step.image.as_ref(), log)
            .map_err(BootFailure::new)?;
        let identity = self
            .identities
            .identity(step.image.as_deref(), &built.rootfs)
            .map_err(|error| {
                log.append_stream(Stream::Stderr, error.cause());
                log.append_stream(Stream::Stderr, error.remedy());
                BootFailure::with_remedy(error.cause(), error.remedy())
            })?;
        let dev = match step.image.as_deref() {
            Some(image) => self
                .dev_mounts
                .dev_for(image, &built)
                .map_err(BootFailure::new)?,
            None => None,
        };
        let rootfs = self
            .clone_rootfs(&built.rootfs, &format!("boot{}", step.line), false)
            .map_err(BootFailure::new)?;
        let binds = self
            .pod_binds(step.image.as_deref(), dev.as_ref())
            .map_err(BootFailure::new)?;
        self.forget_moved_store(step).map_err(BootFailure::new)?;
        let seq = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let mut env = self.pod_env_for(&step.subject, step.image.as_deref(), None);
        upsert_env(&mut env, env_refs);
        let spec = PodSpec {
            id: format!("boot-{seq}"),
            rootfs,
            workdir: dev
                .as_ref()
                .map_or_else(|| built.workdir.clone(), |mount| mount.workdir.clone()),
            argv: vec![
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                shell_command(&command),
            ],
            inherited_env: built.inherited_env,
            env,
            binds,
            files: Vec::new(),
            identity: Some(identity),
        };
        // Setup and hook pods run to completion over `control.sock` with their pipes attached, so
        // independent nodes never stall behind a long `pre-deploy` seed.
        let is_uv_install = PrequelTool::lookup("uv").is_some_and(|tool| tool.install == command);
        let mut uv_hints = UvHintBlock::default();
        let mut tail: VecDeque<String> = VecDeque::new();
        let code = self
            .run_pod_once(&spec, &mut |stream, line| {
                if is_uv_install && uv_hints.hides(line) {
                    log.append_captured(stream, line);
                } else {
                    log.append_stream(stream, line);
                }
                if tail.len() == 10 {
                    tail.pop_front();
                }
                tail.push_back(line.to_owned());
            })
            .map_err(|error| self.boot_failure(&error))?;
        if code == 0 {
            Ok("ok".to_owned())
        } else {
            // A command that printed nothing still leaves one real line in its run capture, so a
            // failed step is never reported against an empty `slipfork logs -r <id>`.
            let line = exit_line(&command, code);
            log.append_stream(Stream::Stdout, &line);
            let tail: Vec<String> = tail.into();
            // The image's Python cannot satisfy `requires-python`: name that one line and its fix,
            // never uv's whole transcript.
            if is_uv_install && let Some(cause) = uv_interpreter_mismatch(&tail) {
                return Err(
                    BootFailure::with_remedy(cause, UV_INTERPRETER_REMEDY).with_exit_code(code)
                );
            }
            // pnpm refused a dependency's build script: that install owns its own remedy.
            let node_remedy = node_build_remedy(&command, &tail)
                .or_else(|| node_manifest_remedy(&command, &tail, self.features.contains("dev")));
            let mut message = line;
            for line in visible_tail(tail, is_uv_install) {
                message.push_str("\n  ");
                message.push_str(&line);
            }
            let failure = match node_remedy {
                Some(remedy) => BootFailure::with_remedy(message, remedy),
                None => BootFailure::new(message),
            };
            Err(failure.with_exit_code(code))
        }
    }

    /// Before a `pnpm install`, drops the install marker of a world-owned `node_modules` that was
    /// filled from another store (by a build that did not pin pnpm 10's). pnpm would refuse to go on
    /// without a terminal; with no marker it installs again over the same packages. Pods write this
    /// folder, so the marker is reached beneath a held folder and never through a link.
    fn forget_moved_store(&self, step: &BootStep) -> Result<(), String> {
        let (Some(command), Some(image), Some(dir)) = (
            step.command.as_deref(),
            step.image.as_deref(),
            step.setup_dir.as_deref(),
        ) else {
            return Ok(());
        };
        if !is_pnpm_install(command) || !self.has_node(Some(image)) {
            return Ok(());
        }
        const MARKER: &str = ".modules.yaml";
        let Ok(env) = HeldFolder::open(&self.env_dir(&node_env_name(image, dir))) else {
            return Ok(());
        };
        match env.read_text(Path::new(MARKER)) {
            Ok(text) if pnpm_store_moved(&text) => env.remove(MARKER).map_err(|error| {
                format!("remove `{}`: {error}", env.path().join(MARKER).display())
            }),
            _ => Ok(()),
        }
    }

    /// Journals the lockfiles a successful `@<tool>` install may have written, then names the stamp
    /// the checkout now holds. A fresh plan computes that digest, so the next `up` and `fork` re-run
    /// nothing. The digests come from the forkfile owner; this runtime only hands them on.
    pub(super) fn settle(
        &self,
        step: &BootStep,
        done: &mut StepOutcome,
    ) -> Result<(), BootFailure> {
        let Some(stamp) = &step.stamp else {
            return Ok(());
        };
        let held = HeldFolder::open(&self.project).map_err(|cause| {
            BootFailure::with_remedy(
                format!(
                    "cannot read the checkout `{}`: {cause}",
                    self.project.display()
                ),
                "next: make the checkout readable, then run `slipfork up` again",
            )
        })?;
        let settled = stamp.settled(&held);
        // Only a tool install whose lockfile alone moved is excused. Anything else journals nothing,
        // so the boot's head check refuses it.
        if stamp.node.tool.is_some() && stamp.node.lock_only_moved(&held) {
            self.setup_writes
                .note(stamp.node.head_part_key(), settled.digest.clone())
                .map_err(|cause| {
                    BootFailure::with_remedy(
                        format!("cannot journal the setup step `{}`: {cause}", step.label),
                        "next: delete the checkout's `.slipfork/setup-writes.json`, then retry `slipfork up`",
                    )
                })?;
        }
        done.stamp = Some(settled);
        Ok(())
    }

    pub(super) fn start_service(
        &self,
        step: &BootStep,
        log: &mut BootSink,
    ) -> Result<Staged, BootFailure> {
        let sigma = step.subject.clone();
        let image = step.image.as_deref().ok_or_else(|| {
            BootFailure::with_remedy(
                format!("service `{sigma}` has no enclosing image"),
                "declare the service inside its image block",
            )
        })?;
        let built = self
            .built_for(step.image.as_ref(), log)
            .map_err(BootFailure::new)?;
        // An unresolvable `USER` must be visible before the pane closes: stream its cause and
        // concrete fix through the step's own gutter, and keep the fix as the envelope remedy.
        let identity = self
            .identities
            .identity(Some(image), &built.rootfs)
            .map_err(|error| {
                log.append_stream(Stream::Stderr, error.cause());
                log.append_stream(Stream::Stderr, error.remedy());
                BootFailure::with_remedy(error.cause(), error.remedy())
            })?;
        // Defense in depth: the same derivation that passed preflight refuses the bind here too.
        let dev = self
            .dev_mounts
            .dev_for(image, &built)
            .map_err(BootFailure::new)?;
        let binds = self
            .pod_binds(Some(image), dev.as_ref())
            .map_err(BootFailure::new)?;
        let rootfs = self
            .clone_rootfs(&built.rootfs, &format!("svc-{sigma}"), true)
            .map_err(BootFailure::new)?;
        let port = self
            .services
            .iter()
            .find(|service| service.id == sigma)
            .and_then(|service| service.port);
        // Build the merged pod env before resolving the launch so a `Forkfile`/image `PATH` is
        // the base the shim directory is prepended to — never something we overwrite.
        let bound = step
            .command
            .as_deref()
            .map(|command| self.bind_env_refs(command))
            .transpose()?;
        let mut env = self.pod_env_for(&step.subject, step.image.as_deref(), port);
        if let Some((_, entries)) = &bound {
            upsert_env(&mut env, entries.clone());
        }
        let path = merge_path(&env, &built.inherited_env);
        let mut launch_env = Vec::new();
        let (argv, display) = if let (Some(label), Some((command, _))) = (&step.command, &bound) {
            let env_dir = self.env_dir(image);
            let nodes = self
                .node_mounts(Some(image), dev.as_ref())
                .map_err(BootFailure::new)?;
            let roots = LaunchRoots {
                project: &self.project,
                dev: dev.as_ref(),
                env: &env_dir,
                workdir: dev
                    .as_ref()
                    .map_or(built.workdir.as_str(), |mount| mount.workdir.as_str()),
                rootfs: &rootfs,
                nodes: &nodes,
            };
            let launch = ServiceLaunch::resolve(&roots, &path, command)?;
            launch_env = launch.env;
            (launch.argv, label.clone())
        } else if built.argv.is_empty() {
            return Err(BootFailure::new(format!(
                "service `{sigma}` declares no `run:` and its image has no `ENTRYPOINT`/`CMD`"
            )));
        } else {
            (built.argv.clone(), built.argv.join(" "))
        };
        let mut spec = PodSpec {
            id: sigma,
            rootfs,
            workdir: dev
                .as_ref()
                .map_or_else(|| built.workdir.clone(), |mount| mount.workdir.clone()),
            argv,
            inherited_env: built.inherited_env,
            env,
            binds,
            files: Vec::new(),
            identity: Some(identity),
        };
        upsert_env(&mut spec.env, launch_env);
        self.launch_pod(&spec)?;
        let ready = service_ready(&self.pods_dir, &spec.id, port, display);
        Ok(Staged {
            state: BootState::Ready,
            detail: "started".to_owned(),
            ready,
            progress: None,
        })
    }
}
