//! The `plan` frame: every row a lifecycle verb will print, announced before the first `Started`.
//!
//! The CLI measures its six columns from this single frame, so a name or a state that arrives
//! later can never move a row that is already on screen. Kinds reuse [`kind_name`], the supervisor's
//! own spelling, so a planned row always matches the `Started`/`Finished` frames that follow.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use slipfork_world::{ResourceKind, WorldPlan, world_plan_with};

use crate::ps::PsKind;
use crate::world::features::WorldFeatures;

/// One planned row: `(kind, name)` exactly as the later frames spell them.
pub(crate) type PlannedRow = (String, String);

/// One planned row's 1-based counter in the merged plan the CLI already latched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlanPosition {
    pub(crate) step: u64,
    pub(crate) total: u64,
}

/// Every step of `project`'s world plan; empty when its `Forkfile` does not compile.
pub(crate) fn world_rows(project: &Path) -> Vec<PlannedRow> {
    world_rows_with(project, None)
}

/// Every step of `project`'s world plan with an optional `fork` feature override evaluated in
/// memory over `<project>/.slipfork/features.json` without mutating the parent checkout.
pub(crate) fn world_rows_with(project: &Path, request: Option<&WorldFeatures>) -> Vec<PlannedRow> {
    let Some(plan) = world_plan_for(project, request) else {
        return Vec::new();
    };
    plan.steps
        .iter()
        .map(|step| (step.kind.as_str().to_owned(), step.node_name()))
        .collect()
}

/// The `$env.KEY` keys any step of `project`'s world plan reads, unique, in first-use order.
///
/// Hooks and service `run:` commands keep their `$env.KEY` sites verbatim until `__supervise`
/// lowers them, so this is the set a request's environment must cover before anything starts.
pub(crate) fn env_refs_with(project: &Path, request: Option<&WorldFeatures>) -> Vec<String> {
    let Some(plan) = world_plan_for(project, request) else {
        return Vec::new();
    };
    let mut keys: Vec<String> = Vec::new();
    for command in plan.steps.iter().filter_map(|step| step.command.as_deref()) {
        for key in slipfork_forkfile::EnvRefs::lower(command).keys {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

/// The world plan `project`'s `Forkfile` declares under its features, or `None` when any input
/// fails to load (the caller then plans nothing, exactly as before).
fn world_plan_for(project: &Path, request: Option<&WorldFeatures>) -> Option<WorldPlan> {
    let source = fs::read_to_string(project.join("Forkfile")).ok()?;
    let checked = slipfork_forkfile::compile(&source).ok()?;
    let config = match request {
        Some(override_request) => WorldFeatures::merged(project, override_request),
        None => WorldFeatures::load(project),
    }
    .ok()?;
    let features = config.resolve(&checked.document).ok()?;
    world_plan_with(&checked.document, project, &features).ok()
}

/// One `exec` target the world plan declares: its kind, the id it is addressed by (the pod id a
/// running service or resource answers to, or the image id), and the image it runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExecDecl {
    pub(crate) kind: PsKind,
    pub(crate) id: String,
    /// The enclosing image of a service, the image itself, or `None` for a resource.
    pub(crate) image: Option<String>,
}

/// Every `exec` target `project`'s world plan declares: services, then resources, then images,
/// each in declaration order. That is the order a candidate list has always named them in, so the
/// `N candidates` text stays the same. Empty when the `Forkfile` does not compile, as
/// [`world_rows`] is.
pub(crate) fn exec_targets(project: &Path) -> Vec<ExecDecl> {
    let Some(plan) = world_plan_for(project, None) else {
        return Vec::new();
    };
    let services = plan.services.iter().map(|service| ExecDecl {
        kind: PsKind::Service,
        id: service.id.clone(),
        image: Some(service.image.clone()),
    });
    let resources = plan.resources.iter().map(|resource| ExecDecl {
        kind: resource_kind(&resource.resource),
        id: resource.id.clone(),
        image: None,
    });
    let images = plan.images.iter().map(|image| ExecDecl {
        kind: PsKind::Image,
        id: image.id.clone(),
        image: Some(image.id.clone()),
    });
    services.chain(resources).chain(images).collect()
}

/// The `exec` kind a declared backing resource is targeted as.
fn resource_kind(kind: &ResourceKind) -> PsKind {
    match kind {
        ResourceKind::Postgres => PsKind::Postgres,
        ResourceKind::Valkey => PsKind::Valkey,
        ResourceKind::S3 => PsKind::S3,
    }
}

/// The fork's own prep rows, ahead of the world steps it boots.
pub(crate) fn fork_rows(branch: &str) -> Vec<PlannedRow> {
    vec![
        ("fork".to_owned(), "snapshot".to_owned()),
        ("git".to_owned(), format!("branch {branch}")),
    ]
}

/// One planned frame with owned cells, so `drop` frames never borrow the row vector.
pub(crate) struct PlanFrame {
    kind: String,
    name: String,
    step: u64,
    total: u64,
}

impl PlanFrame {
    /// The `started` frame, carrying the phrase shown while the row runs.
    pub(crate) fn started(&self, label: String) -> Value {
        self.frame("started", label, None, None)
    }

    /// The settled `finished` frame, with its plain detail cell and elapsed time.
    pub(crate) fn finished(&self, label: String, detail: &str, elapsed_ms: u64) -> Value {
        self.frame("finished", label, Some(detail), Some(elapsed_ms))
    }

    fn frame(
        &self,
        event: &str,
        label: String,
        detail: Option<&str>,
        elapsed_ms: Option<u64>,
    ) -> Value {
        let mut frame = json!({
            "event": event,
            "step": self.step,
            "total": self.total,
            "kind": self.kind,
            "name": self.name,
            "label": label,
        });
        if let Some(detail) = detail {
            frame["detail"] = Value::String(detail.to_owned());
        }
        if let Some(elapsed_ms) = elapsed_ms {
            frame["elapsed_ms"] = Value::from(elapsed_ms);
        }
        frame
    }
}

/// The two frames of one repeated `drop` phase.
pub(crate) struct DropPhase {
    started: PlanFrame,
    finished: PlanFrame,
}

impl DropPhase {
    /// The phase's `started` frame, carrying the phrase shown while the row runs.
    pub(crate) fn started(&self, label: String) -> Value {
        self.started.started(label)
    }

    /// The phase's settled `finished` frame, with its plain detail cell and elapsed time.
    pub(crate) fn finished(&self, label: String, detail: &str, elapsed_ms: u64) -> Value {
        self.finished.finished(label, detail, elapsed_ms)
    }
}

/// `drop <name>`'s one transparent plan: two rows plus the frames that echo them.
pub(crate) struct DropPlan {
    pub(crate) rows: Vec<PlannedRow>,
    pub(crate) stop: DropPhase,
    pub(crate) delete: DropPhase,
}

/// Builds `drop <name>`'s two rows and both phase frames together, so `[1/2]`/`[2/2]` and
/// `total = rows.len()` cannot disagree by construction.
pub(crate) fn drop_plan(name: &str) -> DropPlan {
    let rows: Vec<PlannedRow> = [("stop", name), ("delete", name)]
        .into_iter()
        .map(|(kind, name)| (kind.to_owned(), name.to_owned()))
        .collect();
    let total = total(&rows);
    let phase = |kind: &str, step: u64| DropPhase {
        started: PlanFrame {
            kind: kind.to_owned(),
            name: name.to_owned(),
            step,
            total,
        },
        finished: PlanFrame {
            kind: kind.to_owned(),
            name: name.to_owned(),
            step,
            total,
        },
    };
    DropPlan {
        stop: phase("stop", 1),
        delete: phase("delete", 2),
        rows,
    }
}

/// The merged plan's row count, as every per-row `step`/`total` frame echoes it.
pub(crate) fn total(rows: &[PlannedRow]) -> u64 {
    u64::try_from(rows.len()).unwrap_or(u64::MAX)
}

/// The 1-based position of a planned row, matched by the exact `kind` and `name` the later
/// `started`/`finished` frames carry.
pub(crate) fn index(rows: &[PlannedRow], kind: &str, name: &str) -> Option<u64> {
    occurrence(rows, kind, name, 1)
}

/// One prep frame: the `fork` snapshot, the `git` branch switch, or a `drop` phase row.
///
/// Its counter is resolved once from the merged plan, so `--json` can never disagree with the
/// already latched `plan` frame.
pub(crate) struct PrepFrame<'a> {
    kind: &'a str,
    name: &'a str,
    step: u64,
    total: u64,
}

impl<'a> PrepFrame<'a> {
    /// A prep row announced in the merged plan, falling back only if the row was absent.
    pub(crate) fn planned(
        rows: &[PlannedRow],
        kind: &'a str,
        name: &'a str,
        position: u64,
    ) -> Self {
        Self {
            kind,
            name,
            step: index(rows, kind, name).unwrap_or(position),
            total: total(rows),
        }
    }

    /// The `started` frame, carrying the phrase shown while the row runs.
    pub(crate) fn started(&self, label: String) -> Value {
        self.frame("started", label, None, None)
    }

    /// The settled `finished` frame, with its plain detail cell and elapsed time.
    pub(crate) fn finished(&self, label: String, detail: &str, elapsed_ms: u64) -> Value {
        self.frame("finished", label, Some(detail), Some(elapsed_ms))
    }

    fn frame(
        &self,
        event: &str,
        label: String,
        detail: Option<&str>,
        elapsed_ms: Option<u64>,
    ) -> Value {
        let mut frame = json!({
            "event": event,
            "step": self.step,
            "total": self.total,
            "kind": self.kind,
            "name": self.name,
            "label": label,
        });
        if let Some(detail) = detail {
            frame["detail"] = Value::String(detail.to_owned());
        }
        if let Some(elapsed_ms) = elapsed_ms {
            frame["elapsed_ms"] = Value::from(elapsed_ms);
        }
        frame
    }
}

/// The `nth` (1-based) occurrence of a planned row, matched by the exact kind and name.
fn occurrence(rows: &[PlannedRow], kind: &str, name: &str, nth: usize) -> Option<u64> {
    rows.iter()
        .enumerate()
        .filter(|(_, (planned_kind, planned_name))| planned_kind == kind && planned_name == name)
        .nth(nth.saturating_sub(1))
        .and_then(|(position, _)| u64::try_from(position).ok())
        .map(|position| position + 1)
}

/// Emits the one `plan` frame; `total` is how many rows the verb will finish (0 means all rows).
pub(crate) fn emit(rows: &[PlannedRow], total: usize, emit: &mut dyn FnMut(Value)) {
    if rows.is_empty() {
        return;
    }
    let total = if total == 0 { rows.len() } else { total };
    emit(json!({
        "event": "plan",
        "rows": rows
            .iter()
            .map(|(kind, name)| json!({ "kind": kind, "name": name }))
            .collect::<Vec<_>>(),
        "total": total,
    }));
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{fork_rows, world_rows, world_rows_with};
    use crate::world::features::WorldFeatures;
    use slipfork_forkfile::FeatureEdit;

    #[test]
    fn world_rows_list_every_declared_step_and_a_bad_forkfile_lists_nothing() {
        let root = tempfile::Builder::new()
            .prefix("slipfork-plan-rows")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        fs::write(
            root.path().join("Forkfile"),
            "# forkfile: 0.1\nimage base from python:3.13-slim {\n  service api {\n    run: sleep 3600\n  }\n}\n",
        )
        .expect("write a Forkfile");
        let rows = world_rows(root.path());
        let rendered: Vec<String> = rows
            .iter()
            .map(|(kind, name)| format!("{kind} {name}"))
            .collect();
        assert!(
            rendered.iter().any(|row| row == "service api"),
            "{rendered:?}"
        );
        assert!(
            rendered.iter().any(|row| row == "image base"),
            "{rendered:?}"
        );

        fs::write(root.path().join("Forkfile"), "not a forkfile\n").expect("write garbage");
        assert!(world_rows(root.path()).is_empty());
        assert!(world_rows(&root.path().join("missing")).is_empty());
    }

    #[test]
    fn fork_rows_name_the_two_prep_steps_before_the_world_boots() {
        assert_eq!(
            fork_rows("feat-auth"),
            vec![
                ("fork".to_owned(), "snapshot".to_owned()),
                ("git".to_owned(), "branch feat-auth".to_owned()),
            ]
        );
    }

    #[test]
    fn world_rows_with_evaluates_fork_feature_overrides_without_touching_parent() {
        let root = tempfile::Builder::new()
            .prefix("slipfork-plan-override")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        fs::write(
            root.path().join("Forkfile"),
            "# forkfile: 0.1\nfeatures {\n  dev = [mail]\n  mail\n}\nimage base from python:3.13-slim {\n  service api {\n    run: sleep 3600\n  }\n}\non mail {\n  image mailpit from axllent/mailpit:latest {\n    service mailpit {\n      port 8025\n    }\n  }\n}\n",
        )
        .expect("write a Forkfile");
        let default_rows = world_rows(root.path());
        assert!(default_rows.iter().any(|(_, name)| name == "mailpit"));

        let prod_override = WorldFeatures::new(false, vec![FeatureEdit::Disable("dev".to_owned())]);
        let prod_rows = world_rows_with(root.path(), Some(&prod_override));
        assert!(
            prod_rows.iter().all(|(_, name)| name != "mailpit"),
            "`-F -dev` must omit `mailpit` from the fork's announced plan: {prod_rows:?}"
        );
        assert!(
            !WorldFeatures::path(root.path()).exists(),
            "evaluating the fork's plan must never write the parent's features.json"
        );
    }

    /// The `exec` owner reads the declared images and services with their kind and image, and a
    /// bad `Forkfile` declares none (the same fail-closed rule as the plan rows).
    #[test]
    fn exec_targets_declare_each_image_and_service_with_its_kind_and_image() {
        let root = tempfile::Builder::new()
            .prefix("slipfork-plan-exec")
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory");
        fs::write(
            root.path().join("Forkfile"),
            "# forkfile: 0.1\nimage base from python:3.13-slim {\n  service api {\n    run: sleep 3600\n  }\n}\n",
        )
        .expect("write a Forkfile");
        assert_eq!(
            super::exec_targets(root.path()),
            vec![
                super::ExecDecl {
                    kind: crate::ps::PsKind::Service,
                    id: "api".to_owned(),
                    image: Some("base".to_owned()),
                },
                super::ExecDecl {
                    kind: crate::ps::PsKind::Image,
                    id: "base".to_owned(),
                    image: Some("base".to_owned()),
                },
            ]
        );

        fs::write(root.path().join("Forkfile"), "not a forkfile\n").expect("write garbage");
        assert!(super::exec_targets(root.path()).is_empty());
    }

    /// M3.133: `drop` is one two-row plan (one row per step); both phase frames are built from
    /// the same rows, so `[1/2]`/`[2/2]` and `total = 2` are guaranteed by construction.
    #[test]
    fn drop_plan_builds_two_rows_and_their_frames_together() {
        let plan = super::drop_plan("jello");
        assert_eq!(
            plan.rows,
            vec![
                ("stop".to_owned(), "jello".to_owned()),
                ("delete".to_owned(), "jello".to_owned()),
            ]
        );
        for (frame, (step, kind)) in [
            (plan.stop.started("stopping jello".to_owned()), (1, "stop")),
            (
                plan.stop
                    .finished("stopped".to_owned(), "pods stopped", 100),
                (1, "stop"),
            ),
            (
                plan.delete.started("deleting jello".to_owned()),
                (2, "delete"),
            ),
            (
                plan.delete
                    .finished("deleted".to_owned(), "project + world data", 101),
                (2, "delete"),
            ),
        ] {
            assert_eq!(frame["step"], step, "{frame}");
            assert_eq!(frame["total"], 2, "{frame}");
            assert_eq!(frame["kind"], kind, "{frame}");
            assert_eq!(frame["name"], "jello", "{frame}");
        }
    }
}
