//! The `uv` pod contract: the world-owned venv every `uv` pod binds, the environment every such pod
//! pins, and the one-line classification of uv's interpreter-mismatch error.

/// The fixed in-pod path of the world-owned venv every pod of a `uv` world binds. Never the host's
/// `.venv`: pods never read or write the checkout, and the venv lives in a world-owned Btrfs
/// subvolume that forks snapshot with the world.
pub const UV_PROJECT_VENV: &str = "/opt/slipfork/venv";

/// The `uv` environment pinned on pods: the image's own interpreter only, never a managed CPython
/// downloaded into a pod's `$HOME` (which the service pod would not have), and the container
/// venv at [`UV_PROJECT_VENV`].
pub const UV_POD_ENV: &[(&str, &str)] = &[
    ("UV_PYTHON_DOWNLOADS", "never"),
    ("UV_PYTHON_PREFERENCE", "only-system"),
    ("UV_PROJECT_ENVIRONMENT", UV_PROJECT_VENV),
];

/// The `uv` error that means the image's Python cannot satisfy `requires-python`, as one line.
///
/// Both wordings uv uses for an unsatisfiable interpreter are matched; any other failure stays
/// the raw exit line.
#[must_use]
pub fn uv_interpreter_mismatch(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|line| {
        let plain = strip_ansi(line);
        let text = plain.trim().strip_prefix("error:")?.trim();
        (text.starts_with("No interpreter found for Python")
            || text.contains("incompatible with the project's Python requirement"))
        .then(|| text.to_owned())
    })
}

/// Removes CSI colour and style sequences. Pods force `CLICOLOR_FORCE=1`, so uv colours its
/// `error:` label even though the pod's stdout is a pipe.
fn strip_ansi(line: &str) -> String {
    let mut plain = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            // A CSI sequence ends at its first final byte, `@` through `~`.
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            plain.push(ch);
        }
    }
    plain
}

/// The `uv` workspace manifest. `uv sync` reads it beside `uv.lock`, so its bytes are part of the
/// install stamp: an edit to it alone must re-run the install.
pub(crate) const UV_MANIFEST: &str = "pyproject.toml";
