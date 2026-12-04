//! Length-independent AF_UNIX socket paths for one world's control plane.
//!
//! A world name has no length cap, so a socket path that embeds it can overflow `sun_path` (108
//! bytes). Every socket of a world therefore lives directly in `<runtime>/slipfork/` under a
//! fixed-width digest of the world name: `<digest>.sock` (control), `<digest>-oneoff.sock` (the
//! one-off door), and `<digest>-pty-<seq>.sock` (one console). The name itself never reaches
//! `bind(2)` or `connect(2)`, and the path length is bounded by the digest, not by the name.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

/// Hex characters of the world's SHA-256 that name its sockets: 64 bits. Even 10 000 worlds on one
/// host collide with probability near 3e-12, and the short digest keeps a `/var/tmp` runtime dir of
/// up to 68 bytes inside `sun_path`.
const DIGEST_HEX_LEN: usize = 16;

/// A socket path must stay below this many bytes: `sun_path` is 108 with the trailing NUL, and the
/// margin keeps the check honest on every libc.
const SUN_PATH_BUDGET: usize = 100;

/// Fixed-width identifier of one world's sockets, derived from the world name alone.
pub(crate) fn world_digest(world: &str) -> String {
    let mut hex = hex::encode(Sha256::digest(world.as_bytes()));
    hex.truncate(DIGEST_HEX_LEN);
    hex
}

/// `<runtime>/slipfork/<digest><suffix>` for the world whose pod root is `pods_root`.
///
/// `pods_root` is `<runtime>/slipfork/pods/<world>`, as [`RuntimePods`](crate::RuntimePods)
/// composes it. The path depends on the world name only through its digest, so it is never longer
/// than the runtime directory plus a fixed tail. Callers that return `Result` refuse a runtime
/// directory that is itself too long; they never shorten the name.
pub(crate) fn socket_path(pods_root: &Path, suffix: &str) -> PathBuf {
    let world = pods_root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let slipfork = pods_root
        .parent()
        .and_then(Path::parent)
        .unwrap_or(pods_root);
    slipfork.join(format!("{}{suffix}", world_digest(world)))
}

/// `<runtime>/slipfork/<digest>.sock`: the world's control socket.
///
/// # Errors
///
/// Fails when even the digest-named path overflows `sun_path`, which only a runtime directory of
/// 69 bytes or more can cause.
pub fn control_socket_path(pods_root: &Path) -> Result<PathBuf> {
    bounded(socket_path(pods_root, ".sock"), "control socket")
}

/// `<runtime>/slipfork/<digest>-pty-<seq>.sock`: the `--console-socket` for one `crun exec --tty`.
///
/// # Errors
///
/// Fails when the digest-named path overflows `sun_path`; see [`control_socket_path`].
pub fn console_socket_path(pods_root: &Path, seq: u64) -> Result<PathBuf> {
    bounded(
        socket_path(pods_root, &format!("-pty-{seq}.sock")),
        "PTY console socket",
    )
}

/// `<runtime>/slipfork/<digest>-oneoff.sock`: the one-off door's listener.
#[must_use]
pub fn one_off_socket_path(pods_root: &Path) -> PathBuf {
    socket_path(pods_root, "-oneoff.sock")
}

fn bounded(path: PathBuf, label: &str) -> Result<PathBuf> {
    if path.as_os_str().as_encoded_bytes().len() >= SUN_PATH_BUDGET {
        return Err(Error::Protocol {
            message: format!(
                "{label} `{}` exceeds the AF_UNIX path limit; shorten the runtime dir (`$XDG_RUNTIME_DIR`)",
                path.display()
            ),
        });
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::layout::WorldName;

    /// A valid world name of `len` bytes: a letter, then cycling `a 0 - . _`, so every name
    /// exercises the full `[a-z0-9][a-z0-9._-]*` alphabet.
    fn valid_name(len: usize) -> String {
        const TAIL: &[u8] = b"a0-._";
        std::iter::once('x')
            .chain((1..len).map(|index| char::from(TAIL[index % TAIL.len()])))
            .collect()
    }

    #[test]
    fn socket_paths_are_bounded_by_the_digest_for_every_world_name() {
        let runtime_pods = Path::new("/run/user/1000/slipfork/pods");
        let mut seen = HashSet::new();
        for len in 1..=300 {
            let name = valid_name(len);
            let world = WorldName::parse(&name).expect("every generated name is a valid world");
            let pods_root = runtime_pods.join(world.as_str());
            for path in [
                control_socket_path(&pods_root).expect("control socket fits sun_path"),
                console_socket_path(&pods_root, 1 << 40).expect("console socket fits sun_path"),
                one_off_socket_path(&pods_root),
            ] {
                assert_eq!(path.parent(), Some(Path::new("/run/user/1000/slipfork")));
                assert!(
                    path.as_os_str().as_encoded_bytes().len() < SUN_PATH_BUDGET,
                    "{} must stay under the sun_path budget",
                    path.display()
                );
                assert!(
                    len < 20 || !path.to_string_lossy().contains(&name),
                    "the world name must never reach the socket path"
                );
                assert!(seen.insert(path), "every world and socket kind is distinct");
            }
        }
    }

    #[test]
    fn the_forty_and_eighteen_byte_names_fork_on_a_default_runtime() {
        let branch = "b".repeat(40);
        let project = "p".repeat(18);
        let world = format!("{branch}--{project}");
        let pods_root = Path::new("/run/user/1000/slipfork/pods").join(&world);
        let path = control_socket_path(&pods_root).expect("the digest keeps the path short");
        assert_eq!(
            path.file_name().map(|name| name.len()),
            Some(DIGEST_HEX_LEN + ".sock".len())
        );
    }

    #[test]
    fn an_overlong_runtime_dir_is_refused_not_the_name() {
        let runtime = format!("/run/user/1000/{}", "a".repeat(120));
        let pods_root = Path::new(&runtime).join("slipfork/pods/demo");
        assert!(control_socket_path(&pods_root).is_err());
    }
}
