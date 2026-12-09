//! The decoded `logs` RPC request: one value every resolver reads instead of loose params.

use std::path::PathBuf;

use serde_json::Value;
use slipfork_world::LogStore;
use slipfork_world::run_log::RunRecord;

use super::super::super::Failure;
use super::super::stream::project_param;
use super::LogStream;

/// One decoded `logs` request. Its constructors stamp the follow flag and time bounds onto each
/// plan, so no resolver threads them through by hand.
pub(super) struct LogRequest {
    /// The project directory whose world the request targets.
    pub(super) project: PathBuf,
    /// Explicit target ids, in the order the client named them (empty for bare `logs`).
    pub(super) targets: Vec<String>,
    /// Keep the stream attached (`-f`).
    pub(super) follow: bool,
    /// Merge images and pod-backed resources too (`-a`).
    pub(super) all: bool,
    /// Lower bound in epoch milliseconds.
    pub(super) since_ms: Option<u64>,
    /// Upper bound in epoch milliseconds.
    pub(super) until_ms: Option<u64>,
    /// The client asked for the last N rendered lines (`--last`, or `-f`'s default 20).
    pub(super) tail: bool,
    /// List every recorded step run (`--runs`).
    pub(super) runs: bool,
    /// One recorded run to replay (`-r <id>`), as the client spelled it.
    pub(super) run: Option<String>,
}

impl LogRequest {
    /// Decodes the RPC params; only a missing or invalid project is a failure.
    pub(super) fn decode(params: &Value) -> Result<Self, Failure> {
        let targets: Vec<String> = params
            .get("targets")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            project: project_param(params)?,
            targets,
            follow: params
                .get("follow")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            all: params.get("all").and_then(Value::as_bool).unwrap_or(false),
            since_ms: params.get("since_ms").and_then(Value::as_u64),
            until_ms: params.get("until_ms").and_then(Value::as_u64),
            tail: params.get("tail").and_then(Value::as_bool).unwrap_or(false),
            runs: params.get("runs").and_then(Value::as_bool).unwrap_or(false),
            run: params.get("run").and_then(Value::as_str).map(str::to_owned),
        })
    }

    /// A live stream over one world's pod root.
    pub(super) fn live(
        &self,
        pods_dir: PathBuf,
        roster: Vec<String>,
        service: Option<String>,
        pods: Option<Vec<String>>,
    ) -> LogStream {
        LogStream::live(
            pods_dir,
            roster,
            service,
            pods,
            self.follow,
            self.since_ms,
            self.until_ms,
        )
    }

    /// A capture replay over the given ids; `explicit` marks ids the command line named.
    pub(super) fn captures(&self, store: LogStore, ids: Vec<String>, explicit: bool) -> LogStream {
        LogStream::captures(
            store,
            ids,
            explicit,
            self.follow,
            self.since_ms,
            self.until_ms,
        )
    }

    /// A replay of one already-resolved recorded run.
    pub(super) fn run_replay(
        &self,
        store: LogStore,
        run_id: String,
        record: Option<Box<RunRecord>>,
    ) -> LogStream {
        LogStream::run_replay(store, run_id, record, self.since_ms, self.until_ms)
    }
}
