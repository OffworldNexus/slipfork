//! Who is answering on `daemon.sock`: a client tells the running daemon's build apart from its own.
//!
//! `make install`, or a package upgrade that leaves the old unit running, can keep
//! `slipfork __daemon` serving old code on the same socket. The `ping` reply therefore carries
//! the daemon's compiled version, canonical binary path, and a cheap build stamp (mtime + size
//! read from one `metadata` call), so a rebuild at the same path invalidates the running daemon
//! instead of silently serving the old behaviour. A connecting verb that finds a stale daemon
//! hands it over (`client::handover`); a read-only verb refuses and names `slipfork up`.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::{Value, json};

use super::client::DaemonError;

/// One binary build, identified by its mtime and byte length from a single `metadata` call.
///
/// No hashing: a rebuild rewrites the file (or bumps its mtime), which is enough to tell the
/// running daemon apart from the binary now installed at the very same path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BuildStamp {
    mtime_ns: u64,
    len: u64,
}

impl BuildStamp {
    /// Stats `path` once; `None` when it cannot be read, so identity construction never fails.
    fn read(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        let modified = metadata.modified().ok()?;
        let elapsed = modified.duration_since(UNIX_EPOCH).ok()?;
        Some(Self {
            mtime_ns: u64::try_from(elapsed.as_nanos()).ok()?,
            len: metadata.len(),
        })
    }

    /// The stamp a `ping` reply reports, when it carries one.
    fn from_reply(reply: &Value) -> Option<Self> {
        let build = reply.get("build")?;
        Some(Self {
            mtime_ns: build.get("mtime_ns")?.as_u64()?,
            len: build.get("len")?.as_u64()?,
        })
    }

    fn to_json(self) -> Value {
        json!({ "mtime_ns": self.mtime_ns, "len": self.len })
    }
}

/// One `slipfork` binary: its canonical path, compiled version, and the build at that path.
#[derive(Debug, Clone)]
pub(crate) struct DaemonIdentity {
    exe: PathBuf,
    version: &'static str,
    /// Stat'ed once per identity — the daemon at start-up, the client once per handshake — so a
    /// rebuild between spawn and handshake can never masquerade as a matching identity.
    stamp: Option<BuildStamp>,
}

/// What a `ping` reply proves about the daemon that answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Standing {
    /// The same binary path, compiled version, and build stamp as this CLI.
    Current,
    /// Another build is serving: an older daemon the connecting verb may hand over from.
    Stale(StaleDaemon),
}

/// The running daemon a `ping` reply describes, when that daemon is not this build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StaleDaemon {
    /// The pid the reply names, when it names one that can be signalled.
    pub(crate) pid: Option<u32>,
    /// The compiled version the daemon reports; `None` for a daemon that predates identity.
    pub(crate) version: Option<String>,
    /// Its binary path, when its reply names one.
    exe: Option<PathBuf>,
    skew: Skew,
}

impl StaleDaemon {
    /// A daemon that cannot even answer `ping`: no pid, version, or path can be proven.
    #[must_use]
    pub(crate) fn unidentified() -> Self {
        Self {
            pid: None,
            version: None,
            exe: None,
            skew: Skew::Predates,
        }
    }

    /// The version as a handover line prints it: the daemon's own, or `unknown`.
    #[must_use]
    pub(crate) fn version_label(&self) -> &str {
        self.version.as_deref().unwrap_or("unknown")
    }
}

/// Why a `ping` reply from another build was classified stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Skew {
    /// The reply carries no identity fields at all.
    Predates,
    /// Another binary, or another compiled version.
    Other,
    /// Same path and version, but the file there was rewritten after the daemon started.
    Rebuilt,
    /// Same path and version, but the daemon's `ping` predates the build stamp.
    NoStamp,
}

impl Skew {
    /// The clause that says why a same-path daemon is still a stale build.
    fn detail(self) -> &'static str {
        match self {
            Self::Predates | Self::Other => "",
            Self::Rebuilt => {
                " — a stale build: the binary at this path was rebuilt after that daemon started"
            }
            Self::NoStamp => " — a stale build: its `ping` carries no build stamp",
        }
    }
}

impl DaemonIdentity {
    /// This process's own identity, from the binary its composition root resolved.
    ///
    /// A binary that cannot be stat'ed still yields a usable identity; the stamp is simply absent.
    #[must_use]
    pub(crate) fn new(exe: &Path) -> Self {
        let exe = canonical_exe(exe);
        Self {
            stamp: BuildStamp::read(&exe),
            exe,
            version: env!("CARGO_PKG_VERSION"),
        }
    }

    /// The canonical path of this binary, echoed in the daemon's `ping` reply.
    #[must_use]
    pub(crate) fn exe(&self) -> &Path {
        &self.exe
    }

    /// The version this binary was compiled from, echoed in the daemon's `ping` reply.
    #[must_use]
    pub(crate) fn version(&self) -> &'static str {
        self.version
    }

    /// The build stamp as the daemon's `ping` reply carries it; `null` when this exe is unreadable.
    #[must_use]
    pub(crate) fn build(&self) -> Value {
        self.stamp.map_or(Value::Null, BuildStamp::to_json)
    }

    /// The identity fields of the daemon's `ping` reply: path, version, and build stamp.
    ///
    /// One owner for the reply's identity shape, so the daemon arm never restates it.
    #[must_use]
    pub(crate) fn ping_fields(&self) -> Value {
        json!({
            "version": self.version(),
            "exe": self.exe().display().to_string(),
            "build": self.build(),
        })
    }

    /// Classifies the `ping` reply of the daemon just connected to.
    ///
    /// # Errors
    ///
    /// Refuses with `daemon-skew` only when this CLI cannot stat its own binary: no build can be
    /// proven, so no daemon is trusted and none is handed over to an unverifiable build.
    pub(crate) fn standing(&self, reply: &Value) -> Result<Standing, DaemonError> {
        let pid = reply_pid(reply);
        let (Some(exe), Some(version)) = (
            reply.get("exe").and_then(Value::as_str),
            reply.get("version").and_then(Value::as_str),
        ) else {
            return Ok(Standing::Stale(StaleDaemon {
                pid,
                version: None,
                exe: None,
                skew: Skew::Predates,
            }));
        };
        let daemon = canonical_exe(Path::new(exe));
        let skew = if daemon != self.exe || version != self.version {
            Skew::Other
        } else {
            match (self.stamp, BuildStamp::from_reply(reply)) {
                (Some(mine), Some(theirs)) if mine == theirs => return Ok(Standing::Current),
                (Some(_), Some(_)) => Skew::Rebuilt,
                (Some(_), None) => Skew::NoStamp,
                (None, _) => return Err(self.unverifiable()),
            }
        };
        Ok(Standing::Stale(StaleDaemon {
            pid,
            version: Some(version.to_owned()),
            exe: Some(daemon),
            skew,
        }))
    }

    /// The refusal a read-only verb gives a stale daemon: `slipfork up` hands it over.
    #[must_use]
    pub(crate) fn refusal(&self, stale: &StaleDaemon, socket: &Path) -> DaemonError {
        let next = "next: slipfork up";
        let message = match (stale.skew, stale.exe.as_deref()) {
            (Skew::Predates, _) => format!(
                "the running daemon at `{}` predates this CLI (its `ping` carries no version), \
                 this CLI is `{}` ({})\n{next}",
                socket.display(),
                self.exe.display(),
                self.version,
            ),
            (skew, daemon) => format!(
                "the running daemon is `{}` ({}){}; this CLI is `{}` ({})\n{next}",
                daemon.unwrap_or(socket).display(),
                stale.version_label(),
                skew.detail(),
                self.exe.display(),
                self.version,
            ),
        };
        DaemonError::new("daemon-skew", message)
    }

    fn unverifiable(&self) -> DaemonError {
        DaemonError::new(
            "daemon-skew",
            format!(
                "this CLI's own binary `{}` could not be stat'ed, so the running daemon cannot be verified\n\
                 next: reinstall slipfork, then run `slipfork up`",
                self.exe.display()
            ),
        )
    }
}

/// The pid a `ping` reply reports, when it names one that can be signalled: a `0`, a negative,
/// or an out-of-range value must never reach a `kill`.
fn reply_pid(reply: &Value) -> Option<u32> {
    reply
        .get("pid")
        .and_then(Value::as_u64)
        .filter(|pid| *pid > 0 && *pid <= i32::MAX as u64)
        .map(|pid| pid as u32)
}

/// The canonical path of a binary, so `~/.local/bin/slipfork` and `/usr/bin/slipfork` never
/// alias through a symlink or a relative `$0`.
#[must_use]
pub(crate) fn canonical_exe(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real file under `/var/tmp` (disk, never RAM `/tmp`), so `metadata` drives the stamp.
    fn scratch(name: &str, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::Builder::new()
            .prefix("slipfork-identity-")
            .tempdir_in("/var/tmp")
            .expect("scratch directory under /var/tmp");
        let path = directory.path().join(name);
        std::fs::write(&path, bytes).expect("write the scratch binary");
        (directory, path)
    }

    /// The one and only `next: …` line of a refusal, proving no second remedy is embedded.
    fn single_next(error: &DaemonError) -> &str {
        assert_eq!(error.code, "daemon-skew");
        let mut remedies = error
            .message
            .lines()
            .filter(|line| line.starts_with("next: "));
        let next = remedies
            .next()
            .unwrap_or_else(|| panic!("no remedy line: {}", error.message));
        assert!(
            remedies.next().is_none(),
            "more than one remedy line: {}",
            error.message
        );
        next
    }

    fn stale_of(standing: Standing) -> StaleDaemon {
        match standing {
            Standing::Stale(stale) => stale,
            Standing::Current => panic!("expected a stale daemon"),
        }
    }

    const SOCKET: &str = "/run/user/1000/slipfork/daemon.sock";

    #[test]
    fn a_daemon_from_another_binary_is_stale_and_its_refusal_names_both() {
        let (_directory, own) = scratch("slipfork", b"own");
        let client = DaemonIdentity::new(&own);
        let reply = json!({
            "pong": true,
            "pid": 7,
            "version": "0.0.1",
            "exe": "/opt/slipfork/slipfork",
            "build": { "mtime_ns": 1, "len": 2 },
        });
        let stale = stale_of(client.standing(&reply).expect("a readable CLI classifies"));
        assert_eq!(stale.pid, Some(7));
        assert_eq!(stale.version_label(), "0.0.1");
        let error = client.refusal(&stale, Path::new(SOCKET));
        assert!(error.message.contains("`/opt/slipfork/slipfork` (0.0.1)"));
        assert!(
            error
                .message
                .contains(&format!("`{}`", client.exe().display()))
        );
        assert_eq!(single_next(&error), "next: slipfork up");
    }

    /// An in-place upgrade keeps the path and version but swaps the bytes: the old build is stale.
    #[test]
    fn a_rebuilt_binary_at_the_same_path_is_stale() {
        let (_directory, own) = scratch("slipfork", b"old build");
        let client = DaemonIdentity::new(&own);
        let reply = json!({
            "pong": true,
            "pid": 9,
            "version": env!("CARGO_PKG_VERSION"),
            "exe": client.exe().display().to_string(),
            "build": { "mtime_ns": 1, "len": 1 },
        });
        let stale = stale_of(client.standing(&reply).expect("a readable CLI classifies"));
        assert_eq!(stale.skew, Skew::Rebuilt);
        assert_eq!(stale.pid, Some(9));
        let error = client.refusal(&stale, Path::new(SOCKET));
        assert!(error.message.contains("stale build"), "{}", error.message);
        assert!(error.message.contains("rebuilt"), "{}", error.message);
        assert_eq!(single_next(&error), "next: slipfork up");
    }

    /// A daemon that reports path and version but no stamp cannot prove it is this build.
    #[test]
    fn a_reply_without_a_build_stamp_is_stale() {
        let (_directory, own) = scratch("slipfork", b"own");
        let client = DaemonIdentity::new(&own);
        let reply = json!({
            "pong": true,
            "version": env!("CARGO_PKG_VERSION"),
            "exe": client.exe().display().to_string(),
        });
        let stale = stale_of(client.standing(&reply).expect("a readable CLI classifies"));
        assert_eq!(stale.skew, Skew::NoStamp);
        let error = client.refusal(&stale, Path::new(SOCKET));
        assert!(
            error.message.contains("no build stamp"),
            "{}",
            error.message
        );
    }

    /// A reply naming a pid that cannot be signalled must never hand a `0` to a `kill`.
    #[test]
    fn an_unusable_pid_is_dropped_from_the_stale_daemon() {
        let (_directory, own) = scratch("slipfork", b"own");
        let client = DaemonIdentity::new(&own);
        let reply = json!({
            "pong": true,
            "pid": 0,
            "version": "0.0.1",
            "exe": "/opt/slipfork/slipfork",
            "build": { "mtime_ns": 1, "len": 2 },
        });
        let stale = stale_of(client.standing(&reply).expect("a readable CLI classifies"));
        assert_eq!(stale.pid, None);
    }

    /// A pre-identity daemon has a pid and no version: stale, and refused without a version.
    #[test]
    fn the_legacy_daemon_is_stale_and_names_no_version() {
        let (_directory, own) = scratch("slipfork", b"own");
        let client = DaemonIdentity::new(&own);
        let reply = json!({ "pong": true, "pid": 7, "worlds": 0 });
        let stale = stale_of(client.standing(&reply).expect("a readable CLI classifies"));
        assert_eq!(stale.pid, Some(7));
        assert_eq!(stale.version_label(), "unknown");
        let error = client.refusal(&stale, Path::new("/run/user/1000/daemon.sock"));
        assert!(error.message.contains("predates this CLI"));
        assert!(error.message.contains("/run/user/1000/daemon.sock"));
        assert!(
            error
                .message
                .contains(&format!("`{}`", client.exe().display()))
        );
        assert_eq!(single_next(&error), "next: slipfork up");
    }

    #[test]
    fn this_binarys_own_reply_is_current() {
        let (_directory, own) = scratch("slipfork", b"own");
        let client = DaemonIdentity::new(&own);
        let reply = json!({
            "pong": true,
            "version": env!("CARGO_PKG_VERSION"),
            "exe": client.exe().display().to_string(),
            "build": client.build(),
        });
        assert_eq!(
            client.standing(&reply).expect("a readable CLI classifies"),
            Standing::Current
        );
    }

    /// An exe that cannot be stat'ed fails closed: no build can be proven, so no daemon is trusted.
    #[test]
    fn an_exe_that_cannot_be_statted_refuses_the_daemon() {
        let client = DaemonIdentity::new(Path::new("/nonexistent-slipfork/self"));
        assert!(client.build().is_null());
        let reply = json!({
            "pong": true,
            "version": env!("CARGO_PKG_VERSION"),
            "exe": "/nonexistent-slipfork/self",
        });
        let error = client
            .standing(&reply)
            .expect_err("an unverifiable CLI must refuse the daemon");
        assert!(
            error.message.contains("could not be stat'ed"),
            "{}",
            error.message
        );
        assert_eq!(
            single_next(&error),
            "next: reinstall slipfork, then run `slipfork up`"
        );
    }
}
