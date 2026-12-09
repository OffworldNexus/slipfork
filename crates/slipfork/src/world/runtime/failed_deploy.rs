//! Failed-deploy hooks: the `failed-deploy` commands a boot runs once when it fails.
//!
//! A hook runs through [`WorldRuntime::execute_at`], so it sees the same bound env, the same live
//! gutter, and a run capture `slipfork logs -r` replays. It never touches a stamp, never joins the
//! plan frame, and never emits a `failed` frame: the daemon takes the first `failed` frame as the
//! boot's message, so the original failure stays the only one.

use std::sync::Arc;
use std::time::Instant;

use serde_json::{Value, json};
use slipfork_world::{
    BootEvent, BootKind, BootState, BootStep, FailedHook, HookPhase, Stream, WorldPlan,
};

use super::WorldRuntime;
use crate::world::supervise::{BootSink, events::boot_event_json};

/// The counter every hook frame carries: none. A hook is not a plan row, so its rows print no
/// `[i/n]` and never change the plan's denominator.
const UNNUMBERED: (usize, usize) = (0, 0);

impl WorldRuntime {
    /// Runs the hooks scoped to a failure at plan step `failed_step`, once each, in declaration
    /// order. The caller runs this after every in-flight step settled and before it announces the
    /// original `failed` frame, so no hook can change that frame or its exit code.
    pub(in crate::world) fn run_failed_deploy(&self, plan: &WorldPlan, failed_step: usize) {
        for hook in plan.failed_deploy_for(failed_step) {
            self.run_failed_hook(hook);
        }
    }

    /// One hook's rows: `started`, its streamed output, then `finished`. A failed hook adds one
    /// stderr line naming the hook and its run, and its row settles as `failed`.
    fn run_failed_hook(&self, hook: &FailedHook) {
        let step = BootStep {
            kind: BootKind::Hook,
            image: Some(hook.image.clone()),
            subject: hook.owner.clone(),
            phase: Some(HookPhase::FailedDeploy),
            label: format!("Hook {}:failed-deploy", hook.owner),
            command: Some(hook.command.clone()),
            stamp: None,
            line: hook.line,
            setup_dir: None,
            deps: Vec::new(),
        };
        let name = step.node_name();
        let started = Instant::now();
        let mut opened = boot_event_json(
            &BootEvent::Started {
                step: 0,
                total: 0,
                kind: BootKind::Hook,
                name: name.clone(),
                run_id: None,
            },
            0,
        );
        // `boot_event_json` numbers a started row `step + 1`; a hook row is unnumbered instead.
        opened["step"] = json!(UNNUMBERED.0);
        opened["command"] = json!(hook.command);
        self.send_frame(opened);
        let mut log = BootSink::for_step(
            Arc::clone(&self.emitter),
            UNNUMBERED.0,
            UNNUMBERED.1,
            &step.label,
            &name,
        );
        let finished = match self.execute_at(UNNUMBERED, &step) {
            Ok(done) => BootEvent::Finished {
                step: 0,
                kind: BootKind::Hook,
                name,
                elapsed: started.elapsed(),
                state: done.state,
                detail: done.detail,
                run_id: done.run_id,
            },
            Err(failure) => {
                let first = failure
                    .message
                    .lines()
                    .next()
                    .unwrap_or("hook failed")
                    .to_owned();
                let code = failure
                    .exit_code
                    .map_or_else(String::new, |code| format!(" (exit {code})"));
                log.append_stream(
                    Stream::Stderr,
                    &format!("failed-deploy hook {} failed{code}: {first}", hook.owner),
                );
                if let Some(run_id) = &failure.run_id {
                    log.append_stream(Stream::Stderr, &format!("next: slipfork logs -r {run_id}"));
                }
                BootEvent::Finished {
                    step: 0,
                    kind: BootKind::Hook,
                    name,
                    elapsed: started.elapsed(),
                    state: BootState::Failed,
                    detail: first,
                    run_id: failure.run_id,
                }
            }
        };
        self.send_frame(boot_event_json(&finished, 0));
    }

    fn send_frame(&self, frame: Value) {
        if let Ok(mut emitter) = self.emitter.lock() {
            emitter.send(frame);
        }
    }
}
