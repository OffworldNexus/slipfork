//! Daemon frame decoding: one NDJSON reply, and the refusal frame sent before a descriptor.

use serde_json::Value;

use crate::daemon::wire;

use super::DaemonError;

/// Parses one daemon frame; `Ok(Some(value))` is the final reply, `Ok(None)` an event.
pub(super) fn parse_response(
    line: &str,
    id: &str,
    on_event: &mut dyn FnMut(&Value),
) -> Result<Option<Value>, DaemonError> {
    let response: wire::Response = serde_json::from_str(line.trim()).map_err(|error| {
        DaemonError::new("protocol", format!("malformed daemon frame: {error}"))
    })?;
    if response.v != wire::VERSION {
        return Err(DaemonError::new(
            "protocol",
            format!(
                "the daemon speaks protocol v{}; this client speaks v{}",
                response.v,
                wire::VERSION
            ),
        ));
    }
    if response.id != id {
        return Err(DaemonError::new(
            "protocol",
            format!("unexpected daemon reply id `{}` for `{id}`", response.id),
        ));
    }
    if let Some(event) = response.event {
        on_event(&event);
        return Ok(None);
    }
    if let Some(error) = response.error {
        return Err(DaemonError {
            code: error.code,
            message: error.message,
            runtime: error.runtime,
        });
    }
    Ok(Some(response.ok.unwrap_or(Value::Null)))
}

/// Decodes a pre-descriptor daemon refusal frame into its exact typed error.
///
/// A PTY refusal (`shell-refused` for `s3`/unknown targets, `world-booting`, …) arrives as a plain
/// NDJSON `{"id":…,"error":{code,message}}` frame instead of the `pty` + `SCM_RIGHTS` payload.
pub(super) fn refusal_frame(payload: &[u8]) -> Option<DaemonError> {
    let response: wire::Response = serde_json::from_slice(payload).ok()?;
    let failure = response.error?;
    let mut error = DaemonError::new(&failure.code, failure.message);
    error.runtime = failure.runtime;
    Some(error)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{parse_response, refusal_frame};
    use crate::daemon::{Failure, wire};

    const RAW: &str = "Resource temporarily unavailable (os error 11)";

    /// The error frame the daemon writes for `failure` under request `req-1`, as text.
    fn server_line(failure: &Failure) -> String {
        String::from_utf8(wire::failure("req-1", failure)).expect("the frame is UTF-8")
    }

    #[test]
    fn the_runtime_row_survives_the_daemon_frame_to_the_client() {
        let failure = Failure::new("out-of-process-slots", "m").with_runtime(Some(RAW.to_owned()));
        let line = server_line(&failure);
        let error = parse_response(&line, "req-1", &mut |_: &Value| {})
            .expect_err("an error frame is a refusal");
        assert_eq!(error.code, "out-of-process-slots");
        assert_eq!(error.message, "m");
        assert_eq!(error.runtime.as_deref(), Some(RAW));
        let refused = refusal_frame(line.as_bytes()).expect("a refusal frame");
        assert_eq!(refused.code, "out-of-process-slots");
        assert_eq!(refused.message, "m");
        assert_eq!(refused.runtime.as_deref(), Some(RAW));
    }

    #[test]
    fn no_runtime_writes_no_key_and_reads_back_as_none() {
        let line = server_line(&Failure::new("out-of-process-slots", "m"));
        assert!(
            !line.contains("\"runtime\""),
            "no key without a runtime: {line}"
        );
        let error = parse_response(&line, "req-1", &mut |_: &Value| {})
            .expect_err("an error frame is a refusal");
        assert_eq!(error.runtime, None);
    }

    #[test]
    fn a_frame_from_an_older_daemon_reads_back_as_none() {
        let line = format!(
            r#"{{"v":{},"id":"req-1","error":{{"code":"x","message":"m"}}}}"#,
            wire::VERSION
        );
        let error = parse_response(&line, "req-1", &mut |_: &Value| {})
            .expect_err("an error frame is a refusal");
        assert_eq!(error.runtime, None);
        assert_eq!(refusal_frame(line.as_bytes()).and_then(|e| e.runtime), None);
    }
}
