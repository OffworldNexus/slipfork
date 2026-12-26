//! `logs -f` across a reboot. `up` detaches the live world, which ends the followed stream: the
//! follower prints one line, waits for the boot to finish, then reattaches from its newest
//! forwarded timestamp. A reboot that leaves no world replays what the failed boot captured and
//! ends with one refusal; a world that simply stopped ends the follow with one `stopped` line.

use std::path::Path;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::daemon::rpc::key_of;
use crate::daemon::{Daemon, Failure};

use super::super::stream::project_param;

/// How often a waiting follower rechecks its client and the open reboot.
const REBOOT_POLL: Duration = Duration::from_millis(40);

impl Daemon {
    /// Serves one `logs` request. A one-shot read plans and streams; a followed one survives reboots.
    /// The core lock is held only while planning, never while a stream runs.
    pub(crate) fn run_logs(
        &self,
        params: &Value,
        emit: &mut dyn FnMut(Value) -> bool,
        alive: &mut dyn FnMut() -> bool,
    ) -> Result<Value, Failure> {
        if params.get("follow").and_then(Value::as_bool) != Some(true) {
            let plan = self.core()?.plan_logs_stream(params)?;
            return plan.run(emit, alive);
        }
        self.follow_logs(params, emit, alive)
    }

    fn follow_logs(
        &self,
        params: &Value,
        emit: &mut dyn FnMut(Value) -> bool,
        alive: &mut dyn FnMut() -> bool,
    ) -> Result<Value, Failure> {
        let project = project_param(params)?;
        let key = key_of(&project);
        let mut attach = Attach::new(params.clone());
        let mut rebooted = false;
        loop {
            let before = self.reboots.epoch(&key);
            if !before.open {
                let planned = self.core()?.plan_logs_stream(&attach.attach_params());
                // A reboot that opened while planning makes this plan stale: skip it and wait.
                if self.reboots.epoch(&key).started == before.started {
                    let outcome = match planned {
                        Ok(plan) => {
                            plan.run(&mut |event: Value| attach.forward(&mut *emit, event), alive)
                        }
                        // The first attach keeps its refusal; after a reboot a vanished world is a stop.
                        Err(failure) if !rebooted => return Err(failure),
                        Err(failure) => Err(failure),
                    };
                    if !alive() {
                        return Ok(json!({ "closed": true }));
                    }
                    if self.reboots.epoch(&key).started == before.started {
                        return self.finish_stop(&project, &mut attach, outcome, emit);
                    }
                }
            }
            if !self.await_reboot(&key, &project, &mut attach, emit, alive) {
                return Ok(json!({ "closed": true }));
            }
            rebooted = true;
            // Only a boot that failed is a failed reboot, even when its half-started world stays up.
            if self.reboots.epoch(&key).failed {
                return self.failed_reboot(&project, &mut attach, emit, alive);
            }
            if !self.core()?.world_live(&project) {
                // The boot came up and the world was stopped right after (`down`): a stop, not a failure.
                let replay = self.core()?.plan_logs_stream(&attach.replay_params());
                let outcome = match replay {
                    Ok(plan) => {
                        plan.run(&mut |event: Value| attach.forward(&mut *emit, event), alive)
                    }
                    Err(failure) => Err(failure),
                };
                return self.finish_stop(&project, &mut attach, outcome, emit);
            }
        }
    }

    /// Announces one reboot, then waits while its boot is open. `false` once the client has left.
    fn await_reboot(
        &self,
        key: &str,
        project: &Path,
        attach: &mut Attach,
        emit: &mut dyn FnMut(Value) -> bool,
        alive: &mut dyn FnMut() -> bool,
    ) -> bool {
        let name = self.reboot_world_name(project);
        attach.announce(
            emit,
            &format!("── world {name} is rebooting; reattaching ──"),
        );
        loop {
            if !alive() {
                return false;
            }
            if !self.reboots.epoch(key).open {
                return true;
            }
            thread::sleep(REBOOT_POLL);
        }
    }

    /// The reboot left no live world: replay what the failed boot captured, then refuse once.
    fn failed_reboot(
        &self,
        project: &Path,
        attach: &mut Attach,
        emit: &mut dyn FnMut(Value) -> bool,
        alive: &mut dyn FnMut() -> bool,
    ) -> Result<Value, Failure> {
        let name = self.reboot_world_name(project);
        attach.end_history(emit);
        let replay = self.core()?.plan_logs_stream(&attach.replay_params());
        if let Ok(plan) = replay {
            let _ = plan.run(&mut |event: Value| attach.forward(&mut *emit, event), alive);
        }
        Err(Failure::new(
            "world-not-back",
            format!("✗ world {name} did not come back up"),
        ))
    }

    /// A stream ended with no reboot in flight. A live world keeps its own outcome; a world that
    /// stopped ends the follower with one line and no remedy.
    fn finish_stop(
        &self,
        project: &Path,
        attach: &mut Attach,
        outcome: Result<Value, Failure>,
        emit: &mut dyn FnMut(Value) -> bool,
    ) -> Result<Value, Failure> {
        attach.flush_held_eof(emit);
        let live = self.core()?.world_live(project);
        match outcome {
            Ok(value) if live => Ok(value),
            Err(failure) if live => Err(failure),
            _ => {
                let name = self.reboot_world_name(project);
                Attach::divider(emit, &format!("── world {name} stopped ──"));
                Ok(json!({ "closed": false }))
            }
        }
    }

    /// The world's name for the one-line rows; a project with no ledger row names itself.
    fn reboot_world_name(&self, project: &Path) -> String {
        self.core()
            .ok()
            .and_then(|core| core.row_for_project(project))
            .map_or_else(|| "project".to_owned(), |row| row.world_name)
    }
}

/// What one followed request has forwarded, and what its next attach must ask for.
struct Attach {
    /// The request as the client first sent it.
    request: Value,
    /// Newest `ts_ms` of a forwarded line, divider or step row; `None` until one arrives.
    watermark: Option<u64>,
    /// The `(pod, line)` rows forwarded at exactly the watermark: a reattach starts at it inclusive.
    at_watermark: Vec<(String, String)>,
    /// Rows at the watermark the current reattach must not forward again.
    skip: Vec<(String, String)>,
    /// The renderer's history marker went out, so it writes through from here on.
    history_end: bool,
    /// Per-pod `eof` markers, held back until the stream is known to end without a reboot.
    held_eof: Vec<Value>,
}

impl Attach {
    fn new(request: Value) -> Self {
        Self {
            request,
            watermark: None,
            at_watermark: Vec::new(),
            skip: Vec::new(),
            history_end: false,
            held_eof: Vec::new(),
        }
    }

    /// The request for the next attach: from the watermark inclusive, minus the rows already shown.
    fn attach_params(&mut self) -> Value {
        let mut params = self.request.clone();
        if let Some(mark) = self.watermark {
            params["since_ms"] = json!(mark);
            params["tail"] = json!(false);
            self.skip = self.at_watermark.clone();
        }
        params
    }

    /// The same window as a one-shot replay of the captures.
    fn replay_params(&mut self) -> Value {
        let mut params = self.attach_params();
        params["follow"] = json!(false);
        params
    }

    /// Forwards one daemon event; `emit` returning `false` means the client has gone.
    fn forward(&mut self, emit: &mut dyn FnMut(Value) -> bool, event: Value) -> bool {
        match event.get("kind").and_then(Value::as_str) {
            Some("eof") => {
                self.held_eof.push(event);
                return true;
            }
            Some("history_end") => self.history_end = true,
            Some("line" | "divider" | "step") => {
                if let Some(ts_ms) = event.get("ts_ms").and_then(Value::as_u64)
                    && !self.fresh(ts_ms, &event)
                {
                    return true;
                }
            }
            _ => {}
        }
        emit(event)
    }

    /// Advances the watermark over one timestamped row. `false` when a reattach already showed it.
    fn fresh(&mut self, ts_ms: u64, event: &Value) -> bool {
        let key = (
            event
                .get("pod")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            event
                .get("line")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        );
        match self.watermark {
            Some(mark) if ts_ms == mark => {
                if let Some(index) = self.skip.iter().position(|seen| *seen == key) {
                    self.skip.swap_remove(index);
                    return false;
                }
                self.at_watermark.push(key);
                true
            }
            Some(mark) if ts_ms < mark => true,
            _ => {
                self.watermark = Some(ts_ms);
                self.at_watermark = vec![key];
                self.skip.clear();
                true
            }
        }
    }

    /// Announces a reboot. The held `eof` rows belong to the boot that ended. A `--last` renderer
    /// holds its ring until the history marker, so the marker goes out first once rows were shown.
    fn announce(&mut self, emit: &mut dyn FnMut(Value) -> bool, text: &str) {
        self.held_eof.clear();
        if self.watermark.is_some() {
            self.end_history(emit);
        }
        Self::divider(emit, text);
    }

    fn end_history(&mut self, emit: &mut dyn FnMut(Value) -> bool) {
        if !self.history_end {
            self.history_end = true;
            let _ = emit(json!({ "kind": "history_end" }));
        }
    }

    /// One divider row: grey in a terminal, and a valid object under `--json`.
    fn divider(emit: &mut dyn FnMut(Value) -> bool, text: &str) {
        let _ = emit(json!({
            "kind": "divider",
            "pod": "",
            "stream": "combined",
            "line": text,
        }));
    }

    fn flush_held_eof(&mut self, emit: &mut dyn FnMut(Value) -> bool) {
        for event in std::mem::take(&mut self.held_eof) {
            if !emit(event) {
                break;
            }
        }
    }
}
