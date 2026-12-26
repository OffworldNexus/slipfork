//! `slipfork auth`: pairs this machine with one OSPP v1 endpoint and saves `<state_dir>/ospp.json`.
//!
//! The composition root injects the state directory and the machine name. This module reads the
//! pairing record, asks `slipfork-ospp` to resolve the endpoint and run the pairing, and renders
//! the one success or refusal. Server text never reaches the terminal: a refusal's words come from
//! the table below, and anything else is sanitised before it is printed.

use std::process::ExitCode;
use std::sync::Arc;

use serde_json::json;
use slipfork_ospp::pairing::{guard_record, is_invisible_format, resolve_endpoint};
use slipfork_ospp::{
    FileDeviceKeyStore, LivePairingUrl, OsppClient, OsppError, OsppTimeouts, PairPhase,
    PairingStore, SoftwareP256Signer, WsOsppClient,
};

use crate::commands::Session;
use crate::ui::report::StreamKind;

/// The name `auth` pairs under when the kernel's host name cannot be read; it warns first.
const FALLBACK_MACHINE: &str = "localhost";

/// The `next:` line for an endpoint the rules refuse (`specs/05` §5.1).
const BAD_ENDPOINT_NEXT: &str =
    "use wss://, or ws:// on localhost, 127.0.0.1, or ::1 with no credentials, query, or fragment";

/// Parsed `slipfork auth` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthArgs {
    /// `--ospp-endpoint`: wins over the positional URL and the saved record.
    pub endpoint: Option<String>,
    /// The positional endpoint URL.
    pub positional: Option<String>,
    /// `--json`: one object on stdout; the pair URL goes to stderr and progress is silent.
    pub json: bool,
}

/// The server's `error` codes with the exact `error:` body and `next:` remedy from `specs/05` §5.1.
const SERVER_REFUSALS: [(&str, &str, &str); 12] = [
    (
        "unsupported_version",
        "CI speaks a different ospp-v1 version",
        "update slipfork to a release that speaks ospp-v1 version 2",
    ),
    (
        "unsupported_auth",
        "CI accepts no key method slipfork offers",
        "ask the CI provider to enable the p256 key method",
    ),
    (
        "unsupported_encryption",
        "CI offers no encryption slipfork can use",
        "update slipfork to a release that supports hpke-p256",
    ),
    (
        "unauthorized_key",
        "this machine's key may not act on this project",
        "sign in to CI as the account that owns this project, then run slipfork auth again",
    ),
    (
        "unknown_remote",
        "CI does not know this project's Git remote",
        "connect the remote in CI, then run slipfork up",
    ),
    (
        "bad_proof",
        "CI could not verify this machine's signature",
        "run slipfork auth again; if it repeats, run slipfork doctor and report the output",
    ),
    (
        "rejected",
        "the pairing was denied in the browser",
        "run slipfork auth again and approve the pairing",
    ),
    (
        "already_paired",
        "this machine's key is already enrolled in CI",
        "ask the CI owner to remove the old enrolment, then run slipfork auth again",
    ),
    (
        "throttled",
        "CI is rate-limiting pairing from this machine",
        "wait, then run slipfork auth again",
    ),
    (
        "unresolved",
        "CI has no value for a template lookup in this project",
        "add the missing CI variable or resource, then run slipfork up",
    ),
    (
        "dump_unavailable",
        "CI has no sealed dump for that resource",
        "check the resource path in the Forkfile, then run slipfork up",
    ),
    (
        "bad_frame",
        "CI rejected a frame that breaks ospp-v1",
        "update slipfork; if it repeats, run slipfork doctor and report the output",
    ),
];

/// One refusal: its stable `--json` code, the `error:` body, and the single `next:` remedy.
struct Refusal {
    code: String,
    message: String,
    next: &'static str,
}

impl Session {
    /// Pairs this machine with one endpoint and saves the record on approval.
    pub fn auth(&self, args: &AuthArgs) -> ExitCode {
        let json = args.json;
        let store = PairingStore::new(&self.host().state_dir);
        let record_path = store.path().display().to_string();
        let remedy = format!("delete {record_path} and run slipfork auth <endpoint-url>");

        let record = match store.load() {
            Ok(record) => record,
            Err(error) => {
                let cause = sanitize(&cause(&error));
                return self.report(
                    "pairing-store",
                    &format!("cannot read the pairing record: {cause}"),
                    &remedy,
                    json,
                );
            }
        };
        let endpoint = match resolve_endpoint(
            args.endpoint.as_deref(),
            args.positional.as_deref(),
            record.as_ref(),
        ) {
            Ok(endpoint) => endpoint,
            Err(OsppError::NoEndpoint) => {
                return self.report(
                    "no-endpoint",
                    "this machine has no OSPP endpoint",
                    "slipfork auth <endpoint-url>",
                    json,
                );
            }
            Err(OsppError::InvalidEndpoint { .. }) => {
                return self.report(
                    "bad-endpoint",
                    "endpoint is not a valid ospp-v1 URL",
                    BAD_ENDPOINT_NEXT,
                    json,
                );
            }
            Err(error) => return self.pairing_refusal(&error, json),
        };
        match guard_record(record.as_ref(), &endpoint) {
            Ok(()) => {}
            Err(OsppError::EndpointMismatch { saved }) => {
                return self.report(
                    "ospp",
                    &format!("this machine is already paired with {}", sanitize(&saved)),
                    &remedy,
                    json,
                );
            }
            Err(error) => return self.pairing_refusal(&error, json),
        }

        let key_store = FileDeviceKeyStore::new(self.host().state_dir.join("device-key.json"));
        let signer = match SoftwareP256Signer::from_store(&key_store) {
            Ok(signer) => signer,
            Err(error) => return self.pairing_refusal(&error, json),
        };
        let machine = self.machine_name();

        let endpoint_text = endpoint.as_str().to_owned();
        let client = WsOsppClient::new(
            endpoint,
            Arc::new(signer),
            Some(store.path().to_path_buf()),
            OsppTimeouts::default(),
        );
        let palette = self.renderer().palette();
        let mut phase = |step: PairPhase| {
            if !json {
                let _ = self
                    .renderer()
                    .emit_text(StreamKind::Stderr, &format!("{}\n", phase_text(step)));
            }
        };
        let mut show_url = |live: &LivePairingUrl| -> Result<(), OsppError> {
            let (stream, text) = if json {
                (StreamKind::Stderr, live.as_str().to_owned())
            } else {
                (StreamKind::Stdout, palette.url(live.as_str()))
            };
            self.renderer()
                .emit_text(stream, &format!("{text}\n"))
                .map_err(|error| OsppError::Transport {
                    kind: "io",
                    message: error.to_string(),
                })
        };
        let approval = match client.pair(&machine, &mut phase, &mut show_url) {
            Ok(approval) => approval,
            Err(error) => return self.pairing_refusal(&error, json),
        };

        if json {
            return self.renderer().json_exit(&json!({
                "endpoint": endpoint_text,
                "account": approval.account,
                "machine": approval.machine,
            }));
        }
        let fingerprint: String = approval.public_key.chars().take(4).collect();
        let text = format!(
            "[auth] paired p256:{fingerprint}… account={}\nnext: {}\n",
            sanitize(&approval.account),
            palette.next("slipfork up"),
        );
        self.renderer().emit_text_exit(StreamKind::Stdout, &text)
    }

    /// The name this machine pairs under. An unreadable host name warns on stderr first, so the
    /// fallback is never silent.
    fn machine_name(&self) -> String {
        if !self.machine.is_empty() {
            return self.machine.clone();
        }
        let _ = self.renderer().emit_text(
            StreamKind::Stderr,
            "warning: cannot read this machine's host name from /proc/sys/kernel/hostname; pairing as localhost\nnext: set the host name, then run slipfork auth again\n",
        );
        FALLBACK_MACHINE.to_owned()
    }

    fn pairing_refusal(&self, error: &OsppError, json: bool) -> ExitCode {
        let refusal = refusal(error);
        self.report(&refusal.code, &refusal.message, refusal.next, json)
    }
}

fn phase_text(phase: PairPhase) -> &'static str {
    match phase {
        PairPhase::SolvingAltcha => "→ solving ALTCHA",
        PairPhase::AwaitingApproval => "→ awaiting approval",
        PairPhase::Approved => "→ approved",
    }
}

/// Maps a local or transport failure, or a server `error` frame, to its refusal row.
fn refusal(error: &OsppError) -> Refusal {
    match error {
        OsppError::Server { code, .. } => server_refusal(code),
        OsppError::PairingWindowClosed => Refusal {
            code: "ospp".to_owned(),
            message: "the pairing window closed before anyone approved it".to_owned(),
            next: "run slipfork auth again",
        },
        other => Refusal {
            code: "ospp".to_owned(),
            message: sanitize(&other.to_string()),
            next: "run slipfork auth again, or check the endpoint",
        },
    }
}

/// The refusal for one server `error` code: a table row when the code is in `specs/05` §5.1,
/// otherwise the code itself reduced to letters, digits and underscores.
fn server_refusal(code: &str) -> Refusal {
    if let Some((known, message, next)) =
        SERVER_REFUSALS.iter().find(|(known, _, _)| *known == code)
    {
        return Refusal {
            code: (*known).to_owned(),
            message: (*message).to_owned(),
            next,
        };
    }
    let shown: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(40)
        .collect();
    Refusal {
        code: if shown.is_empty() {
            "server".to_owned()
        } else {
            shown.clone()
        },
        message: format!("CI sent an unrecognised error code: {shown}"),
        next: "update slipfork; if it repeats, run slipfork doctor and report the output",
    }
}

fn cause(error: &OsppError) -> String {
    match error {
        OsppError::State { message, .. } | OsppError::InvalidPairingUrl(message) => message.clone(),
        other => other.to_string(),
    }
}

/// Drops invisible bidi and format characters, turns control characters into spaces, and bounds
/// the length, so a server string can never reach the terminal as a control sequence or as text
/// reordered by a bidi override.
fn sanitize(text: &str) -> String {
    let flat: String = text
        .chars()
        .filter(|c| !is_invisible_format(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    flat.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(240)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spec_server_code_maps_to_its_exact_error_and_next_lines() {
        let expected = [
            (
                "unsupported_version",
                "CI speaks a different ospp-v1 version",
                "update slipfork to a release that speaks ospp-v1 version 2",
            ),
            (
                "unsupported_auth",
                "CI accepts no key method slipfork offers",
                "ask the CI provider to enable the p256 key method",
            ),
            (
                "unsupported_encryption",
                "CI offers no encryption slipfork can use",
                "update slipfork to a release that supports hpke-p256",
            ),
            (
                "unauthorized_key",
                "this machine's key may not act on this project",
                "sign in to CI as the account that owns this project, then run slipfork auth again",
            ),
            (
                "unknown_remote",
                "CI does not know this project's Git remote",
                "connect the remote in CI, then run slipfork up",
            ),
            (
                "bad_proof",
                "CI could not verify this machine's signature",
                "run slipfork auth again; if it repeats, run slipfork doctor and report the output",
            ),
            (
                "rejected",
                "the pairing was denied in the browser",
                "run slipfork auth again and approve the pairing",
            ),
            (
                "already_paired",
                "this machine's key is already enrolled in CI",
                "ask the CI owner to remove the old enrolment, then run slipfork auth again",
            ),
            (
                "throttled",
                "CI is rate-limiting pairing from this machine",
                "wait, then run slipfork auth again",
            ),
            (
                "unresolved",
                "CI has no value for a template lookup in this project",
                "add the missing CI variable or resource, then run slipfork up",
            ),
            (
                "dump_unavailable",
                "CI has no sealed dump for that resource",
                "check the resource path in the Forkfile, then run slipfork up",
            ),
            (
                "bad_frame",
                "CI rejected a frame that breaks ospp-v1",
                "update slipfork; if it repeats, run slipfork doctor and report the output",
            ),
        ];
        for (code, message, next) in expected {
            let refusal = server_refusal(code);
            assert_eq!(refusal.code, code);
            assert_eq!(refusal.message, message);
            assert_eq!(refusal.next, next);
        }
    }

    #[test]
    fn an_unknown_server_code_is_reduced_to_a_plain_token() {
        let refusal = server_refusal("weird\u{1b}[31m code");
        assert_eq!(refusal.code, "weird31mcode");
        assert_eq!(
            refusal.message,
            "CI sent an unrecognised error code: weird31mcode"
        );
        assert_eq!(
            refusal.next,
            "update slipfork; if it repeats, run slipfork doctor and report the output"
        );
        assert_eq!(server_refusal("!!!").code, "server");
    }

    #[test]
    fn sanitize_drops_bidi_and_invisible_characters_and_flattens_lines() {
        assert_eq!(
            sanitize("a\u{202E}b\u{200B}c\u{FEFF}d\nline\u{2066}x\u{2069}"),
            "abcd linex"
        );
        assert_eq!(sanitize("\u{1b}[2Jplain\r\n"), "[2Jplain");
    }
}
