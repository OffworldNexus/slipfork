//! Streaming verbs: `exec` target resolution and the `shell` → `exec` pipe hand-off.
//!
//! The daemon never re-renders output: it forwards typed `line`/`divider`/`note`/`eof` events and
//! lets the CLI own gutters and colour. Targets resolve against the world plan the daemon boots from
//! and the pods its live world runs, never against the `ps` view or a `Forkfile` re-parse; the
//! real-PTY links live in [`super::pty`]. A service that
//! is not running, or an image id, resolves to a [`OneOffSpec`]: the supervisor starts a fresh pod
//! for it, and the daemon discards that pod when the command ends.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slipfork_forkfile::{Forkfile, SymbolKind};
use slipfork_world::control::{PROTOCOL_VERSION, Request, StreamClient, list_pods};

use super::super::Failure;
use super::super::rpc::key_of;
use super::core::{Core, World};
use super::plan;
use super::pty::shell_argv;
use crate::ps::{PsKind, PsReply, PsWorld};

mod cwd;
use cwd::PickVerb;

/// Kinds a plain `exec` may target.
const ANY: &[PsKind] = &[
    PsKind::Service,
    PsKind::Image,
    PsKind::Postgres,
    PsKind::Valkey,
];
/// Kinds a `shell` may attach to interactively.
pub(super) const SHELLABLE: &[PsKind] = &[
    PsKind::Service,
    PsKind::Image,
    PsKind::Postgres,
    PsKind::Valkey,
];
/// Kinds the daemon `exec` `select` param (`postgres`) may target.
const DATABASES: &[PsKind] = &[PsKind::Postgres];
/// Kinds the daemon `exec` `select` param (`valkey`) may target.
const CACHES: &[PsKind] = &[PsKind::Valkey];

/// One validated `exec` destination inside a live pod: the owning project, pod id, and argv.
pub(super) struct ExecTarget {
    pub(super) project: PathBuf,
    pub(super) pod: String,
    pub(super) argv: Vec<String>,
}

/// A one-off `exec`: a fresh pod from `image`, with `subject`'s env, started for one command.
pub(super) struct OneOffSpec {
    pub(super) project: PathBuf,
    /// The service id, or the image id when the target was an image.
    pub(super) subject: String,
    pub(super) image: String,
    /// Whether the target was a declared service that is not running (as opposed to an image id).
    pub(super) service: bool,
    pub(super) argv: Vec<String>,
}

impl OneOffSpec {
    /// The one grey (`meta`) line `exec` prints before the command starts in its fresh pod.
    pub(super) fn note(&self) -> String {
        if self.service {
            format!(
                "{} isn't running; running in a fresh pod of image {}",
                self.subject, self.image
            )
        } else {
            format!("running in a fresh pod of image {}", self.image)
        }
    }
}

/// How one `exec` target resolved: a live pod to enter, or a one-off pod to start first.
pub(super) enum ExecLookup {
    Running(ExecTarget),
    OneOff(OneOffSpec),
}

impl Core {
    /// Resolves one `exec` `target`/`argv` pair against the live roster; the one validation path.
    pub(super) fn resolve_exec(&mut self, params: &Value) -> Result<ExecLookup, Failure> {
        let project = project_param(params)?;
        let select = select_param(params);
        let kinds = match select {
            Some(PsKind::Postgres) => DATABASES,
            Some(PsKind::Valkey) => CACHES,
            _ => ANY,
        };
        let target = params.get("target").and_then(Value::as_str);
        let cwd = params.get("cwd").and_then(Value::as_str).map(PathBuf::from);
        let argv: Vec<String> = params
            .get("argv")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if argv.is_empty() {
            return Err(Failure::new(
                "bad-params",
                "`argv` must be a non-empty array",
            ));
        }
        let key = key_of(&project);
        if !self.worlds.contains_key(&key) && self.row_for_project(&project).is_none() {
            return Err(Failure::new(
                "no-world",
                "no world is running in this project",
            ));
        }
        let resolve = self.exec_resolve(project, kinds)?;
        // No named target: the cwd names the image (or its one service) exactly as naming it would.
        let picked = match (target, cwd) {
            (None, Some(cwd)) => Some(resolve.pick_by_cwd(&cwd, PickVerb::Exec)?),
            _ => None,
        };
        let target = picked.as_deref().or(target);
        let ids = resolve.running_ids();
        if let Some(target) = target
            && resolve.is_orphan(target)
        {
            return Err(Failure::new(
                "orphan-pod",
                format!("`{target}` is running but the Forkfile no longer declares it"),
            ));
        }
        if let Some(target) = target
            && !ids.iter().any(|id| id == target)
            && let Some(spec) = resolve.one_off(target, &argv)
        {
            return Ok(ExecLookup::OneOff(spec));
        }
        let pod = choose(target, &ids, select)?;
        Ok(ExecLookup::Running(ExecTarget {
            project: resolve.project,
            pod,
            argv,
        }))
    }

    /// The one lookup both verbs resolve against: the verb's kinds, the world plan's declared
    /// targets, and the pods the live world runs. A world that answers nothing is refused here.
    fn exec_resolve(
        &self,
        project: PathBuf,
        kinds: &'static [PsKind],
    ) -> Result<ExecResolve, Failure> {
        Ok(ExecResolve {
            declared: plan::exec_targets(&project),
            running: self.running_pods(&project)?,
            project,
            kinds,
        })
    }

    /// Opens the world stream for one resolved live `exec` target; the caller pumps stdin.
    pub(super) fn open_exec(
        &mut self,
        params: &Value,
        target: &ExecTarget,
    ) -> Result<(StreamClient, bool), Failure> {
        let stdin = params
            .get("stdin")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let pods_dir = self.live_pods_dir(&target.project)?;
        let mut client = StreamClient::open(&pods_dir)
            .map_err(|error| Failure::new("world-unavailable", error.to_string()))?;
        client
            .send(&Request::Exec {
                v: PROTOCOL_VERSION,
                id: "daemon-exec".to_owned(),
                pod: target.pod.clone(),
                argv: target.argv.clone(),
                stdin,
            })
            .map_err(|error| Failure::new("world-unavailable", error.to_string()))?;
        Ok((client, stdin))
    }

    /// Resolves one `shell` request into the `exec` payload that runs it: the named target, or the
    /// target the cwd picks. The payload carries the shell argv, so `exec` relays it on a PTY or a
    /// pipe, and a one-off pod runs it when the pick is an image with no service.
    pub(crate) fn shell_exec_params(&mut self, params: &Value) -> Result<Value, Failure> {
        let project = project_param(params)?;
        let tty = params.get("tty").and_then(Value::as_bool).unwrap_or(false);
        let mut exec = match params.get("target").and_then(Value::as_str) {
            Some(target) => {
                let plan = self.shell_plan(&project, target, tty)?;
                shell_request(&project, plan.pod, plan.argv)
            }
            None => self.shell_by_cwd(project, params, tty)?,
        };
        for key in ["tty", "cols", "rows"] {
            if let Some(value) = params.get(key) {
                exec[key] = value.clone();
            }
        }
        Ok(exec)
    }

    /// `shell` with no target: the cwd picks the image exactly as `exec` does. A declared service is
    /// shelled into as if it were named; an image with no service runs its shell in a one-off pod.
    fn shell_by_cwd(
        &mut self,
        project: PathBuf,
        params: &Value,
        tty: bool,
    ) -> Result<Value, Failure> {
        let cwd = params
            .get("cwd")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .ok_or_else(|| {
                Failure::new("bad-params", "`cwd` is required when no target is named")
            })?;
        let resolve = self.exec_resolve(project, ANY)?;
        let picked = resolve.pick_by_cwd(&cwd, PickVerb::Shell)?;
        if resolve.is_service(&picked) {
            let plan = self.shell_plan(&resolve.project, &picked, tty)?;
            return Ok(shell_request(&resolve.project, plan.pod, plan.argv));
        }
        let world = self.shell_world_name(&resolve.project)?;
        let argv = shell_argv(&world, &picked, tty);
        Ok(shell_request(&resolve.project, picked, argv))
    }

    /// The name of the world a one-off `shell` runs in, which its prompt shows.
    fn shell_world_name(&mut self, project: &Path) -> Result<String, Failure> {
        let reply = self.ps()?;
        world_rows(&reply, project)
            .next()
            .map(|world| world.world.clone())
            .ok_or_else(|| Failure::new("no-world", "no world is running in this project"))
    }

    /// The ids of the pods the live world's control socket reports running. A booting or absent
    /// world is refused by [`Self::live_pods_dir`]; a live world whose socket does not answer is
    /// refused here, so an unreachable world is never read as "nothing is running".
    fn running_pods(&self, project: &Path) -> Result<Vec<String>, Failure> {
        let pods_dir = self.live_pods_dir(project)?;
        let pods = list_pods(&pods_dir).map_err(|error| {
            Failure::new(
                "world-refused",
                format!("the live world did not list its pods: {error}"),
            )
        })?;
        Ok(pods
            .into_iter()
            .filter(|pod| pod.running)
            .map(|pod| pod.id)
            .collect())
    }

    /// The live world's pod root.
    pub(super) fn live_pods_dir(&self, project: &Path) -> Result<PathBuf, Failure> {
        let entity = self
            .worlds
            .get(&key_of(project))
            .ok_or_else(|| Failure::new("no-world", "no world is running in this project"))?;
        match entity {
            World::Booting { row, .. } => Err(Failure::new(
                "world-booting",
                format!("world `{}` is still starting", row.world_name),
            )),
            World::Live { row, .. } => row
                .pods_dir
                .clone()
                .ok_or_else(|| Failure::new("no-world", "no world is running in this project")),
        }
    }
}

/// One `exec` lookup: the project, the kinds the verb may target, the world plan's declared
/// targets, and the pod ids the live world reports running. Every question about the target is
/// answered from these; no `ps` projection is consulted.
struct ExecResolve {
    project: PathBuf,
    kinds: &'static [PsKind],
    declared: Vec<plan::ExecDecl>,
    running: Vec<String>,
}

impl ExecResolve {
    /// The declared targets of the verb's kinds, in plan order.
    fn targetable(&self) -> impl Iterator<Item = &plan::ExecDecl> {
        self.declared
            .iter()
            .filter(|decl| self.kinds.contains(&decl.kind))
    }

    /// The running ids of the targetable kinds, in first-seen order. An image has no pod of its
    /// own, so it never counts as running.
    fn running_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for decl in self.targetable() {
            if decl.kind != PsKind::Image
                && self.running.contains(&decl.id)
                && !ids.contains(&decl.id)
            {
                ids.push(decl.id.clone());
            }
        }
        ids
    }

    /// Whether `id` is a declared service, which `shell` attaches to rather than one-off-runs.
    fn is_service(&self, id: &str) -> bool {
        self.declared
            .iter()
            .any(|decl| decl.kind == PsKind::Service && decl.id == id)
    }

    /// A running pod whose id no declared target answers to: the Forkfile dropped its service.
    fn is_orphan(&self, target: &str) -> bool {
        self.running.iter().any(|id| id == target)
            && !self.declared.iter().any(|decl| decl.id == target)
    }

    /// A declared service or image that is not running, which a one-off pod can start from.
    fn one_off(&self, target: &str, argv: &[String]) -> Option<OneOffSpec> {
        let decl = self.targetable().find(|decl| {
            decl.id == target && matches!(decl.kind, PsKind::Service | PsKind::Image)
        })?;
        let (image, service) = match decl.kind {
            PsKind::Image => (decl.id.clone(), false),
            _ => (decl.image.clone()?, true),
        };
        Some(OneOffSpec {
            project: self.project.clone(),
            subject: decl.id.clone(),
            image,
            service,
            argv: argv.to_vec(),
        })
    }
}

/// The `select` kind a daemon `exec` asks for. Absent, `any`, and unknown names select no kind,
/// so they fall back to every targetable kind.
fn select_param(params: &Value) -> Option<PsKind> {
    params
        .get("select")
        .and_then(Value::as_str)
        .and_then(|name| serde_json::from_value(Value::from(name)).ok())
}

fn choose(target: Option<&str>, ids: &[String], select: Option<PsKind>) -> Result<String, Failure> {
    if let Some(target) = target {
        if ids.iter().any(|id| id == target) {
            return Ok(target.to_owned());
        }
        return Err(Failure::new(
            "no-target",
            format!("`{target}` is not a running target in this world"),
        ));
    }
    match ids {
        [] => Err(Failure::new(
            "no-target",
            format!("this world declares no running {} target", noun(select)),
        )),
        [only] => Ok(only.clone()),
        many => Err(Failure::new(
            "ambiguous-target",
            format!("{} candidates: {}", many.len(), many.join(", ")),
        )),
    }
}

fn noun(select: Option<PsKind>) -> &'static str {
    match select {
        Some(PsKind::Postgres) => SymbolKind::Postgres.label(),
        Some(PsKind::Valkey) => SymbolKind::Valkey.label(),
        _ => "service",
    }
}

/// The `Forkfile` loaded through the folder-aware compile: `None` when the file is absent or
/// unreadable (nothing to resolve), and the one-line refusal when it is present but cannot boot.
pub(super) fn load_document(project: &Path) -> Result<Option<Forkfile>, String> {
    let Ok(source) = fs::read_to_string(project.join("Forkfile")) else {
        return Ok(None);
    };
    slipfork_forkfile::compile_in(&source, project)
        .map(|checked| Some(*checked.document))
        .map_err(|diagnostics| diagnostics.refusal_line())
}

pub(super) fn project_param(params: &Value) -> Result<PathBuf, Failure> {
    params
        .get("project")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| Failure::new("bad-params", "`project` is required"))
}

/// The `exec` payload one `shell` runs: the project, the pod that answers, and the argv it runs.
fn shell_request(project: &Path, target: String, argv: Vec<String>) -> Value {
    json!({
        "project": project,
        "target": target,
        "argv": argv,
        "select": "any",
        "stdin": true,
    })
}

/// The world matching `project`, plus its forks.
pub(super) fn world_rows<'a>(
    reply: &'a PsReply,
    project: &Path,
) -> impl Iterator<Item = &'a PsWorld> {
    reply
        .worlds
        .iter()
        .flat_map(|world| std::iter::once(world).chain(world.forks.iter()))
        .filter(move |world| world.project == project)
}

/// Turns the world's final reply into the daemon's `ok` payload.
pub(crate) fn finish(
    ok: Option<Value>,
    error: Option<slipfork_world::ControlError>,
) -> Result<Value, Failure> {
    match (error, ok) {
        (Some(error), _) => Err(Failure::new("world-refused", error.message)),
        (None, Some(value)) => Ok(value),
        (None, None) => Err(Failure::new("world-refused", "the world sent no reply")),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{ANY, ExecResolve, load_document, plan};
    use crate::ps::PsKind;

    /// A Forkfile whose missing `./<id>` folder cannot boot surfaces the one-line refusal to its
    /// callers; an absent Forkfile loads nothing, and the folder makes the same Forkfile load.
    #[test]
    fn a_missing_image_folder_surfaces_the_refusal_and_the_folder_loads() {
        let root = tempfile::Builder::new()
            .prefix("stream-compile-in")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        assert!(matches!(load_document(root.path()), Ok(None)));

        std::fs::write(
            root.path().join("Forkfile"),
            "# forkfile: 0.1\n\nimage api {\n  service api {\n    port 8000\n  }\n}\n",
        )
        .expect("write the Forkfile");
        let Err(message) = load_document(root.path()) else {
            panic!("the missing ./api folder must refuse the stream document");
        };
        assert_eq!(
            message,
            "Forkfile:3:7: image `api` has no folder `./api`\nnext: create ./api, or name the folder: image api <dir> {"
        );

        std::fs::create_dir(root.path().join("api")).expect("create ./api");
        assert!(matches!(load_document(root.path()), Ok(Some(_))));
    }

    /// A live pod the Forkfile no longer declares is an orphan, never a target; a declared running
    /// service is a target, and an id nothing runs is neither.
    #[test]
    fn a_running_pod_the_forkfile_dropped_is_an_orphan_not_a_target() {
        let resolve = ExecResolve {
            project: PathBuf::from("/var/tmp/app"),
            kinds: ANY,
            declared: vec![plan::ExecDecl {
                kind: PsKind::Service,
                id: "web".to_owned(),
                image: Some("app".to_owned()),
                context: None,
            }],
            running: vec!["web".to_owned(), "old".to_owned()],
        };
        assert!(resolve.is_orphan("old"));
        assert!(!resolve.is_orphan("web"));
        assert!(!resolve.is_orphan("gone"));
        assert_eq!(resolve.running_ids(), vec!["web".to_owned()]);
    }
}
