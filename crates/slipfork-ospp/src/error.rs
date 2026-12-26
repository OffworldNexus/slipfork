//! The single typed error for the OSPP v1 client.
//!
//! Every variant is fail-closed and nothing carries a bearer token or private
//! key material: transport and URL failures report a scheme, host, or status —
//! never the full dump URL.

use std::io;

use thiserror::Error;

/// An `ospp-v1` client failure.
#[derive(Debug, Error)]
pub enum OsppError {
    /// The endpoint URL is not a valid `ws(s)://` identity (host only, never secrets).
    #[error("ospp-v1 endpoint {url_host} is invalid: {reason}")]
    InvalidEndpoint {
        /// Host (or `<unparseable>`) reported by the URL, never userinfo.
        url_host: String,
        /// Why the endpoint was refused.
        reason: String,
    },
    /// The out-of-band dump endpoint refused the request with an HTTP status.
    #[error("ospp-v1 dump endpoint returned HTTP {status}")]
    DumpHttp {
        /// HTTP status code.
        status: u16,
    },
    /// A transport failed; `kind` names the layer without echoing the URL.
    #[error("ospp-v1 {kind} transport failed: {message}")]
    Transport {
        /// Transport layer (`socket`, `websocket`, `dump-http`, `dump-url`, `io`).
        kind: &'static str,
        /// Failure description with no bearer token.
        message: String,
    },
    /// A received frame is not part of the closed `ospp-v1` frame set.
    #[error("ospp-v1 protocol violation: {0}")]
    Protocol(String),
    /// The server answered with an `error` frame.
    #[error("ospp-v1 server error ({code}): {message}")]
    Server {
        /// Correlation id when the error answers a specific request.
        id: Option<String>,
        /// Typed code from the server.
        code: String,
        /// Human-readable explanation.
        message: String,
    },
    /// An ECDSA P-256 signature did not verify over the reconstructed transcript.
    #[error("ospp-v1 signature verification failed")]
    InvalidSignature,
    /// Hex, SEC1, or scalar key material was malformed.
    #[error("ospp-v1 key material is invalid: {0}")]
    InvalidKey(String),
    /// An RFC 9180 HPKE operation failed.
    #[error("ospp-v1 hpke operation failed: {0}")]
    Hpke(String),
    /// The session did not answer within the injected I/O bound.
    #[error("ospp-v1 session timed out")]
    Timeout,
    /// The session thread is gone or was closed by the caller.
    #[error("ospp-v1 session is closed")]
    Closed,
    /// A sealed dump stream ended before its mandatory `len = 0` EOF frame.
    #[error("ospp-v1 dump stream is truncated")]
    TruncatedDump,
    /// The injected machine-key file could not be read or created.
    #[error("ospp-v1 device key I/O failed at {path}: {message}")]
    KeyStore {
        /// Injected key path.
        path: String,
        /// Underlying failure.
        message: String,
    },
    /// The injected pairing-state or vault file could not be read or created.
    #[error("ospp-v1 state I/O failed at {path}: {message}")]
    State {
        /// Injected state path.
        path: String,
        /// Underlying failure.
        message: String,
    },
    /// A pairing handle or server-supplied URL is malformed.
    #[error("ospp-v1 pairing URL is invalid: {0}")]
    InvalidPairingUrl(String),
    /// Nobody approved the pairing before the injected window elapsed.
    #[error("ospp-v1 pairing window closed\nnext: open the pairing URL again")]
    PairingWindowClosed,
    /// No endpoint was named by a flag, a positional URL, or a saved pairing record.
    #[error("ospp-v1 has no endpoint: pass a URL or pair once")]
    NoEndpoint,
    /// The saved pairing record names another endpoint than the one requested.
    #[error("ospp-v1 record pairs {saved}, not the requested endpoint")]
    EndpointMismatch {
        /// The endpoint the record already pairs with.
        saved: String,
    },
    /// The operating-system random source failed.
    #[error("ospp-v1 entropy source failed: {0}")]
    Entropy(String),
}

impl OsppError {
    /// The typed server code when this error came from an `error` frame.
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Server { code, .. } => Some(code),
            _ => None,
        }
    }

    /// Build a server-error variant from a received frame.
    pub fn server(id: Option<String>, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Server {
            id,
            code: code.into(),
            message: message.into(),
        }
    }
}

impl From<io::Error> for OsppError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Self::Timeout,
            io::ErrorKind::UnexpectedEof => Self::TruncatedDump,
            _ => Self::Transport {
                kind: "io",
                message: error.to_string(),
            },
        }
    }
}

impl From<tungstenite::Error> for OsppError {
    fn from(error: tungstenite::Error) -> Self {
        match error {
            tungstenite::Error::Io(error) => error.into(),
            tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => {
                Self::Closed
            }
            tungstenite::Error::Utf8(error) => {
                Self::Protocol(format!("frame is not UTF-8: {error}"))
            }
            other => Self::Transport {
                kind: "websocket",
                message: other.to_string(),
            },
        }
    }
}
