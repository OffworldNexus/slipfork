//! Bounded retries for transient registry failures: a `5xx` or `429` status, or a connection the
//! peer dropped (reset, aborted, broken pipe, or EOF). Auth, `404`, other `4xx`, DNS, TLS, bad URLs
//! and timeouts are reported on the first try.

use std::io;
use std::time::Duration;

use crate::error::Error;
use crate::runtime::Stream;
use crate::step_log::StepLog;

/// Waits before each retry: three retries after the first attempt, backing off 1 s, 2 s and 4 s.
const BACKOFF: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// One failed attempt, classified before [`run`] decides whether another attempt follows.
pub(super) enum Failure {
    /// Another attempt may succeed; this is the error reported when none does.
    Transient(Error),
    /// Reported as-is, with no retry.
    Final(Error),
    /// A `401` and its `WWW-Authenticate` header (absent when the registry sent none).
    Challenge(Option<String>),
}

impl Failure {
    /// The typed error this failure reports.
    pub(super) fn into_error(self) -> Error {
        match self {
            Self::Transient(error) | Self::Final(error) => error,
            Self::Challenge(header) => Error::Challenge {
                header: header.unwrap_or_default(),
            },
        }
    }
}

/// Classifies a failed request. A `401` becomes a [`Failure::Challenge`] for the token re-mint.
pub(super) fn exchange_failure(url: &str, err: ureq::Error) -> Failure {
    match err {
        ureq::Error::Status(401, response) => {
            Failure::Challenge(response.header("WWW-Authenticate").map(str::to_owned))
        }
        err => plain_failure(url, err),
    }
}

/// Classifies a failed request with no challenge to answer, such as the token mint.
pub(super) fn plain_failure(url: &str, err: ureq::Error) -> Failure {
    let transient = is_transient(&err);
    let error = match err {
        ureq::Error::Status(status, _) => Error::Http {
            url: url.to_owned(),
            status,
        },
        ureq::Error::Transport(transport) => Error::Transport {
            url: url.to_owned(),
            message: transport.to_string(),
        },
    };
    classify(error, transient)
}

/// Classifies a failure while reading a response body.
pub(super) fn io_failure(url: &str, err: io::Error) -> Failure {
    let transient = is_dropped(err.kind());
    classify(
        Error::Transport {
            url: url.to_owned(),
            message: err.to_string(),
        },
        transient,
    )
}

fn classify(error: Error, transient: bool) -> Failure {
    if transient {
        Failure::Transient(error)
    } else {
        Failure::Final(error)
    }
}

/// A `5xx` or `429` status, or an I/O failure on a connection the peer dropped.
fn is_transient(err: &ureq::Error) -> bool {
    match err {
        ureq::Error::Status(status, _) => *status >= 500 || *status == 429,
        ureq::Error::Transport(transport) => {
            transport.kind() == ureq::ErrorKind::Io
                && std::error::Error::source(transport)
                    .and_then(|source| source.downcast_ref::<io::Error>())
                    .is_some_and(|source| is_dropped(source.kind()))
        }
    }
}

/// A connection the peer closed, reset or aborted. Timeouts (`TimedOut`, which ureq also uses for
/// a normalized `WouldBlock`) are not transient: a slow registry is not retried.
fn is_dropped(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::UnexpectedEof
    )
}

/// Runs `attempt` once, then again after each backoff while it fails transiently. Each wait is one
/// stderr line on `log`, so default output shows it; when the last retry fails, that failure's
/// error is returned unchanged.
pub(super) fn run<T>(
    log: &mut StepLog<'_>,
    mut attempt: impl FnMut() -> Result<T, Failure>,
) -> Result<T, Failure> {
    let mut retries = 0;
    loop {
        match attempt() {
            Err(Failure::Transient(error)) => {
                let Some(delay) = BACKOFF.get(retries) else {
                    return Err(Failure::Final(error));
                };
                retries += 1;
                log.line(
                    Stream::Stderr,
                    &format!(
                        "{}; retrying in {}s ({retries}/{})",
                        error.cause(),
                        delay.as_secs(),
                        BACKOFF.len()
                    ),
                );
                std::thread::sleep(*delay);
            }
            outcome => return outcome,
        }
    }
}
